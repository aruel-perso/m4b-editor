//! Per-user SQLite state. Legacy JSON is retained as the migration backup.
use anyhow::{ensure, Context, Result};
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::{Path, PathBuf},
    ptr,
};

use crate::preferences::{Changes, Preferences};

#[derive(Debug)]
struct SqliteError(c_int, String);

impl std::fmt::Display for SqliteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "SQLite status {}: {}", self.0, self.1)
    }
}

impl std::error::Error for SqliteError {}

pub fn is_contention(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<SqliteError>()
        .is_some_and(|error| matches!(error.0 & 0xff, 5 | 6))
}

#[derive(Debug)]
pub struct UnsupportedSchema;

impl std::fmt::Display for UnsupportedSchema {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Unsupported SQLite app state version")
    }
}

impl std::error::Error for UnsupportedSchema {}

/// The canonical JSON takes precedence over the historical path.
pub fn legacy_preferences(path: &Path, legacy: Option<&Path>) -> Result<Option<Preferences>> {
    let canonical = path.with_file_name("preferences.json");
    for file in std::iter::once(canonical.as_path()).chain(legacy) {
        match std::fs::File::open(file) {
            Ok(file) => {
                use std::io::Read;
                let mut bytes = Vec::new();
                file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
                ensure!(
                    bytes.len() <= 1024 * 1024,
                    "Legacy preferences exceed size limit"
                );
                return Ok(Some(
                    serde_json::from_slice::<Preferences>(&bytes)?.normalized(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}

type Callback =
    unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;
type Open = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
type BusyTimeout = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ErrorMessage = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type Exec = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    Option<Callback>,
    *mut c_void,
    *mut *mut c_char,
) -> c_int;

struct Api {
    open: Open,
    close: Close,
    busy_timeout: BusyTimeout,
    error_message: ErrorMessage,
    exec: Exec,
    #[cfg(windows)]
    _library: libloading::os::windows::Library,
}

#[cfg(not(windows))]
fn api() -> Result<&'static Api> {
    #[cfg_attr(target_os = "macos", link(name = "sqlite3"))]
    #[cfg_attr(
        target_os = "linux",
        link(name = "libsqlite3.so.0", kind = "dylib", modifiers = "+verbatim")
    )]
    extern "C" {
        fn sqlite3_open_v2(
            name: *const c_char,
            db: *mut *mut c_void,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
        fn sqlite3_busy_timeout(db: *mut c_void, timeout: c_int) -> c_int;
        fn sqlite3_errmsg(db: *mut c_void) -> *const c_char;
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            cb: Option<Callback>,
            arg: *mut c_void,
            err: *mut *mut c_char,
        ) -> c_int;
    }
    Ok(&Api {
        open: sqlite3_open_v2,
        close: sqlite3_close,
        busy_timeout: sqlite3_busy_timeout,
        error_message: sqlite3_errmsg,
        exec: sqlite3_exec,
    })
}

#[cfg(windows)]
fn api() -> Result<&'static Api> {
    use libloading::os::windows::{Library, LOAD_LIBRARY_SEARCH_SYSTEM32};
    use std::sync::OnceLock;
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        // Load only the Windows system copy, independent of the executable directory and PATH.
        let load = || -> Result<Api, libloading::Error> {
            unsafe {
                let library =
                    Library::load_with_flags("winsqlite3.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)?;
                Ok(Api {
                    open: *library.get::<Open>(b"sqlite3_open_v2")?,
                    close: *library.get::<Close>(b"sqlite3_close")?,
                    busy_timeout: *library.get::<BusyTimeout>(b"sqlite3_busy_timeout")?,
                    error_message: *library.get::<ErrorMessage>(b"sqlite3_errmsg")?,
                    exec: *library.get::<Exec>(b"sqlite3_exec")?,
                    _library: library,
                })
            }
        };
        load().map_err(|error| format!("Windows SQLite unavailable: {error}"))
    })
    .as_ref()
    .map_err(|error| anyhow::anyhow!("{error}"))
}

#[cfg(test)]
pub fn sqlite_available_for_test() -> bool {
    // Wine versions without winsqlite3 can still exercise the other desktop paths.
    if cfg!(windows) && std::env::var_os("M4B_EDITOR_TEST_WINE").is_some() && api().is_err() {
        eprintln!("SKIP Windows SQLite test: system winsqlite3 unavailable under Wine");
        return false;
    }
    true
}

struct Db {
    pointer: *mut c_void,
    api: &'static Api,
}
impl Drop for Db {
    fn drop(&mut self) {
        if !self.pointer.is_null() {
            unsafe { (self.api.close)(self.pointer) };
        }
    }
}

impl Db {
    fn open(path: &Path, timeout_ms: c_int) -> Result<Self> {
        let api = api()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        match path.symlink_metadata() {
            Ok(meta) => ensure!(meta.is_file(), "Invalid SQLite state file"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        #[cfg(unix)]
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        #[cfg(windows)]
        let name = CString::new(path.to_str().context("Invalid SQLite state path")?)?;
        let mut db = Self {
            pointer: ptr::null_mut(),
            api,
        };
        // READWRITE | CREATE. SQLite consumes the UTF-8 path on all targets.
        let status = unsafe { (db.api.open)(name.as_ptr(), &mut db.pointer, 6, ptr::null()) };
        db.check(status)?;
        db.check(unsafe { (db.api.busy_timeout)(db.pointer, timeout_ms) })?;
        Ok(db)
    }

    fn check(&self, status: c_int) -> Result<()> {
        if status != 0 {
            let message = if self.pointer.is_null() {
                "No database handle".into()
            } else {
                unsafe { CStr::from_ptr((self.api.error_message)(self.pointer)) }
                    .to_string_lossy()
                    .into_owned()
            };
            return Err(SqliteError(status, message).into());
        }
        Ok(())
    }

    fn query(&self, sql: &str) -> Result<Option<String>> {
        Ok(self.rows(sql)?.into_iter().next())
    }

    fn rows(&self, sql: &str) -> Result<Vec<String>> {
        unsafe extern "C" fn receive(
            data: *mut c_void,
            count: c_int,
            values: *mut *mut c_char,
            _: *mut *mut c_char,
        ) -> c_int {
            if count == 1 && !(*values).is_null() {
                (*data.cast::<Vec<String>>())
                    .push(CStr::from_ptr(*values).to_string_lossy().into_owned());
            }
            0
        }
        let sql = CString::new(sql)?;
        let mut value: Vec<String> = Vec::new();
        self.check(unsafe {
            (self.api.exec)(
                self.pointer,
                sql.as_ptr(),
                Some(receive),
                (&mut value as *mut Vec<String>).cast(),
                ptr::null_mut(),
            )
        })?;
        Ok(value)
    }

    fn version(&self) -> Result<String> {
        self.query("PRAGMA user_version")?
            .context("Missing SQLite schema version")
    }
}

pub struct State(Db);

impl State {
    #[cfg(test)]
    pub fn open(path: &Path, legacy: Option<&Path>) -> Result<Self> {
        Self::open_with_timeout(path, legacy, 800)
    }

    pub fn open_with_timeout(
        path: &Path,
        legacy: Option<&Path>,
        timeout_ms: c_int,
    ) -> Result<Self> {
        let db = Db::open(path, timeout_ms)?;
        if db.version()? == "0" {
            db.query("BEGIN IMMEDIATE")?;
            if db.version()? == "0" {
                let source = legacy_preferences(path, legacy)?;
                db.query("CREATE TABLE preferences (id INTEGER PRIMARY KEY CHECK (id=1), payload BLOB NOT NULL);
                          CREATE TABLE recent (id INTEGER PRIMARY KEY, path BLOB NOT NULL UNIQUE);
                          CREATE TRIGGER recent_limit AFTER INSERT ON recent BEGIN
                              DELETE FROM recent WHERE id NOT IN (SELECT id FROM recent ORDER BY id DESC LIMIT 20);
                          END;
                          CREATE TABLE listening (book BLOB PRIMARY KEY, position_ms INTEGER NOT NULL CHECK(position_ms>=0));
                          PRAGMA user_version=1;")?;
                if let Some(prefs) = source {
                    write_preferences(&db, &prefs)?;
                    for path in prefs.recent.iter().rev() {
                        write_recent(&db, path)?;
                    }
                }
            }
            db.query("COMMIT")?;
        }
        ensure!(db.version()? == "1", UnsupportedSchema);
        Ok(Self(db))
    }

    fn settings(&self) -> Result<Preferences> {
        Ok(
            match self
                .0
                .query("SELECT hex(payload) FROM preferences WHERE id=1")?
            {
                Some(payload) => {
                    serde_json::from_slice::<Preferences>(&hex::decode(payload)?)?.normalized()
                }
                None => Preferences::default(),
            },
        )
    }

    pub fn preferences(&self) -> Result<Preferences> {
        let mut prefs = self.settings()?;
        prefs.recent = self
            .0
            .rows("SELECT hex(path) FROM recent ORDER BY id DESC LIMIT 20")?
            .into_iter()
            .map(|hex| decode_path(hex::decode(hex)?))
            .collect::<Result<_>>()?;
        Ok(prefs)
    }

    pub fn save_preferences(&self, changes: &Changes) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        self.0.query("BEGIN IMMEDIATE")?;
        let result = (|| {
            let mut prefs = self.settings()?;
            changes.apply(&mut prefs);
            write_preferences(&self.0, &prefs)?;
            self.0.query("COMMIT")?;
            Ok(())
        })();
        if result.is_err() {
            self.0.query("ROLLBACK")?;
        }
        result
    }

    pub fn set_busy_timeout(&self, timeout_ms: c_int) -> Result<()> {
        self.0
            .check(unsafe { (self.0.api.busy_timeout)(self.0.pointer, timeout_ms) })
    }

    pub fn remember(&self, path: &Path) -> Result<()> {
        write_recent(&self.0, path)
    }

    pub fn remove_recent(&self, path: &Path) -> Result<()> {
        self.0.query(&format!(
            "DELETE FROM recent WHERE path=X'{}'",
            encode_path(path)
        ))?;
        Ok(())
    }

    pub fn position(&self, book: &[u8; 32]) -> Result<u64> {
        self.0
            .query(&format!(
                "SELECT position_ms FROM listening WHERE book=X'{}'",
                hex::encode(book)
            ))?
            .map_or(Ok(0), |value| Ok(value.parse()?))
    }

    pub fn save_position(&self, book: &[u8; 32], position: u64) -> Result<()> {
        let position = i64::try_from(position)?;
        self.0.query(&format!(
            "INSERT OR REPLACE INTO listening VALUES(X'{}', {position})",
            hex::encode(book)
        ))?;
        Ok(())
    }
}

// SQLite text statements embed only hex-encoded dynamic data and checked integers.
fn write_preferences(db: &Db, prefs: &Preferences) -> Result<()> {
    let preferences = Preferences {
        recent: Vec::new(),
        ..prefs.clone()
    };
    let payload = hex::encode(serde_json::to_vec(&preferences)?);
    db.query(&format!(
        "INSERT OR REPLACE INTO preferences VALUES (1, X'{payload}')"
    ))?;
    Ok(())
}

fn write_recent(db: &Db, path: &Path) -> Result<()> {
    db.query(&format!(
        "INSERT OR REPLACE INTO recent (path) VALUES (X'{}')",
        encode_path(path)
    ))?;
    Ok(())
}

#[cfg(unix)]
fn encode_path(path: &Path) -> String {
    hex::encode(path.as_os_str().as_encoded_bytes())
}

#[cfg(unix)]
fn decode_path(bytes: Vec<u8>) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Ok(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(windows)]
fn encode_path(path: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    hex::encode(
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

#[cfg(windows)]
fn decode_path(bytes: Vec<u8>) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let (words, remaining) = bytes.as_chunks::<2>();
    ensure!(remaining.is_empty(), "Invalid SQLite path encoding");
    let path: Vec<_> = words.iter().copied().map(u16::from_le_bytes).collect();
    Ok(std::ffi::OsString::from_wide(&path).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lookup_sources_migrate_and_persist_independently_across_reopens() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let legacy = dir.path().join("preferences.json");
        std::fs::write(&legacy, br#"{"language":"fr","sidebar":213.0}"#).unwrap();
        let open = || {
            crate::StateLocation {
                path: path.clone(),
                legacy: Some(legacy.clone()),
            }
            .open(50)
            .unwrap()
        };
        let (first, original) = open();
        let (second, other_original) = open();
        assert_eq!(
            original.lookup_sources,
            crate::preferences::LookupSources::default()
        );
        assert_eq!(original.language, "fr");
        let mut changed = original.clone();
        changed.lookup_sources.bnf = false;
        let mut changes = crate::preferences::Changes::default();
        changes.record(&original, &changed);
        first.save_preferences(&changes).unwrap();
        assert_eq!(open().1.lookup_sources, changed.lookup_sources);
        let mut other_changed = other_original.clone();
        other_changed.lookup_sources.open_library = false;
        let mut changes = crate::preferences::Changes::default();
        changes.record(&other_original, &other_changed);
        second.save_preferences(&changes).unwrap();
        drop((first, second));
        let (_, prefs) = open();
        assert!(!prefs.lookup_sources.open_library);
        assert!(!prefs.lookup_sources.bnf);
        assert_eq!(prefs.sidebar, 213.);
    }

    #[test]
    fn review_idle_exit_and_concurrent_preferences() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let open = || {
            let (state, prefs, state_retry, error) =
                crate::load_app_state(Some(crate::StateLocation {
                    path: path.clone(),
                    legacy: None,
                }));
            assert!(state_retry.is_none());
            assert!(error.is_none());
            crate::App {
                state,
                prefs,
                ..Default::default()
            }
        };
        let idle = open();
        let mut first = open();
        let mut second = open();
        let before = first.prefs.clone();
        first.prefs.theme = Some(crate::preferences::Theme::Dark);
        first.prefs.prerelease = !first.prefs.prerelease;
        first.record_preferences(&before);
        let before = second.prefs.clone();
        second.prefs.language = if second.prefs.language == "fr" {
            "en"
        } else {
            "fr"
        }
        .into();
        second.record_preferences(&before);
        eframe::App::on_exit(&mut first, None);
        eframe::App::on_exit(&mut second, None);
        eframe::App::on_exit(&mut { idle }, None);
        let saved = open().prefs;
        assert_eq!(saved.theme, first.prefs.theme);
        assert_eq!(saved.prerelease, first.prefs.prerelease);
        assert_eq!(saved.language, second.prefs.language);
    }

    #[test]
    fn review_startup_recovers_after_exclusive_sqlite_lock() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let db = State::open(&path, None).unwrap();
        let prefs = Preferences {
            theme: Some(crate::preferences::Theme::Dark),
            language: "fr".into(),
            ..Default::default()
        };
        write_preferences(&db.0, &prefs).unwrap();
        db.save_position(&[1; 32], 1600).unwrap();
        let legacy = dir.path().join("preferences.json");
        let bytes = br#"{"language":"en","theme":"light","sidebar":250}"#;
        std::fs::write(&legacy, bytes).unwrap();
        let project = crate::listening::tests::fixture(dir.path());
        let key = crate::listening::book_key(None, &project).unwrap();
        db.save_position(&key, 2200).unwrap();
        db.remember(Path::new("existing.m4bproj")).unwrap();
        db.0.query("BEGIN EXCLUSIVE").unwrap();
        let (state, prefs, state_retry, error) =
            crate::load_app_state(Some(crate::StateLocation {
                path: path.clone(),
                legacy: None,
            }));
        assert!(state.is_none());
        assert!(error.unwrap().to_string().contains("SQLite status 5"));
        assert_eq!(prefs.theme, Some(crate::preferences::Theme::Light));
        let mut app = crate::App {
            state,
            prefs,
            state_retry,
            project,
            startup_checked: true,
            ..Default::default()
        };
        app.open_listening();
        let before = app.prefs.clone();
        app.prefs.sidebar = 313.;
        app.record_preferences(&before);
        let ctx = eframe::egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
        assert!(app.state.is_none());
        db.0.query("COMMIT").unwrap();
        app.next_state_sync = std::time::Instant::now();
        let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
        assert!(app.state.is_some());
        assert_eq!(app.prefs.theme, Some(crate::preferences::Theme::Dark));
        assert_eq!(app.prefs.language, "fr");
        assert_eq!(app.prefs.sidebar, 313.);
        assert_eq!(app.prefs.recent, [Path::new("existing.m4bproj")]);
        assert_eq!(app.listening.as_ref().unwrap().position, 2200);
        app.seek_listening(3100, false, false);
        let reopened = State::open(&path, None).unwrap();
        assert_eq!(reopened.position(&key).unwrap(), 3100);
        assert_eq!(reopened.position(&[1; 32]).unwrap(), 1600);
        assert_eq!(reopened.preferences().unwrap().sidebar, 313.);
        assert_eq!(std::fs::read(legacy).unwrap(), bytes);
    }

    #[test]
    fn sqlite_write_contention_keeps_changes_and_cursor_across_navigation() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let project = crate::listening::tests::fixture(dir.path());
        let key = crate::listening::book_key(None, &project).unwrap();
        let db = State::open(&path, None).unwrap();
        db.save_position(&key, 2200).unwrap();
        let (state, prefs, state_retry, error) =
            crate::load_app_state(Some(crate::StateLocation {
                path: path.clone(),
                legacy: None,
            }));
        assert!(error.is_none() && state_retry.is_none());
        let mut app = crate::App {
            state,
            prefs,
            project,
            ..Default::default()
        };
        app.open_listening();
        db.0.query("BEGIN EXCLUSIVE").unwrap();
        let before = app.prefs.clone();
        app.prefs.theme = Some(crate::preferences::Theme::Light);
        app.record_preferences(&before);
        app.seek_listening(0, false, false);
        app.stop_preview();
        let mut latest = db.preferences().unwrap();
        latest.sidebar = 328.;
        write_preferences(&db.0, &latest).unwrap();
        db.0.query("COMMIT").unwrap();
        app.sync_state(None);
        assert_eq!(db.position(&key).unwrap(), 0);
        let saved = db.preferences().unwrap();
        assert_eq!(saved.theme, Some(crate::preferences::Theme::Light));
        assert_eq!(saved.sidebar, 328.);
    }

    #[test]
    fn normal_close_retries_pending_state_after_a_writer_releases_the_lock() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let (state, prefs) = crate::StateLocation {
            path: path.clone(),
            legacy: None,
        }
        .open(800)
        .unwrap();
        let mut app = crate::App {
            state: Some(state),
            prefs: prefs.clone(),
            ..Default::default()
        };
        let recent = dir.path().join("book.m4bproj");
        let key = [5; 32];
        app.prefs.sidebar = 313.;
        app.record_preferences(&prefs);
        app.pending_recents.push_back((recent.clone(), true));
        app.pending_positions.insert(key, 1800);

        let writer = State::open(&path, None).unwrap();
        writer.0.query("BEGIN IMMEDIATE").unwrap();
        let ctx = eframe::egui::Context::default();
        let mut input = eframe::egui::RawInput::default();
        input
            .viewports
            .get_mut(&eframe::egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(eframe::egui::ViewportEvent::Close);
        let _ = ctx.run(input, |ctx| app.render(ctx));
        assert!(app.state_close_pending);
        assert!(!app.allow_close);
        assert!(app.state_has_pending_changes());
        assert_eq!(writer.preferences().unwrap().sidebar, prefs.sidebar);
        assert!(writer.preferences().unwrap().recent.is_empty());
        assert_eq!(writer.position(&key).unwrap(), 0);
        writer.0.query("COMMIT").unwrap();
        let writer_path = path.clone();
        let (locked, wait_for_lock) = std::sync::mpsc::channel();
        let background = std::thread::spawn(move || {
            let writer = State::open(&writer_path, None).unwrap();
            writer.0.query("BEGIN IMMEDIATE").unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(125));
            writer.0.query("COMMIT").unwrap();
        });
        wait_for_lock.recv().unwrap();
        assert!(app.flush_state_for_close(None));
        background.join().unwrap();
        assert!(!app.state_has_pending_changes());
        assert_eq!(writer.preferences().unwrap().sidebar, 313.);
        assert_eq!(writer.preferences().unwrap().recent, [recent]);
        assert_eq!(writer.position(&key).unwrap(), 1800);
    }

    #[test]
    fn update_handoff_waits_for_pending_state_to_be_saved() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let (state, prefs) = crate::StateLocation {
            path: path.clone(),
            legacy: None,
        }
        .open(800)
        .unwrap();
        let mut app = crate::App {
            state: Some(state),
            prefs: prefs.clone(),
            ..Default::default()
        };
        let recent = dir.path().join("book.m4bproj");
        let key = [5; 32];
        app.prefs.language = "fr".into();
        app.prefs.sidebar = 313.;
        app.record_preferences(&prefs);
        app.pending_recents.push_back((recent.clone(), true));
        app.pending_positions.insert(key, 1800);
        let writer = State::open(&path, None).unwrap();
        writer.0.query("BEGIN IMMEDIATE").unwrap();
        let ctx = eframe::egui::Context::default();
        let (started, calls) = std::sync::mpsc::channel();
        let blocked = started.clone();
        assert!(!app.start_update_handoff(&ctx, move || {
            blocked.send(()).unwrap();
            Ok(())
        }));
        assert!(matches!(
            calls.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        assert_eq!(
            app.status,
            "Impossible d’enregistrer l’état de l’application. Réessayez la mise à jour."
        );
        assert!(!app.busy && !app.allow_close && !app.state_close_pending);
        assert!(app.state_has_pending_changes());
        assert_eq!(writer.preferences().unwrap().sidebar, prefs.sidebar);
        assert!(writer.preferences().unwrap().recent.is_empty());
        assert_eq!(writer.position(&key).unwrap(), 0);

        writer.0.query("COMMIT").unwrap();
        assert!(app.start_update_handoff(&ctx, move || {
            let reader = State::open(&path, None).unwrap();
            let saved = reader.preferences().unwrap();
            assert_eq!(saved.language, "fr");
            assert_eq!(saved.sidebar, 313.);
            assert_eq!(saved.recent, [recent]);
            assert_eq!(reader.position(&key).unwrap(), 1800);
            started.send(()).unwrap();
            Ok(())
        }));
        calls
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(!app.state_has_pending_changes());
        let message = app
            .rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(matches!(message, crate::Message::UpdateInstalled(Ok(()))));
    }

    #[test]
    fn migration_restart_and_positions_are_isolated() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let legacy = dir.path().join("preferences.json");
        let bytes = br#"{"language":"fr","recent":["book.m4bproj"]}"#;
        std::fs::write(&legacy, bytes).unwrap();
        let state = State::open(&path, None).unwrap();
        let mut prefs = state.preferences().unwrap();
        assert_eq!(prefs.language, "fr");
        assert_eq!(prefs.recent, [Path::new("book.m4bproj")]);
        let before = prefs.clone();
        prefs.language = "en".into();
        let mut changes = Changes::default();
        changes.record(&before, &prefs);
        state.save_preferences(&changes).unwrap();
        state.save_position(&[0; 32], 7310).unwrap();
        state.remember(Path::new("local.m4bproj")).unwrap();
        let second = State::open(&path, None).unwrap();
        second.remember(Path::new("other.m4bproj")).unwrap();
        state.save_preferences(&Changes::default()).unwrap();
        second.remove_recent(Path::new("local.m4bproj")).unwrap();
        drop(state);
        let state = State::open(&path, None).unwrap();
        let saved = state.preferences().unwrap();
        assert_eq!(saved.language, "en");
        assert_eq!(
            saved.recent,
            [Path::new("other.m4bproj"), Path::new("book.m4bproj")]
        );
        assert_eq!(state.position(&[0; 32]).unwrap(), 7310);
        assert_eq!(state.position(&[1; 32]).unwrap(), 0);
        assert_eq!(std::fs::read(legacy).unwrap(), bytes);
    }

    #[test]
    fn unknown_schema_is_reported_without_retry_or_mutation() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let db = Db::open(&path, 800).unwrap();
        db.query("CREATE TABLE sentinel (value TEXT); INSERT INTO sentinel VALUES ('keep'); PRAGMA user_version=42").unwrap();
        let original = std::fs::read(&path).unwrap();
        let (state, _, retry, error) = crate::load_app_state(Some(crate::StateLocation {
            path: path.clone(),
            legacy: None,
        }));
        assert!(state.is_none() && retry.is_none());
        assert_eq!(
            error.unwrap().to_string(),
            "Unsupported SQLite app state version"
        );
        assert_eq!(
            db.query("SELECT value FROM sentinel").unwrap().as_deref(),
            Some("keep")
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn invalid_legacy_migration_can_be_retried_during_the_same_session() {
        if !sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite3");
        let legacy = dir.path().join("preferences.json");
        let malformed = b"{bad";
        std::fs::write(&legacy, malformed).unwrap();
        let (state, prefs, state_retry, error) =
            crate::load_app_state(Some(crate::StateLocation {
                path: path.clone(),
                legacy: None,
            }));
        assert!(state.is_none() && state_retry.is_some() && error.is_some());
        let mut app = crate::App {
            state,
            prefs,
            state_retry,
            state_open_error: error.map(|error| error.to_string()),
            ..Default::default()
        };
        let ctx = eframe::egui::Context::default();
        assert!(!app.start_update_handoff(&ctx, || panic!("handoff before migration")));
        assert_eq!(
            app.status,
            "Could not save app state. Try the update again."
        );

        let before = app.prefs.clone();
        app.prefs.sidebar = 313.;
        app.record_preferences(&before);
        let recent = dir.path().join("book.m4bproj");
        app.pending_recents.push_back((recent.clone(), true));
        let key = [7; 32];
        app.pending_positions.insert(key, 1800);
        assert!(!app.start_update_handoff(&ctx, || panic!("handoff before saving state")));
        assert!(app.state_has_pending_changes() && app.state_retry.is_some());
        assert_eq!(Db::open(&path, 800).unwrap().version().unwrap(), "0");
        assert_eq!(std::fs::read(&legacy).unwrap(), malformed);

        let repaired = br#"{"language":"fr","recent":["legacy.m4bproj"]}"#;
        std::fs::write(&legacy, repaired).unwrap();
        assert!(app.start_update_handoff(&ctx, move || {
            let state = State::open(&path, None).unwrap();
            let saved = state.preferences().unwrap();
            assert_eq!(saved.language, "fr");
            assert_eq!(saved.sidebar, 313.);
            assert_eq!(saved.recent, [recent, PathBuf::from("legacy.m4bproj")]);
            assert_eq!(state.position(&key).unwrap(), 1800);
            Ok(())
        }));
        let message = app
            .rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(matches!(message, crate::Message::UpdateInstalled(Ok(()))));
        assert!(!app.state_has_pending_changes() && app.state_retry.is_none());
        assert_eq!(std::fs::read(&legacy).unwrap(), repaired);
    }
}
