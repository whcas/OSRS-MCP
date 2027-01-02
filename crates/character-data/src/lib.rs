//! Reading the local `RuneLite` account exports.
//!
//! Supports `character.json` ([`parse_character_export`]), bank, inventory and
//! equipment exports ([`parse_container_export`]), `quests.json`
//! ([`parse_quest_export`]) and diary progress ([`parse_diary_export`]) from the
//! Character State Exporter plugin. The formats are recorded in `docs/research/`.
//! The OSRS Data Sync plugin's `progress.json` is read separately
//! ([`DataSyncSource`], [`parse_data_sync_diaries`]); its format is described in
//! `docs/local-exports.md`.
//!
//! The parsers read bytes they are given. They perform no file or network I/O
//! and have no knowledge of where exports live, so they work on synthetic
//! fixtures and on authentic exports alike. [`LocalExportSource`] and
//! [`DataSyncSource`] are the separate, bounded, read-only readers that supply
//! those bytes from a configured directory.

// Nested so that the parsers' shared helpers are visible to each other only.
mod runelite;

pub use runelite::*;
