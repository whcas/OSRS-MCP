//! Where the account exports are, as the environment describes it. An unset or
//! empty variable means not configured; any other value is the directory. The
//! path is not checked here.

use std::ffi::OsString;
use std::path::PathBuf;

use character_data::{DataSyncSource, LocalExportSource};

/// Environment variable naming the account's Character Exporter directory,
/// the one that contains `character.json`.
const EXPORT_DIR_VAR: &str = "OSRS_MCP_RUNELITE_EXPORT_DIR";

/// Environment variable naming the account's OSRS Data Sync directory, the
/// one that contains `progress.json`.
const DATA_SYNC_DIR_VAR: &str = "OSRS_MCP_DATA_SYNC_DIR";

/// The Character Exporter source the process environment describes.
#[must_use]
pub fn export_source() -> LocalExportSource {
    export_source_from(std::env::var_os(EXPORT_DIR_VAR))
}

/// The OSRS Data Sync source the process environment describes.
#[must_use]
pub fn data_sync_source() -> DataSyncSource {
    data_sync_source_from(std::env::var_os(DATA_SYNC_DIR_VAR))
}

fn export_source_from(value: Option<OsString>) -> LocalExportSource {
    directory(value).map_or_else(LocalExportSource::unconfigured, LocalExportSource::new)
}

fn data_sync_source_from(value: Option<OsString>) -> DataSyncSource {
    directory(value).map_or_else(DataSyncSource::unconfigured, DataSyncSource::new)
}

fn directory(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|path| !path.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use character_data::{CHARACTER_FILE_NAME, DATA_SYNC_PROGRESS_FILE_NAME, ExportReadError};
    use tempfile::TempDir;

    use super::*;

    const SYNTHETIC_EXPORT: &[u8] = include_bytes!(
        "../../crates/character-data/tests/fixtures/runelite_export/character.synthetic.json"
    );
    const SYNTHETIC_PROGRESS: &[u8] = include_bytes!(
        "../../crates/character-data/tests/fixtures/data_sync/progress.synthetic.json"
    );

    fn new_dir() -> TempDir {
        TempDir::with_prefix("osrs-mcp-source-").unwrap()
    }

    #[test]
    fn an_unset_or_empty_variable_means_not_configured() {
        for value in [None, Some(OsString::new())] {
            let source = export_source_from(value);
            assert_eq!(source.read_character(), Err(ExportReadError::NotConfigured));
        }
    }

    #[test]
    fn a_non_empty_variable_names_the_directory_to_read() {
        let dir = new_dir();
        fs::write(dir.path().join(CHARACTER_FILE_NAME), SYNTHETIC_EXPORT).unwrap();

        let source = export_source_from(Some(dir.path().as_os_str().to_owned()));

        assert!(source.read_character().is_ok());
    }

    #[test]
    fn an_unset_or_empty_data_sync_variable_means_not_configured() {
        for value in [None, Some(OsString::new())] {
            let source = data_sync_source_from(value);
            assert!(!source.is_configured());
            assert_eq!(source.read_diaries(), Err(ExportReadError::NotConfigured));
        }
    }

    #[test]
    fn a_non_empty_data_sync_variable_names_the_directory_to_read() {
        let dir = new_dir();
        fs::write(
            dir.path().join(DATA_SYNC_PROGRESS_FILE_NAME),
            SYNTHETIC_PROGRESS,
        )
        .unwrap();

        let source = data_sync_source_from(Some(dir.path().as_os_str().to_owned()));

        assert!(source.is_configured());
        assert!(source.read_diaries().is_ok());
    }
}
