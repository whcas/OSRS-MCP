//! Where the Wiki database and the request queue are, and whether the MCP
//! server may return passages of Wiki text, for the MCP server: the same files
//! the command line builds, found through [`DATABASE_ENV`] and [`QUEUE_ENV`].

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::PathBuf;

use super::commands::{Corpus, DATABASE_ENV, StatusRequest};
use super::queue_commands::{AddRequest, Motive, QUEUE_ENV, QueueTarget, ReadRequest};

/// The environment variable that lets the MCP server return passages of Wiki
/// text. Unset, empty and every value but `1`, `true`, `on` or `yes` (in any
/// case) leave it off.
pub const EXCERPTS_ENV: &str = "OSRS_MCP_WIKI_EXCERPTS";

/// The environment variable that lets the MCP server add to the request queue.
/// Unset, empty and every value but `1`, `true`, `on` or `yes` (in any case)
/// leave it off.
pub const QUEUE_WRITES_ENV: &str = "OSRS_MCP_WIKI_QUEUE_WRITES";

/// Whether an environment variable's value is one of the accepted true
/// spellings: `1`, `true`, `on` or `yes`, in any case, ignoring surrounding
/// space. Every opt-in setting of the MCP server is read this way.
#[must_use]
pub fn is_enabled(value: Option<&OsStr>) -> bool {
    value
        .and_then(OsStr::to_str)
        .map(str::trim)
        .is_some_and(|value| {
            ["1", "true", "on", "yes"]
                .iter()
                .any(|accepted| value.eq_ignore_ascii_case(accepted))
        })
}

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
        if is_enabled(value) {
            Self::On
        } else {
            Self::Off
        }
    }

    /// Whether passages are returned.
    #[must_use]
    pub const fn returns_excerpts(self) -> bool {
        matches!(self, Self::On)
    }
}

/// Whether the MCP server may add to the request queue.
///
/// Off by default, and a separate decision from configuring the queue: the
/// server then only reads it. With it on, the server offers the one tool that
/// writes the local queue file (never the Wiki database), and `server_info`
/// says so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QueueWriteSetting {
    /// The queue is only read. The default.
    #[default]
    Off,
    /// A client may add requests to the queue.
    On,
}

impl QueueWriteSetting {
    /// The setting a variable's value asks for; anything unrecognised is off.
    fn from_env_value(value: Option<&OsStr>) -> Self {
        if is_enabled(value) {
            Self::On
        } else {
            Self::Off
        }
    }

    /// Whether a client may add to the queue.
    #[must_use]
    pub const fn allows_requests(self) -> bool {
        matches!(self, Self::On)
    }
}

/// The Wiki database and request queue the server reads, if configured,
/// whether it may return passages of Wiki text and whether it may add to the
/// queue.
#[derive(Clone)]
pub struct LocalWikiSource {
    database: Option<PathBuf>,
    queue: Option<PathBuf>,
    excerpts: ExcerptSetting,
    queue_writes: QueueWriteSetting,
}

/// Prints only whether each file is configured: the paths are personal.
impl fmt::Debug for LocalWikiSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalWikiSource")
            .field("configured", &self.database.is_some())
            .field("queue_configured", &self.queue.is_some())
            .field("excerpts", &self.excerpts)
            .field("queue_writes", &self.queue_writes)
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
            queue: None,
            excerpts: ExcerptSetting::Off,
            queue_writes: QueueWriteSetting::Off,
        }
    }

    /// A source with nothing configured: the Wiki tools report that.
    #[must_use]
    pub const fn unconfigured() -> Self {
        Self {
            database: None,
            queue: None,
            excerpts: ExcerptSetting::Off,
            queue_writes: QueueWriteSetting::Off,
        }
    }

    /// Sets whether the tools return passages of Wiki text.
    #[must_use]
    pub const fn with_excerpts(mut self, excerpts: ExcerptSetting) -> Self {
        self.excerpts = excerpts;
        self
    }

    /// Sets whether a client may add to the request queue.
    #[must_use]
    pub const fn with_queue_writes(mut self, queue_writes: QueueWriteSetting) -> Self {
        self.queue_writes = queue_writes;
        self
    }

    /// Sets the request queue file. It is only read unless
    /// [`with_queue_writes`](Self::with_queue_writes) allows requests.
    #[must_use]
    pub fn with_queue(mut self, queue: PathBuf) -> Self {
        self.queue = Some(queue);
        self
    }

    /// Whether the tools return passages of Wiki text.
    #[must_use]
    pub const fn excerpts(&self) -> ExcerptSetting {
        self.excerpts
    }

    /// Whether a client may add to the request queue.
    #[must_use]
    pub const fn queue_writes(&self) -> QueueWriteSetting {
        self.queue_writes
    }

    fn from_env_value(value: Option<OsString>) -> Self {
        match value {
            Some(path) if !path.is_empty() => Self::new(PathBuf::from(path)),
            _ => Self::unconfigured(),
        }
    }

    /// Builds the source from [`DATABASE_ENV`] and [`QUEUE_ENV`] (unset or
    /// empty means not configured), and [`EXCERPTS_ENV`] and
    /// [`QUEUE_WRITES_ENV`] (each off unless set to a true value).
    #[must_use]
    pub fn from_env() -> Self {
        let source = Self::from_env_value(std::env::var_os(DATABASE_ENV)).with_excerpts(
            ExcerptSetting::from_env_value(std::env::var_os(EXCERPTS_ENV).as_deref()),
        );
        source
            .with_queue_value(std::env::var_os(QUEUE_ENV))
            .with_queue_writes(QueueWriteSetting::from_env_value(
                std::env::var_os(QUEUE_WRITES_ENV).as_deref(),
            ))
    }

    fn with_queue_value(self, value: Option<OsString>) -> Self {
        match value {
            Some(path) if !path.is_empty() => self.with_queue(PathBuf::from(path)),
            _ => self,
        }
    }

    /// The queue to read for `site`, or `None` unless both the database and the
    /// queue file are configured. The database names which source the queue
    /// belongs to.
    #[must_use]
    pub fn queue_request(&self, site: Option<String>) -> Option<ReadRequest> {
        self.queue_target(site).map(|target| ReadRequest { target })
    }

    /// The request to add `titles` for `site`, or `None` unless queue writes
    /// are on and both the database and the queue file are configured. The
    /// setting is checked here, where the request is made, so a write cannot
    /// be built while it is off.
    #[must_use]
    pub fn add_request(
        &self,
        site: Option<String>,
        titles: Vec<String>,
        motive: Motive,
    ) -> Option<AddRequest> {
        if !self.queue_writes.allows_requests() {
            return None;
        }
        let target = self.queue_target(site)?;
        Some(AddRequest {
            target,
            titles,
            motive,
        })
    }

    /// Whether a request could be added: queue writes are on and both the
    /// database and the queue file are configured.
    #[must_use]
    pub fn can_add_requests(&self) -> bool {
        self.queue_writes.allows_requests() && self.queue_target(None).is_some()
    }

    fn queue_target(&self, site: Option<String>) -> Option<QueueTarget> {
        let corpus = self.corpus(site)?;
        let queue = self.queue.clone()?;
        Some(QueueTarget { queue, corpus })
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
    fn the_queue_needs_both_the_database_and_its_own_file() {
        let queue = || Some(OsString::from("queue.sqlite"));
        let only_database = LocalWikiSource::new(PathBuf::from("wiki.sqlite"));
        assert!(only_database.queue_request(None).is_none());

        let only_queue = LocalWikiSource::unconfigured().with_queue_value(queue());
        assert!(only_queue.queue_request(None).is_none());

        let both = LocalWikiSource::new(PathBuf::from("wiki.sqlite")).with_queue_value(queue());
        let request = both.queue_request(Some("Example".to_owned())).unwrap();
        assert_eq!(request.target.queue, PathBuf::from("queue.sqlite"));
        assert_eq!(request.target.corpus.database, PathBuf::from("wiki.sqlite"));
        assert_eq!(request.target.corpus.site.as_deref(), Some("Example"));

        for empty in [None, Some(OsString::new())] {
            let source = LocalWikiSource::new(PathBuf::from("wiki.sqlite")).with_queue_value(empty);
            assert!(source.queue_request(None).is_none());
        }
    }

    #[test]
    fn queue_writes_are_off_unless_the_variable_says_on() {
        for on in ["1", "true", "TRUE", "On", " yes "] {
            let setting = QueueWriteSetting::from_env_value(Some(OsStr::new(on)));
            assert_eq!(setting, QueueWriteSetting::On, "{on:?}");
        }
        for off in ["", "0", "false", "off", "no", "2", "enabled", "ontrue"] {
            let setting = QueueWriteSetting::from_env_value(Some(OsStr::new(off)));
            assert_eq!(setting, QueueWriteSetting::Off, "{off:?}");
        }
        assert_eq!(
            QueueWriteSetting::from_env_value(None),
            QueueWriteSetting::Off
        );
    }

    fn motive() -> Motive {
        Motive {
            reason: "a note".to_owned(),
            priority: None,
        }
    }

    #[test]
    fn configuring_the_queue_does_not_allow_requests() {
        let source = LocalWikiSource::new(PathBuf::from("wiki.sqlite"))
            .with_queue(PathBuf::from("queue.sqlite"));
        assert!(!source.queue_writes().allows_requests());
        assert!(source.queue_request(None).is_some());
        assert!(
            source
                .add_request(None, vec!["Bank".to_owned()], motive())
                .is_none()
        );
    }

    #[test]
    fn a_request_needs_the_setting_the_database_and_the_queue() {
        let on = QueueWriteSetting::On;
        let titles = || vec!["Bank".to_owned()];
        let only_setting = LocalWikiSource::unconfigured().with_queue_writes(on);
        assert!(only_setting.add_request(None, titles(), motive()).is_none());

        let no_queue = LocalWikiSource::new(PathBuf::from("wiki.sqlite")).with_queue_writes(on);
        assert!(no_queue.add_request(None, titles(), motive()).is_none());

        let ready = LocalWikiSource::new(PathBuf::from("wiki.sqlite"))
            .with_queue(PathBuf::from("queue.sqlite"))
            .with_queue_writes(on);
        let request = ready
            .add_request(Some("Example".to_owned()), titles(), motive())
            .unwrap();
        assert_eq!(request.titles, titles());
        assert_eq!(request.target.queue, PathBuf::from("queue.sqlite"));
        assert_eq!(request.target.corpus.site.as_deref(), Some("Example"));
    }

    #[test]
    fn requests_can_be_added_only_with_the_setting_the_database_and_the_queue() {
        let on = QueueWriteSetting::On;
        let database = || LocalWikiSource::new(PathBuf::from("wiki.sqlite"));
        let queue = || PathBuf::from("queue.sqlite");
        assert!(!LocalWikiSource::unconfigured().can_add_requests());
        assert!(
            !LocalWikiSource::unconfigured()
                .with_queue_writes(on)
                .can_add_requests()
        );
        assert!(!database().with_queue_writes(on).can_add_requests());
        assert!(!database().with_queue(queue()).can_add_requests());
        assert!(
            database()
                .with_queue(queue())
                .with_queue_writes(on)
                .can_add_requests()
        );
    }

    #[test]
    fn debug_output_does_not_contain_the_paths() {
        let text = format!(
            "{:?}",
            LocalWikiSource::new(PathBuf::from("private-name.sqlite"))
                .with_queue(PathBuf::from("private-queue.sqlite"))
        );
        assert!(!text.contains("private-"), "{text}");
        assert!(text.contains("configured: true"), "{text}");
        assert!(text.contains("queue_configured: true"), "{text}");
    }
}
