mod assets;
pub use assets::write_bnf_cover_png;
mod audio_memory;
mod jobs;
mod metadata_export;
mod mp4;
pub use jobs::{available_space, preflight, required_export_bytes, Job};
mod project;
pub use project::{ExportFormat, ProjectBaseline};
mod rar;
mod zip;
// Portable project model and media contracts. Only `DesktopFfmpeg` spawns processes.
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        Arc,
    },
    time::Duration,
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Metadata {
    pub title: String,
    pub series: String,
    pub volume: String,
    pub author: String,
    pub narrator: String,
    pub description: String,
    pub genre: String,
    pub date: String,
    pub copyright: String,
    pub publisher: String,
    pub book_language: String,
}
impl Metadata {
    /// Series and volume are optional single-line UTF-8 tags.
    pub fn valid_series_or_volume(value: &str) -> bool {
        value.len() <= 512 && value == value.trim() && !value.chars().any(char::is_control)
    }

    fn validate_series_and_volume(&self) -> Result<()> {
        for (name, value) in [("Series", &self.series), ("Volume", &self.volume)] {
            ensure!(
                Self::valid_series_or_volume(value),
                "{name} must be at most 512 UTF-8 bytes with no control characters or surrounding whitespace"
            );
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_bitrate_bps: Option<u64>,
    /// Duration reported for this audio stream, excluding playback fallbacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_duration_ms: Option<u64>,
    /// Absolute FFmpeg stream index; None selects the first audio stream in legacy projects.
    #[serde(default)]
    pub stream_index: Option<u32>,
}
impl Track {
    /// Refresh legacy technical fields only after probing the same selected source.
    pub fn backfill_audio_info(&mut self, fresh: &Track) {
        if (self.path == fresh.path
            || dunce::canonicalize(&self.path).is_ok_and(|path| path == fresh.path))
            && self
                .stream_index
                .is_none_or(|index| fresh.stream_index == Some(index))
            && self.duration_ms.abs_diff(fresh.duration_ms) <= 100
            && self.codec == fresh.codec
            && self.sample_rate == fresh.sample_rate
            && self.channels == fresh.channels
        {
            self.audio_bitrate_bps = fresh.audio_bitrate_bps;
            self.audio_duration_ms = fresh.audio_duration_ms;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub start_ms: u64,
    pub title: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VbrQuality {
    Standard,
    High,
}

impl VbrQuality {
    fn encoder_quality(self, format: ExportFormat) -> &'static str {
        match (format, self) {
            (ExportFormat::M4b, Self::Standard) => "1",
            (ExportFormat::M4b, Self::High) => "2",
            (ExportFormat::Mp3, Self::Standard) => "4",
            (ExportFormat::Mp3, Self::High) => "2",
            (ExportFormat::Flac, _) => unreachable!("FLAC has no VBR preset"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub format: ExportFormat,
    pub language: String,
    pub theme: String,
    pub bitrate_kbps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vbr_quality: Option<VbrQuality>,
    #[serde(default = "default_remux")]
    pub lossless_remux: bool,
}
fn default_remux() -> bool {
    true
}
impl Settings {
    fn audio_rate_args(&self) -> [std::ffi::OsString; 2] {
        match self.vbr_quality {
            Some(quality) => ["-q:a".into(), quality.encoder_quality(self.format).into()],
            None => ["-b:a".into(), format!("{}k", self.bitrate_kbps).into()],
        }
    }
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            format: ExportFormat::M4b,
            language: "en".into(),
            theme: "system".into(),
            bitrate_kbps: 160,
            vbr_quality: Some(VbrQuality::Standard),
            lossless_remux: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataSource {
    pub source: String,
    pub record_url: String,
    pub retrieved_on: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_on: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub name: String,
    pub version: u32,
    pub metadata: Metadata,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata_sources: Vec<MetadataSource>,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub cover: Option<PathBuf>,
    pub settings: Settings,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub filename_template: String,
    /// The chapter added for editing when opening a chapterless M4B.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthesized_source_chapter: Option<Chapter>,
}
impl Default for Project {
    fn default() -> Self {
        Self {
            name: String::new(),
            version: 1,
            metadata: Metadata::default(),
            metadata_sources: vec![],
            tracks: vec![],
            chapters: vec![],
            cover: None,
            settings: Settings::default(),
            filename_template: String::new(),
            synthesized_source_chapter: None,
        }
    }
}
impl Project {
    pub fn named(name: &str) -> Result<Self> {
        ensure!(!name.trim().is_empty(), "Project name is required");
        let mut project = Self {
            name: name.trim().to_owned(),
            ..Self::default()
        };
        project.metadata.title = project.name.clone();
        Ok(project)
    }
    pub fn duration_ms(&self) -> u64 {
        self.tracks
            .iter()
            .fold(0u64, |sum, t| sum.saturating_add(t.duration_ms))
    }
    pub fn audio_bitrate_bps(&self) -> Option<f64> {
        let (bits, duration) =
            self.tracks
                .iter()
                .try_fold((0_f64, 0_f64), |(bits, total), track| {
                    let rate = track.audio_bitrate_bps.filter(|rate| *rate > 0)?;
                    let duration = track.audio_duration_ms.filter(|ms| *ms > 0)? as f64;
                    (track.duration_ms > 0)
                        .then_some((bits + rate as f64 * duration, total + duration))
                })?;
        (duration > 0.).then_some(bits / duration)
    }

    pub fn estimated_bytes(&self) -> u64 {
        if self.settings.format == ExportFormat::Flac {
            return self.duration_ms().saturating_mul(192);
        }
        self.duration_ms()
            .saturating_mul(u64::from(self.settings.bitrate_kbps))
            / 8
    }
    pub fn reset_chapters(&mut self) {
        self.synthesized_source_chapter = None;
        let mut start = 0u64;
        self.chapters = self
            .tracks
            .iter()
            .map(|t| {
                let c = Chapter {
                    start_ms: start,
                    title: t
                        .path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                };
                start = start.saturating_add(t.duration_ms);
                c
            })
            .collect();
    }
    pub fn import(&mut self, backend: &dyn MediaBackend, paths: Vec<PathBuf>) -> Result<()> {
        self.import_with_job(backend, paths, &Job::default())
    }
    pub fn import_with_job(
        &mut self,
        backend: &dyn MediaBackend,
        paths: Vec<PathBuf>,
        job: &Job,
    ) -> Result<()> {
        self.import_observed(backend, paths, job, &mut |_| {})
    }

    fn import_observed(
        &mut self,
        backend: &dyn MediaBackend,
        mut paths: Vec<PathBuf>,
        job: &Job,
        event: &mut dyn FnMut(ImportEvent),
    ) -> Result<()> {
        job.check()?;
        self.chapter_anchors()?;
        paths.sort_by(|a, b| {
            natural_cmp(
                &a.file_name().unwrap_or(a.as_os_str()).to_string_lossy(),
                &b.file_name().unwrap_or(b.as_os_str()).to_string_lossy(),
            )
            .then_with(|| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()))
        });
        let mut probes = Vec::with_capacity(paths.len());
        event(ImportEvent::Probing {
            done: 0,
            total: paths.len(),
        });
        for path in &paths {
            probes.push(backend.probe_with_job(path, job)?);
            event(ImportEvent::Probing {
                done: probes.len(),
                total: paths.len(),
            });
        }
        job.check()?;
        let mut next = self.clone();
        if self.tracks.is_empty() && self.chapters.is_empty() && probes.len() == 1 {
            next.chapters.clone_from(&probes[0].chapters);
        }
        for (field, tag) in [
            (
                &mut next.metadata.title,
                (|m: &Metadata| m.title.as_str()) as fn(&Metadata) -> &str,
            ),
            (&mut next.metadata.author, |m| &m.author),
            (&mut next.metadata.narrator, |m| &m.narrator),
            (&mut next.metadata.description, |m| &m.description),
            (&mut next.metadata.genre, |m| &m.genre),
            (&mut next.metadata.date, |m| &m.date),
            (&mut next.metadata.copyright, |m| &m.copyright),
            (&mut next.metadata.publisher, |m| &m.publisher),
        ] {
            if field.is_empty() && self.tracks.is_empty() {
                let mut values = probes
                    .iter()
                    .map(|p| tag(&p.metadata).trim())
                    .filter(|value| !value.is_empty() && *value != "und");
                if let Some(value) = values.next() {
                    if values.all(|other| other == value) {
                        *field = value.to_owned();
                    }
                }
            }
        }
        if self.tracks.is_empty() {
            import_series_metadata(&mut next.metadata, &probes);
        }
        // Audio tags may contain names, two-letter codes or multiple languages.
        // Do not guess a conversion or import a value that prevents saving.
        if next.metadata.book_language.is_empty() && self.tracks.is_empty() {
            let mut values = probes
                .iter()
                .map(|probe| probe.metadata.book_language.trim())
                .filter(|value| !value.is_empty() && *value != "und");
            if let Some(value) = values.next() {
                if value.len() == 3
                    && value.bytes().all(|byte| byte.is_ascii_lowercase())
                    && values.all(|other| other == value)
                {
                    next.metadata.book_language = value.to_owned();
                }
            }
        }
        if next.cover.is_none() && self.tracks.is_empty() {
            let covers: Vec<_> = probes.iter().filter(|probe| probe.has_cover).collect();
            if let Some(first) = covers.first() {
                let mut same = covers.len() == 1;
                if covers.len() > 1 {
                    event(ImportEvent::ComparingCovers {
                        done: 0,
                        total: covers.len(),
                    });
                    let fingerprint = backend.cover_fingerprint(&first.track.path, job);
                    same = fingerprint.is_some();
                    for (index, cover) in covers.iter().enumerate().skip(1) {
                        job.check()?;
                        if !same || backend.cover_fingerprint(&cover.track.path, job) != fingerprint
                        {
                            same = false;
                            break;
                        }
                        event(ImportEvent::ComparingCovers {
                            done: index + 1,
                            total: covers.len(),
                        });
                    }
                }
                if same {
                    next.cover = Some(first.track.path.clone());
                }
            }
        }
        job.check()?;
        let embedded_chapters = self.tracks.is_empty() && !next.chapters.is_empty();
        let synthesized = !embedded_chapters
            && self.tracks.is_empty()
            && matches!(probes.as_slice(), [probe] if is_m4b_source(&probe.track.path));
        next.synthesized_source_chapter = None;
        let mut start = self.duration_ms();
        for probe in probes {
            let track = probe.track;
            if !embedded_chapters {
                next.chapters.push(Chapter {
                    start_ms: start,
                    title: track
                        .path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                });
            }
            start = start
                .checked_add(track.duration_ms)
                .context("Duration overflow")?;
            next.tracks.push(track);
        }
        if synthesized {
            next.synthesized_source_chapter = next.chapters.first().cloned();
        }
        *self = next;
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        self.validate_export(false)
    }

    pub fn validate_export(&self, metadata_only: bool) -> Result<()> {
        if metadata_only {
            ensure!(
                matches!(self.tracks.as_slice(), [track] if is_m4b_source(&track.path)),
                "Metadata-only export requires a single M4B source"
            );
        }
        ensure!(
            self.version == 1,
            "Unsupported project version {}",
            self.version
        );
        self.metadata.validate_series_and_volume()?;
        ensure!(!self.tracks.is_empty(), "No audio tracks");
        ensure!(
            self.metadata.book_language.is_empty()
                || (self.metadata.book_language.len() == 3
                    && self
                        .metadata
                        .book_language
                        .bytes()
                        .all(|b| b.is_ascii_lowercase())),
            "Book language must be a lowercase ISO 639-2 code (for example fra or eng)"
        );
        ensure!(
            self.tracks
                .iter()
                .try_fold(0u64, |sum, t| sum.checked_add(t.duration_ms))
                .is_some(),
            "Project duration overflow"
        );
        ensure!(
            [48, 64, 96, 128, 160, 192, 256, 320].contains(&self.settings.bitrate_kbps),
            "Unsupported AAC bitrate"
        );
        ensure!(
            self.tracks
                .iter()
                .all(|t| t.duration_ms > 0 && t.path.is_file()),
            "Missing or empty source track"
        );
        ensure!(
            self.chapters.first().map(|c| c.start_ms) == Some(0)
                || (metadata_only && self.chapters.is_empty()),
            "First chapter must start at 0"
        );
        ensure!(
            self.chapters
                .windows(2)
                .all(|w| w[0].start_ms < w[1].start_ms),
            "Chapter starts must strictly increase"
        );
        ensure!(
            self.chapters
                .iter()
                .all(|c| c.start_ms < self.duration_ms()),
            "Chapter outside audio duration"
        );
        if let Some(p) = &self.cover {
            ensure!(p.is_file(), "Cover does not exist");
        }
        Ok(())
    }
    pub fn can_remux(&self) -> bool {
        self.settings.format == ExportFormat::M4b
            && self.settings.lossless_remux
            && self.settings.vbr_quality.is_none()
            && self.tracks.len() == 1
            && self.tracks[0].codec == "aac"
            && self.tracks[0]
                .path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("m4b") || e.eq_ignore_ascii_case("m4a"))
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        self.write_project(path, true)
    }
    /// Creates a project atomically and refuses an existing destination.
    pub fn save_new(&self, path: &Path) -> Result<()> {
        self.write_project(path, false)
    }
    fn write_project(&self, path: &Path, replace: bool) -> Result<()> {
        self.metadata.validate_series_and_volume()?;
        if let Ok(target) = dunce::canonicalize(path) {
            for source in self.tracks.iter().map(|t| &t.path).chain(self.cover.iter()) {
                ensure!(
                    dunce::canonicalize(source).ok().as_ref() != Some(&target),
                    "Cannot save project over a source or cover"
                );
            }
        }
        let parent = parent_dir(path);
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        if replace {
            temp.persist(path).map_err(|e| e.error)?;
        } else {
            temp.persist_noclobber(path).map_err(|e| e.error)?;
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_bytes(path, &fs::read(path)?)
    }
    fn load_bytes(path: &Path, bytes: &[u8]) -> Result<Self> {
        let mut p: Self = serde_json::from_slice(bytes)?;
        ensure!(p.version == 1, "Unsupported project version");
        p.metadata.validate_series_and_volume()?;
        let base = dunce::canonicalize(path)?
            .parent()
            .context("Project has no parent")?
            .to_path_buf();
        for t in &mut p.tracks {
            if t.path.is_relative() {
                t.path = base.join(&t.path);
            }
        }
        if let Some(c) = &mut p.cover {
            if c.is_relative() {
                *c = base.join(&*c);
            }
        }
        Ok(p)
    }
}
fn is_m4b_source(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m4b"))
}

fn parent_dir(p: &Path) -> &Path {
    p.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let x = a[si..i]
                .iter()
                .position(|c| *c != b'0')
                .map(|n| &a[si + n..i])
                .unwrap_or(&[]);
            let y = b[sj..j]
                .iter()
                .position(|c| *c != b'0')
                .map(|n| &b[sj + n..j])
                .unwrap_or(&[]);
            let c = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if c != Ordering::Equal {
                return c;
            }
        } else {
            let c = a[i].cmp(&b[j]);
            if c != Ordering::Equal {
                return c;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(b))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioStream {
    pub index: u32,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub language: String,
}
#[derive(Clone, Debug)]
pub struct Probe {
    pub track: Track,
    pub metadata: Metadata,
    pub chapters: Vec<Chapter>,
    pub has_cover: bool,
}
#[derive(Debug)]
struct PasswordRequired;
impl std::fmt::Display for PasswordRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Encrypted archive requires a password")
    }
}
impl std::error::Error for PasswordRequired {}

#[derive(Debug)]
pub struct ArchivePassword {
    pub path: PathBuf,
    pub rejected: bool,
}
impl std::fmt::Display for ArchivePassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.rejected {
            "Archive password rejected"
        } else {
            "Encrypted archive requires a password"
        })
    }
}
impl std::error::Error for ArchivePassword {}

#[derive(Clone, Copy, Debug)]
pub enum ImportEvent {
    Inspecting,
    Extracting { done: usize, total: usize },
    Probing { done: usize, total: usize },
    ComparingCovers { done: usize, total: usize },
}

#[derive(Clone, Copy, Debug)]
pub enum ExportPhase {
    CheckingSources,
    PreparingTrack(usize),
    Encoding,
    CheckingOutput,
    VerifyingAudio,
    Publishing,
}

fn import_series_metadata(metadata: &mut Metadata, probes: &[Probe]) {
    let mut names = probes
        .iter()
        .map(|probe| probe.metadata.series.as_str())
        .filter(|name| !name.is_empty());
    let series = names.next().unwrap_or_default();
    if !names.all(|name| name == series) {
        return;
    }
    if metadata.series.is_empty() && metadata.volume.is_empty() {
        metadata.series = series.to_owned();
    }
    if metadata.volume.is_empty() && metadata.series == series {
        // With a named series, only a tag on the same track can supply its volume.
        let mut volumes = probes.iter().filter_map(|probe| {
            let tags = &probe.metadata;
            (tags.series == series && !tags.volume.is_empty()).then_some(tags.volume.as_str())
        });
        if let Some(volume) = volumes.next() {
            if volumes.all(|other| other == volume) {
                metadata.volume = volume.to_owned();
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum ExportEvent {
    Log(String),
    Progress(f32),
    Phase(ExportPhase),
    Activity {
        media_time_us: u64,
        stdout_bytes: u64,
        stderr_bytes: u64,
        stderr_category: &'static str,
        idle_ms: u64,
        exit_code: Option<i32>,
        outcome: &'static str,
    },
}
pub type Cancel = Arc<AtomicBool>;
pub trait MediaBackend: Send + Sync {
    fn probe(&self, path: &Path) -> Result<Probe>;
    fn probe_with_job(&self, path: &Path, job: &Job) -> Result<Probe> {
        job.check()?;
        let result = self.probe(path)?;
        job.check()?;
        Ok(result)
    }
    /// A fingerprint only when the embedded artwork can be read within limits.
    fn cover_fingerprint(&self, _path: &Path, _job: &Job) -> Option<[u8; 32]> {
        None
    }
    fn encoders(&self) -> Result<Vec<String>>;
    fn export(
        &self,
        project: &Project,
        output: &Path,
        cancel: Cancel,
        event: &mut dyn FnMut(ExportEvent),
    ) -> Result<()>;
}
#[derive(Clone, Debug)]
pub struct DesktopFfmpeg {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub job: Job,
}
impl Default for DesktopFfmpeg {
    fn default() -> Self {
        let directory = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        Self::discover_in(directory.as_deref())
    }
}
impl DesktopFfmpeg {
    /// Resolve a complete pair from bin/, or the historical adjacent layout.
    /// Developer builds without a bundle may use a pair on PATH.
    pub fn discover_in(directory: Option<&Path>) -> Self {
        let suffix = std::env::consts::EXE_SUFFIX;
        let ffmpeg = format!("ffmpeg{suffix}");
        let ffprobe = format!("ffprobe{suffix}");
        let bundled = directory.and_then(|dir| {
            [dir.join("bin"), dir.to_path_buf()]
                .into_iter()
                .find(|candidate| {
                    candidate.is_absolute()
                        && candidate.join(&ffmpeg).is_file()
                        && candidate.join(&ffprobe).is_file()
                })
        });
        Self {
            ffmpeg: bundled
                .as_ref()
                .map_or_else(|| PathBuf::from(&ffmpeg), |dir| dir.join(&ffmpeg)),
            ffprobe: bundled
                .as_ref()
                .map_or_else(|| PathBuf::from(&ffprobe), |dir| dir.join(&ffprobe)),
            job: Job::default(),
        }
    }
}
fn command(path: &Path) -> Command {
    let mut c = Command::new(path);
    c.stdin(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c
}
impl DesktopFfmpeg {
    /// Opens an M4B as a single source while retaining its chapter timeline and tags.
    pub fn open(&self, path: &Path) -> Result<Project> {
        let info = self.probe(path)?;
        let mut p = Project {
            metadata: info.metadata,
            tracks: vec![info.track],
            chapters: info.chapters,
            ..Project::default()
        };
        if info.has_cover {
            p.cover = Some(p.tracks[0].path.clone());
        }
        if p.chapters.is_empty() {
            p.reset_chapters();
            if is_m4b_source(&p.tracks[0].path) {
                p.synthesized_source_chapter = p.chapters.first().cloned();
            }
        }
        Ok(p)
    }
    /// Small preview extracted off the UI thread; one scaled frame only.
    pub fn extract_cover_preview(&self, input: &Path, output: &Path) -> Result<()> {
        self.cover_preview(input, output, None)
    }

    /// Decode a downloaded still image with a fixed demuxer and decoder.
    pub fn extract_still_cover_preview(&self, input: &Path, output: &Path) -> Result<()> {
        let decoder = match input.extension().and_then(|extension| extension.to_str()) {
            Some("png") => "png",
            Some("jpg") => "mjpeg",
            _ => anyhow::bail!("Unsupported still cover format"),
        };
        self.cover_preview(input, output, Some(decoder))
    }

    fn cover_preview(&self, input: &Path, output: &Path, decoder: Option<&str>) -> Result<()> {
        self.read_cover(input, output, decoder, true)
    }

    pub fn extract_cover(&self, input: &Path, output: &Path) -> Result<()> {
        self.read_cover(input, output, None, false)
    }

    fn read_cover(
        &self,
        input: &Path,
        output: &Path,
        decoder: Option<&str>,
        preview: bool,
    ) -> Result<()> {
        ensure!(!output.exists(), "Cover destination exists");
        let decoder = decoder.or_else(|| {
            let extension = input.extension()?.to_str()?;
            if extension.eq_ignore_ascii_case("png") {
                Some("png")
            } else if extension.eq_ignore_ascii_case("jpg")
                || extension.eq_ignore_ascii_case("jpeg")
            {
                Some("mjpeg")
            } else if extension.eq_ignore_ascii_case("ppm") {
                Some("ppm")
            } else if extension.eq_ignore_ascii_case("bmp") {
                Some("bmp")
            } else {
                None
            }
        });
        let mut input = audio_memory::MediaInput::open(input)?;
        let max_alloc = if decoder.is_some() {
            ENCODER_ALLOCATION_LIMIT
        } else {
            input.admit(&self.job)?.0.probe
        };
        let mut process = command(&self.ffmpeg);
        process.args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-threads",
            "1",
            "-max_alloc",
            &max_alloc.to_string(),
            "-protocol_whitelist",
            "file,pipe",
        ]);
        if let Some(decoder) = decoder {
            process.args(["-f", "image2", "-pattern_type", "none", "-c:v", decoder]);
        }
        process
            .args(["-max_pixels", AUDIO_PROBE_MAX_PIXELS, "-i"])
            .arg(&input.read_path)
            .args(["-map", "0:v:0", "-frames:v", "1"]);
        if preview {
            process.args([
                "-vf",
                "scale=560:560:force_original_aspect_ratio=decrease",
                "-threads",
                "1",
                "-fs",
                "16777216",
            ]);
        }
        let result = jobs::capture(process.arg(output), &self.job, 65536)?;
        ensure!(
            result.status.success() && result.stderr.is_empty(),
            "Cover extraction failed"
        );
        Ok(())
    }

    fn run(
        &self,
        args: &[std::ffi::OsString],
        cancel: &Cancel,
        event: &mut dyn FnMut(ExportEvent),
        progress: std::ops::Range<f32>,
        duration_ms: u64,
        run: FfmpegRun,
    ) -> Result<()> {
        if cancel.load(AtomicOrdering::Relaxed) {
            bail!("Export cancelled");
        }
        let mut encoder = command(&self.ffmpeg);
        encoder.args(["-progress", "pipe:1"]);
        let (max_alloc, output) = match run {
            FfmpegRun::Standard(max_alloc) => {
                encoder.args(["-v", "warning"]);
                (max_alloc, jobs::EncoderOutput::Progress)
            }
            FfmpegRun::StrictDecode(max_alloc) => {
                encoder.args(["-v", "error", "-xerror", "-abort_on", "empty_output"]);
                (max_alloc, jobs::EncoderOutput::DecodeProgress)
            }
        };
        let child = encoder
            .args([
                "-hide_banner",
                "-nostdin",
                "-threads",
                "1",
                "-filter_threads",
                "1",
                "-filter_complex_threads",
                "1",
                "-nostats",
            ])
            .args(["-max_alloc", &max_alloc.to_string()])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Start ffmpeg (install it or configure its path)")?;
        jobs::watch_encoder(child, &self.job, cancel, output, |activity| {
            if let ExportEvent::Activity { media_time_us, .. } = activity {
                if media_time_us > 0 {
                    event(ExportEvent::Progress(
                        progress.start
                            + (progress.end - progress.start)
                                * (media_time_us as f32 / (duration_ms.max(1) as f32 * 1000.))
                                    .min(1.),
                    ));
                }
            }
            event(activity);
        })?;
        Ok(())
    }
}
enum FfmpegRun {
    Standard(u64),
    StrictDecode(u64),
}

const ENCODER_ALLOCATION_LIMIT: u64 = 64 * 1024 * 1024;
// Limit incidental image probing in processes with an audio index allowance.
const AUDIO_PROBE_MAX_PIXELS: &str = "8388608";
#[cfg(test)]
#[test]
fn aac_mov_packet_index_allocation_regression() {
    let ffmpeg = DesktopFfmpeg::default().ffmpeg;
    let directory = tempfile::tempdir().unwrap();
    let baseline = 1024 * 1024; // Exercise the same boundary with small synthetic audio.
    let encode = |file: &str, limit: u64| {
        command(&ffmpeg)
            .args([
                "-hide_banner",
                "-nostdin",
                "-v",
                "warning",
                "-max_alloc",
                &limit.to_string(),
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-t",
                "420",
                "-c:a",
                "aac",
                "-threads:a",
                "1",
                "-f",
                "ipod",
            ])
            .arg(directory.path().join(file))
            .output()
            .unwrap()
    };
    let limited = encode("limited.m4b", baseline);
    assert!(!limited.status.success());
    let stderr = String::from_utf8_lossy(&limited.stderr);
    assert!(
        stderr.contains("Error muxing a packet") && stderr.contains("Cannot allocate memory"),
        "{stderr}"
    );
    let plan = audio_memory::small_mux_regression_plan(420_000, baseline).unwrap();
    assert!(plan.mux > baseline);
    let widened = encode("widened.m4b", plan.mux);
    assert!(
        widened.status.success(),
        "{}",
        String::from_utf8_lossy(&widened.stderr)
    );
}

fn tag(v: &serde_json::Value, key: &str) -> String {
    v.as_object()
        .and_then(|object| {
            object
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .and_then(|(_, v)| v.as_str())
        })
        .unwrap_or_default()
        .into()
}
fn vorbis_chapters(tags: &serde_json::Value) -> Vec<Chapter> {
    let mut chapters = Vec::new();
    for index in 1..=4096 {
        let key = format!("CHAPTER{index:03}");
        let start = tag(tags, &key);
        if start.is_empty() {
            break;
        }
        let parts: Vec<_> = start.split(':').collect();
        if parts.len() != 3 {
            return Vec::new();
        }
        let parse = || -> Option<u64> {
            let hours = parts[0].parse::<u64>().ok()?;
            let minutes = parts[1].parse::<u64>().ok()?;
            let seconds = parts[2].parse::<f64>().ok()?;
            if minutes >= 60 || !seconds.is_finite() || !(0.0..60.0).contains(&seconds) {
                return None;
            }
            hours
                .checked_mul(3600000)?
                .checked_add(minutes * 60000)?
                .checked_add((seconds * 1000.).round() as u64)
        };
        let Some(start_ms) = parse() else {
            return Vec::new();
        };
        chapters.push(Chapter {
            start_ms,
            title: tag(tags, &format!("{key}NAME")),
        });
    }
    chapters
}
fn meta_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('=', "\\=")
        .replace(';', "\\;")
        .replace('#', "\\#")
        .replace('\r', "")
        .replace('\n', "\\\n")
}
impl DesktopFfmpeg {
    fn probe_document(&self, path: &Path, max_alloc: u64) -> Result<serde_json::Value> {
        let o = jobs::capture(
            command(&self.ffprobe)
                .args([
                    "-v",
                    "error",
                    "-max_alloc",
                    &max_alloc.to_string(),
                    "-max_pixels",
                    AUDIO_PROBE_MAX_PIXELS,
                    "-show_format",
                    "-show_streams",
                    "-show_chapters",
                    "-of",
                    "json",
                ])
                .arg(path),
            &self.job,
            16 * 1024 * 1024,
        )?;
        check_probe_result(o.status.success(), &o.stderr)?;
        Ok(serde_json::from_slice(&o.stdout)?)
    }
    pub fn audio_streams(&self, path: &Path) -> Result<Vec<AudioStream>> {
        let mut input = audio_memory::MediaInput::open(path)?;
        let (plan, _) = input.admit(&self.job)?;
        let v = self.probe_document(&input.read_path, plan.probe)?;
        Ok(v["streams"]
            .as_array()
            .context("No streams")?
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .map(|s| AudioStream {
                index: s["index"].as_u64().unwrap_or(0) as u32,
                codec: tag(s, "codec_name"),
                sample_rate: tag(s, "sample_rate").parse().unwrap_or(0),
                channels: s["channels"].as_u64().unwrap_or(0) as u32,
                language: tag(&s["tags"], "language"),
            })
            .collect())
    }
    pub fn probe_stream(&self, path: &Path, stream_index: Option<u32>) -> Result<Probe> {
        let mut input = audio_memory::MediaInput::open(path)?;
        let (plan, _) = input.admit(&self.job)?;
        let v = self.probe_document(&input.read_path, plan.probe)?;
        probe_audio_document(input.original, &v, stream_index)
    }
}

fn check_decoded_coverage(bytes: u64, rate: u64, duration_ms: u64) -> Result<()> {
    let samples = bytes / 2;
    let expected_samples = (duration_ms * rate).div_ceil(1000);
    // Allow codec delay, end padding and millisecond rounding. Limit the
    // tolerance on short clips so a truncated decode cannot pass on one frame.
    let tolerance = (2_048 + rate / 1000).min(expected_samples / 8 + rate / 1000);
    ensure!(
        bytes.is_multiple_of(2)
            && samples > 0
            && samples.saturating_add(tolerance) >= expected_samples,
        "decoded {samples} samples, expected at least {}",
        expected_samples.saturating_sub(tolerance)
    );
    Ok(())
}

fn check_probe_result(success: bool, stderr: &[u8]) -> Result<()> {
    // At -v error, an error diagnostic invalidates even a zero exit status.
    ensure!(
        success && stderr.is_empty(),
        "ffprobe: {}",
        String::from_utf8_lossy(stderr)
    );
    Ok(())
}

#[test]
fn audio_memory_probe_rejects_success_status_with_index_error() {
    assert!(check_probe_result(true, b"").is_ok());
    let error = check_probe_result(true, b"[mov] Cannot add index entry\n").unwrap_err();
    assert!(error.to_string().contains("Cannot add index entry"));
    assert!(check_probe_result(false, b"").is_err());
}

fn attached_picture_stream(document: &serde_json::Value) -> Option<&serde_json::Value> {
    document["streams"]
        .as_array()?
        .iter()
        .find(|stream| stream["disposition"]["attached_pic"] == 1)
}

fn probe_audio_document(
    path: PathBuf,
    v: &serde_json::Value,
    stream_index: Option<u32>,
) -> Result<Probe> {
    let streams = v["streams"].as_array().context("No streams")?;
    let audio = streams
        .iter()
        .find(|s| {
            s["codec_type"] == "audio"
                && stream_index.is_none_or(|i| s["index"].as_u64() == Some(u64::from(i)))
        })
        .context("No audio stream")?;
    let duration = audio["duration"]
        .as_str()
        .or(v["format"]["duration"].as_str())
        .context("Unknown duration")?
        .parse::<f64>()?;
    ensure!(
        duration.is_finite() && duration > 0. && duration < 1e9,
        "Invalid duration"
    );
    let tags = &v["format"]["tags"];
    let field = |name| {
        let value = tag(tags, name);
        if value.is_empty() {
            tag(&audio["tags"], name)
        } else {
            value
        }
    };
    let series = tag(tags, "series");
    let volume = tag(tags, "volume");
    let (series, volume) = (series.trim(), volume.trim());
    // An invalid series makes its volume unusable as a standalone tag.
    let (series, volume) = if Metadata::valid_series_or_volume(series) {
        let volume = if Metadata::valid_series_or_volume(volume) {
            volume
        } else {
            ""
        };
        (series, volume)
    } else {
        ("", "")
    };
    let mut chapters: Vec<Chapter> = v["chapters"]
        .as_array()
        .map(|cs| {
            cs.iter()
                .map(|c| Chapter {
                    start_ms: (c["start_time"]
                        .as_str()
                        .unwrap_or("0")
                        .parse::<f64>()
                        .unwrap_or(0.)
                        * 1000.)
                        .round() as u64,
                    title: tag(&c["tags"], "title"),
                })
                .collect()
        })
        .unwrap_or_default();
    if chapters.is_empty() {
        chapters = vorbis_chapters(tags);
    }
    Ok(Probe {
        track: Track {
            path,
            duration_ms: (duration * 1000.).round() as u64,
            codec: tag(audio, "codec_name"),
            sample_rate: tag(audio, "sample_rate").parse().unwrap_or(0),
            channels: audio["channels"].as_u64().unwrap_or(0) as u32,
            audio_bitrate_bps: tag(audio, "bit_rate")
                .parse::<u64>()
                .ok()
                .filter(|rate| *rate > 0),
            audio_duration_ms: audio["duration"]
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0. && *value < 1e9)
                .map(|value| (value * 1000.).round() as u64),
            stream_index: audio["index"].as_u64().map(|v| v as u32),
        },
        metadata: Metadata {
            title: {
                let album = field("album");
                if chapters.is_empty() && !album.is_empty() {
                    album
                } else {
                    field("title")
                }
            },
            author: {
                let artist = field("artist");
                let album_artist = field("album_artist");
                if chapters.is_empty() && !album_artist.is_empty() {
                    album_artist
                } else {
                    artist
                }
            },
            narrator: field("composer"),
            description: {
                let description = field("description");
                if description.is_empty() && field(metadata_export::DESCRIPTION_CLEARED).is_empty()
                {
                    field("comment")
                } else {
                    description
                }
            },
            series: series.to_owned(),
            volume: volume.to_owned(),
            genre: field("genre"),
            date: field("date"),
            copyright: field("copyright"),
            publisher: field("publisher"),
            book_language: {
                let language = tag(&audio["tags"], "language");
                if language.is_empty() || language == "und" {
                    let fallback = field("language");
                    if fallback == "und" {
                        String::new()
                    } else {
                        fallback
                    }
                } else {
                    language
                }
            },
        },
        chapters,
        has_cover: streams
            .iter()
            .any(|s| s["disposition"]["attached_pic"] == 1),
    })
}
impl MediaBackend for DesktopFfmpeg {
    fn probe_with_job(&self, path: &Path, job: &Job) -> Result<Probe> {
        let mut backend = self.clone();
        backend.job = job.clone();
        backend.probe(path)
    }
    fn probe(&self, path: &Path) -> Result<Probe> {
        self.probe_stream(path, None)
    }
    fn cover_fingerprint(&self, path: &Path, job: &Job) -> Option<[u8; 32]> {
        let mut backend = self.clone();
        backend.job = job.clone();
        let mut input = audio_memory::MediaInput::open(path).ok()?;
        let (plan, _) = input.admit(job).ok()?;
        backend.cover_fingerprint_at(&input.read_path, plan.probe)
    }

    fn encoders(&self) -> Result<Vec<String>> {
        let o = jobs::capture(
            command(&self.ffmpeg).args(["-hide_banner", "-encoders"]),
            &self.job,
            4 * 1024 * 1024,
        )?;
        ensure!(o.status.success(), "Cannot query encoders");
        Ok(String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| {
                let mut s = l.split_whitespace();
                let flags = s.next()?;
                let name = s.next()?;
                if flags.starts_with('A') && name != "=" {
                    Some(name.into())
                } else {
                    None
                }
            })
            .collect())
    }
    fn export(
        &self,
        project: &Project,
        output: &Path,
        cancel: Cancel,
        event: &mut dyn FnMut(ExportEvent),
    ) -> Result<()> {
        let mut backend = self.clone();
        backend.job.cancel = cancel.clone();
        if backend.job.deadline.is_none() {
            backend.job.deadline = Some(std::time::Instant::now() + Duration::from_secs(86400));
        }
        backend.export_impl(project, output, cancel, event, false)
    }
}
impl DesktopFfmpeg {
    fn cover_fingerprint_at(&self, path: &Path, max_alloc: u64) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let document = self.probe_document(path, max_alloc).ok()?;
        let index = attached_picture_stream(&document)?["index"].as_u64()?;
        let bytes = self
            .attached_picture(path, index, max_alloc, 16 * 1024 * 1024)
            .ok()?;
        Some(Sha256::digest(bytes).into())
    }

    fn attached_picture(
        &self,
        path: &Path,
        index: u64,
        max_alloc: u64,
        limit: usize,
    ) -> Result<Vec<u8>> {
        // Copy only the compressed picture. Any subsequent decode runs separately.
        let output = jobs::capture(
            command(&self.ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-max_alloc",
                    &max_alloc.to_string(),
                    "-max_pixels",
                    AUDIO_PROBE_MAX_PIXELS,
                    "-i",
                ])
                .arg(path)
                .args([
                    "-map",
                    &format!("0:{index}"),
                    "-c",
                    "copy",
                    "-frames:v",
                    "1",
                    "-f",
                    "image2",
                    "-update",
                    "1",
                    "pipe:1",
                ]),
            &self.job,
            limit,
        )?;
        ensure!(
            output.status.success() && output.stderr.is_empty() && !output.stdout.is_empty(),
            "Could not read embedded cover: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(output.stdout)
    }

    fn verify_decoded_audio(
        &self,
        path: &Path,
        stream: &serde_json::Value,
        expected_ms: u64,
        max_alloc: u64,
        cancel: &Cancel,
        event: &mut dyn FnMut(ExportEvent),
    ) -> Result<()> {
        let index = stream["index"]
            .as_u64()
            .context("Missing output audio stream index")?;
        let rate: u64 = stream["sample_rate"]
            .as_str()
            .context("Missing output audio sample rate")?
            .parse()?;
        ensure!(
            (1..=768_000).contains(&rate),
            "Invalid output audio sample rate"
        );
        // Stream mono PCM through a bounded reader so missing samples cannot hide
        // behind timestamp gaps or a longer audio stream in the same container.
        let child = command(&self.ffmpeg)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-xerror",
                "-abort_on",
                "empty_output",
                "-max_alloc",
                &max_alloc.to_string(),
                "-max_pixels",
                AUDIO_PROBE_MAX_PIXELS,
                "-threads",
                "1",
                "-i",
            ])
            .arg(path)
            .args([
                "-map",
                &format!("0:{index}"),
                "-ac",
                "1",
                "-ar",
                &rate.to_string(),
                "-c:a",
                "pcm_s16le",
                "-f",
                "s16le",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Start full output audio decode")?;
        let bytes = jobs::watch_encoder(
            child,
            &self.job,
            cancel,
            jobs::EncoderOutput::Pcm(rate * 2),
            |activity| {
                if let ExportEvent::Activity { media_time_us, .. } = activity {
                    event(ExportEvent::Progress(
                        0.95 + 0.04 * (media_time_us as f32 / (expected_ms as f32 * 1000.)).min(1.),
                    ));
                }
                event(activity);
            },
        )
        .with_context(|| format!("Fully verify output audio stream {index}"))?;
        check_decoded_coverage(bytes, rate, expected_ms)
            .with_context(|| format!("Output audio stream {index} coverage"))
    }

    pub fn export_metadata_only(
        &self,
        project: &Project,
        output: &Path,
        event: &mut dyn FnMut(ExportEvent),
    ) -> Result<()> {
        let mut project = project.clone();
        project.settings.format = ExportFormat::M4b;
        project.settings.vbr_quality = None;
        project.settings.lossless_remux = true;
        self.export_impl(&project, output, self.job.cancel.clone(), event, true)
    }

    fn export_impl(
        &self,
        p: &Project,
        output: &Path,
        cancel: Cancel,
        event: &mut dyn FnMut(ExportEvent),
        verify_copy: bool,
    ) -> Result<()> {
        self.job.check()?;
        p.validate_export(verify_copy)?;
        ensure!(
            !output.exists(),
            "Output already exists; refusing overwrite"
        );
        ensure!(
            output
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(p.settings.format.extension())),
            "Output extension must match selected format"
        );
        event(ExportEvent::Phase(ExportPhase::CheckingSources));
        let remux = verify_copy || p.can_remux();
        let transcode_m4b = !remux && p.settings.format == ExportFormat::M4b;
        if transcode_m4b {
            audio_memory::OutputPlan::transcode(p.duration_ms(), p.tracks.len())?;
        }
        let mut total = 0u64;
        let mut sources = Vec::with_capacity(p.tracks.len());
        let mut copy = None;
        let mut plan = None;
        let mut source_cover = None;
        for t in &p.tracks {
            let mut input = audio_memory::MediaInput::open(&t.path)?;
            let (source, index, document, fresh, samples) = loop {
                let (source, index) = input.admit(&self.job)?;
                let document = self.probe_document(&input.read_path, source.probe)?;
                let fresh =
                    probe_audio_document(input.original.clone(), &document, t.stream_index)?.track;
                let samples = if remux {
                    let streams = document["streams"]
                        .as_array()
                        .context("No source streams")?;
                    let selected = if verify_copy {
                        None
                    } else {
                        Some(
                            fresh
                                .stream_index
                                .context("Missing selected audio stream index")?,
                        )
                    };
                    let samples = audio_memory::mapped_samples(streams.iter(), selected, &index)?;
                    if input.retain_for_copy(&self.job, &index, samples)? {
                        // The canonical path may have been replaced during the probe.
                        // Rebuild the document and mapping from the retained bytes.
                        continue;
                    }
                    Some(samples)
                } else {
                    None
                };
                break (source, index, document, fresh, samples);
            };
            ensure!(
                fresh.duration_ms.abs_diff(t.duration_ms) <= 100,
                "Source duration changed; reimport {}",
                t.path.display()
            );
            ensure!(
                !remux || verify_copy || fresh.codec == "aac",
                "Source codec changed; reimport source"
            );
            total = total
                .checked_add(fresh.duration_ms)
                .context("Duration overflow")?;
            if p.cover.as_ref() == Some(&t.path) {
                source_cover = attached_picture_stream(&document).and_then(|stream| {
                    let decoder = match stream["codec_name"].as_str()? {
                        "mjpeg" => "mjpeg",
                        "png" => "png",
                        _ => return None,
                    };
                    Some((
                        sources.len(),
                        stream["index"].as_u64()?,
                        source.probe,
                        decoder,
                    ))
                });
            }
            if let Some(samples) = samples {
                plan = Some(audio_memory::OutputPlan::copy(
                    samples,
                    source,
                    input.stable && index.classic,
                )?);
                if verify_copy {
                    copy = Some(metadata_export::CopyPlan::inspect(p, &document)?);
                }
            }
            sources.push((input, source));
        }
        if transcode_m4b {
            plan = Some(audio_memory::OutputPlan::transcode(total, p.tracks.len())?);
        }
        if !remux {
            ensure!(
                self.encoders()?
                    .iter()
                    .any(|e| e == p.settings.format.encoder()),
                "This FFmpeg lacks the selected encoder"
            );
        }
        let parent = dunce::canonicalize(parent_dir(output))?;
        let output = parent.join(output.file_name().context("Invalid output")?);
        if verify_copy {
            jobs::preflight_bytes(&parent, jobs::required_copy_bytes(p))?;
        } else {
            preflight(p, &parent)?;
        }
        // Same filesystem as destination: hard-link publishes atomically with no replace.
        let stage = tempfile::Builder::new()
            .prefix(".m4b-editor-")
            .tempdir_in(&parent)?;
        let mut export_chapters = p.chapters.clone();
        let mut source_chapters_unchanged = false;
        let mut source_chapter_starts_unchanged = false;
        if let Some(copy) = &copy {
            if copy.source_chapters.is_empty()
                && p.synthesized_source_chapter.as_slice() == export_chapters.as_slice()
            {
                export_chapters.clear();
            }
            source_chapters_unchanged = !copy.source_chapters.is_empty()
                && copy
                    .source_chapters
                    .iter()
                    .map(|(chapter, _)| chapter)
                    .eq(&export_chapters);
            source_chapter_starts_unchanged = copy
                .source_chapters
                .iter()
                .map(|(chapter, _)| chapter.start_ms)
                .eq(export_chapters.iter().map(|chapter| chapter.start_ms));
        }
        if !remux {
            let mut list = String::new();
            let mut decoded_durations = Vec::new();
            let mut elapsed = 0u64;
            for (i, t) in p.tracks.iter().enumerate() {
                event(ExportEvent::Phase(ExportPhase::PreparingTrack(i + 1)));
                event(ExportEvent::Log(format!(
                    "Preparing track {}: {}",
                    i + 1,
                    t.path.display()
                )));
                let wav = stage.path().join(format!("track{i}.wav"));
                let args = vec![
                    "-n".into(),
                    "-max_pixels".into(),
                    AUDIO_PROBE_MAX_PIXELS.into(),
                    "-i".into(),
                    sources[i].0.read_path.as_os_str().into(),
                    "-map".into(),
                    t.stream_index
                        .map(|i| format!("0:{i}"))
                        .unwrap_or_else(|| "0:a:0".into())
                        .into(),
                    "-vn".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-ac".into(),
                    "2".into(),
                    "-c:a".into(),
                    "pcm_s16le".into(),
                    "-rf64".into(),
                    "auto".into(),
                    wav.as_os_str().into(),
                ];
                self.run(
                    &args,
                    &cancel,
                    event,
                    (0.45 * elapsed as f32 / total as f32)
                        ..(0.45 * (elapsed + t.duration_ms) as f32 / total as f32),
                    t.duration_ms,
                    FfmpegRun::StrictDecode(sources[i].1.verify),
                )?;
                decoded_durations.push(self.probe(&wav)?.track.duration_ms);
                list.push_str(&format!("file 'track{i}.wav'\n"));
                elapsed += t.duration_ms;
            }
            // Compressed stream durations can include encoder delay/padding. Use the
            // decoded samples for the output timeline, retaining chapter offsets
            // within their source track rather than accumulating padding as gaps.
            export_chapters.clear();
            for c in &p.chapters {
                let (mut source_start, mut decoded_start) = (0u64, 0u64);
                for (track, decoded) in p.tracks.iter().zip(&decoded_durations) {
                    if c.start_ms < source_start + track.duration_ms {
                        let offset = c.start_ms - source_start;
                        ensure!(
                            offset < *decoded,
                            "Chapter '{}' lies in discarded source padding; adjust its start",
                            c.title
                        );
                        export_chapters.push(Chapter {
                            start_ms: decoded_start + offset,
                            title: c.title.clone(),
                        });
                        break;
                    }
                    source_start += track.duration_ms;
                    decoded_start += decoded;
                }
            }
            total = decoded_durations
                .iter()
                .try_fold(0u64, |sum, &ms| sum.checked_add(ms))
                .context("Decoded duration overflow")?;
            if transcode_m4b {
                plan = Some(audio_memory::OutputPlan::transcode(total, 0)?);
            }
            if total != p.duration_ms() {
                event(ExportEvent::Log(format!(
                    "Chapter timeline aligned to decoded audio: {total} ms (source headers: {} ms)",
                    p.duration_ms()
                )));
            }
            fs::write(stage.path().join("concat.txt"), list)?;
        }
        let mut meta = String::from(";FFMETADATA1\n");
        if let Some(copy) = &copy {
            for (key, value) in &copy.global_tags {
                if key.starts_with('[') || key.contains(['\r', '\n']) || value.contains('\r') {
                    continue;
                }
                meta.push_str(&format!("{}={}\n", meta_escape(key), meta_escape(value)));
            }
        }
        for (key, val) in [
            ("title", &p.metadata.title),
            ("artist", &p.metadata.author),
            ("album_artist", &p.metadata.author),
            ("composer", &p.metadata.narrator),
            ("description", &p.metadata.description),
            ("genre", &p.metadata.genre),
            ("date", &p.metadata.date),
            ("copyright", &p.metadata.copyright),
            ("publisher", &p.metadata.publisher),
            ("language", &p.metadata.book_language),
            ("album", &p.metadata.title),
        ] {
            meta.push_str(&format!("{key}={}\n", meta_escape(val)));
        }
        if p.settings.format != ExportFormat::M4b {
            for (key, value) in [
                ("series", &p.metadata.series),
                ("volume", &p.metadata.volume),
            ] {
                if !value.is_empty() {
                    meta.push_str(&format!("{key}={}\n", meta_escape(value)));
                }
            }
        }
        if p.settings.format == ExportFormat::Flac {
            for (i, c) in export_chapters.iter().enumerate() {
                let ms = c.start_ms;
                meta.push_str(&format!(
                    "CHAPTER{:03}={:02}:{:02}:{:02}.{:03}\nCHAPTER{:03}NAME={}\n",
                    i + 1,
                    ms / 3600000,
                    ms / 60000 % 60,
                    ms / 1000 % 60,
                    ms % 1000,
                    i + 1,
                    meta_escape(&c.title)
                ));
            }
        }
        let chapter_ends: Vec<_> = export_chapters
            .iter()
            .enumerate()
            .map(|(i, _)| {
                if let Some(copy) = copy.as_ref().filter(|_| source_chapter_starts_unchanged) {
                    copy.source_chapters[i].1
                } else {
                    export_chapters.get(i + 1).map_or(total, |c| c.start_ms)
                }
            })
            .collect();
        for (c, end) in export_chapters.iter().zip(&chapter_ends) {
            meta.push_str(&format!(
                "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={end}\ntitle={}\n",
                c.start_ms,
                meta_escape(&c.title)
            ));
        }
        let metadata = stage.path().join("metadata.txt");
        fs::write(&metadata, meta)?;
        let temp = stage
            .path()
            .join(format!("output.{}", p.settings.format.extension()));
        let mut args: Vec<std::ffi::OsString> = if remux {
            vec![
                "-n".into(),
                "-max_pixels".into(),
                AUDIO_PROBE_MAX_PIXELS.into(),
                "-i".into(),
                sources[0].0.read_path.as_os_str().into(),
            ]
        } else {
            vec![
                "-n".into(),
                "-f".into(),
                "concat".into(),
                "-safe".into(),
                "1".into(),
                "-i".into(),
                stage.path().join("concat.txt").into_os_string(),
            ]
        };
        args.extend([
            "-f".into(),
            "ffmetadata".into(),
            "-i".into(),
            metadata.into_os_string(),
        ]);
        let embedded_cover = copy
            .as_ref()
            .and_then(metadata_export::CopyPlan::embedded_cover);
        let mut replacement_cover = None;
        if let Some(cover) = p.cover.as_ref().filter(|_| embedded_cover.is_none()) {
            // Decode the cover in its own process with the original allocation limit.
            let staged_cover = stage.path().join("cover.jpg");
            let extracted_cover = stage.path().join("embedded-cover");
            let mut image = command(&self.ffmpeg);
            image
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-n",
                    "-threads",
                    "1",
                    "-max_alloc",
                ])
                .arg(ENCODER_ALLOCATION_LIMIT.to_string());
            let external;
            let cover_input = if let Some((source, index, max_alloc, decoder)) = source_cover {
                image.args(["-f", "image2", "-pattern_type", "none", "-c:v", decoder]);
                fs::write(
                    &extracted_cover,
                    self.attached_picture(
                        &sources[source].0.read_path,
                        index,
                        max_alloc,
                        16 * 1024 * 1024,
                    )?,
                )?;
                extracted_cover.as_path()
            } else {
                use std::io::Read;
                // Keep the extension for bundled FFmpeg's image2 demuxer.
                external = stage
                    .path()
                    .join("source-cover")
                    .with_extension(cover.extension().unwrap_or_default());
                let mut source =
                    audio_memory::open_regular(cover)?.take(ENCODER_ALLOCATION_LIMIT + 1);
                let mut snapshot = fs::File::create(&external)?;
                let bytes = std::io::copy(&mut source, &mut snapshot)?;
                ensure!(
                    bytes <= ENCODER_ALLOCATION_LIMIT,
                    "Export cover exceeds 64 MiB"
                );
                external.as_path()
            };
            let image = jobs::capture(
                image
                    .args(["-max_pixels", AUDIO_PROBE_MAX_PIXELS, "-i"])
                    .arg(cover_input)
                    .args([
                        "-map",
                        "0:v:0",
                        "-frames:v",
                        "1",
                        "-c:v",
                        "mjpeg",
                        "-threads:v",
                        "1",
                        "-f",
                        "image2",
                        "-update",
                        "1",
                    ])
                    .arg(&staged_cover),
                &self.job,
                65536,
            )?;
            ensure!(
                image.status.success()
                    && image.stderr.is_empty()
                    && staged_cover
                        .metadata()
                        .is_ok_and(|metadata| (1..=16 * 1024 * 1024).contains(&metadata.len())),
                "Export cover conversion failed or exceeds 16 MiB"
            );
            assets::retain_cover_credit(cover, cover_input, &staged_cover)?;
            let cover_document = self.probe_document(&staged_cover, ENCODER_ALLOCATION_LIMIT)?;
            let image = &cover_document["streams"][0];
            let pixels = image["width"]
                .as_u64()
                .zip(image["height"].as_u64())
                .and_then(|(width, height)| width.checked_mul(height));
            ensure!(
                image["codec_name"] == "mjpeg"
                    && pixels.is_some_and(|count| (1..=8_388_608).contains(&count)),
                "Staged JPEG exceeds the export pixel limit or is invalid"
            );
            args.extend([
                "-max_pixels".into(),
                AUDIO_PROBE_MAX_PIXELS.into(),
                "-i".into(),
                staged_cover.as_os_str().into(),
            ]);
            replacement_cover = Some(staged_cover);
        }
        if verify_copy {
            args.extend([
                "-copyts".into(),
                "-avoid_negative_ts".into(),
                "disabled".into(),
                "-fflags".into(),
                "+bitexact".into(),
            ]);
        }
        if let Some(copy) = &copy {
            copy.map_audio(&mut args)?;
        } else {
            args.extend([
                "-map".into(),
                if remux {
                    p.tracks[0]
                        .stream_index
                        .map(|i| format!("0:{i}"))
                        .unwrap_or_else(|| "0:a:0".into())
                } else {
                    "0:a:0".into()
                }
                .into(),
            ]);
        }
        args.extend([
            "-map_metadata".into(),
            "1".into(),
            "-map_chapters".into(),
            if source_chapters_unchanged {
                "0"
            } else if export_chapters.is_empty() {
                "-1"
            } else {
                "1"
            }
            .into(),
        ]);
        args.extend([
            "-c:a".into(),
            if remux {
                "copy"
            } else {
                p.settings.format.encoder()
            }
            .into(),
        ]);
        if !remux && p.settings.format != ExportFormat::Flac {
            args.extend(p.settings.audio_rate_args());
        }
        if p.cover.is_some() {
            args.extend([
                "-map".into(),
                embedded_cover
                    .map_or_else(|| "2:v:0".to_owned(), |index| format!("0:{index}"))
                    .into(),
                "-c:v".into(),
                "copy".into(),
                "-disposition:v:0".into(),
                "attached_pic".into(),
            ]);
        }
        args.extend([
            "-threads:a".into(),
            "1".into(),
            "-threads:v".into(),
            "1".into(),
        ]);
        if verify_copy || !p.metadata.book_language.is_empty() {
            args.extend([
                "-metadata:s:a:0".into(),
                format!(
                    "language={}",
                    if p.metadata.book_language.is_empty() {
                        "und"
                    } else {
                        &p.metadata.book_language
                    }
                )
                .into(),
            ]);
        }
        if p.settings.format == ExportFormat::M4b {
            args.extend(["-f".into(), "ipod".into()]);
        } else {
            args.extend(["-f".into(), p.settings.format.extension().into()]);
        }
        args.push(temp.as_os_str().into());
        event(ExportEvent::Log(
            if verify_copy {
                "Copying original audio and updating M4B metadata"
            } else if remux {
                "Lossless AAC remux and chapters"
            } else {
                match p.settings.format {
                    ExportFormat::M4b => "Encoding AAC and chapters",
                    ExportFormat::Mp3 => "Encoding MP3 and chapters",
                    ExportFormat::Flac => "Encoding FLAC and chapters",
                }
            }
            .into(),
        ));
        event(ExportEvent::Phase(ExportPhase::Encoding));
        let base = if remux { 0. } else { 0.45 };
        let mux_limit = plan.as_ref().map_or(ENCODER_ALLOCATION_LIMIT, |p| p.mux);
        let probe_limit = plan
            .as_ref()
            .map_or(audio_memory::INPUT_FLOOR, |p| p.read.probe);
        let verify_limit = plan
            .as_ref()
            .map_or(ENCODER_ALLOCATION_LIMIT, |p| p.read.verify);
        self.run(
            &args,
            &cancel,
            event,
            base..0.95,
            total,
            FfmpegRun::Standard(mux_limit),
        )
        .map_err(|error| anyhow::anyhow!("Mux output: {error:#}"))?;
        event(ExportEvent::Phase(ExportPhase::CheckingOutput));
        if p.settings.format == ExportFormat::M4b {
            let muxed = copy
                .as_ref()
                .map(|_| self.probe_document(&temp, probe_limit))
                .transpose()?;
            let mut tags = vec![
                ("publisher", p.metadata.publisher.as_str()),
                ("series", p.metadata.series.as_str()),
                ("volume", p.metadata.volume.as_str()),
            ];
            if let (Some(copy), Some(muxed)) = (&copy, &muxed) {
                tags.extend(copy.missing_tags(muxed));
                if p.metadata.description.is_empty() && copy.has_comment() {
                    tags.push((metadata_export::DESCRIPTION_CLEARED, "1"));
                }
            }
            mp4::write_freeform(&temp, &tags)?;
        }
        let checked_document = self.probe_document(&temp, probe_limit)?;
        let check = probe_audio_document(temp.clone(), &checked_document, None)?;
        ensure!(
            verify_copy || check.track.codec == p.settings.format.codec(),
            "Output codec validation failed"
        );
        ensure!(
            check.track.duration_ms.abs_diff(total) < 500,
            "Output duration validation failed"
        );
        for (name, actual, expected) in [
            ("title", &check.metadata.title, &p.metadata.title),
            ("author", &check.metadata.author, &p.metadata.author),
            ("series", &check.metadata.series, &p.metadata.series),
            ("volume", &check.metadata.volume, &p.metadata.volume),
            ("narrator", &check.metadata.narrator, &p.metadata.narrator),
            (
                "description",
                &check.metadata.description,
                &p.metadata.description,
            ),
            ("genre", &check.metadata.genre, &p.metadata.genre),
            ("date", &check.metadata.date, &p.metadata.date),
            (
                "copyright",
                &check.metadata.copyright,
                &p.metadata.copyright,
            ),
            (
                "publisher",
                &check.metadata.publisher,
                &p.metadata.publisher,
            ),
        ] {
            ensure!(
                actual == expected,
                "Output {} metadata validation failed: {name}",
                p.settings.format.extension()
            );
        }
        ensure!(
            (!verify_copy && p.metadata.book_language.is_empty())
                || check.metadata.book_language == p.metadata.book_language
                || (p.metadata.book_language == "und" && check.metadata.book_language.is_empty()),
            "Output book language validation failed"
        );
        ensure!(
            (check.chapters.len() == export_chapters.len()
                && check.chapters.iter().zip(&export_chapters).all(|(a, b)| a
                    .start_ms
                    .abs_diff(b.start_ms)
                    <= 2
                    && a.title == b.title)),
            "Output chapter validation failed"
        );
        ensure!(
            if verify_copy {
                p.cover.is_some() == check.has_cover
            } else {
                p.cover.is_none() || check.has_cover
            },
            "Output cover validation failed"
        );
        event(ExportEvent::Phase(ExportPhase::VerifyingAudio));
        if let Some(copy) = &copy {
            let document = &checked_document;
            let actual_chapters = metadata_export::chapters(document)?;
            ensure!(
                actual_chapters.len() == chapter_ends.len()
                    && actual_chapters
                        .iter()
                        .zip(&chapter_ends)
                        .all(|((_, actual), expected)| actual.abs_diff(*expected) <= 2),
                "Metadata-only export cannot preserve chapter end times"
            );
            if let Some(path) = replacement_cover {
                use sha2::{Digest, Sha256};
                let staged: [u8; 32] = Sha256::digest(fs::read(path)?).into();
                ensure!(
                    self.cover_fingerprint_at(&temp, probe_limit) == Some(staged),
                    "Metadata-only export cannot preserve the replacement cover"
                );
            }
            copy.verify(
                self,
                (&sources[0].0.read_path, sources[0].1.verify),
                (&temp, verify_limit),
                document,
            )?;
        }
        let mut audio = checked_document["streams"]
            .as_array()
            .context("No output streams")?
            .iter()
            .filter(|stream| stream["codec_type"] == "audio");
        let primary = audio.next().context("No output audio to verify")?;
        let expected_ms = if !remux && p.settings.format == ExportFormat::Mp3 {
            // Some probes report the full MP3 frame span, including encoder
            // delay and end padding that the decoder discards. Compare with
            // the prepared PCM timeline used as input to this encode.
            total
        } else {
            audio_memory::stream_duration_ms(primary)
                .unwrap_or(total)
                .max(total)
        };
        self.verify_decoded_audio(&temp, primary, expected_ms, verify_limit, &cancel, event)?;
        if verify_copy {
            for stream in audio {
                let expected_ms = audio_memory::stream_duration_ms(stream)
                    .context("Missing output audio stream duration")?;
                self.verify_decoded_audio(
                    &temp,
                    stream,
                    expected_ms,
                    verify_limit,
                    &cancel,
                    event,
                )?;
            }
        }
        event(ExportEvent::Phase(ExportPhase::Publishing));
        ensure!(!cancel.load(AtomicOrdering::Relaxed), "Export cancelled");
        // FlushFileBuffers on Windows requires a write-capable handle.
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&temp)?
            .sync_all()?;
        self.job.check()?;
        fs::hard_link(&temp,
                    &output).context("Atomic no-overwrite publication failed (destination filesystem must support hard links)")?;
        event(ExportEvent::Progress(1.));
        event(ExportEvent::Log(format!("Saved {}", output.display())));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn natural_order() {
        let mut a = vec!["track10", "track2", "track1"];
        a.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(a, vec!["track1", "track2", "track10"]);
        assert_eq!(natural_cmp("a01", "a1x"), Ordering::Less);
        assert_eq!(
            natural_cmp("a999999999999999999999", "a10"),
            Ordering::Greater
        );
    }
    #[test]
    fn persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project.json");
        let mut p = Project::default();
        p.metadata.title = "Écoute\n=;#".into();
        p.save(&path).unwrap();
        assert_eq!(
            Project::load(&path).unwrap().metadata.title,
            p.metadata.title
        );
        p.metadata.title = "Updated".into();
        assert!(p.save_new(&path).is_err());
        assert_ne!(Project::load(&path).unwrap().metadata.title, "Updated");
        p.save(&path).unwrap();
        assert_eq!(Project::load(&path).unwrap().metadata.title, "Updated");
    }
    #[test]
    fn selected_stream_without_duration_has_no_weight_despite_container_fallback() {
        let mut document = serde_json::json!({
            "streams": [
                {"index": 0, "codec_type": "audio", "bit_rate": "96000"},
                {"index": 1, "codec_type": "audio", "bit_rate": "192000", "duration": "30"}
            ],
            "format": {"duration": "30"}
        });
        let path = PathBuf::from("mixed.mka");
        let probe = |document: &serde_json::Value, stream| {
            probe_audio_document(path.clone(), document, Some(stream))
                .unwrap()
                .track
        };
        let mut project = Project {
            tracks: vec![probe(&document, 0), probe(&document, 1)],
            ..Project::default()
        };
        assert_eq!(project.duration_ms(), 60_000);
        assert_eq!(project.tracks[0].audio_bitrate_bps, Some(96_000));
        assert_eq!(project.audio_bitrate_bps(), None);
        let earlier_project_json = serde_json::to_value(&project).unwrap();
        let mut earlier: Project = serde_json::from_value(earlier_project_json).unwrap();
        assert_eq!(earlier.audio_bitrate_bps(), None);
        earlier.tracks[0].backfill_audio_info(&probe(&document, 0));
        assert_eq!(earlier.audio_bitrate_bps(), None);
        earlier.tracks[0].backfill_audio_info(&probe(&document, 1));
        assert_eq!(earlier.tracks[0].audio_bitrate_bps, Some(96_000));

        document["streams"][0]["duration"] = "10".into();
        let reported = probe(&document, 0);
        earlier.tracks[0].backfill_audio_info(&reported);
        assert_eq!(earlier.audio_bitrate_bps(), None); // The saved duration disagrees.
        earlier.tracks[0].duration_ms = 10_000;
        earlier.tracks[0].backfill_audio_info(&reported);
        assert_eq!(earlier.audio_bitrate_bps(), Some(168_000.));
        project.tracks[0] = reported;
        assert_eq!(project.audio_bitrate_bps(), Some(168_000.));
    }

    #[test]
    fn invalid_chapters() {
        let mut p = Project::default();
        assert!(p.validate().is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.wav");
        fs::write(&path, b"source bytes").unwrap();
        p.tracks.push(Track {
            path: path.clone(),
            duration_ms: 2000,
            codec: "pcm_s16le".into(),
            sample_rate: 48000,
            channels: 2,
            audio_bitrate_bps: None,
            audio_duration_ms: None,
            stream_index: None,
        });
        p.reset_chapters();
        assert!(p.validate().is_ok());
        assert!(p.save(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"source bytes");
        p.chapters[0].start_ms = 1;
        assert!(p.validate().is_err());
        p.chapters[0].start_ms = 0;
        p.chapters.push(Chapter {
            start_ms: 2000,
            title: "outside".into(),
        });
        assert!(p.validate().is_err());
        p.chapters[1].start_ms = 0;
        assert!(p.validate().is_err());
        p.chapters[1].start_ms = 1000;
        assert!(p.validate().is_ok());
    }
}

#[cfg(test)]
mod alpha_regressions {
    use super::*;
    #[test]
    fn vbr_settings_are_optional_and_choose_encoder_specific_arguments() {
        let defaults = Settings::default();
        assert_eq!(defaults.audio_rate_args(), ["-q:a", "1"]);
        let legacy = serde_json::to_value(Settings {
            vbr_quality: None,
            ..defaults
        })
        .unwrap();
        assert!(legacy.get("vbr_quality").is_none());
        let mut settings: Settings = serde_json::from_value(legacy).unwrap();
        assert_eq!(settings.audio_rate_args(), ["-b:a", "160k"]);
        settings.vbr_quality = Some(VbrQuality::Standard);
        assert_eq!(settings.audio_rate_args(), ["-q:a", "1"]);
        settings.format = ExportFormat::Mp3;
        assert_eq!(settings.audio_rate_args(), ["-q:a", "4"]);
        settings.vbr_quality = Some(VbrQuality::High);
        assert_eq!(settings.audio_rate_args(), ["-q:a", "2"]);
        let encoded = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            serde_json::from_str::<Settings>(&encoded)
                .unwrap()
                .vbr_quality,
            Some(VbrQuality::High)
        );
    }

    #[test]
    fn new_default_and_legacy_bitrate_assets_roundtrip() {
        assert_eq!(Project::default().settings.bitrate_kbps, 160);
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::named("Legacy").unwrap();
        project.settings.bitrate_kbps = 96;
        project.settings.vbr_quality = None;
        project.cover = Some(PathBuf::from("book.assets/cover.png"));
        let legacy = dir.path().join("book.json");
        project.save(&legacy).unwrap();
        let loaded = Project::load(&legacy).unwrap();
        assert_eq!(loaded.settings.bitrate_kbps, 96);
        assert_eq!(loaded.settings.vbr_quality, None);
        assert_eq!(loaded.cover, Some(dir.path().join("book.assets/cover.png")));
        let modern = dir.path().join("book.m4bproj");
        loaded.save(&modern).unwrap();
        assert_eq!(Project::load(&modern).unwrap().settings.bitrate_kbps, 96);
        assert!(legacy.exists());
    }
}
