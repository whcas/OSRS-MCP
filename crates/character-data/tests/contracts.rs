//! The public contract of `character-data`: the `character.json` importer
//! against the full synthetic fixture, and what the two bounded sources read
//! and reveal. Focused parsing, validation and error tests live next to the
//! implementation. No authentic export is read by any test here.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use character_data::{
    CharacterParseError, ContainerKind, DataSyncSource, ExportReadError, LocalExportSource,
    MAX_CHARACTER_EXPORT_BYTES, MAX_CONTAINER_EXPORT_BYTES, MAX_DATA_SYNC_PROGRESS_BYTES,
    MAX_DIARY_EXPORT_BYTES, MAX_QUEST_EXPORT_BYTES, Skill, parse_character_export,
};
use tempfile::TempDir;

const SYNTHETIC: &[u8] = include_bytes!("fixtures/runelite_export/character.synthetic.json");

/// Every file a source reads, with its synthetic content.
const FILES: [(&str, &[u8]); 7] = [
    ("character.json", SYNTHETIC),
    (
        "bank.json",
        include_bytes!("fixtures/runelite_export/bank.synthetic.json"),
    ),
    (
        "inventory.json",
        include_bytes!("fixtures/runelite_export/inventory.synthetic.json"),
    ),
    (
        "equipment.json",
        include_bytes!("fixtures/runelite_export/equipment.synthetic.json"),
    ),
    (
        "quests.json",
        include_bytes!("fixtures/runelite_export/quests.synthetic.json"),
    ),
    (
        "diaries.json",
        include_bytes!("fixtures/runelite_export/diaries.synthetic.json"),
    ),
    (
        "progress.json",
        include_bytes!("fixtures/data_sync/progress.synthetic.json"),
    ),
];

#[test]
fn the_synthetic_fixture_parses_into_levels_and_experience() {
    let export = parse_character_export(SYNTHETIC).expect("synthetic fixture is valid");

    assert_eq!(export.skills().len(), 24);
    let attack = export.skill(&Skill::Attack).expect("attack present");
    assert_eq!((attack.real_level, attack.experience), (40, 37_224));
    let mining = export.skill(&Skill::Mining).expect("mining present");
    assert_eq!((mining.real_level, mining.experience), (99, 13_034_431));
    assert!(export.skill(&Skill::Sailing).is_some());
    assert_eq!(export.warnings(), []);
    assert_eq!(export.plugin_version(), Some("0.6.0"));
}

#[test]
fn the_export_time_keeps_its_original_text_and_a_parsed_instant() {
    let export = parse_character_export(SYNTHETIC).expect("valid");
    let at = export.exported_at();
    assert_eq!(at.text(), "2026-01-01T12:00:00.123456Z");
    assert_eq!(at.timestamp().as_second(), 1_767_268_800);
    assert_eq!(at.timestamp().subsec_nanosecond(), 123_456_000);
}

#[test]
fn identifiers_are_not_retained_in_the_parsed_value() {
    let export = parse_character_export(SYNTHETIC).expect("valid");
    let debug = format!("{export:?}");
    assert!(!debug.contains("Synthetic Account"));
    assert!(!debug.contains("synthetic-session"));
}

#[test]
fn a_half_written_fixture_is_reported_as_truncated_and_retryable() {
    let half = &SYNTHETIC[..SYNTHETIC.len() / 2];
    let err = parse_character_export(half).unwrap_err();
    assert_eq!(err, CharacterParseError::Truncated);
    assert!(err.is_transient());
}

type Read = Result<(), ExportReadError>;

/// Every read both sources offer, from `directory`.
fn read_everything(directory: &Path) -> [(&'static str, Read); 8] {
    let export = LocalExportSource::new(directory.to_path_buf());
    let data_sync = DataSyncSource::new(directory.to_path_buf());
    read_all(&export, &data_sync)
}

fn read_all(export: &LocalExportSource, data_sync: &DataSyncSource) -> [(&'static str, Read); 8] {
    let container = |kind| export.read_container(kind).map(drop);
    [
        ("character.json", export.read_character().map(drop)),
        ("bank.json", container(ContainerKind::Bank)),
        ("inventory.json", container(ContainerKind::Inventory)),
        ("equipment.json", container(ContainerKind::Equipment)),
        ("quests.json", export.read_quests().map(drop)),
        ("diaries.json", export.read_diaries().map(drop)),
        ("progress.json", data_sync.read_diaries().map(drop)),
        (
            "progress.json",
            data_sync.read_combat_achievements().map(drop),
        ),
    ]
}

fn snapshot(directory: &Path) -> io::Result<BTreeMap<String, Vec<u8>>> {
    fs::read_dir(directory)?
        .map(|entry| {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            Ok((name, fs::read(entry.path())?))
        })
        .collect()
}

fn directory_with_every_file() -> io::Result<TempDir> {
    let directory = TempDir::with_prefix("osrs-mcp-private-")?;
    for (file, content) in FILES {
        fs::write(directory.path().join(file), content)?;
    }
    Ok(directory)
}

#[test]
fn every_dataset_is_read_from_its_fixed_file_and_nothing_is_written() {
    let directory = directory_with_every_file().unwrap();
    let before = snapshot(directory.path()).unwrap();

    for (file, read) in read_everything(directory.path()) {
        assert_eq!(read, Ok(()), "{file}");
    }

    assert_eq!(snapshot(directory.path()).unwrap(), before);
}

#[test]
fn an_unconfigured_source_and_a_missing_file_are_errors_not_empty_results() {
    let unconfigured = read_all(
        &LocalExportSource::unconfigured(),
        &DataSyncSource::unconfigured(),
    );
    for (file, read) in unconfigured {
        assert_eq!(read, Err(ExportReadError::NotConfigured), "{file}");
    }

    let empty = TempDir::new().unwrap();
    for (file, read) in read_everything(empty.path()) {
        assert_eq!(read, Err(ExportReadError::FileNotFound), "{file}");
    }
    for (file, read) in read_everything(&empty.path().join("absent")) {
        assert_eq!(read, Err(ExportReadError::DirectoryUnavailable), "{file}");
    }
}

#[test]
fn each_file_is_refused_one_byte_past_its_own_limit() {
    let bytes = |limit: usize| u64::try_from(limit).unwrap();
    let limits = [
        ("character.json", MAX_CHARACTER_EXPORT_BYTES),
        ("bank.json", bytes(MAX_CONTAINER_EXPORT_BYTES)),
        ("inventory.json", bytes(MAX_CONTAINER_EXPORT_BYTES)),
        ("equipment.json", bytes(MAX_CONTAINER_EXPORT_BYTES)),
        ("quests.json", bytes(MAX_QUEST_EXPORT_BYTES)),
        ("diaries.json", bytes(MAX_DIARY_EXPORT_BYTES)),
        ("progress.json", bytes(MAX_DATA_SYNC_PROGRESS_BYTES)),
    ];
    for (file, limit) in limits {
        let directory = TempDir::new().unwrap();
        let created = fs::File::create(directory.path().join(file)).unwrap();
        created.set_len(limit + 1).unwrap();

        for (read_file, read) in read_everything(directory.path()) {
            if read_file == file {
                assert_eq!(read, Err(ExportReadError::TooLarge { limit }), "{file}");
            }
        }
    }
}

#[test]
fn errors_and_debug_output_reveal_no_path_or_file_content() {
    let directory = TempDir::with_prefix("osrs-mcp-private-").unwrap();
    for (file, _) in FILES {
        fs::write(directory.path().join(file), br#"{"private-marker": "#).unwrap();
    }
    let export = LocalExportSource::new(directory.path().to_path_buf());
    let data_sync = DataSyncSource::new(directory.path().to_path_buf());

    let reads = read_all(&export, &data_sync);
    let text = format!("{export:?} {data_sync:?} {reads:?}");

    for (file, read) in reads {
        let error = read.unwrap_err();
        assert!(error.is_transient(), "{file}");
        let chain = std::error::Error::source(&error).map(ToString::to_string);
        let message = format!("{error} {chain:?}");
        assert!(!message.contains("private"), "{file}: {message}");
    }
    assert!(!text.contains("private"), "{text}");
}
