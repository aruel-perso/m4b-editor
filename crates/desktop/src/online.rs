mod bnf;

use crate::{modal_with_width, preferences::LookupSources, state_directory, ui_media, App};
use anyhow::{ensure, Context, Result};
use eframe::egui;
use m4b_editor_core::{DesktopFfmpeg, Job, Metadata, MetadataSource, Project};
use reqwest::{blocking::Client, redirect, StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};

const SEARCH: &str = "https://openlibrary.org/search.json";
const JSON_LIMIT: usize = 256 * 1024;
const COVER_LIMIT: usize = 4 * 1024 * 1024;
static OPEN_LIBRARY_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);
const WORK_LIMIT: usize = 12;
const EDITION_LIMIT: usize = 20;
const EDITION_JSON_LIMIT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CoverKey {
    OpenLibrary(u64),
    Bnf(u64),
}

impl CoverKey {
    fn url(self) -> Result<Url> {
        match self {
            Self::OpenLibrary(id) => Ok(Url::parse(&format!(
                "https://covers.openlibrary.org/b/id/{id}-M.jpg?default=false"
            ))?),
            Self::Bnf(id) => bnf::cover_url(id),
        }
    }
}

#[derive(Clone, Deserialize)]
struct Match {
    key: String,
    title: String,
    #[serde(default)]
    author_name: Vec<String>,
    cover_i: Option<u64>,
    #[serde(skip)]
    edition: Option<String>,
    #[serde(default)]
    editions: Value,
    #[serde(skip)]
    confirmed_edition: Option<Value>,
    #[serde(skip)]
    bnf: Option<bnf::Edition>,
}

impl Match {
    fn from_bnf(edition: bnf::Edition) -> Self {
        Self {
            title: edition.metadata.title.clone(),
            author_name: vec![edition.metadata.author.clone()],
            key: edition.ark.clone(),
            cover_i: edition.cover_id,
            edition: None,
            editions: Value::Null,
            confirmed_edition: None,
            bnf: Some(edition),
        }
    }

    fn author(&self) -> String {
        let edition_author = field(&self.edition_record()["by_statement"], 512);
        if edition_author.is_empty() {
            self.author_name.join(", ")
        } else {
            edition_author.to_owned()
        }
    }

    fn title(&self) -> &str {
        let title = field(&self.edition_record()["title"], 512);
        if title.is_empty() {
            &self.title
        } else {
            title
        }
    }

    fn edition_record(&self) -> &Value {
        self.confirmed_edition.as_ref().unwrap_or(&Value::Null)
    }

    fn cover_key(&self, id: u64) -> CoverKey {
        if self.bnf.is_some() {
            CoverKey::Bnf(id)
        } else {
            CoverKey::OpenLibrary(id)
        }
    }

    fn source(&self) -> &'static str {
        if self.bnf.is_some() {
            "BnF"
        } else {
            "Open Library"
        }
    }

    fn source_url(&self) -> String {
        if self.bnf.is_some() {
            format!("https://{}/{}", bnf::HOST, self.key)
        } else {
            format!(
                "https://openlibrary.org{}",
                self.edition.as_ref().unwrap_or(&self.key)
            )
        }
    }

    fn edition_metadata(&self) -> Metadata {
        if let Some(edition) = &self.bnf {
            return edition.metadata.clone();
        }
        let mut metadata =
            Details::from_records(self, &Value::Null, self.edition_record()).metadata;
        metadata.title = self.title().to_owned();
        metadata.author = self.author();
        metadata
    }

    fn language(&self) -> &str {
        self.bnf.as_ref().map_or_else(
            || edition_language(self.edition_record()),
            |edition| edition.metadata.book_language.as_str(),
        )
    }

    fn volume(&self) -> &str {
        self.bnf.as_ref().map_or_else(
            || edition_series(self, self.edition_record()).1,
            |edition| edition.metadata.volume.as_str(),
        )
    }

    fn publisher(&self) -> String {
        self.bnf.as_ref().map_or_else(
            || joined(&self.edition_record()["publishers"]),
            |edition| edition.metadata.publisher.clone(),
        )
    }

    fn date(&self) -> &str {
        self.bnf.as_ref().map_or_else(
            || field(&self.edition_record()["publish_date"], 512),
            |edition| edition.metadata.date.as_str(),
        )
    }

    fn format(&self) -> String {
        if let Some(edition) = &self.bnf {
            return edition.format.clone();
        }
        [
            field(&self.edition_record()["physical_format"], 128),
            field(&self.edition_record()["edition_name"], 128),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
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

fn edition_belongs_to_work(found: &Match, edition: &Value) -> bool {
    let edition_key = edition["key"]
        .as_str()
        .and_then(|key| catalog_path(key, "/books/", 'M'));
    edition_key.is_some()
        && edition_key == found.edition
        && edition["works"].as_array().is_none_or(|works| {
            works.is_empty()
                || works.iter().any(|work| {
                    work["key"]
                        .as_str()
                        .and_then(|key| catalog_path(key, "/works/", 'W'))
                        .as_ref()
                        == Some(&found.key)
                })
        })
}

fn canonical_language(code: &str) -> &str {
    match code {
        "alb" => "sqi",
        "arm" => "hye",
        "baq" => "eus",
        "bur" => "mya",
        "chi" => "zho",
        "cze" => "ces",
        "dut" => "nld",
        "fre" => "fra",
        "geo" => "kat",
        "ger" => "deu",
        "gre" => "ell",
        "ice" => "isl",
        "mac" => "mkd",
        "mao" => "mri",
        "may" => "msa",
        "per" => "fas",
        "rum" => "ron",
        "slo" => "slk",
        "tib" => "bod",
        "wel" => "cym",
        _ => code,
    }
}

fn edition_language(edition: &Value) -> &str {
    let mut codes = items(&edition["languages"]).map(|entry| {
        entry["key"]
            .as_str()
            .and_then(|key| key.strip_prefix("/languages/"))
            .filter(|code| valid_language(code))
            .map(canonical_language)
            .unwrap_or_default()
    });
    let code = codes.next().unwrap_or_default();
    if codes.all(|other| other == code) {
        code
    } else {
        ""
    }
}

fn valid_language(code: &str) -> bool {
    code.len() == 3
        && code.bytes().all(|byte| byte.is_ascii_lowercase())
        && !matches!(code, "und" | "mul" | "zxx" | "mis")
}

fn volume_key(value: &str) -> Option<(&str, &str)> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || (value.contains('.') && !digits(fraction)) {
        return None;
    }
    Some((
        whole.trim_start_matches('0'),
        fraction.trim_end_matches('0'),
    ))
}

fn edition_series<'a>(found: &Match, edition: &'a Value) -> (&'a str, &'a str) {
    if !edition_belongs_to_work(found, edition) {
        return Default::default();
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
            if !Metadata::valid_series_or_volume(name) || (!series.is_empty() && series != name) {
                return Default::default();
            }
            series = name;
        }
    }
    if let Some((name, number)) = series
        .rsplit_once(" #")
        .or_else(|| series.rsplit_once(" -- "))
    {
        if name.is_empty()
            || name.contains('#')
            || name.contains(" -- ")
            || name != name.trim()
            || volume_key(number).is_none()
        {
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
        let edition = if edition_belongs_to_work(found, edition) {
            edition
        } else {
            &Value::Null
        };
        let description = [
            field(&edition["description"], 32_768),
            field(&work["description"], 32_768),
        ]
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or_default();
        let mut genre = joined(&work["subjects"]);
        if genre.is_empty() {
            genre = joined(&edition["subjects"]);
        }
        let date = field(&edition["publish_date"], 512).to_owned();
        let book_language = edition_language(edition);
        let work_covers = if found.confirmed_edition.is_some() {
            &Value::Null
        } else {
            &work["covers"]
        };
        let cover_id = [&edition["covers"], work_covers]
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

    #[cfg(test)]
    fn apply(&self, metadata: &mut Metadata) -> bool {
        apply_fields(metadata, &self.metadata, &[true; FIELD_COUNT])
    }
}

macro_rules! selectable_fields {
    ($($label:literal => $field:ident),+ $(,)?) => {
        fn fields(source: &Metadata) -> [(&'static str, &str); FIELD_COUNT - 1] {
            [$(($label, &source.$field)),+]
        }
        fn apply_fields(target: &mut Metadata, source: &Metadata, selected: &[bool; FIELD_COUNT]) -> bool {
            let mut selected = selected.iter().copied();
            let pair = selected.next().unwrap();
            let mut changed = false;
            if pair && !source.series.is_empty() && (!source.volume.is_empty() || target.volume.is_empty() || target.series == source.series) {
                changed |= replace(&mut target.series, &source.series);
                changed |= replace(&mut target.volume, &source.volume);
            }
            $(if selected.next().unwrap() {
                changed |= replace(&mut target.$field, &source.$field);
            })+
            changed
        }
    };
}

const FIELD_COUNT: usize = 10;
selectable_fields! {
    "Title" => title, "Author" => author, "Description" => description,
    "Genre" => genre, "Date" => date, "Publisher" => publisher,
    "Book language (ISO 639-2)" => book_language, "Narrator" => narrator,
    "Copyright" => copyright,
}

fn apply_selection(project: &mut Project, found: &Match, selection: &Selection) -> bool {
    if !apply_fields(
        &mut project.metadata,
        &selection.supplied,
        &selection.fields,
    ) {
        return false;
    }
    if let Some(record) = &found.bnf {
        let source = MetadataSource {
            source: "Bibliothèque nationale de France (BnF)".into(),
            record_url: found.source_url(),
            retrieved_on: record.retrieved.clone(),
            updated_on: record.updated.clone(),
        };
        if !project.metadata_sources.contains(&source) {
            project.metadata_sources.push(source);
        }
    }
    true
}

fn record(path: &str, active: &Weak<()>) -> Result<Value> {
    let url = Url::parse(&format!("https://openlibrary.org{path}"))?;
    Ok(serde_json::from_slice(&request(url, JSON_LIMIT, active)?)?)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Filters {
    language: String,
    volume: String,
}

impl Filters {
    fn valid(&self) -> bool {
        (self.language.is_empty() || valid_language(&self.language))
            && (self.volume.is_empty() || volume_key(&self.volume).is_some())
    }

    fn active(&self) -> bool {
        !self.language.is_empty() || !self.volume.is_empty()
    }

    #[cfg(test)]
    fn matches(&self, found: &Match, edition: &Value) -> bool {
        edition_belongs_to_work(found, edition)
            && (self.language.is_empty()
                || edition_language(edition) == canonical_language(&self.language))
            && (self.volume.is_empty()
                || volume_key(edition_series(found, edition).1)
                    .is_some_and(|number| Some(number) == volume_key(&self.volume)))
    }
}

struct SearchReport {
    results: Vec<Match>,
    base_matches: bool,
    missing_fields: bool,
    partial: bool,
    truncated: bool,
}

impl SearchReport {
    fn filter(editions: Vec<Match>, filters: &Filters, base_matches: bool, partial: bool) -> Self {
        let mut missing_fields = false;
        let results = editions
            .into_iter()
            .filter(|found| {
                let language_matches = filters.language.is_empty()
                    || found.language() == canonical_language(&filters.language);
                let volume = volume_key(found.volume());
                let required_volume = volume_key(&filters.volume);
                let volume_matches = required_volume.is_none() || volume == required_volume;
                missing_fields |= (!filters.language.is_empty() && found.language().is_empty())
                    || (required_volume.is_some() && volume.is_none());
                language_matches && volume_matches
            })
            .collect();
        Self {
            results,
            base_matches,
            missing_fields,
            partial,
            truncated: false,
        }
    }
}

fn open_library_results(
    url: Url,
    filters: &Filters,
    checking: &AtomicBool,
    ctx: &egui::Context,
    active: &Weak<()>,
) -> Result<SearchReport> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let (works, mut partial, mut truncated) =
        parse_results(&request_until(url, JSON_LIMIT, active, deadline)?)?;
    let base_matches = !works.is_empty();
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    if base_matches {
        checking.store(true, Ordering::Relaxed);
        ctx.request_repaint();
    }
    for mut found in works {
        ensure!(active.strong_count() != 0, "Lookup cancelled");
        if Instant::now() >= deadline {
            partial = true;
            break;
        }
        let url = Url::parse(&format!(
            "https://openlibrary.org{}/editions.json?limit={EDITION_LIMIT}",
            found.key
        ))?;
        let editions = request_until(url, EDITION_JSON_LIMIT, active, deadline)
            .and_then(|bytes| Ok(serde_json::from_slice::<Value>(&bytes)?));
        let Ok(editions) = editions else {
            partial = true;
            continue;
        };
        let Some(entries) = editions["entries"].as_array() else {
            partial = true;
            continue;
        };
        let total = editions["size"].as_u64();
        truncated |= bounded_window(entries.len(), EDITION_LIMIT, total);
        partial |= entries.is_empty()
            || total.is_some_and(|count| (entries.len() as u64) < count.min(EDITION_LIMIT as u64));
        for edition in entries.iter().take(EDITION_LIMIT) {
            found.edition = edition["key"]
                .as_str()
                .and_then(|key| catalog_path(key, "/books/", 'M'));
            if !edition_belongs_to_work(&found, edition) {
                partial = true;
                continue;
            }
            if !seen.insert(found.edition.clone().unwrap()) {
                continue;
            }
            let mut row = found.clone();
            row.cover_i = items(&edition["covers"])
                .filter_map(Value::as_u64)
                .find(|id| *id != 0);
            row.confirmed_edition = Some(edition.clone());
            results.push(row);
        }
    }
    ensure!(
        !base_matches || !results.is_empty(),
        "Open Library returned no usable editions"
    );
    Ok(SearchReport {
        truncated,
        ..SearchReport::filter(results, filters, base_matches, partial)
    })
}

fn details(found: &Match, active: &Weak<()>) -> Details {
    let work = record(&format!("{}.json", found.key), active);
    let mut found = found.clone();
    let edition = if let Some(edition) = &found.confirmed_edition {
        Ok(edition.clone())
    } else if let Some(path) = &found.edition {
        record(&format!("{path}.json"), active)
    } else {
        record(&format!("{}/editions.json?limit=1", found.key), active).map(|value| {
            let edition = value["entries"].get(0).cloned().unwrap_or_default();
            found.edition = edition["key"]
                .as_str()
                .and_then(|key| catalog_path(key, "/books/", 'M'));
            edition
        })
    };
    let mut details = Details::from_records(
        &found,
        work.as_ref().unwrap_or(&Value::Null),
        edition.as_ref().unwrap_or(&Value::Null),
    );
    details.failure = edition
        .err()
        .or_else(|| {
            work.err()
                .filter(|_| details.metadata.description.is_empty())
        })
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
    request_until(url, limit, active, Instant::now() + Duration::from_secs(12))
}

fn request_until(url: Url, limit: usize, active: &Weak<()>, deadline: Instant) -> Result<Vec<u8>> {
    ensure!(
        url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "Invalid lookup endpoint"
    );
    let cover = url.host_str() == Some("covers.openlibrary.org");
    let open_library = url.host_str() == Some("openlibrary.org") || cover;
    ensure!(
        open_library
            || (url.host_str() == Some(bnf::HOST)
                && matches!(url.path(), bnf::SEARCH_PATH | bnf::COVER_PATH)),
        "Invalid lookup host"
    );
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
    if open_library {
        loop {
            let mut previous = OPEN_LIBRARY_REQUEST
                .lock()
                .map_err(|_| anyhow::anyhow!("Lookup unavailable"))?;
            let wait = previous.map_or(Duration::ZERO, |time| {
                Duration::from_secs(1).saturating_sub(time.elapsed())
            });
            ensure!(active.strong_count() != 0, "Lookup cancelled");
            ensure!(Instant::now() < deadline, "Lookup deadline exceeded");
            if wait.is_zero() {
                *previous = Some(Instant::now());
                break;
            }
            drop(previous);
            std::thread::sleep(wait.min(Duration::from_millis(100)));
        }
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    ensure!(!remaining.is_zero(), "Lookup deadline exceeded");
    let client = Client::builder()
        .https_only(true)
        .redirect(redirect)
        .referer(false)
        .connect_timeout(Duration::from_secs(4))
        .timeout(remaining.min(Duration::from_secs(12)))
        .user_agent(concat!(
            "M4B Editor/",
            env!("CARGO_PKG_VERSION"),
            " (aruel-perso@users.noreply.github.com)"
        ))
        .build()?;
    ensure!(active.strong_count() != 0, "Lookup cancelled");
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
            "key,title,author_name,cover_i,editions,editions.key",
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

fn bounded_window(returned: usize, limit: usize, total: Option<u64>) -> bool {
    returned > limit || total.map_or(returned == limit, |count| count > limit as u64)
}

fn parse_results(bytes: &[u8]) -> Result<(Vec<Match>, bool, bool)> {
    #[derive(Deserialize)]
    struct Response {
        docs: Vec<Match>,
        #[serde(default, rename = "numFound")]
        num_found: Option<u64>,
        #[serde(default, rename = "num_found")]
        legacy_num_found: Option<u64>,
        #[serde(default, rename = "numFoundExact")]
        num_found_exact: Option<bool>,
        #[serde(default, rename = "num_found_exact")]
        legacy_num_found_exact: Option<bool>,
    }
    let mut results: Response = serde_json::from_slice(bytes)?;
    // The live API sends both spellings in one response. Serde aliases would
    // reject that as a duplicate field; prefer the documented camelCase values
    // and retain compatibility with responses carrying only legacy snake_case.
    results.num_found = results.num_found.or(results.legacy_num_found);
    results.num_found_exact = results.num_found_exact.or(results.legacy_num_found_exact);
    let safe_text = |text: &str| {
        !text.trim().is_empty() && text.len() <= 512 && !text.chars().any(char::is_control)
    };
    let returned = results.docs.len();
    let has_matches = results.num_found.unwrap_or_default() != 0 || returned != 0;
    let truncated = bounded_window(returned, WORK_LIMIT, results.num_found)
        || results.num_found_exact == Some(false);
    let rows = results
        .docs
        .into_iter()
        .take(WORK_LIMIT)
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
        .collect::<Vec<_>>();
    ensure!(
        !has_matches || !rows.is_empty(),
        "Invalid Open Library catalogue records"
    );
    let partial = rows.len() < returned.min(WORK_LIMIT)
        || results
            .num_found
            .is_some_and(|count| (returned as u64) < count.min(WORK_LIMIT as u64));
    Ok((rows, partial, truncated))
}

struct Cover {
    bytes: Vec<u8>,
    texture: egui::TextureHandle,
    credit: Option<String>,
}

fn cover(key: CoverKey, backend: &DesktopFfmpeg, active: &Weak<()>) -> CoverReply {
    let (bytes, image, credit) = download_cover(key, backend, active, 560)?;
    let bytes = if let Some(date) = &credit {
        let rgba = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.to_rgba8();
        let mut credited = Vec::new();
        m4b_editor_core::write_bnf_cover_png(
            &mut credited,
            rgba.width(),
            rgba.height(),
            rgba.as_raw(),
            date,
        )?;
        credited
    } else {
        bytes
    };
    Ok((bytes, image, credit))
}

fn download_cover(
    key: CoverKey,
    backend: &DesktopFfmpeg,
    active: &Weak<()>,
    max_side: u32,
) -> Result<(Vec<u8>, egui::ColorImage, Option<String>)> {
    let bytes = request(key.url()?, COVER_LIMIT, active)?;
    ensure!(active.strong_count() != 0, "Lookup cancelled");
    let credit = matches!(key, CoverKey::Bnf(_)).then(|| utc_date(std::time::SystemTime::now()));
    let (bytes, image) = decode_cover_at(&bytes, backend, max_side)?;
    Ok((bytes, image, credit))
}

// Convert UTC epoch days to the Gregorian calendar, starting on a March boundary.
fn utc_date(time: std::time::SystemTime) -> String {
    let days = time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
        / 86_400
        + 719_468;
    let era = days / 146_097;
    let era_day = days % 146_097;
    let era_year = (era_day - era_day / 1460 + era_day / 36_524 - era_day / 146_096) / 365;
    let year_day = era_day - (365 * era_year + era_year / 4 - era_year / 100);
    let march_month = (5 * year_day + 2) / 153;
    let day = year_day - (153 * march_month + 2) / 5 + 1;
    let month = (march_month + 2) % 12 + 1;
    let year = era * 400 + era_year + i64::from(month < 3);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
fn decode_cover(bytes: &[u8], backend: &DesktopFfmpeg) -> Result<(Vec<u8>, egui::ColorImage)> {
    decode_cover_at(bytes, backend, 560)
}

fn decode_cover_at(
    bytes: &[u8],
    backend: &DesktopFfmpeg,
    max_side: u32,
) -> Result<(Vec<u8>, egui::ColorImage)> {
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
    let image = ui_media::load_cover(backend, &output, max_side)?;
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

type CoverReply = Result<(Vec<u8>, egui::ColorImage, Option<String>)>;
type Thumbnail = (egui::TextureHandle, Option<String>);
type ThumbnailReply = Result<(egui::ColorImage, Option<String>)>;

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
    if error.to_string() == "Lookup deadline exceeded" {
        return "Online lookup timed out. Try again.";
    }
    if let Some(http) = error.downcast_ref::<reqwest::Error>() {
        if http.is_timeout() {
            return "Online lookup timed out. Try again.";
        }
        if http.is_connect() {
            return "Could not connect to the catalogue. Check your connection and try again.";
        }
        if http.status() == Some(StatusCode::TOO_MANY_REQUESTS) {
            return "The catalogue is limiting requests. Wait a moment and try again.";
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
    supplied: Metadata,
    fields: [bool; FIELD_COUNT],
}

#[cfg(test)]
#[derive(Default)]
struct Fixture {
    details: Vec<mpsc::Sender<Details>>,
    covers: Vec<(u64, mpsc::Sender<CoverReply>)>,
    thumbnails: Option<Vec<(CoverKey, mpsc::Sender<ThumbnailReply>)>>,
    searches: Option<Vec<(LookupSources, Filters)>>,
}

pub struct Lookup {
    title: String,
    author: String,
    query: Option<(String, String, Filters)>,
    filters: Filters,
    results: Vec<Match>,
    sources: LookupSources,
    covers: HashMap<CoverKey, Cover>,
    thumbnails: HashMap<CoverKey, Option<Thumbnail>>,
    thumbnail: Option<(CoverKey, Task<ThumbnailReply>)>,
    checking: Arc<AtomicBool>,
    base_matches: bool,
    missing_fields: bool,
    failures: [Option<&'static str>; 2],
    truncated: [bool; 2],
    selected: Option<Selection>,
    worker: Option<Task<Result<SearchReport>>>,
    bnf_worker: Option<Task<Result<SearchReport>>>,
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
            filters: Filters::default(),
            results: Vec::new(),
            sources: LookupSources::default(),
            covers: HashMap::new(),
            thumbnails: HashMap::new(),
            thumbnail: None,
            checking: Arc::default(),
            base_matches: false,
            missing_fields: false,
            failures: [None; 2],
            truncated: [false; 2],
            selected: None,
            worker: None,
            bnf_worker: None,
            notice: "",
            #[cfg(test)]
            fixture: None,
        }
    }

    fn draft(&self) -> (String, String, Filters) {
        (
            self.title.clone(),
            self.author.clone(),
            self.filters.clone(),
        )
    }

    fn invalidate_changed_draft(&mut self, draft: &(String, String, Filters)) {
        if self.query.as_ref().is_some_and(|query| query != draft) {
            self.clear_search();
        }
    }

    pub fn set_sources(&mut self, sources: LookupSources) {
        if self.sources != sources {
            self.clear_search();
            self.sources = sources;
        }
    }

    fn clear_search(&mut self) {
        self.query = None;
        self.worker = None;
        self.bnf_worker = None;
        self.checking = Arc::default();
        self.results.clear();
        self.covers.clear();
        self.thumbnail = None;
        self.thumbnails.clear();
        self.selected = None;
        self.base_matches = false;
        self.missing_fields = false;
        self.failures = [None; 2];
        self.truncated = [false; 2];
        self.notice = "";
    }

    fn can_search_draft(&self, draft: &(String, String, Filters)) -> bool {
        self.query.as_ref() != Some(draft)
            || self.results.is_empty()
            || self.failures.iter().any(Option::is_some)
    }

    fn searching(&self) -> bool {
        self.worker.is_some() || self.bnf_worker.is_some()
    }

    fn start_search(
        &mut self,
        ctx: &egui::Context,
        url: Url,
        title: String,
        author: String,
        filters: Filters,
    ) {
        self.clear_search();
        self.query = Some(self.draft());
        #[cfg(test)]
        if let Some(searches) = self
            .fixture
            .as_mut()
            .and_then(|fixture| fixture.searches.as_mut())
        {
            searches.push((self.sources, filters));
            return;
        }
        if self.sources.open_library {
            let checking = self.checking.clone();
            let progress = ctx.clone();
            let filters = filters.clone();
            self.worker = Some(Task::start(ctx, move |active| {
                open_library_results(url, &filters, &checking, &progress, active)
            }));
        }
        if self.sources.bnf {
            self.bnf_worker = Some(Task::start(ctx, move |active| {
                let (editions, partial, truncated) = bnf::search(&title, &author, active)?;
                let base_matches = !editions.is_empty();
                let rows = editions.into_iter().map(Match::from_bnf).collect();
                Ok(SearchReport {
                    truncated,
                    ..SearchReport::filter(rows, &filters, base_matches, partial)
                })
            }));
        }
    }

    fn poll_search(&mut self) {
        let mut completed = false;
        for (index, reply) in [
            Task::poll(&mut self.worker),
            Task::poll(&mut self.bnf_worker),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(reply) = reply else { continue };
            completed = true;
            match reply {
                Ok(Ok(report)) => {
                    self.base_matches |= report.base_matches;
                    self.missing_fields |= report.missing_fields;
                    self.results.extend(report.results);
                    self.truncated[index] = report.truncated;
                    if report.partial {
                        self.failures[index] =
                            Some("Some catalogue editions could not be checked.");
                    }
                }
                Ok(Err(error)) => self.failures[index] = Some(search_failure(&error)),
                Err(_) => self.failures[index] = Some("Online lookup failed. Try again."),
            }
        }
        if completed && !self.searching() {
            let failed = self.failures.iter().any(Option::is_some);
            let truncated = self.truncated.contains(&true);
            self.notice = match (self.results.is_empty(), self.base_matches, failed) {
                (false, _, false) if truncated => "Showing results from a limited catalogue search.",
                (true, _, _) if truncated => "No matching editions in the records checked.",
                (false, _, false) => "Edition search complete.",
                (false, _, true) => "Some sources returned incomplete results.",
                (true, true, _) if self.missing_fields => "Matches were excluded by the filters. Some catalogue fields are missing or unconfirmed.",
                (true, true, _) => "Matches were excluded by the language or volume filters.",
                (true, false, false) => "No matching books",
                (true, false, true) => "Search incomplete. Try again.",
            };
        }
    }

    fn poll_thumbnail(&mut self, ctx: &egui::Context) {
        let Some((key, task)) = &self.thumbnail else {
            return;
        };
        let result = match task.receiver.try_recv() {
            Ok(reply) => reply.ok().map(|(image, credit)| {
                (
                    ctx.load_texture("edition thumbnail", image, Default::default()),
                    credit,
                )
            }),
            Err(mpsc::TryRecvError::Disconnected) => None,
            Err(mpsc::TryRecvError::Empty) => return,
        };
        self.thumbnails.insert(*key, result);
        self.thumbnail = None;
    }

    fn start_thumbnail(&mut self, ctx: &egui::Context, backend: &DesktopFfmpeg, key: CoverKey) {
        if self.thumbnail.is_some()
            || self.thumbnails.contains_key(&key)
            || self.covers.contains_key(&key)
        {
            return;
        }
        #[cfg(test)]
        if let Some(fixture) = &mut self.fixture {
            if let Some(thumbnails) = &mut fixture.thumbnails {
                let (tx, task) = Task::channel();
                thumbnails.push((key, tx));
                self.thumbnail = Some((key, task));
            }
            return;
        }
        let mut backend = backend.clone();
        backend.job = Job::new(Default::default(), Duration::from_secs(8));
        self.thumbnail = Some((
            key,
            Task::start(ctx, move |active| {
                let (_, image, credit) = download_cover(key, &backend, active, 72)?;
                Ok((image, credit))
            }),
        ));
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
            supplied: found.edition_metadata(),
            fields: [true; FIELD_COUNT],
        });
        self.start_cover(ctx, &app.backend);
        if self.results[index].bnf.is_none() {
            self.start_details(ctx);
        }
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
        let key = self.results[selection.index].cover_key(id);
        if self.covers.contains_key(&key) || selection.cover.is_some() {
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
        selection.cover = Some(Task::start(ctx, move |active| cover(key, &backend, active)));
    }

    fn poll_selection(&mut self, ctx: &egui::Context, app: &mut App) {
        let Some(selection) = &mut self.selected else {
            return;
        };
        let mut new_cover = false;
        if let Some(result) = Task::poll(&mut selection.details) {
            match result {
                Ok(details) => {
                    selection.supplied = Metadata {
                        title: selection.supplied.title.clone(),
                        author: selection.supplied.author.clone(),
                        ..details.metadata
                    };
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
                Ok(Ok((bytes, image, credit))) => {
                    if self.covers.len() >= 12 {
                        self.covers.clear();
                    }
                    self.covers.insert(
                        self.results[selection.index].cover_key(selection.cover_id.unwrap()),
                        Cover {
                            bytes,
                            credit,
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
        lookup.set_sources(self.prefs.lookup_sources);
        let mut close = false;
        modal_with_width(ctx, "online-book-lookup", 870., |ui| {
            ui.heading(self.text("Search books and covers online"));
            ui.label(
                self.text(match (lookup.sources.open_library, lookup.sources.bnf) {
                    (true, true) => "Open Library and BnF receive the title and author you submit.",
                    (true, false) => "Open Library receives the title and author you submit.",
                    (false, true) => "BnF receives the title and author you submit.",
                    (false, false) => "Enable an online metadata source in Settings to search.",
                }),
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button(self.text("Settings")).clicked() {
                    self.settings_open = true;
                }
                if lookup.sources.open_library {
                    ui.hyperlink_to(
                        self.text("Open Library cover guidelines"),
                        "https://openlibrary.org/dev/docs/api/covers",
                    );
                }
                if lookup.sources.bnf {
                    ui.hyperlink_to(
                        self.text("BnF cover terms"),
                        "https://api.bnf.fr/fr/api-service-couvertures-du-catalogue-general",
                    );
                }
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
                ui.label(self.text("Language filter (ISO 639-2)"));
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("lookup-language")
                        .selected_text(if lookup.filters.language.is_empty() {
                            self.text("Any language")
                        } else {
                            &lookup.filters.language
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut lookup.filters.language,
                                String::new(),
                                self.text("Any language"),
                            );
                            for (code, name) in [
                                ("eng", "English"),
                                ("fra", "Français"),
                                ("deu", "Deutsch"),
                                ("ita", "Italiano"),
                                ("spa", "Español"),
                                ("por", "Português"),
                            ] {
                                ui.selectable_value(
                                    &mut lookup.filters.language,
                                    code.into(),
                                    name,
                                );
                            }
                        });
                    ui.add(
                        egui::TextEdit::singleline(&mut lookup.filters.language)
                            .hint_text("ISO 639-2")
                            .desired_width(68.)
                            .char_limit(3),
                    );
                });
                ui.end_row();
                ui.label(self.text("Volume filter"));
                ui.add(
                    egui::TextEdit::singleline(&mut lookup.filters.volume)
                        .hint_text(self.text("Any volume"))
                        .char_limit(32),
                );
                ui.end_row();
            });
            let draft = lookup.draft();
            lookup.invalidate_changed_draft(&draft);
            lookup.poll_search();
            lookup.poll_thumbnail(ctx);
            let title = lookup.title.trim().to_owned();
            let author = lookup.author.trim().to_owned();
            let filters = Filters {
                language: lookup.filters.language.to_ascii_lowercase(),
                volume: lookup.filters.volume.trim().to_owned(),
            };
            if !filters.valid() {
                ui.label(self.text("Enter a three-letter language code or a numeric volume."));
            }
            let url = search_url(&title, &author).ok();
            let enabled = (lookup.sources.open_library || lookup.sources.bnf)
                && url.is_some()
                && filters.valid()
                && !lookup.searching();
            let mut start = false;
            let mut retry = false;
            ui.horizontal_wrapped(|ui| {
                start = ui
                    .add_enabled(
                        enabled && lookup.can_search_draft(&draft),
                        egui::Button::new(self.text("Search")),
                    )
                    .clicked();
                if lookup.searching() {
                    ui.spinner();
                    let checking =
                        lookup.worker.is_some() && lookup.checking.load(Ordering::Relaxed);
                    ui.label(self.text(if checking {
                        "Checking catalogue editions…"
                    } else {
                        "Searching catalogues…"
                    }));
                } else if !lookup.notice.is_empty() {
                    ui.label(self.text(lookup.notice));
                }
            });
            if lookup.results.is_empty() && lookup.missing_fields && !lookup.searching() {
                ui.label(self.text(
                    "Missing catalogue fields do not prove that the edition does not exist.",
                ));
            }
            for (index, provider) in ["Open Library", "BnF"].into_iter().enumerate() {
                let failure = lookup.failures[index];
                if let Some(failure) = failure {
                    ui.label(format!("{provider} · {}", self.text(failure)));
                }
                if lookup.truncated[index] {
                    ui.label(format!(
                        "{provider} · {}",
                        self.text("More catalogue records may exist beyond this search window.")
                    ));
                }
            }
            if enabled
                && !lookup.searching()
                && lookup.base_matches
                && lookup.results.is_empty()
                && filters.active()
            {
                retry = ui.button(self.text("Retry without filters")).clicked();
            }
            if let Some(url) = url.filter(|_| start || retry) {
                let filters = if retry {
                    lookup.filters = Filters::default();
                    Filters::default()
                } else {
                    filters
                };
                lookup.start_search(ctx, url, title, author, filters);
            }
            let mut clicked = None;
            let mut next_thumb = None;
            egui::ScrollArea::both()
                .auto_shrink([false, true])
                .max_height(236.)
                .min_scrolled_height(236.)
                .show(ui, |ui| {
                    egui::Grid::new("lookup-results-table")
                        .striped(true)
                        .show(ui, |ui| {
                            let columns = [
                                ("Cover", 64.),
                                ("Title", 155.),
                                ("Author", 105.),
                                ("Edition language", 78.),
                                ("Volume", 45.),
                                ("Publisher", 108.),
                                ("Date", 65.),
                                ("Format", 110.),
                                ("Source", 82.),
                            ];
                            for (heading, width) in columns {
                                ui.add_sized(
                                    [width, 32.],
                                    egui::Label::new(
                                        egui::RichText::new(self.text(heading)).strong(),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.end_row();
                            for (index, found) in lookup.results.iter().enumerate() {
                                let key = found.cover_i.map(|id| found.cover_key(id));
                                let (cell, response) = ui.allocate_exact_size(
                                    egui::vec2(columns[0].1, 60.),
                                    egui::Sense::click(),
                                );
                                let rect = egui::Rect::from_center_size(
                                    egui::pos2(cell.center().x, cell.top() + 24.),
                                    egui::vec2(36., 48.),
                                );
                                if response.clicked() {
                                    clicked = Some(index);
                                }
                                if ui.is_rect_visible(rect) {
                                    let full = key
                                        .and_then(|key| lookup.covers.get(&key))
                                        .map(|cover| (&cover.texture, cover.credit.as_ref()));
                                    let thumbnail = key
                                        .and_then(|key| lookup.thumbnails.get(&key))
                                        .and_then(Option::as_ref)
                                        .map(|(texture, credit)| (texture, credit.as_ref()));
                                    if let Some((texture, credit)) = full.or(thumbnail) {
                                        let size = texture.size_vec2();
                                        let scale =
                                            (rect.width() / size.x).min(rect.height() / size.y);
                                        ui.painter().image(
                                            texture.id(),
                                            egui::Rect::from_center_size(
                                                rect.center(),
                                                size * scale,
                                            ),
                                            egui::Rect::from_min_max(
                                                egui::Pos2::ZERO,
                                                egui::pos2(1., 1.),
                                            ),
                                            egui::Color32::WHITE,
                                        );
                                        if let Some(date) = credit {
                                            ui.painter().text(
                                                egui::pos2(cell.center().x, cell.bottom()),
                                                egui::Align2::CENTER_BOTTOM,
                                                date,
                                                egui::FontId::proportional(10.),
                                                ui.visuals().text_color(),
                                            );
                                            response.on_hover_text(format!(
                                                "Bibliothèque nationale de France (BnF) · {date}"
                                            ));
                                        }
                                    } else {
                                        ui.painter().rect_filled(
                                            rect.shrink(2.),
                                            3.,
                                            ui.visuals().faint_bg_color,
                                        );
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "—",
                                            egui::FontId::default(),
                                            ui.visuals().weak_text_color(),
                                        );
                                        if let Some(key) =
                                            key.filter(|key| !lookup.thumbnails.contains_key(key))
                                        {
                                            next_thumb.get_or_insert(key);
                                        }
                                    }
                                }
                                if ui
                                    .add_sized(
                                        [columns[1].1, 32.],
                                        egui::Button::new(found.title()).truncate().selected(
                                            lookup
                                                .selected
                                                .as_ref()
                                                .is_some_and(|s| s.index == index),
                                        ),
                                    )
                                    .on_hover_text(found.title())
                                    .clicked()
                                {
                                    clicked = Some(index);
                                }
                                let values = [
                                    &found.author(),
                                    found.language(),
                                    found.volume(),
                                    &found.publisher(),
                                    found.date(),
                                    &found.format(),
                                    found.source(),
                                ];
                                for ((_, width), value) in columns[2..].iter().zip(values) {
                                    ui.add_sized([*width, 20.], egui::Label::new(value).truncate())
                                        .on_hover_text(value);
                                }
                                ui.end_row();
                            }
                        });
                });
            if let Some(key) = next_thumb {
                lookup.start_thumbnail(ctx, &self.backend, key);
            }
            if let Some(index) = clicked {
                lookup.select(index, ctx, self);
            }
            if let Some(selection) = &lookup.selected {
                ui.separator();
                ui.hyperlink_to(
                    self.text("View source record"),
                    lookup.results[selection.index].source_url(),
                );
                if let Some(record) = &lookup.results[selection.index].bnf {
                    let credit = format!(
                        "Bibliothèque nationale de France (BnF) · {}",
                        record.retrieved
                    );
                    ui.label(&credit);
                    if ui
                        .button(self.text("Copy catalogue credit for reuse"))
                        .clicked()
                    {
                        ui.ctx().copy_text(credit);
                    }
                    if !record.original_language.is_empty() {
                        ui.label(format!(
                            "{}  {}",
                            self.text("Original language (ISO 639-2)"),
                            record.original_language
                        ));
                    }
                }
                if selection.details.is_some() || selection.cover.is_some() {
                    ui.spinner();
                }
                if let Some(notice) = selection.detail_failure {
                    ui.label(self.text(notice));
                    if ui.button(self.text("Retry book details")).clicked() {
                        lookup.start_details(ctx);
                    }
                }
                let selection = lookup.selected.as_mut().unwrap();
                egui::ScrollArea::vertical()
                    .id_salt("supplied-fields")
                    .max_height(190.)
                    .show(ui, |ui| {
                        let source = &selection.supplied;
                        if !source.series.is_empty() {
                            let pair = if source.volume.is_empty() {
                                source.series.clone()
                            } else {
                                format!("{} · {}", source.series, source.volume)
                            };
                            ui.checkbox(
                                &mut selection.fields[0],
                                format!(
                                    "{} / {}  {pair}",
                                    self.text("Series"),
                                    self.text("Volume")
                                ),
                            );
                            let existing = &self.project.metadata;
                            if source.volume.is_empty() && !existing.volume.is_empty() && source.series != existing.series {
                                ui.label(self.text("This result has no confirmed volume. Your current series and volume will be kept."));
                            }
                        }
                        for (index, (label, value)) in fields(source).into_iter().enumerate() {
                            if !value.is_empty() {
                                ui.checkbox(
                                    &mut selection.fields[index + 1],
                                    format!("{}  {value}", self.text(label)),
                                );
                            }
                        }
                    });
                if ui.button(self.text("Apply selected metadata")).clicked() {
                    self.dirty |= apply_selection(
                        &mut self.project,
                        &lookup.results[selection.index],
                        selection,
                    );
                }
                if let Some(cover) = selection.cover_id.and_then(|id| {
                    lookup
                        .covers
                        .get(&lookup.results[selection.index].cover_key(id))
                }) {
                    ui.add(egui::Image::new(&cover.texture).max_size(egui::vec2(150., 150.)));
                    if let Some(date) = &cover.credit {
                        let credit = format!("Bibliothèque nationale de France (BnF) · {date}");
                        ui.label(&credit);
                        if ui
                            .button(self.text("Copy cover credit for reuse"))
                            .clicked()
                        {
                            ui.ctx().copy_text(credit);
                        }
                    }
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

    fn frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000., 800.),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                if app.settings_open {
                    app.show_settings(ctx);
                } else {
                    app.show_lookup(ctx);
                }
            },
        )
    }

    fn lookup_labels(app: &mut App, ctx: &egui::Context) -> HashMap<String, egui::Pos2> {
        let _ = frame(app, ctx, vec![]);
        frame(app, ctx, vec![])
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.pos + text.galley.rect.center().to_vec2(),
                )),
                _ => None,
            })
            .collect()
    }

    fn click_lookup(app: &mut App, ctx: &egui::Context, label: &str) {
        let labels = lookup_labels(app, ctx);
        let pos = *labels
            .get(label)
            .unwrap_or_else(|| panic!("Missing {label:?} in {labels:?}"));
        let _ = frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let _ = frame(
                app,
                ctx,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }

    #[test]
    fn rendered_providers_show_progress_edition_rows_and_first_column_thumbnails() {
        let mut app = App::default();
        app.prefs.language = "en".into();
        let ctx = egui::Context::default();
        let mut lookup = Lookup::new(&Metadata::default());
        lookup.title = "Bound Test".into();
        lookup.author = "Example Author".into();
        lookup.query = Some(lookup.draft());
        lookup.fixture = Some(Fixture {
            thumbnails: Some(vec![]),
            ..Fixture::default()
        });
        let (open, worker) = Task::channel();
        lookup.worker = Some(worker);
        let (bnf, worker) = Task::channel();
        lookup.bnf_worker = Some(worker);
        app.lookup = Some(lookup);

        let shown = lookup_labels(&mut app, &ctx);
        assert!((shown["Search"].y - shown["Searching catalogues…"].y).abs() < 5.);
        app.lookup
            .as_ref()
            .unwrap()
            .checking
            .store(true, Ordering::Relaxed);
        let shown = lookup_labels(&mut app, &ctx);
        assert!((shown["Search"].y - shown["Checking catalogue editions…"].y).abs() < 5.);

        let print = Match::from_bnf(bnf::Edition {
            ark: "ark:/12148/cb00000101x".into(),
            metadata: Metadata {
                title: "Bound Test".into(),
                author: "Example Author".into(),
                publisher: "Print House".into(),
                date: "2021".into(),
                book_language: "fra".into(),
                volume: "4".into(),
                ..Metadata::default()
            },
            original_language: "eng".into(),
            format: "Texte imprimé".into(),
            cover_id: Some(1),
            updated: Some("2020-04-04".into()),
            retrieved: "2025-01-03".into(),
        });
        bnf.send(Ok(SearchReport::filter(
            vec![print],
            &Filters::default(),
            true,
            false,
        )))
        .unwrap();
        let shown = lookup_labels(&mut app, &ctx);
        assert!(shown.contains_key("Print House"));
        assert!(shown.contains_key("Texte imprimé"));
        let lookup = app.lookup.as_mut().unwrap();
        let (key, thumb) = lookup
            .fixture
            .as_mut()
            .unwrap()
            .thumbnails
            .as_mut()
            .unwrap()
            .remove(0);
        assert_eq!(key, CoverKey::Bnf(1));
        thumb
            .send(Ok((
                egui::ColorImage::new([2, 2], egui::Color32::RED),
                Some("2025-01-03".into()),
            )))
            .unwrap();

        // Same work, separate editions and identical numeric cover IDs across providers.
        let mut paperback = parse_results(
            br#"{"docs":[{"key":"OL3W","title":"Bound Test","author_name":["Example Author"]}]}"#,
        )
        .unwrap()
        .0
        .remove(0);
        paperback.edition = Some("/books/OL10M".into());
        paperback.confirmed_edition = Some(
            serde_json::json!({"key":"OL10M","title":"Bound Test","publishers":["Paper Press"],"publish_date":"2022","physical_format":"Paperback","languages":[{"key":"/languages/eng"}]}),
        );
        paperback.cover_i = Some(1);
        let mut hardback = paperback.clone();
        hardback.edition = Some("/books/OL11M".into());
        hardback.confirmed_edition = Some(
            serde_json::json!({"key":"OL11M","title":"Bound Test","publishers":["Hardback Press"],"publish_date":"2023","physical_format":"Hardback"}),
        );
        hardback.cover_i = None;
        open.send(Ok(SearchReport::filter(
            vec![paperback, hardback],
            &Filters::default(),
            true,
            false,
        )))
        .unwrap();
        let shown = lookup_labels(&mut app, &ctx);
        assert!(shown.contains_key("Edition search complete."));
        for descriptor in [
            "Print House",
            "Paper Press",
            "Hardback Press",
            "Paperback",
            "Hardback",
            "Open Library",
            "BnF",
            "fra",
            "eng",
        ] {
            assert!(
                shown.contains_key(descriptor),
                "{descriptor:?} absent from {shown:?}"
            );
        }
        let lookup = app.lookup.as_mut().unwrap();
        let id = lookup.thumbnails[&CoverKey::Bnf(1)]
            .as_ref()
            .unwrap()
            .0
            .id();
        let (key, failing) = lookup
            .fixture
            .as_mut()
            .unwrap()
            .thumbnails
            .as_mut()
            .unwrap()
            .remove(0);
        assert_eq!(key, CoverKey::OpenLibrary(1));
        failing
            .send(Err(anyhow::anyhow!("Synthetic image failure")))
            .unwrap();
        let output = frame(&mut app, &ctx, vec![]);
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Mesh(mesh) if mesh.texture_id == id
            && mesh.calc_bounds().max.x < shown["Title"].x)));
        assert!(app.lookup.as_ref().unwrap().thumbnails[&CoverKey::OpenLibrary(1)].is_none());
        assert!(app.lookup.as_ref().unwrap().selected.is_none());
        assert!(app.project.cover.is_none());
        assert!(app.project.metadata.title.is_empty());
        assert!(!app.dirty);
    }

    fn synthetic_bnf() -> Match {
        Match::from_bnf(bnf::Edition {
            ark: "ark:/12148/cb00000123x".into(),
            metadata: Metadata {
                title: "Synthetic BnF edition".into(),
                publisher: "Synthetic Press".into(),
                ..Metadata::default()
            },
            original_language: String::new(),
            format: "Texte".into(),
            cover_id: Some(7),
            updated: Some("2024-06-07".into()),
            retrieved: "2025-01-03".into(),
        })
    }

    #[test]
    fn editing_each_query_field_cancels_apply_after_partial_success() {
        for provider_failed in [false, true] {
            for field in 0..4 {
                let mut app = App::default();
                app.prefs.language = "en".into();
                let ctx = egui::Context::default();
                let mut lookup = Lookup::new(&Metadata::default());
                lookup.title = "Original draft".into();
                lookup.query = Some(lookup.draft());
                lookup.fixture = Some(Fixture {
                    thumbnails: Some(vec![]),
                    ..Fixture::default()
                });
                let (bnf, task) = Task::channel();
                lookup.bnf_worker = Some(task);
                bnf.send(Ok(SearchReport::filter(
                    vec![synthetic_bnf()],
                    &lookup.filters,
                    true,
                    !provider_failed,
                )))
                .unwrap();
                if provider_failed {
                    let (open, task) = Task::channel();
                    lookup.worker = Some(task);
                    open.send(Err(anyhow::anyhow!("Synthetic provider failure")))
                        .unwrap();
                }
                app.lookup = Some(lookup);
                click_lookup(&mut app, &ctx, "Synthetic BnF edition");
                assert!(lookup_labels(&mut app, &ctx).contains_key("Apply selected metadata"));

                let lookup = app.lookup.as_mut().unwrap();
                assert!(lookup.can_search_draft(&lookup.draft()));
                let fixture = lookup.fixture.as_mut().unwrap();
                let (_, cover) = fixture.covers.pop().unwrap();
                let (_, thumbnail) = fixture.thumbnails.as_mut().unwrap().pop().unwrap();
                match field {
                    0 => lookup.title.push('!'),
                    1 => lookup.author.push('!'),
                    2 => lookup.filters.language = "fra".into(),
                    _ => lookup.filters.volume = "5".into(),
                }
                let shown = lookup_labels(&mut app, &ctx);
                for stale in [
                    "Synthetic BnF edition",
                    "Apply selected metadata",
                    "Apply this cover",
                ] {
                    assert!(!shown.contains_key(stale), "{stale}");
                }
                let lookup = app.lookup.as_ref().unwrap();
                assert!(lookup.results.is_empty() && lookup.selected.is_none());
                assert!(lookup.covers.is_empty() && lookup.thumbnails.is_empty());
                assert!(cover.send(Err(anyhow::anyhow!("Late cover"))).is_err());
                assert!(thumbnail
                    .send(Err(anyhow::anyhow!("Late thumbnail")))
                    .is_err());
                assert!(!app.dirty);
                assert!(app.project.metadata.title.is_empty());
            }
        }
    }

    #[test]
    fn provider_windows_are_reported_separately_from_failed_records() {
        let (_, partial, truncated) =
            parse_results(br#"{"numFound":13,"docs":[{"key":"OL1W","title":"Synthetic work"}]}"#)
                .unwrap();
        assert!(partial && truncated);
        assert!(bounded_window(1, EDITION_LIMIT, Some(21)));
        assert!(!bounded_window(20, EDITION_LIMIT, Some(20)));
        assert!(bounded_window(20, EDITION_LIMIT, None));

        let mut app = App::default();
        app.prefs.language = "en".into();
        let ctx = egui::Context::default();
        let mut lookup = Lookup::new(&Metadata::default());
        let (sender, task) = Task::channel();
        lookup.worker = Some(task);
        sender
            .send(Ok(SearchReport {
                truncated: true,
                ..SearchReport::filter(vec![], &Filters::default(), true, false)
            }))
            .unwrap();
        app.lookup = Some(lookup);
        let shown = lookup_labels(&mut app, &ctx);
        assert!(shown.contains_key("No matching editions in the records checked."));
        assert!(shown.contains_key(
            "Open Library · More catalogue records may exist beyond this search window."
        ));
        assert!(!shown.contains_key("Open Library · Some catalogue editions could not be checked."));
    }

    #[test]
    fn bnf_metadata_and_cover_credit_survive_save_save_as_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.m4bproj");
        let copy_dir = dir.path().join("copy");
        std::fs::create_dir(&copy_dir).unwrap();
        let copy = copy_dir.join("copy.m4bproj");
        std::fs::write(&path, r#"{"version":1,"metadata":{"author":"Manual author","description":"Manual description"},"tracks":[],"chapters":[],"cover":null,"settings":{"language":"en","theme":"system","bitrate_kbps":160}}"#).unwrap();
        let (project, baseline) = Project::load_with_baseline(&path).unwrap();
        assert!(project.metadata_sources.is_empty());
        let mut app = App {
            project,
            path: Some(path.clone()),
            ..App::default()
        };
        app.prefs.language = "en".into();
        let ctx = egui::Context::default();
        let mut lookup = Lookup::new(&app.project.metadata);
        lookup.results.push(synthetic_bnf());
        lookup.fixture = Some(Fixture {
            thumbnails: Some(vec![]),
            ..Fixture::default()
        });
        app.lookup = Some(lookup);
        click_lookup(&mut app, &ctx, "Synthetic BnF edition");
        assert!(app.project.metadata_sources.is_empty());
        click_lookup(&mut app, &ctx, "Apply selected metadata");
        let source = &app.project.metadata_sources[0];
        assert_eq!(source.source, "Bibliothèque nationale de France (BnF)");
        assert_eq!(
            source.record_url,
            "https://catalogue.bnf.fr/ark:/12148/cb00000123x"
        );
        assert_eq!(source.retrieved_on, "2025-01-03");
        assert_eq!(source.updated_on.as_deref(), Some("2024-06-07"));
        click_lookup(&mut app, &ctx, "Apply selected metadata");
        assert_eq!(app.project.metadata_sources.len(), 1);
        assert!(app.project.cover.is_none());

        let mut png = Vec::new();
        let cover_date = "2025-01-04";
        m4b_editor_core::write_bnf_cover_png(&mut png, 2, 2, &[255; 16], cover_date).unwrap();
        let lookup = app.lookup.as_mut().unwrap();
        let (_, sender) = lookup.fixture.as_mut().unwrap().covers.pop().unwrap();
        sender
            .send(Ok((
                png.clone(),
                egui::ColorImage::new([2, 2], egui::Color32::WHITE),
                Some(cover_date.into()),
            )))
            .unwrap();
        lookup_labels(&mut app, &ctx);
        click_lookup(&mut app, &ctx, "Apply this cover");
        assert!(
            app.project.cover.is_some(),
            "{:?}",
            app.lookup.as_ref().unwrap().notice
        );
        app.project
            .save_with_baseline(&path, Some(&baseline))
            .unwrap();
        let (saved, _) = Project::load_with_baseline(&path).unwrap();
        saved.save_with_baseline(&copy, None).unwrap();
        for reopened in [saved, Project::load_with_baseline(&copy).unwrap().0] {
            assert_eq!(reopened.metadata_sources, app.project.metadata_sources);
            assert_eq!(reopened.metadata.publisher, "Synthetic Press");
            assert_eq!(reopened.metadata.author, "Manual author");
            assert_eq!(reopened.metadata.description, "Manual description");
            assert_eq!(std::fs::read(reopened.cover.unwrap()).unwrap(), png);
        }
    }

    #[test]
    fn rendered_retry_and_settings_invalidate_pending_source_tasks() {
        let mut app = App::default();
        app.prefs.language = "en".into();
        let ctx = egui::Context::default();
        let mut lookup = Lookup::new(&Metadata::default());
        lookup.title = "Synthetic query".into();
        lookup.author = "Synthetic author".into();
        lookup.filters = Filters {
            language: "fra".into(),
            volume: "5".into(),
        };
        lookup.query = Some(lookup.draft());
        lookup.fixture = Some(Fixture {
            searches: Some(vec![]),
            ..Fixture::default()
        });
        let (open, worker) = Task::channel();
        lookup.worker = Some(worker);
        let (bnf, worker) = Task::channel();
        lookup.bnf_worker = Some(worker);
        let rows = parse_results(br#"{"docs":[{"key":"OL1W","title":"Synthetic query"}]}"#)
            .unwrap()
            .0;
        open.send(Ok(SearchReport::filter(rows, &lookup.filters, true, false)))
            .unwrap();
        bnf.send(Err(anyhow::anyhow!("Synthetic transport failure")))
            .unwrap();
        app.lookup = Some(lookup);
        let shown = lookup_labels(&mut app, &ctx);
        assert!(shown.contains_key(
            "Missing catalogue fields do not prove that the edition does not exist."
        ));
        assert!(shown.contains_key("BnF · Online lookup failed. Try again."));
        click_lookup(&mut app, &ctx, "Retry without filters");
        let lookup = app.lookup.as_mut().unwrap();
        assert_eq!(
            lookup.draft(),
            (
                "Synthetic query".into(),
                "Synthetic author".into(),
                Filters::default()
            )
        );
        assert_eq!(
            lookup
                .fixture
                .as_mut()
                .unwrap()
                .searches
                .as_mut()
                .unwrap()
                .pop(),
            Some((LookupSources::default(), Filters::default()))
        );
        let (pending_search, search) = Task::channel();
        lookup.bnf_worker = Some(search);
        let (pending_thumb, thumbnail) = Task::channel();
        lookup.thumbnail = Some((CoverKey::Bnf(7), thumbnail));
        click_lookup(&mut app, &ctx, "Settings");
        click_lookup(&mut app, &ctx, "Bibliothèque nationale de France (BnF)");
        assert!(!app.prefs.lookup_sources.bnf && app.prefs.lookup_sources.open_library);
        assert!(pending_search
            .send(Ok(SearchReport::filter(
                vec![],
                &Filters::default(),
                false,
                false
            )))
            .is_err());
        assert!(pending_thumb
            .send(Err(anyhow::anyhow!("Late thumbnail")))
            .is_err());
        click_lookup(&mut app, &ctx, "Close");
        click_lookup(&mut app, &ctx, "Search");
        let fixture = app.lookup.as_mut().unwrap().fixture.as_mut().unwrap();
        assert_eq!(
            fixture.searches.as_mut().unwrap().pop().unwrap().0,
            LookupSources {
                open_library: true,
                bnf: false
            }
        );
        click_lookup(&mut app, &ctx, "Settings");
        click_lookup(&mut app, &ctx, "Open Library");
        click_lookup(&mut app, &ctx, "Close");
        let shown = lookup_labels(&mut app, &ctx);
        assert!(shown.contains_key("Enable an online metadata source in Settings to search."));
        click_lookup(&mut app, &ctx, "Search");
        assert!(app
            .lookup
            .as_mut()
            .unwrap()
            .fixture
            .as_mut()
            .unwrap()
            .searches
            .as_ref()
            .unwrap()
            .is_empty());
        click_lookup(&mut app, &ctx, "Settings");
        click_lookup(&mut app, &ctx, "Bibliothèque nationale de France (BnF)");
        click_lookup(&mut app, &ctx, "Close");
        click_lookup(&mut app, &ctx, "Search");
        let fixture = app.lookup.as_mut().unwrap().fixture.as_mut().unwrap();
        assert_eq!(
            fixture.searches.as_mut().unwrap().pop().unwrap().0,
            LookupSources {
                open_library: false,
                bnf: true
            },
        );
        assert!(!app.dirty);
    }

    fn fixture_results(bytes: &[u8]) -> Result<SearchReport> {
        let rows = parse_results(bytes)?.0;
        Ok(SearchReport::filter(rows, &Filters::default(), true, false))
    }

    #[test]
    fn edition_filters_require_one_confirmed_language_and_numeric_series_position() {
        use serde_json::json;
        let found = parse_results(br#"{"docs":[{"key":"OL1W","title":"The Cedar Clock, Book 8","editions":{"docs":[{"key":"OL2M"}]}}]}"#).unwrap().0.remove(0);
        let mut edition = json!({
            "key": "/books/OL2M", "works": [{"key": "/works/OL1W"}],
            "languages": [{"key": "/languages/fre"}], "series": ["Cedar -- 01.50"]
        });
        let both = Filters {
            language: "fra".into(),
            volume: "1.5".into(),
        };
        assert!(both.matches(&found, &edition));
        edition["languages"] = json!([{"key": "/languages/fra"}, {"key": "/languages/eng"}]);
        assert!(!both.matches(&found, &edition));
        assert_eq!(
            Details::from_records(&found, &Value::Null, &edition)
                .metadata
                .book_language,
            ""
        );
        edition["languages"] = json!([{"key": "/languages/eng"}]);
        assert!(!both.matches(&found, &edition));
        let volume_only = Filters {
            volume: "1.5".into(),
            ..Filters::default()
        };
        assert!(volume_only.matches(&found, &edition));
        for series in [
            json!(["Cedar #2"]),
            json!(["Cedar #1.5", "Cedar #2"]),
            json!(["Cedar"]),
            json!(["Cedar #Special"]),
            Value::Null,
        ] {
            edition["series"] = series;
            edition["edition_name"] = json!("1.5");
            assert!(!volume_only.matches(&found, &edition));
        }
        edition["series"] = json!(["Cedar #1.5"]);
        edition["key"] = json!("/books/OL3M");
        assert!(!volume_only.matches(&found, &edition));
    }

    #[test]
    fn applies_matched_edition_series_and_leaves_volume_manual() {
        use serde_json::json;

        let mut found = parse_results(
            br#"{"docs":[{"key":"OL1W","title":"Title, Book 9","editions":{"docs":[{"key":"OL2M"}]}}]}"#,
        )
        .unwrap().0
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

    fn synthetic_numbered_edition() -> Match {
        parse_results(
            br#"{"docs":[{
            "key":"/works/OL101W","title":"Lantern Archive",
            "editions":{"docs":[{"key":"/books/OL102M"}]}
        }]}"#,
        )
        .unwrap()
        .0
        .remove(0)
    }

    #[test]
    fn imports_explicit_edition_number_as_a_coherent_pair() {
        use serde_json::json;

        let found = synthetic_numbered_edition();
        let mut edition = json!({
            "key": "/books/OL102M",
            "works": [{"key": "/works/OL101W"}],
            "series": ["Lantern Archive #1"]
        });
        let details = Details::from_records(&found, &Value::Null, &edition);
        for (series, volume, expected_series, expected_volume) in [
            ("", "", "Lantern Archive", "1"),
            ("Lantern Archive", "", "Lantern Archive", "1"),
            ("Lantern Archive", "2", "Lantern Archive", "1"),
            ("Manual", "", "Lantern Archive", "1"),
            ("Manual", "Special", "Lantern Archive", "1"),
            ("", "Special", "Lantern Archive", "1"),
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
        ] {
            edition["series"] = entries;
            assert_eq!(edition_series(&found, &edition), ("", ""));
        }
    }

    #[test]
    fn search_accepts_simultaneous_camel_and_snake_case_counts() {
        for counts in [
            serde_json::json!({"numFound":1,"numFoundExact":true}),
            serde_json::json!({"num_found":1,"num_found_exact":true}),
            serde_json::json!({"numFound":1,"num_found":1,"numFoundExact":true,"num_found_exact":true}),
        ] {
            let mut response = counts;
            response["docs"] =
                serde_json::json!([{"key":"/works/OL123W","title":"Synthetic catalogue title"}]);
            let (rows, partial, truncated) =
                parse_results(&serde_json::to_vec(&response).unwrap()).unwrap();
            assert_eq!(rows.len(), 1);
            assert!(!partial);
            assert!(!truncated);
        }
        let (_, _, truncated) = parse_results(br#"{"numFound":1,"num_found":1,"numFoundExact":false,"num_found_exact":false,"docs":[{"key":"OL123W","title":"Synthetic title"}]}"#).unwrap();
        assert!(truncated);
    }

    #[test]
    fn search_accepts_both_work_key_formats() {
        let url = search_url("Lantern Archive", "alice example").unwrap();
        assert_eq!(
            url.query_pairs().collect::<Vec<_>>(),
            [
                (
                    "fields".into(),
                    "key,title,author_name,cover_i,editions,editions.key".into()
                ),
                ("limit".into(), "12".into()),
                ("title".into(), "Lantern Archive".into()),
                ("author".into(), "alice example".into()),
            ]
        );
        let results = parse_results(br#"{"docs":[
            {"key":"OL123W","title":"Lantern Archive","author_name":["Alice Example"],"cover_i":42,"editions":{"docs":[{"key":"https://example.com/OL9M"},{"key":"OL9M"}]}},
            {"key":"/works/OL456W","title":"Another book"},
            {"key":"OL123W/../123","title":"Invalid ID"},
            {"key":"/books/OL123M","title":"Edition"}
        ]}"#)
        .unwrap().0;
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].key, "/works/OL123W");
        assert_eq!(results[0].title, "Lantern Archive");
        assert_eq!(results[0].author(), "Alice Example");
        assert_eq!(results[0].cover_i, Some(42));
        assert_eq!(results[0].edition.as_deref(), Some("/books/OL9M"));
        assert_eq!(results[1].key, "/works/OL456W");
    }

    #[test]
    fn search_failure_empty_response_and_worker_exit_allow_retry() {
        let mut lookup = Lookup::new(&Metadata::default());
        for (reply, notice) in [
            (
                Some(Err(anyhow::anyhow!("offline fixture"))),
                "Search incomplete. Try again.",
            ),
            (
                Some(Ok(SearchReport::filter(
                    vec![],
                    &Filters::default(),
                    false,
                    false,
                ))),
                "No matching books",
            ),
            (None, "Search incomplete. Try again."),
        ] {
            lookup.clear_search();
            let (tx, task) = Task::channel();
            lookup.worker = Some(task);
            lookup.query = Some((
                "Lantern Archive".into(),
                "alice example".into(),
                Filters::default(),
            ));
            if let Some(reply) = reply {
                tx.send(reply).unwrap();
            }
            drop(tx);
            lookup.poll_search();
            assert!(lookup.can_search_draft(lookup.query.as_ref().unwrap()));
            assert!(lookup.worker.is_none());
            assert!(lookup.results.is_empty());
            assert_eq!(lookup.notice, notice);
        }
    }

    #[test]
    fn selecting_and_rejecting_fields_preserves_metadata_until_apply() {
        let mut app = App::default();
        app.prefs.language = "en".into();
        app.project.metadata.title = "Manual title".into();
        app.project.metadata.narrator = "Manual narrator".into();
        app.project.cover = Some("manual-cover.png".into());
        let mut lookup = Lookup::new(&app.project.metadata);
        let (tx, task) = Task::channel();
        lookup.query = Some(lookup.draft());
        lookup.worker = Some(task);
        lookup.fixture = Some(Fixture::default());
        app.lookup = Some(lookup);
        tx.send(fixture_results(
            br#"{"docs":[
            {"key":"/works/OL1W","title":"Other Book","author_name":["Other Author"],"cover_i":1},
            {"key":"OL2W","title":"The Cedar Clock","author_name":["Lee Rivers", "  "],"cover_i":2,"editions":{"docs":[{"key":"OL20M"}]}},
            {"key":"OL3W","title":"No listed cover","author_name":["  "],"first_publish_year":2025}
        ]}"#,
        ))
        .unwrap();

        let ctx = egui::Context::default();
        let labels = |app: &mut App| lookup_labels(app, &ctx);
        let click = |app: &mut App, label| click_lookup(app, &ctx, label);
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
                None,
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
        assert!(initial_ui.contains_key("Other Book"));
        assert!(!initial_ui.contains_key("View source record"));
        assert!(app.lookup.as_ref().unwrap().selected.is_none());
        assert_eq!(app.project.metadata.title, "Manual title");
        assert!(!app.dirty);

        click(&mut app, "Other Book");
        let (details_a, cover_a) = take_tasks(&mut app, 1);
        let stale_details = record(&app, json!({"description": "Stale A"}), Value::Null);
        click(&mut app, "The Cedar Clock");
        let (details_b, cover_b) = take_tasks(&mut app, 2);
        assert_eq!(app.project.metadata.title, "Manual title");
        assert_eq!(app.project.metadata.author, "Manual author");
        assert_eq!(app.project.metadata.description, "Manual description");
        assert!(!app.dirty);

        let details = record(
            &app,
            json!({"description": {"value": "Selected description"}, "subjects": ["", "Fantasy"]}),
            json!({"key":"/books/OL20M","publishers": ["Publisher"], "publish_date": "2022", "languages": [{"key":"/languages/eng"}], "copyright":"  "}),
        );
        details_b.send(details).unwrap();
        cover_b.send(Ok(image())).unwrap();
        assert!(details_a.send(stale_details).is_err());
        assert!(cover_a.send(Err(anyhow::anyhow!("stale failure"))).is_err());
        let shown = labels(&mut app);
        assert_eq!(app.project.metadata.description, "Manual description");
        assert!(!app.dirty);
        click(&mut app, "Author  Lee Rivers");
        click(&mut app, "Apply selected metadata");
        assert_eq!(app.project.metadata.title, "The Cedar Clock");
        assert_eq!(app.project.metadata.author, "Manual author");
        assert!(app.dirty);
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

        click(&mut app, "Other Book");
        let (details_a, cover_a) = take_tasks(&mut app, 1);
        assert!(!labels(&mut app).contains_key("Apply this cover"));
        click(&mut app, "The Cedar Clock");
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

        click(&mut app, "Other Book");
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
        assert_eq!(app.project.metadata.author, "Manual author");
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
        assert_eq!(app.project.metadata.date, "2022");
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
        // A post-search edit removes both actions and invalidates already running detail/cover work.
        let lookup = app.lookup.as_mut().unwrap();
        lookup.filters.volume = "2".into();
        let shown = labels(&mut app);
        for stale in [
            "No listed cover",
            "Apply selected metadata",
            "Apply this cover",
        ] {
            assert!(!shown.contains_key(stale), "{stale}");
        }
        assert!(pending_details.send(pending).is_err());
        assert!(pending_cover.send(Ok(image())).is_err());
        assert!(app.lookup.as_ref().unwrap().selected.is_none());
        assert!(app.lookup.as_ref().unwrap().covers.is_empty());

        // Cover a queued reply, a delayed reply, and editing back to the original draft.
        for change in 0..4 {
            let lookup = app.lookup.as_mut().unwrap();
            let original = lookup.draft();
            let (sender, worker) = Task::channel();
            lookup.query = Some(original.clone());
            lookup.worker = Some(worker);
            let result = || fixture_results(br#"{"docs":[{"key":"OL1W","title":"Stale result"}]}"#);
            if change == 0 {
                sender.send(result()).unwrap();
            }
            match change {
                0 => lookup.title.push('!'),
                1 => lookup.filters.language = "fra".into(),
                2 => lookup.filters.volume = "3".into(),
                _ => lookup.author.push('!'),
            }
            assert!(!labels(&mut app).contains_key("Stale result"));
            assert!(sender.send(result()).is_err());
            let lookup = app.lookup.as_mut().unwrap();
            (lookup.title, lookup.author, lookup.filters) = original;
            assert!(!labels(&mut app).contains_key("Stale result"));
        }

        let lookup = app.lookup.as_mut().unwrap();
        let (sender, worker) = Task::channel();
        lookup.query = Some(lookup.draft());
        lookup.worker = Some(worker);
        sender
            .send(fixture_results(
                br#"{"docs":[{"key":"OL1W","title":"Fresh result","cover_i":1}]}"#,
            ))
            .unwrap();
        click(&mut app, "Fresh result");
        let (details, cover) = take_tasks(&mut app, 1);
        details
            .send(record(&app, Value::Null, Value::Null))
            .unwrap();
        cover.send(Ok(image())).unwrap();
        let shown = labels(&mut app);
        assert!(shown.contains_key("Apply this cover"));
        assert!(shown.contains_key("Apply selected metadata"));
        app.lookup.as_mut().unwrap().filters.language = "eng".into();
        let shown = labels(&mut app);
        assert!(!shown.contains_key("Apply this cover"));
        assert!(!shown.contains_key("Apply selected metadata"));
        assert_eq!(app.project.metadata.description, "Selected description");

        click(&mut app, "Close");
        assert!(app.lookup.is_none());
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
        let hits = parse_results(br#"{"docs":[{"key":"/works/OL7W","title":"A Book","author_name":["An Author"],"cover_i":42},{"key":"//example.com","title":"Rejected"}]}"#).unwrap().0;
        assert_eq!(hits.len(), 1);
        let url = search_url("An & unusual title", "").unwrap();
        assert_eq!(url.host_str(), Some("openlibrary.org"));
        assert!(url
            .query_pairs()
            .any(|(name, value)| name == "title" && value == "An & unusual title"));
    }
}
