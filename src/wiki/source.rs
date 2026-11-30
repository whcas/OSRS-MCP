//! Where the Wiki database is, for the MCP server: the same database the
//! command line builds, found through [`DATABASE_ENV`].

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use super::commands::{Corpus, DATABASE_ENV, StatusRequest};

/// The Wiki database the server reads, if one is configured.
#[derive(Clone)]
pub struct LocalWikiSource {
    database: Option<PathBuf>,
}

/// Prints only whether a database is configured: the path is personal.
impl fmt::Debug for LocalWikiSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalWikiSource")
            .field("configured", &self.database.is_some())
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
        }
    }

    /// A source with nothing configured: the Wiki tools report that.
    #[must_use]
    pub const fn unconfigured() -> Self {
        Self { database: None }
    }

    fn from_env_value(value: Option<OsString>) -> Self {
        match value {
            Some(path) if !path.is_empty() => Self::new(PathBuf::from(path)),
            _ => Self::unconfigured(),
        }
    }

    /// Builds the source from [`DATABASE_ENV`]; unset or empty means not
    /// configured.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var_os(DATABASE_ENV))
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
    fn debug_output_does_not_contain_the_path() {
        let text = format!(
            "{:?}",
            LocalWikiSource::new(PathBuf::from("private-name.sqlite"))
        );
        assert!(!text.contains("private-name"), "{text}");
        assert!(text.contains("configured: true"), "{text}");
    }
}
