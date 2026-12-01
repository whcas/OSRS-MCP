//! Where the Wiki database is, and whether the MCP server may return passages
//! of it, for the MCP server: the same database the command line builds, found
//! through [`DATABASE_ENV`].

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::PathBuf;

use super::commands::{Corpus, DATABASE_ENV, StatusRequest};

/// The environment variable that lets the MCP server return passages of Wiki
/// text. Unset, empty and every value but `1`, `true`, `on` or `yes` (in any
/// case) leave it off.
pub const EXCERPTS_ENV: &str = "OSRS_MCP_WIKI_EXCERPTS";

/// Whether the Wiki tools return passages of Wiki text.
///
/// A client may pass returned text on to a hosted model. Configuring a database
/// does not turn this on: it is a separate, per-server decision because whether such excerpts may be
/// reused or sent to a hosted model is not settled (see the Wiki acquisition
/// investigation). With it off the tools still return titles, section paths,
/// chunk kinds and citations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExcerptSetting {
    /// Return no passage of Wiki text. The default.
    #[default]
    Off,
    /// Return bounded passages, marked as untrusted quoted data.
    On,
}

impl ExcerptSetting {
    /// The setting a variable's value asks for; anything unrecognised is off.
    fn from_env_value(value: Option<&OsStr>) -> Self {
        let on = value
            .and_then(OsStr::to_str)
            .map(str::trim)
            .is_some_and(|value| {
                ["1", "true", "on", "yes"]
                    .iter()
                    .any(|accepted| value.eq_ignore_ascii_case(accepted))
            });
        if on { Self::On } else { Self::Off }
    }

    /// Whether passages are returned.
    #[must_use]
    pub const fn returns_excerpts(self) -> bool {
        matches!(self, Self::On)
    }
}

/// The Wiki database the server reads, if one is configured, and whether it
/// may return passages of it.
#[derive(Clone)]
pub struct LocalWikiSource {
    database: Option<PathBuf>,
    excerpts: ExcerptSetting,
}

/// Prints only whether a database is configured: the path is personal.
impl fmt::Debug for LocalWikiSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalWikiSource")
            .field("configured", &self.database.is_some())
            .field("excerpts", &self.excerpts)
            .finish()
    }
}

impl LocalWikiSource {
    /// A source that reads `database`. The path is not checked until a read,
    /// so an invalid path does not stop the server from starting.
    #[must_use]
    pub const fn new(database: PathBuf) -> Self {
        Self {
            database: Some(database),
            excerpts: ExcerptSetting::Off,
        }
    }

    /// A source with nothing configured: the Wiki tools report that.
    #[must_use]
    pub const fn unconfigured() -> Self {
        Self {
            database: None,
            excerpts: ExcerptSetting::Off,
        }
    }

    /// Sets whether the tools return passages of Wiki text.
    #[must_use]
    pub const fn with_excerpts(mut self, excerpts: ExcerptSetting) -> Self {
        self.excerpts = excerpts;
        self
    }

    /// Whether the tools return passages of Wiki text.
    #[must_use]
    pub const fn excerpts(&self) -> ExcerptSetting {
        self.excerpts
    }

    fn from_env_value(value: Option<OsString>) -> Self {
        match value {
            Some(path) if !path.is_empty() => Self::new(PathBuf::from(path)),
            _ => Self::unconfigured(),
        }
    }

    /// Builds the source from [`DATABASE_ENV`] (unset or empty means not
    /// configured) and [`EXCERPTS_ENV`] (off unless set to a true value).
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var_os(DATABASE_ENV)).with_excerpts(
            ExcerptSetting::from_env_value(std::env::var_os(EXCERPTS_ENV).as_deref()),
        )
    }

    /// The corpus to read for `site`, or `None` if nothing is configured.
    #[must_use]
    pub fn corpus(&self, site: Option<String>) -> Option<Corpus> {
        self.database
            .clone()
            .map(|database| Corpus { database, site })
    }

    /// The status request, or `None` if nothing is configured.
    #[must_use]
    pub fn status_request(&self) -> Option<StatusRequest> {
        self.database
            .clone()
            .map(|database| StatusRequest { database })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_or_empty_variable_means_not_configured() {
        for value in [None, Some(OsString::new())] {
            let source = LocalWikiSource::from_env_value(value);
            assert!(source.corpus(None).is_none());
            assert!(source.status_request().is_none());
        }
    }

    #[test]
    fn a_non_empty_variable_names_the_database() {
        let source = LocalWikiSource::from_env_value(Some(OsString::from("wiki.sqlite")));
        let corpus = source.corpus(Some("Example".to_owned())).unwrap();
        assert_eq!(corpus.database, PathBuf::from("wiki.sqlite"));
        assert_eq!(corpus.site.as_deref(), Some("Example"));
    }

    #[test]
    fn excerpts_are_off_unless_the_variable_says_on() {
        for on in ["1", "true", "TRUE", "On", " yes "] {
            let setting = ExcerptSetting::from_env_value(Some(OsStr::new(on)));
            assert_eq!(setting, ExcerptSetting::On, "{on:?}");
        }
        for off in ["", "0", "false", "off", "no", "2", "enabled", "ontrue"] {
            let setting = ExcerptSetting::from_env_value(Some(OsStr::new(off)));
            assert_eq!(setting, ExcerptSetting::Off, "{off:?}");
        }
        assert_eq!(ExcerptSetting::from_env_value(None), ExcerptSetting::Off);
    }

    #[test]
    fn configuring_a_database_does_not_turn_excerpts_on() {
        let source = LocalWikiSource::new(PathBuf::from("wiki.sqlite"));
        assert!(!source.excerpts().returns_excerpts());
        let source = source.with_excerpts(ExcerptSetting::On);
        assert!(source.excerpts().returns_excerpts());
    }

    #[test]
    fn debug_output_does_not_contain_the_path() {
        let text = format!(
            "{:?}",
            LocalWikiSource::new(PathBuf::from("private-name.sqlite"))
        );
        assert!(!text.contains("private-name"), "{text}");
        assert!(text.contains("configured: true"), "{text}");
    }
}
