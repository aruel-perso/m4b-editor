use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn from_project(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookupSources {
    pub open_library: bool,
    pub bnf: bool,
}

impl Default for LookupSources {
    fn default() -> Self {
        Self {
            open_library: true,
            bnf: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: String,
    pub sidebar: f32,
    pub theme: Option<Theme>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<PathBuf>,
    pub prerelease: bool,
    pub lookup_sources: LookupSources,
}
#[derive(Default, PartialEq)]
pub struct Changes {
    language: Option<String>,
    sidebar: Option<f32>,
    theme: Option<Option<Theme>>,
    prerelease: Option<bool>,
    open_library: Option<bool>,
    bnf: Option<bool>,
}

impl Changes {
    pub fn record(&mut self, before: &Preferences, after: &Preferences) {
        if before.language != after.language {
            self.language = Some(after.language.clone());
        }
        if before.sidebar != after.sidebar {
            self.sidebar = Some(after.sidebar);
        }
        if before.theme != after.theme {
            self.theme = Some(after.theme);
        }
        if before.lookup_sources.open_library != after.lookup_sources.open_library {
            self.open_library = Some(after.lookup_sources.open_library);
        }
        if before.lookup_sources.bnf != after.lookup_sources.bnf {
            self.bnf = Some(after.lookup_sources.bnf);
        }
        if before.prerelease != after.prerelease {
            self.prerelease = Some(after.prerelease);
        }
    }

    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn apply(&self, prefs: &mut Preferences) {
        if let Some(language) = &self.language {
            prefs.language.clone_from(language);
        }
        if let Some(sidebar) = self.sidebar {
            prefs.sidebar = sidebar;
        }
        if let Some(theme) = self.theme {
            prefs.theme = theme;
        }
        if let Some(enabled) = self.open_library {
            prefs.lookup_sources.open_library = enabled;
        }
        if let Some(enabled) = self.bnf {
            prefs.lookup_sources.bnf = enabled;
        }
        if let Some(prerelease) = self.prerelease {
            prefs.prerelease = prerelease;
        }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: os_language(),
            sidebar: 180.,
            theme: None,
            recent: vec![],
            lookup_sources: LookupSources::default(),
            prerelease: !semver::Version::parse(env!("CARGO_PKG_VERSION"))
                .unwrap()
                .pre
                .is_empty(),
        }
    }
}
pub fn language(locale: &str) -> String {
    if locale
        .split(['_', '-', '.'])
        .next()
        .is_some_and(|v| v.eq_ignore_ascii_case("fr"))
    {
        "fr"
    } else {
        "en"
    }
    .into()
}
fn os_language() -> String {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(name) {
            if !value.is_empty() {
                return language(&value);
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // Windows primary language identifiers cover all French regional variants.
        // Use the UI language, not regional formatting, and never spawn a console.
        if unsafe { GetUserDefaultUILanguage() } & 0x03ff == 0x000c {
            "fr"
        } else {
            "en"
        }
        .into()
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
        {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(preferred) = text
                    .split(['(', ')', '"', ',', '\n'])
                    .map(str::trim)
                    .find(|part| !part.is_empty())
                {
                    return language(preferred);
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let result = std::process::Command::new("locale").output();
    #[cfg(not(target_os = "windows"))]
    {
        result
            .ok()
            .filter(|v| v.status.success())
            .map(|v| {
                let text = String::from_utf8_lossy(&v.stdout);
                let locale = text
                    .lines()
                    .find_map(|line| line.strip_prefix("LANG="))
                    .unwrap_or(text.trim())
                    .trim_matches('"');
                language(locale)
            })
            .unwrap_or_else(|| "en".into())
    }
}
impl Preferences {
    pub fn normalized(mut self) -> Self {
        self.language = language(&self.language);
        self.sidebar = if self.sidebar.is_finite() {
            self.sidebar.clamp(120., 400.)
        } else {
            180.
        };
        self.recent.truncate(20);
        self
    }
    pub fn remember(&mut self, path: PathBuf) {
        self.recent.retain(|p| p != &path);
        self.recent.insert(0, path);
        self.recent.truncate(20);
    }
    pub fn remove(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_fallback() {
        for v in ["fr_FR.UTF-8", "FR-ca", "fr"] {
            assert_eq!(language(v), "fr");
        }
        for v in ["de_DE", "", "en_US"] {
            assert_eq!(language(v), "en");
        }
    }
}
