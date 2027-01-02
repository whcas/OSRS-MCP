//! Every kind of typed read failure, for every tool and source. The whole
//! result is compared, so no path, file content or operating system message
//! can appear in it.

use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;

use character_data::{DataSyncSource, LocalExportSource};
use mcp_tool_contract_testkit::{VERSIONS, negotiated, tool_error, wire_result};
use serde_json::{Value, json};

use super::{Directories, Sources, connect};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// One tool reading one file.
struct Reader {
    tool: &'static str,
    arguments: Option<&'static str>,
    file: &'static str,
    /// The largest file the reader accepts, in bytes.
    limit: u64,
}

impl Reader {
    const fn new(tool: &'static str, file: &'static str, limit: u64) -> Self {
        Self {
            tool,
            arguments: None,
            file,
            limit,
        }
    }

    fn reads_data_sync(&self) -> bool {
        self.file == "progress.json"
    }

    fn arguments(&self) -> serde_json::Result<Option<Value>> {
        self.arguments.map(serde_json::from_str).transpose()
    }

    /// Where this reader looks for its file.
    fn path(&self, directories: &Directories) -> PathBuf {
        let directory = if self.reads_data_sync() {
            &directories.data_sync
        } else {
            &directories.export
        };
        directory.path().join(self.file)
    }
}

const READERS: [Reader; 8] = [
    Reader::new("character_summary", "character.json", 256 * KIB),
    Reader::new("bank_contents", "bank.json", 4 * MIB),
    Reader::new("equipment_contents", "equipment.json", 4 * MIB),
    Reader::new("inventory_contents", "inventory.json", 4 * MIB),
    Reader::new("quest_status", "quests.json", MIB),
    Reader {
        arguments: Some(r#"{"source":"character_exporter"}"#),
        ..Reader::new("diary_status", "diaries.json", 2 * MIB)
    },
    Reader {
        arguments: Some(r#"{"source":"osrs_data_sync"}"#),
        ..Reader::new("diary_status", "progress.json", MIB)
    },
    Reader::new("combat_achievements", "progress.json", MIB),
];

/// The failure's JSON text, with the fields in the order they are sent.
fn failure(status: &str, message: &str) -> String {
    format!(r#"{{"status":"{status}","message":{}}}"#, json!(message))
}

fn unreadable(message: &str, reason: &str) -> String {
    let base = failure("unreadable", message);
    format!(r#"{},"reason":"{reason}"}}"#, base.trim_end_matches('}'))
}

fn invalid_export(message: &str, retryable: bool, detail: Option<&str>) -> String {
    let base = failure("invalid_export", message);
    let detail = detail.map_or_else(String::new, |text| format!(r#","detail":{}"#, json!(text)));
    format!(
        r#"{},"retryable":{retryable}{detail}}}"#,
        base.trim_end_matches('}')
    )
}

/// Calls every reader and expects `expected` for it, as a tool error.
async fn assert_failures(
    sources: impl Fn() -> Sources,
    readers: &[Reader],
    expected: impl Fn(&Reader) -> String,
) -> Result<(), Box<dyn Error>> {
    for version in VERSIONS {
        let client = connect(sources(), &version).await?;
        for reader in readers {
            let arguments = reader.arguments()?;
            assert_eq!(
                wire_result(&client, reader.tool, arguments.as_ref()).await?,
                negotiated(tool_error(&expected(reader)), &version),
                "{version:?} {} {}",
                reader.tool,
                reader.file
            );
        }
        client.close().await?;
    }
    Ok(())
}

fn not_configured(reader: &Reader) -> String {
    let message = if reader.reads_data_sync() {
        "No OSRS Data Sync directory is configured. Set OSRS_MCP_DATA_SYNC_DIR to the \
         account's OSRS Data Sync folder in the server configuration."
    } else {
        "No RuneLite export directory is configured. Set OSRS_MCP_RUNELITE_EXPORT_DIR to \
         the account's Character Exporter folder in the server configuration."
    };
    failure("not_configured", message)
}

#[tokio::test]
async fn an_unconfigured_source_names_its_setting() {
    assert_failures(Sources::default, &READERS, not_configured)
        .await
        .unwrap();
}

// The other source is readable, so a substitute would succeed.
#[tokio::test]
async fn an_unconfigured_source_is_never_replaced_by_the_other_one() {
    let directories = Directories::synthetic().unwrap();
    let (data_sync_readers, export_readers): (Vec<_>, Vec<_>) =
        READERS.into_iter().partition(Reader::reads_data_sync);

    let only_export = || Sources {
        export: directories.export_source(),
        ..Sources::default()
    };
    assert_failures(only_export, &data_sync_readers, not_configured)
        .await
        .unwrap();

    let only_data_sync = || Sources {
        data_sync: directories.data_sync_source(),
        ..Sources::default()
    };
    assert_failures(only_data_sync, &export_readers, not_configured)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_missing_directory_is_unavailable() {
    let directories = Directories::empty().unwrap();
    let sources = || Sources {
        export: LocalExportSource::new(directories.export.path().join("absent")),
        data_sync: DataSyncSource::new(directories.data_sync.path().join("absent")),
    };

    assert_failures(sources, &READERS, |_| {
        failure(
            "directory_unavailable",
            "The configured export directory does not exist or is not a directory.",
        )
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_missing_file_is_named() {
    let directories = Directories::empty().unwrap();

    assert_failures(
        || directories.sources(),
        &READERS,
        |reader| {
            failure(
                "file_not_found",
                &format!(
                    "The export directory has no {}. The exporter plugin may not have written \
                     it yet.",
                    reader.file
                ),
            )
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_directory_in_place_of_the_file_is_not_a_regular_file() {
    let directories = Directories::empty().unwrap();
    for reader in &READERS {
        let path = reader.path(&directories);
        if !path.exists() {
            fs::create_dir(path).unwrap();
        }
    }

    assert_failures(
        || directories.sources(),
        &READERS,
        |reader| {
            unreadable(
                &format!("{} is not a regular file.", reader.file),
                "not_a_regular_file",
            )
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_file_over_the_limit_is_too_large() {
    for reader in READERS {
        let directories = Directories::empty().unwrap();
        let file = fs::File::create(reader.path(&directories)).unwrap();
        file.set_len(reader.limit + 1).unwrap();

        assert_failures(
            || directories.sources(),
            std::slice::from_ref(&reader),
            |reader| {
                unreadable(
                    &format!("{} is larger than the size this server reads.", reader.file),
                    "too_large",
                )
            },
        )
        .await
        .unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_the_system_refuses_is_permission_denied() {
    use std::os::unix::fs::PermissionsExt;

    let directories = Directories::synthetic().unwrap();
    for reader in &READERS {
        fs::set_permissions(reader.path(&directories), fs::Permissions::from_mode(0o000)).unwrap();
    }
    // A privileged user can open the file anyway, so there is nothing to test.
    if fs::File::open(READERS[0].path(&directories)).is_ok() {
        return;
    }

    assert_failures(
        || directories.sources(),
        &READERS,
        |reader| {
            unreadable(
                &format!("The operating system refused access to {}.", reader.file),
                "permission_denied",
            )
        },
    )
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn another_read_failure_is_an_io_error() {
    let directories = Directories::empty().unwrap();
    for reader in &READERS {
        let path = reader.path(&directories);
        if path.symlink_metadata().is_err() {
            // A link to itself cannot be followed.
            std::os::unix::fs::symlink(reader.file, path).unwrap();
        }
    }

    assert_failures(
        || directories.sources(),
        &READERS,
        |reader| unreadable(&format!("{} could not be read.", reader.file), "io_error"),
    )
    .await
    .unwrap();
}

fn write_every_file(content: &str) -> io::Result<Directories> {
    let directories = Directories::empty()?;
    for reader in &READERS {
        fs::write(reader.path(&directories), content)?;
    }
    Ok(directories)
}

#[tokio::test]
async fn an_unacceptable_file_is_an_invalid_export() {
    let directories = write_every_file("not json PRIVATE-MARKER").unwrap();

    assert_failures(
        || directories.sources(),
        &READERS,
        |reader| {
            invalid_export(
                &format!("{} is not an acceptable export.", reader.file),
                false,
                Some("export is not valid JSON"),
            )
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_file_that_ends_early_is_retryable() {
    let directories = write_every_file(r#"{"exported_at":"2026-01-01T12:00:00Z","#).unwrap();

    assert_failures(
        || directories.sources(),
        &READERS,
        |reader| {
            invalid_export(
                &format!(
                    "{} ended unexpectedly. This may be a write in progress, so reading again \
                     shortly may help, but that is not certain.",
                    reader.file
                ),
                true,
                Some("export ended unexpectedly (a write may be in progress)"),
            )
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_snapshot_with_too_many_rows_for_an_unpaged_tool_is_refused_whole() {
    let directories = Directories::empty().unwrap();
    let readers = [
        (Reader::new("equipment_contents", "equipment.json", 0), 64),
        (Reader::new("inventory_contents", "inventory.json", 0), 28),
    ];
    for (reader, bound) in readers {
        let rows: Vec<Value> = (0..=bound)
            .map(|slot| json!({ "slot": slot, "id": 1, "quantity": 1 }))
            .collect();
        let export = json!({
            "exported_at": "2026-01-01T12:00:00Z",
            "kind": reader.file.trim_end_matches(".json"),
            "item_count": rows.len(),
            "items": rows,
        });
        fs::write(reader.path(&directories), export.to_string()).unwrap();

        assert_failures(
            || directories.sources(),
            std::slice::from_ref(&reader),
            |reader| {
                invalid_export(
                    &format!(
                        "{} lists more rows than this tool can return in one piece (at most \
                         {bound}), and the tool does not return a partial list.",
                        reader.file
                    ),
                    false,
                    None,
                )
            },
        )
        .await
        .unwrap();
    }
}
