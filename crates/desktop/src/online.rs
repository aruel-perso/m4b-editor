use crate::{modal, state_directory, ui_media, App};
use anyhow::{ensure, Context, Result};
use eframe::egui;
use m4b_editor_core::{DesktopFfmpeg, Job, Metadata};
use reqwest::{blocking::Client, redirect, StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex, Weak},
    time::{Duration, Instant},
};

const SEARCH: &str = "https://openlibrary.org/search.json";
const JSON_LIMIT: usize = 256 * 1024;
const COVER_LIMIT: usize = 4 * 1024 * 1024;
static REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Clone, Deserialize)]
struct Match {
    key: String,
    title: String,
    #[serde(default)]
    author_name: Vec<String>,
    cover_i: Option<u64>,
    first_publish_year: Option<i32>,
    #[serde(skip)]
    edition: Option<String>,
    #[serde(default)]
    editions: Value,
}

impl Match {
    fn author(&self) -> String {
        self.author_name.join(", ")
    }
}

fn replace(field: &mut String, candidate: &str) -> bool {
    if candidate.is_empty() || field == candidate {
        return false;
    }
    *field = candidate.to_owned();
    true
}

fn catalog_path(key: &str, prefix: &str, suffix: char) -> Option<String> {
    let key = key.strip_prefix(prefix).unwrap_or(key);
    let id = key.strip_prefix("OL")?.strip_suffix(suffix)?;
    (!id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("{prefix}{key}"))
}

fn meaningful(text: &str, limit: usize) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty()
        && text.len() <= limit
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')))
    .then_some(text)
}

fn field(value: &Value, limit: usize) -> &str {
    value
        .as_str()
        .or_else(|| value["value"].as_str())
        .and_then(|text| meaningful(text, limit))
        .unwrap_or_default()
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn joined(value: &Value) -> String {
    items(value)
        .map(|entry| field(entry, 512))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn edition_series<'a>(found: &Match, edition: &'a Value) -> (&'a str, &'a str) {
    let edition_key = edition["key"]
        .as_str()
        .and_then(|key| catalog_path(key, "/books/", 'M'));
    if found.edition.is_none() || edition_key != found.edition {
        return Default::default();
    }
    if let Some(works) = edition["works"].as_array() {
        if !works.is_empty()
            && !works
                .iter()
                .any(|work| work["key"].as_str() == Some(found.key.as_str()))
        {
            return Default::default();
        }
    }

    let mut series = "";
    if !edition["series"].is_null() {
        let Some(entries) = edition["series"].as_array() else {
            return Default::default();
        };
        for entry in entries {
            let Some(name) = entry.as_str().map(str::trim) else {
                return Default::default();
            };
            if name.is_empty() {
                continue;
            }
            // The MARC importer joins the series and its numbering using " -- ".
            if !Metadata::valid_series_or_volume(name)
                || name.contains(" -- ")
                || (!series.is_empty() && series != name)
            {
                return Default::default();
            }
            series = name;
        }
    }
    if let Some((name, number)) = series.rsplit_once(" #") {
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let valid_number = number.split_once('.').map_or_else(
            || digits(number),
            |(whole, fraction)| digits(whole) && digits(fraction),
        );
        if name.is_empty() || name.contains('#') || name != name.trim() || !valid_number {
            return Default::default();
        }
        (name, number)
    } else if series.contains('#') {
        Default::default()
    } else {
        (series, "")
    }
}

struct Details {
    metadata: Metadata,
    cover_id: Option<u64>,
    failure: Option<&'static str>,
}

impl Details {
    fn from_records(found: &Match, work: &Value, edition: &Value) -> Self {
        let description = [
            field(&work["description"], 32_768),
            field(&edition["description"], 32_768),
        ]
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or_default();
        let mut genre = joined(&work["subjects"]);
        if genre.is_empty() {
            genre = joined(&edition["subjects"]);
        }
        let date = [
            field(&edition["publish_date"], 512),
            field(&work["first_publish_date"], 512),
        ]
        .into_iter()
        .find(|text| !text.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            found
                .first_publish_year
                .filter(|year| *year != 0)
                .map(|year| year.to_string())
        })
        .unwrap_or_default();
        let book_language = items(&edition["languages"])
            .filter_map(|entry| entry["key"].as_str()?.strip_prefix("/languages/"))
            .find(|code| code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_lowercase()))
            .unwrap_or_default();
        let cover_id = [&edition["covers"], &work["covers"]]
            .into_iter()
            .flat_map(items)
            .filter_map(Value::as_u64)
            .find(|id| *id != 0);
        let (series, volume) = edition_series(found, edition);
        Self {
            metadata: Metadata {
                series: series.to_owned(),
                volume: volume.to_owned(),
                description: description.to_owned(),
                genre,
                date,
                publisher: joined(&edition["publishers"]),
                book_language: book_language.to_owned(),
                narrator: field(&edition["narrator"], 512).to_owned(),
                copyright: field(&edition["copyright"], 512).to_owned(),
                ..Metadata::default()
            },
            cover_id,
            failure: None,
        }
    }

    fn apply(&self, metadata: &mut Metadata) -> bool {
        let source = &self.metadata;
        let mut changed = false;
        if metadata.volume.is_empty()
            && (source.volume.is_empty()
                || metadata.series.is_empty()
                || metadata.series == source.series)
        {
            changed |= replace(&mut metadata.series, &source.series);
            changed |= replace(&mut metadata.volume, &source.volume);
        }
        [
            (&mut metadata.description, &source.description),
            (&mut metadata.genre, &source.genre),
            (&mut metadata.date, &source.date),
            (&mut metadata.publisher, &source.publisher),
            (&mut metadata.book_language, &source.book_language),
            (&mut metadata.narrator, &source.narrator),
            (&mut metadata.copyright, &source.copyright),
        ]
        .into_iter()
        .fold(changed, |changed, (field, candidate)| {
            replace(field, candidate) || changed
        })
    }
}

fn details(found: &Match, active: &Weak<()>) -> Details {
    fn record(path: &str, active: &Weak<()>) -> Result<Value> {
        let url = Url::parse(&format!("https://openlibrary.org{path}"))?;
        Ok(serde_json::from_slice(&request(url, JSON_LIMIT, active)?)?)
    }

    let work = record(&format!("{}.json", found.key), active);
    let edition = match &found.edition {
        Some(path) => record(&format!("{path}.json"), active),
        None => record(&format!("{}/editions.json?limit=1", found.key), active)
            .map(|value| value["entries"].get(0).cloned().unwrap_or_default()),
    };
    let mut details = Details::from_records(
        found,
        work.as_ref().unwrap_or(&Value::Null),
        edition.as_ref().unwrap_or(&Value::Null),
    );
    details.failure = edition
        .err()
        .or_else(|| work.err())
        .map(|error| search_failure(&error));
    details
}

fn archive_cover_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| host == "archive.org" || host.ends_with(".archive.org"))
}

fn request(url: Url, limit: usize, active: &Weak<()>) -> Result<Vec<u8>> {
    let cover = url.host_str() == Some("covers.openlibrary.org");
    let redirect = if cover {
        // Archived covers can pass through archive.org to an Archive storage node.
        redirect::Policy::custom(|attempt| {
            if attempt.previous().len() <= 3 && archive_cover_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        })
    } else {
        redirect::Policy::none()
    };
    ensure!(active.strong_count() != 0, "Lookup cancelled");
    let mut last_request = REQUEST
        .lock()
        .map_err(|_| anyhow::anyhow!("Lookup unavailable"))?;
    ensure!(active.strong_count() != 0, "Lookup cancelled");
    if let Some(previous) = *last_request {
        std::thread::sleep(Duration::from_secs(1).saturating_sub(previous.elapsed()));
    }
    ensure!(active.strong_count() != 0, "Lookup cancelled");
    *last_request = Some(Instant::now());
    let client = Client::builder()
        .https_only(true)
        .redirect(redirect)
        .referer(false)
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(12))
        .user_agent(concat!(
            "M4B Editor/",
            env!("CARGO_PKG_VERSION"),
            " (aruel-perso@users.noreply.github.com)"
        ))
        .build()?;
    let response = client.get(url).send()?.error_for_status()?;
    ensure!(
        response.status().is_success(),
        "Lookup HTTP status {}",
        response.status()
    );
    ensure!(
        response
            .content_length()
            .is_none_or(|size| size <= limit as u64),
        "Lookup response exceeds limit"
    );
    let mut bytes = Vec::new();
    response.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "Lookup response exceeds limit");
    Ok(bytes)
}

fn search_url(title: &str, author: &str) -> Result<Url> {
    let mut url = Url::parse(SEARCH)?;
    ensure!(
        title.len() <= 250 && author.len() <= 250 && !(title.is_empty() && author.is_empty()),
        "Invalid query length"
    );
    let mut parameters = url.query_pairs_mut();
    parameters
        .append_pair(
            "fields",
            "key,title,author_name,cover_i,first_publish_year,editions,editions.key",
        )
        .append_pair("limit", "12");
    if !title.is_empty() {
        parameters.append_pair("title", title);
    }
    if !author.is_empty() {
        parameters.append_pair("author", author);
    }
    drop(parameters);
    Ok(url)
}

fn parse_results(bytes: &[u8]) -> Result<Vec<Match>> {
    #[derive(Deserialize)]
    struct Response {
        docs: Vec<Match>,
    }
    let results: Response = serde_json::from_slice(bytes)?;
    let safe_text = |text: &str| {
        !text.trim().is_empty() && text.len() <= 512 && !text.chars().any(char::is_control)
    };
    Ok(results
        .docs
        .into_iter()
        .take(12)
        .filter_map(|mut entry| {
            entry.key = catalog_path(&entry.key, "/works/", 'W')?;
            if !safe_text(&entry.title) {
                return None;
            }
            entry.title = entry.title.trim().to_owned();
            entry.author_name.retain(|value| safe_text(value));
            for author in &mut entry.author_name {
                *author = author.trim().to_owned();
            }
            entry.cover_i = entry.cover_i.filter(|id| *id != 0);
            entry.edition = items(&entry.editions["docs"])
                .find_map(|doc| catalog_path(doc["key"].as_str()?, "/books/", 'M'));
            entry.editions = Value::Null;
            Some(entry)
        })
        .collect())
}

struct Cover {
    bytes: Vec<u8>,
    texture: egui::TextureHandle,
}

fn cover(id: u64, backend: &DesktopFfmpeg, active: &Weak<()>) -> Result<CoverImage> {
    let url = Url::parse(&format!(
        "https://covers.openlibrary.org/b/id/{id}-M.jpg?default=false"
    ))?;
    let bytes = request(url, COVER_LIMIT, active)?;
    ensure!(active.strong_count() != 0, "Lookup cancelled");
    decode_cover(&bytes, backend)
}

fn decode_cover(bytes: &[u8], backend: &DesktopFfmpeg) -> Result<(Vec<u8>, egui::ColorImage)> {
    let filename = if bytes.starts_with(b"\xff\xd8\xff") {
        "download.jpg"
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "download.png"
    } else {
        anyhow::bail!("Unrecognized cover format");
    };
    let dir = tempfile::tempdir()?;
    let input = dir.path().join(filename);
    let output = dir.path().join("cover.png");
    std::fs::write(&input, bytes)?;
    backend.extract_still_cover_preview(&input, &output)?;
    let image = ui_media::load_cover(backend, &output, 560)?;
    ensure!(
        image.size[0] >= 2 && image.size[1] >= 2,
        "Cover placeholder"
    );
    Ok((std::fs::read(output)?, image))
}

fn persist_cover(project: Option<&Path>, png: &[u8]) -> Result<PathBuf> {
    let directory = project.map_or_else(
        || state_directory().join("covers"),
        |path| path.with_extension("assets"),
    );
    std::fs::create_dir_all(&directory)?;
    let directory = dunce::canonicalize(directory)?;
    let mut file = tempfile::Builder::new()
        .prefix("online-cover-")
        .suffix(".png")
        .tempfile_in(directory)?;
    file.write_all(png)?;
    file.as_file().sync_all()?;
    Ok(file.keep()?.1)
}

type CoverImage = (Vec<u8>, egui::ColorImage);
type CoverReply = Result<CoverImage>;

struct Task<T> {
    receiver: mpsc::Receiver<T>,
    active: Arc<()>,
}

impl<T: Send + 'static> Task<T> {
    fn channel() -> (mpsc::Sender<T>, Self) {
        let (sender, receiver) = mpsc::channel();
        (
            sender,
            Self {
                receiver,
                active: Arc::new(()),
            },
        )
    }

    fn start(ctx: &egui::Context, run: impl FnOnce(&Weak<()>) -> T + Send + 'static) -> Self {
        let (sender, task) = Self::channel();
        let active = Arc::downgrade(&task.active);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(run(&active));
            ctx.request_repaint();
        });
        task
    }

    fn poll(task: &mut Option<Self>) -> Option<Result<T, mpsc::TryRecvError>> {
        let result = task.as_ref()?.receiver.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        *task = None;
        Some(result)
    }
}

fn search_failure(error: &anyhow::Error) -> &'static str {
    if let Some(http) = error.downcast_ref::<reqwest::Error>() {
        if http.is_timeout() {
            return "Online lookup timed out. Try again.";
        }
        if http.is_connect() {
            return "Could not connect to Open Library. Check your connection and try again.";
        }
        if http.status() == Some(StatusCode::TOO_MANY_REQUESTS) {
            return "Open Library is limiting requests. Wait a moment and try again.";
        }
    }
    "Online lookup failed. Try again."
}

struct Selection {
    index: usize,
    cover_id: Option<u64>,
    details: Option<Task<Details>>,
    cover: Option<Task<CoverReply>>,
    detail_failure: Option<&'static str>,
    cover_failed: bool,
    cover_applied: bool,
}

#[cfg(test)]
#[derive(Default)]
struct Fixture {
    details: Vec<mpsc::Sender<Details>>,
    covers: Vec<(u64, mpsc::Sender<CoverReply>)>,
}

pub struct Lookup {
    title: String,
    author: String,
    query: Option<(String, String)>,
    results: Vec<Match>,
    covers: HashMap<u64, Cover>,
    selected: Option<Selection>,
    worker: Option<Task<Result<Vec<Match>>>>,
    notice: &'static str,
    #[cfg(test)]
    fixture: Option<Fixture>,
}

impl Lookup {
    pub fn new(metadata: &Metadata) -> Self {
        Self {
            title: metadata.title.clone(),
            author: metadata.author.clone(),
            query: None,
            results: Vec::new(),
            covers: HashMap::new(),
            selected: None,
            worker: None,
            notice: "",
            #[cfg(test)]
            fixture: None,
        }
    }

    fn poll_search(&mut self) {
        match Task::poll(&mut self.worker) {
            Some(Ok(Ok(results))) => {
                self.results = results;
                if self.results.is_empty() {
                    self.query = None;
                    self.notice = "No matching books";
                }
            }
            Some(result) => {
                self.query = None;
                self.notice = match result {
                    Ok(Err(error)) => search_failure(&error),
                    _ => "Online lookup failed. Try again.",
                };
            }
            None => {}
        }
    }

    fn select(&mut self, index: usize, ctx: &egui::Context, app: &mut App) {
        if self
            .selected
            .as_ref()
            .is_some_and(|selection| selection.index == index)
        {
            return;
        }
        let found = &self.results[index];
        app.dirty |= replace(&mut app.project.metadata.title, &found.title);
        app.dirty |= replace(&mut app.project.metadata.author, &found.author());
        self.notice = "";
        // Dropping the previous receivers invalidates both successes and failures,
        // even when a later selection returns to the same record or cover ID.
        self.selected = Some(Selection {
            index,
            cover_id: found.cover_i,
            details: None,
            cover: None,
            detail_failure: None,
            cover_failed: false,
            cover_applied: false,
        });
        self.start_cover(ctx, &app.backend);
        self.start_details(ctx);
    }

    fn start_details(&mut self, ctx: &egui::Context) {
        let Some(selection) = &mut self.selected else {
            return;
        };
        selection.detail_failure = None;
        #[cfg(test)]
        if let Some(fixture) = &mut self.fixture {
            let (sender, task) = Task::channel();
            fixture.details.push(sender);
            selection.details = Some(task);
            return;
        }
        let found = self.results[selection.index].clone();
        selection.details = Some(Task::start(ctx, move |active| details(&found, active)));
    }

    fn start_cover(&mut self, ctx: &egui::Context, backend: &DesktopFfmpeg) {
        let Some(selection) = &mut self.selected else {
            return;
        };
        let Some(id) = selection.cover_id else { return };
        if self.covers.contains_key(&id) || selection.cover.is_some() {
            return;
        }
        selection.cover_failed = false;
        #[cfg(test)]
        if let Some(fixture) = &mut self.fixture {
            let (sender, task) = Task::channel();
            fixture.covers.push((id, sender));
            selection.cover = Some(task);
            return;
        }
        let mut backend = backend.clone();
        backend.job = Job::new(Default::default(), Duration::from_secs(8));
        selection.cover = Some(Task::start(ctx, move |active| cover(id, &backend, active)));
    }

    fn poll_selection(&mut self, ctx: &egui::Context, app: &mut App) {
        let Some(selection) = &mut self.selected else {
            return;
        };
        let mut new_cover = false;
        if let Some(result) = Task::poll(&mut selection.details) {
            match result {
                Ok(details) => {
                    app.dirty |= details.apply(&mut app.project.metadata);
                    selection.detail_failure = details.failure;
                    if selection.cover_id.is_none() {
                        selection.cover_id = details.cover_id;
                        new_cover = selection.cover_id.is_some();
                    }
                }
                Err(_) => selection.detail_failure = Some("Online lookup failed. Try again."),
            }
            ctx.request_repaint();
        }
        if let Some(result) = Task::poll(&mut selection.cover) {
            match result {
                Ok(Ok((bytes, image))) => {
                    if self.covers.len() >= 12 {
                        self.covers.clear();
                    }
                    self.covers.insert(
                        selection.cover_id.unwrap(),
                        Cover {
                            bytes,
                            texture: ctx.load_texture("online cover", image, Default::default()),
                        },
                    );
                }
                _ => selection.cover_failed = true,
            }
            ctx.request_repaint();
        }
        if new_cover {
            self.start_cover(ctx, &app.backend);
        }
    }
}

impl App {
    pub fn show_lookup(&mut self, ctx: &egui::Context) {
        let Some(mut lookup) = self.lookup.take() else {
            return;
        };
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        lookup.poll_search();
        let mut close = false;
        modal(ctx, "online-book-lookup", |ui| {
            ui.heading(self.text("Search books and covers online"));
            ui.label(self.text("Open Library receives the title and author you submit."));
            ui.label(self.text("Selecting a result updates project metadata and loads its details and cover from Open Library."));
            ui.horizontal(|ui| {
                ui.hyperlink_to("Open Library", "https://openlibrary.org/");
                ui.hyperlink_to(
                    self.text("Cover use guidelines"),
                    "https://openlibrary.org/dev/docs/api/covers",
                );
            });
            egui::Grid::new("lookup-fields").show(ui, |ui| {
                ui.label(self.text("Title"));
                ui.add(
                    egui::TextEdit::singleline(&mut lookup.title)
                        .desired_width(240.)
                        .min_size(egui::vec2(240., 20.))
                        .char_limit(250),
                );
                ui.end_row();
                ui.label(self.text("Author"));
                ui.add(
                    egui::TextEdit::singleline(&mut lookup.author)
                        .desired_width(240.)
                        .min_size(egui::vec2(240., 20.))
                        .char_limit(250),
                );
                ui.end_row();
            });
            let query = (
                lookup.title.trim().to_owned(),
                lookup.author.trim().to_owned(),
            );
            let url = search_url(&query.0, &query.1).ok();
            if ui
                .add_enabled(
                    url.is_some()
                        && lookup.worker.is_none()
                        && lookup.query.as_ref() != Some(&query),
                    egui::Button::new(self.text("Search")),
                )
                .clicked()
            {
                let url = url.unwrap();
                lookup.query = Some(query);
                lookup.results.clear();
                lookup.covers.clear();
                lookup.selected = None;
                lookup.notice = "";
                lookup.worker = Some(Task::start(ctx, move |active| {
                    request(url, JSON_LIMIT, active).and_then(|data| parse_results(&data))
                }));
            }
            let mut clicked = None;
            egui::ScrollArea::vertical()
                .max_height(130.)
                .show(ui, |ui| {
                    for (index, found) in lookup.results.iter().enumerate() {
                        let author = found.author();
                        let label = if author.is_empty() {
                            found.title.clone()
                        } else {
                            format!("{} · {author}", found.title)
                        };
                        if ui
                            .selectable_label(
                                lookup
                                    .selected
                                    .as_ref()
                                    .is_some_and(|selection| selection.index == index),
                                label,
                            )
                            .clicked()
                        {
                            clicked = Some(index);
                        }
                    }
                });
            if let Some(index) = clicked {
                lookup.select(index, ctx, self);
            }
            if let Some(selection) = &lookup.selected {
                ui.separator();
                ui.hyperlink_to(
                    self.text("View source record"),
                    format!(
                        "https://openlibrary.org{}",
                        lookup.results[selection.index].key
                    ),
                );
                if selection.details.is_some() || selection.cover.is_some() {
                    ui.spinner();
                }
                if let Some(notice) = selection.detail_failure {
                    ui.label(self.text(notice));
                    if ui.button(self.text("Retry book details")).clicked() {
                        lookup.start_details(ctx);
                    }
                }
                let selection = lookup.selected.as_ref().unwrap();
                if let Some(cover) = selection.cover_id.and_then(|id| lookup.covers.get(&id)) {
                    ui.add(egui::Image::new(&cover.texture).max_size(egui::vec2(150., 150.)));
                    if ui
                        .add_enabled(
                            !selection.cover_applied,
                            egui::Button::new(self.text("Apply this cover")),
                        )
                        .clicked()
                    {
                        match persist_cover(self.path.as_deref(), &cover.bytes)
                            .context("Save online cover")
                        {
                            Ok(path) => {
                                self.project.cover = Some(path);
                                self.dirty = true;
                                lookup.selected.as_mut().unwrap().cover_applied = true;
                            }
                            Err(error) => {
                                lookup.notice = "Could not save cover";
                                self.log_error(error.to_string());
                            }
                        }
                    }
                } else if selection.cover_failed {
                    ui.label(self.text("Online cover unavailable. Try again."));
                    if ui.button(self.text("Retry cover")).clicked() {
                        lookup.start_cover(ctx, &self.backend);
                    }
                }
            }
            if lookup.worker.is_some() {
                ui.spinner();
            }
            if !lookup.notice.is_empty() {
                ui.label(self.text(lookup.notice));
            }
            close |= ui.button(self.text("Close")).clicked();
        });
        if !close {
            lookup.poll_selection(ctx, self);
            self.lookup = Some(lookup);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_matched_edition_series_and_leaves_volume_manual() {
        use serde_json::json;

        let mut found = parse_results(
            br#"{"docs":[{"key":"OL1W","title":"Title, Book 9","editions":{"docs":[{"key":"OL2M"}]}}]}"#,
        )
        .unwrap()
        .remove(0);
        let work = json!({"title":"Title, Book 9", "series":["Work label"], "volume":"9"});
        let mut existing = Metadata {
            series: "Manual series".into(),
            volume: "Special".into(),
            ..Default::default()
        };
        for edition in [
            Value::Null,
            json!({"key":"/books/OL2M", "title":"Title, Volume 12"}),
            json!({"key":"/books/OL2M", "series":["First", "Second"], "volume":"1.5"}),
            json!({"key":"/books/OL2M", "series":["Series -- 1.5"]}),
            json!({"key":"/books/OL2M", "series":["Series"], "works":[{"key":"/works/OL3W"}]}),
            json!({"key":"/books/OL3M", "series":["Wrong edition"], "volume":"3"}),
        ] {
            assert!(!Details::from_records(&found, &work, &edition).apply(&mut existing));
            assert_eq!(existing.series, "Manual series");
            assert_eq!(existing.volume, "Special");
        }
        let edition = json!({"key":"/books/OL2M", "works":[{"key":"/works/OL1W"}],
            "series":[" Saga ", "Saga"], "volume":"1.5", "volumes":[{"key":"/volumes/OL1V"}]});
        let details = Details::from_records(&found, &work, &edition);
        assert!(!details.apply(&mut existing));
        assert_eq!(existing.series, "Manual series");
        assert_eq!(existing.volume, "Special");
        let mut blank = Metadata::default();
        assert!(details.apply(&mut blank));
        assert_eq!(blank.series, "Saga");
        assert!(blank.volume.is_empty());
        blank.volume = "Special".into();
        assert!(!details.apply(&mut blank));
        assert_eq!(blank.volume, "Special");
        let mut volume_only = Metadata {
            volume: "3".into(),
            ..Default::default()
        };
        assert!(!details.apply(&mut volume_only));
        assert!(volume_only.series.is_empty());
        found.edition = None;
        assert!(!Details::from_records(&found, &work, &edition).apply(&mut existing));
    }

    fn dungeon_crawler_carl_edition() -> Match {
        parse_results(
            br#"{"docs":[{
            "key":"/works/OL24593432W","title":"Dungeon Crawler Carl",
            "editions":{"docs":[{"key":"/books/OL61416418M"}]}
        }]}"#,
        )
        .unwrap()
        .remove(0)
    }

    #[test]
    fn imports_explicit_edition_number_as_a_coherent_pair() {
        use serde_json::json;

        let found = dungeon_crawler_carl_edition();
        // Relevant fields from the parent-observed public edition record.
        let mut edition = json!({
            "key": "/books/OL61416418M",
            "works": [{"key": "/works/OL24593432W"}],
            "series": ["Dungeon Crawler Carl #1"]
        });
        let details = Details::from_records(&found, &Value::Null, &edition);
        for (series, volume, expected_series, expected_volume) in [
            ("", "", "Dungeon Crawler Carl", "1"),
            ("Dungeon Crawler Carl", "", "Dungeon Crawler Carl", "1"),
            ("Dungeon Crawler Carl", "2", "Dungeon Crawler Carl", "2"),
            ("Manual", "", "Manual", ""),
            ("Manual", "Special", "Manual", "Special"),
            ("", "Special", "", "Special"),
        ] {
            let mut metadata = Metadata {
                series: series.into(),
                volume: volume.into(),
                ..Default::default()
            };
            details.apply(&mut metadata);
            assert_eq!(
                (metadata.series.as_str(), metadata.volume.as_str()),
                (expected_series, expected_volume)
            );
        }

        edition["series"] = json!(["Saga #1.5", "Saga #1.5"]);
        assert_eq!(edition_series(&found, &edition), ("Saga", "1.5"));
        for entries in [
            json!(["Saga #1", "Saga #2"]),
            json!(["Saga", "Saga #1"]),
            json!(["Saga #1 or #2"]),
            json!(["Saga #1 #2"]),
            json!(["Saga #1.2.3"]),
            json!(["Saga #II"]),
            json!(["Saga -- 1"]),
        ] {
            edition["series"] = entries;
            assert_eq!(edition_series(&found, &edition), ("", ""));
        }
    }

    #[test]
    #[ignore = "requires live access to Open Library"]
    fn live_dungeon_crawler_carl_numbered_edition() {
        let found = dungeon_crawler_carl_edition();
        let url = Url::parse("https://openlibrary.org/books/OL61416418M.json").unwrap();
        let active = Arc::new(());
        let edition =
            serde_json::from_slice(&request(url, JSON_LIMIT, &Arc::downgrade(&active)).unwrap())
                .unwrap();
        let details = Details::from_records(&found, &Value::Null, &edition);
        let mut metadata = Metadata::default();
        assert!(details.apply(&mut metadata));
        assert_eq!(metadata.series, "Dungeon Crawler Carl");
        assert_eq!(metadata.volume, "1");
    }

    #[test]
    fn search_accepts_both_work_key_formats() {
        let url = search_url("Dungeon Crawler Carl", "matt dinniman").unwrap();
        assert_eq!(
            url.query_pairs().collect::<Vec<_>>(),
            [
                (
                    "fields".into(),
                    "key,title,author_name,cover_i,first_publish_year,editions,editions.key".into()
                ),
                ("limit".into(), "12".into()),
                ("title".into(), "Dungeon Crawler Carl".into()),
                ("author".into(), "matt dinniman".into()),
            ]
        );
        // Synthetic IDs and cover IDs. The title and author are public catalog text.
        let results = parse_results(br#"{"docs":[
            {"key":"OL123W","title":"Dungeon Crawler Carl","author_name":["Matt Dinniman"],"cover_i":42,"editions":{"docs":[{"key":"https://example.com/OL9M"},{"key":"OL9M"}]}},
            {"key":"/works/OL456W","title":"Another book"},
            {"key":"OL123W/../123","title":"Invalid ID"},
            {"key":"/books/OL123M","title":"Edition"}
        ]}"#)
        .unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].key, "/works/OL123W");
        assert_eq!(results[0].title, "Dungeon Crawler Carl");
        assert_eq!(results[0].author(), "Matt Dinniman");
        assert_eq!(results[0].cover_i, Some(42));
        assert_eq!(results[0].edition.as_deref(), Some("/books/OL9M"));
        assert_eq!(results[1].key, "/works/OL456W");
    }

    #[test]
    #[ignore = "requires live access to Open Library"]
    fn live_dungeon_crawler_carl_search() {
        let url = search_url("Dungeon Crawler Carl", "matt dinniman").unwrap();
        let active = Arc::new(());
        let results =
            parse_results(&request(url, JSON_LIMIT, &Arc::downgrade(&active)).unwrap()).unwrap();
        assert!(results.iter().any(|found| {
            found.title == "Dungeon Crawler Carl"
                && found.author().eq_ignore_ascii_case("Matt Dinniman")
        }));
    }

    #[test]
    fn search_failure_empty_response_and_worker_exit_allow_retry() {
        let mut lookup = Lookup::new(&Metadata::default());
        for (reply, notice) in [
            (
                Some(Err(anyhow::anyhow!("offline fixture"))),
                "Online lookup failed. Try again.",
            ),
            (Some(Ok(Vec::new())), "No matching books"),
            (None, "Online lookup failed. Try again."),
        ] {
            let (tx, task) = Task::channel();
            lookup.worker = Some(task);
            lookup.query = Some(("Dungeon Crawler Carl".into(), "matt dinniman".into()));
            if let Some(reply) = reply {
                tx.send(reply).unwrap();
            }
            drop(tx);
            lookup.poll_search();
            assert!(lookup.query.is_none());
            assert!(lookup.worker.is_none());
            assert!(lookup.results.is_empty());
            assert_eq!(lookup.notice, notice);
        }
    }

    #[test]
    fn explicit_selection_replaces_available_metadata_without_applying_cover() {
        let mut app = App::default();
        app.prefs.language = "en".into();
        app.project.metadata.title = "Manual title".into();
        app.project.metadata.narrator = "Manual narrator".into();
        app.project.cover = Some("manual-cover.png".into());
        let mut lookup = Lookup::new(&app.project.metadata);
        let (tx, task) = Task::channel();
        lookup.worker = Some(task);
        lookup.fixture = Some(Fixture::default());
        app.lookup = Some(lookup);
        tx.send(parse_results(
            br#"{"docs":[
            {"key":"/works/OL1W","title":"Other Book","author_name":["Other Author"],"cover_i":1},
            {"key":"OL2W","title":"Dungeon Crawler Carl","author_name":["Matt Dinniman", "  "],"cover_i":2},
            {"key":"OL3W","title":"No listed cover","author_name":["  "],"first_publish_year":2025}
        ]}"#,
        ))
        .unwrap();

        let ctx = egui::Context::default();
        let render = |app: &mut App, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000., 800.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.show_lookup(ctx),
            )
        };
        let labels = |app: &mut App| {
            let _ = render(app, vec![]);
            render(app, vec![])
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.pos + text.galley.rect.center().to_vec2(),
                    )),
                    _ => None,
                })
                .collect::<HashMap<_, _>>()
        };
        let click = |app: &mut App, label| {
            let pos = labels(app)[label];
            let _ = render(app, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                let _ = render(
                    app,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            }
        };
        let take_tasks = |app: &mut App, id| {
            let fixture = app.lookup.as_mut().unwrap().fixture.as_mut().unwrap();
            let (cover_id, cover) = fixture.covers.pop().unwrap();
            assert_eq!(cover_id, id);
            (fixture.details.pop().unwrap(), cover)
        };
        let record = |app: &App, work: Value, edition: Value| {
            let lookup = app.lookup.as_ref().unwrap();
            Details::from_records(
                &lookup.results[lookup.selected.as_ref().unwrap().index],
                &work,
                &edition,
            )
        };
        let image = || {
            (
                include_bytes!("../../../tests/fixtures/cover.png").to_vec(),
                egui::ColorImage::new([2, 2], egui::Color32::BLUE),
            )
        };
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        app.path = Some(dir.path().join("book.m4bproj"));
        app.project.metadata.author = "Manual author".into();
        app.project.metadata.description = "Manual description".into();
        app.project.metadata.publisher = "Manual publisher".into();
        app.project.metadata.book_language = "fra".into();
        app.project.metadata.copyright = "Manual copyright".into();
        let initial_ui = labels(&mut app);
        assert!(initial_ui.contains_key("Other Book · Other Author"));
        assert!(!initial_ui.contains_key("View source record"));
        assert!(app.lookup.as_ref().unwrap().selected.is_none());
        assert_eq!(app.project.metadata.title, "Manual title");
        assert!(!app.dirty);

        click(&mut app, "Other Book · Other Author");
        let (details_a, cover_a) = take_tasks(&mut app, 1);
        let stale_details = record(&app, json!({"description": "Stale A"}), Value::Null);
        click(&mut app, "Dungeon Crawler Carl · Matt Dinniman");
        let (details_b, cover_b) = take_tasks(&mut app, 2);
        assert_eq!(app.project.metadata.title, "Dungeon Crawler Carl");
        assert_eq!(app.project.metadata.author, "Matt Dinniman");
        assert_eq!(app.project.metadata.description, "Manual description");
        assert!(app.dirty);

        let details = record(
            &app,
            json!({"description": {"value": "Selected description"}, "subjects": ["", "Fantasy"]}),
            json!({"publishers": ["Publisher"], "publish_date": "2022", "languages": [{"key":"/languages/eng"}], "copyright":"  "}),
        );
        details_b.send(details).unwrap();
        cover_b.send(Ok(image())).unwrap();
        assert!(details_a.send(stale_details).is_err());
        assert!(cover_a.send(Err(anyhow::anyhow!("stale failure"))).is_err());
        let shown = labels(&mut app);
        assert_eq!(app.project.metadata.description, "Selected description");
        assert_eq!(app.project.metadata.genre, "Fantasy");
        assert_eq!(app.project.metadata.publisher, "Publisher");
        assert_eq!(app.project.metadata.date, "2022");
        assert_eq!(app.project.metadata.book_language, "eng");
        assert_eq!(app.project.metadata.copyright, "Manual copyright");
        assert_eq!(app.project.metadata.narrator, "Manual narrator");
        assert!(shown.contains_key("Apply this cover"));
        for removed in [
            "I have permission to reuse this cover",
            "Preview selected cover",
            "Fill empty title and author fields",
            "Retry cover",
        ] {
            assert!(!shown.contains_key(removed), "{removed}");
        }
        assert_eq!(app.project.cover, Some("manual-cover.png".into()));
        assert!(!dir.path().join("book.assets").exists());

        click(&mut app, "Other Book · Other Author");
        let (details_a, cover_a) = take_tasks(&mut app, 1);
        assert!(!labels(&mut app).contains_key("Apply this cover"));
        click(&mut app, "Dungeon Crawler Carl · Matt Dinniman");
        assert!(labels(&mut app).contains_key("Apply this cover"));
        assert!(app
            .lookup
            .as_ref()
            .unwrap()
            .fixture
            .as_ref()
            .unwrap()
            .covers
            .is_empty());
        assert!(cover_a.send(Ok(image())).is_err());
        let mut failure = record(&app, Value::Null, Value::Null);
        failure.failure = Some("Online lookup failed. Try again.");
        assert!(details_a.send(failure).is_err());
        assert!(!labels(&mut app).contains_key("Retry book details"));

        click(&mut app, "Other Book · Other Author");
        let (details_a, cover_a) = take_tasks(&mut app, 1);
        drop(details_a);
        cover_a
            .send(Err(anyhow::anyhow!("fixture failure")))
            .unwrap();
        assert!(labels(&mut app).contains_key("Retry cover"));
        click(&mut app, "Retry cover");
        let (id, retry_cover) = app
            .lookup
            .as_mut()
            .unwrap()
            .fixture
            .as_mut()
            .unwrap()
            .covers
            .pop()
            .unwrap();
        assert_eq!(id, 1);
        retry_cover.send(Ok(image())).unwrap();
        click(&mut app, "Retry book details");
        let pending_details = app
            .lookup
            .as_mut()
            .unwrap()
            .fixture
            .as_mut()
            .unwrap()
            .details
            .pop()
            .unwrap();
        let pending = record(&app, json!({"description": "After close"}), Value::Null);
        click(&mut app, "Apply this cover");
        let applied = app.project.cover.as_ref().unwrap();
        assert!(applied.starts_with(dir.path().join("book.assets")));
        assert!(applied.is_file());

        click(&mut app, "No listed cover");
        assert!(pending_details.send(pending).is_err());
        assert_eq!(app.project.metadata.author, "Other Author");
        let fixture = app.lookup.as_mut().unwrap().fixture.as_mut().unwrap();
        assert!(fixture.covers.is_empty());
        let detail = fixture.details.pop().unwrap();
        let fallback = record(&app, json!({"covers":[-1, 3]}), Value::Null);
        let fallback = Details {
            failure: Some("Online lookup failed. Try again."),
            ..fallback
        };
        detail.send(fallback).unwrap();
        assert!(!labels(&mut app).contains_key("Apply this cover"));
        assert_eq!(app.project.metadata.date, "2025");
        let (id, pending_cover) = app
            .lookup
            .as_mut()
            .unwrap()
            .fixture
            .as_mut()
            .unwrap()
            .covers
            .pop()
            .unwrap();
        assert_eq!(id, 3);
        click(&mut app, "Retry book details");
        let pending_details = app
            .lookup
            .as_mut()
            .unwrap()
            .fixture
            .as_mut()
            .unwrap()
            .details
            .pop()
            .unwrap();
        let pending = record(&app, json!({"description": "After close"}), Value::Null);
        click(&mut app, "Close");
        assert!(pending_details.send(pending).is_err());
        assert!(app.lookup.is_none());
        assert!(pending_cover.send(Ok(image())).is_err());
        assert_eq!(app.project.metadata.description, "Selected description");
    }

    #[test]
    fn query_input_has_readable_clip_width() {
        let mut app = App::default();
        app.project.metadata.title = "Keep this manual title".into();
        app.lookup = Some(Lookup::new(&app.project.metadata));
        let ctx = egui::Context::default();
        for frame in 0..3 {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000., 800.),
                    )),
                    ..Default::default()
                },
                |ctx| app.show_lookup(ctx),
            );
            if frame == 2 {
                let width = output.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Keep this manual title" => {
                        Some(s.clip_rect.width())
                    }
                    _ => None,
                });
                assert!(
                    width.is_some_and(|w| w >= 200.),
                    "Query text is clipped: {width:?}"
                );
            }
        }
    }

    #[test]
    fn cover_redirects_require_the_archive_domain_and_standard_https() {
        for allowed in [
            "https://archive.org/download/cover.jpg",
            "https://ia123.us.archive.org/cover.jpg",
        ] {
            assert!(archive_cover_redirect(&Url::parse(allowed).unwrap()));
        }
        for rejected in [
            "https://notarchive.org/cover.jpg",
            "https://archive.org.example/cover.jpg",
            "http://archive.org/cover.jpg",
            "https://archive.org:4430/cover.jpg",
            "https://user@archive.org/cover.jpg",
            "https://127.0.0.1/cover.jpg",
        ] {
            assert!(!archive_cover_redirect(&Url::parse(rejected).unwrap()));
        }
    }

    #[test]
    fn downloads_require_real_still_images_before_persistence() {
        let backend = DesktopFfmpeg::default();
        assert!(decode_cover(b"<html>error</html>", &backend).is_err());
        assert!(decode_cover(b"\xff\xd8\xff", &backend).is_err());
        let jpeg = include_bytes!("../../../tests/fixtures/cover.jpg");
        let (png, preview) = decode_cover(jpeg, &backend).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(preview
            .size
            .into_iter()
            .all(|side| (2..=560).contains(&side)));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.m4bproj");
        let cover = persist_cover(Some(&path), &png).unwrap();
        assert!(cover.starts_with(dir.path().join("book.assets")));
        assert_eq!(std::fs::read(cover).unwrap(), png);
        assert!(!path.exists());
    }

    #[test]
    fn results_use_only_valid_catalog_keys() {
        let hits = parse_results(br#"{"docs":[{"key":"/works/OL7W","title":"A Book","author_name":["An Author"],"cover_i":42},{"key":"//example.com","title":"Rejected"}]}"#).unwrap();
        assert_eq!(hits.len(), 1);
        let url = search_url("An & unusual title", "").unwrap();
        assert_eq!(url.host_str(), Some("openlibrary.org"));
        assert!(url
            .query_pairs()
            .any(|(name, value)| name == "title" && value == "An & unusual title"));
    }
}
