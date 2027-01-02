//! Where local usage metrics are kept, and whether the server records them.
//!
//! The application decides both. The usage-metrics library takes a path from
//! its caller and reads neither the environment nor the home directory.

use std::ffi::OsStr;
use std::path::PathBuf;

/// Set to exactly `0` in the server's environment to stop recording.
const DISABLE_VARIABLE: &str = "OSRS_MCP_METRICS";

/// Shared by the CLI and server. Never fall back to the working directory.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    std::env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join(".osrs-mcp/metrics.sqlite3"))
}

/// Whether the server records completed tool calls. The CLI reads and clears
/// history whatever this says.
#[must_use]
pub(crate) fn recording_enabled() -> bool {
    is_enabled(std::env::var_os(DISABLE_VARIABLE).as_deref())
}

/// Only exactly `0` turns recording off. Other values, including `false`, do not.
fn is_enabled(value: Option<&OsStr>) -> bool {
    value != Some(OsStr::new("0"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exactly_zero_turns_recording_off() {
        assert!(is_enabled(None));
        for value in ["1", "", "00", " 0", "0 ", "false"] {
            assert!(is_enabled(Some(OsStr::new(value))), "{value:?}");
        }
        assert!(!is_enabled(Some(OsStr::new("0"))));
    }
}
