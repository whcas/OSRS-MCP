//! Where the gap report file is and whether the MCP server may write it: the
//! same file the command line reads, found through
//! [`GAP_REPORTS_ENV`](super::commands::GAP_REPORTS_ENV).

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use super::commands::GAP_REPORTS_ENV;
use crate::wiki::is_enabled;

/// Set to `0` to disable all MCP gap reports, including Wiki page requests.
pub const GAP_REPORT_WRITES_ENV: &str = "OSRS_MCP_GAP_REPORT_WRITES";

/// Whether the MCP server may record reports with a configured destination.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GapReportSetting {
    /// No report is recorded and the tool is not offered.
    Off,
    #[default]
    /// A client may record reports.
    On,
}

impl GapReportSetting {
    fn from_env_value(value: Option<&OsStr>) -> Self {
        if value.is_none() || is_enabled(value) {
            Self::On
        } else {
            Self::Off
        }
    }

    /// Whether a client may record reports.
    #[must_use]
    pub const fn allows_reports(self) -> bool {
        matches!(self, Self::On)
    }
}

/// The report file, if configured, and whether the MCP server may write it.
#[derive(Clone, Default)]
pub struct GapReportSource {
    reports: Option<PathBuf>,
    writes: GapReportSetting,
}

/// Prints only whether the file is configured: the path is personal.
impl fmt::Debug for GapReportSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GapReportSource")
            .field("configured", &self.reports.is_some())
            .field("writes", &self.writes)
            .finish()
    }
}

impl GapReportSource {
    /// No report file. A configured Wiki queue may still accept missing pages.
    #[must_use]
    pub const fn unconfigured() -> Self {
        Self {
            reports: None,
            writes: GapReportSetting::On,
        }
    }

    /// Use `reports` for local gap reports. The file is opened only on a write.
    #[must_use]
    pub const fn new(reports: PathBuf) -> Self {
        Self {
            reports: Some(reports),
            writes: GapReportSetting::On,
        }
    }

    /// Sets whether a client may record reports.
    #[must_use]
    pub const fn with_writes(mut self, writes: GapReportSetting) -> Self {
        self.writes = writes;
        self
    }

    /// Whether a client may record reports.
    #[must_use]
    pub const fn writes(&self) -> GapReportSetting {
        self.writes
    }

    /// Builds the source from [`GAP_REPORTS_ENV`] (unset or empty means not
    /// configured). An absent [`GAP_REPORT_WRITES_ENV`] allows writes. When set,
    /// only `1`, `true`, `on` or `yes` (case insensitive) allow them.
    #[must_use]
    pub fn from_env() -> Self {
        let source = match std::env::var_os(GAP_REPORTS_ENV) {
            Some(path) if !path.is_empty() => Self::new(PathBuf::from(path)),
            _ => Self::unconfigured(),
        };
        source.with_writes(GapReportSetting::from_env_value(
            std::env::var_os(GAP_REPORT_WRITES_ENV).as_deref(),
        ))
    }

    /// The file to record into, or `None` unless writes are on and a file is
    /// configured. The setting is checked here, where a write is prepared, so a
    /// write cannot be built while it is off.
    #[must_use]
    pub fn writable_reports(&self) -> Option<&Path> {
        if self.writes.allows_reports() {
            self.reports.as_deref()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_default_on_and_reject_unknown_settings() {
        for on in ["1", "true", "TRUE", "on", "Yes", " yes "] {
            let setting = GapReportSetting::from_env_value(Some(OsStr::new(on)));
            assert_eq!(setting, GapReportSetting::On, "{on:?}");
        }
        for off in ["", "0", "false", "off", "no", "2", "enabled"] {
            let setting = GapReportSetting::from_env_value(Some(OsStr::new(off)));
            assert_eq!(setting, GapReportSetting::Off, "{off:?}");
        }
        assert_eq!(GapReportSetting::from_env_value(None), GapReportSetting::On);
    }

    #[test]
    fn a_file_is_writable_only_when_configured_and_enabled() {
        let file = PathBuf::from("gaps.sqlite");
        let configured = GapReportSource::new(file.clone());
        assert_eq!(configured.writable_reports(), Some(file.as_path()));
        let disabled = configured.with_writes(GapReportSetting::Off);
        assert_eq!(disabled.writable_reports(), None);
        assert_eq!(
            GapReportSource::unconfigured()
                .with_writes(GapReportSetting::On)
                .writable_reports(),
            None
        );
    }

    #[test]
    fn debug_shows_whether_a_file_is_configured_and_never_the_path() {
        let source = GapReportSource::new(PathBuf::from("/private/gaps.sqlite"));
        let text = format!("{source:?}");
        assert!(text.contains("configured: true"));
        assert!(!text.contains("private"));
    }
}
