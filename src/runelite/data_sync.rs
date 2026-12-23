//! Parsing of OSRS Data Sync's `progress.json`.
//!
//! OSRS Data Sync is a separate `RuneLite` plugin from Character Exporter. Its
//! `progress.json` holds several datasets; each is parsed by its own function
//! so that a problem in one never blocks another. The file also carries the
//! account's display name (`player`), which is never read: nothing here can
//! return it, and no error mentions it.
//!
//! The file is written atomically, so a half-written file is not expected, but
//! a premature end is still reported as transient, as for every other export.

use std::collections::BTreeMap;

use serde_json::Value;
use thiserror::Error;

use super::envelope::{EnvelopeError, Fields, decode_object, read_timestamp, required};
use super::{DiaryTier, ExportedAt};

/// Largest `progress.json` accepted, in bytes. A real file is tens of
/// kilobytes: quests, skills, diary flags and combat achievement IDs.
pub const MAX_DATA_SYNC_PROGRESS_BYTES: usize = 1024 * 1024;

/// Most completed combat achievement IDs accepted. The game has fewer than
/// 700 tasks and the plugin reads 21 varps of 32 bits.
const MAX_COMBAT_TASK_IDS: usize = 1024;
const MAX_AREAS: usize = 64;
const MAX_TIERS_PER_AREA: usize = 16;
const MAX_TASK_FLAGS_PER_TIER: usize = 128;
const MAX_LABEL_BYTES: usize = 128;

/// One tier as OSRS Data Sync records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSyncDiaryTier {
    complete: bool,
    task_flags: Option<Vec<bool>>,
}

impl DataSyncDiaryTier {
    /// The tier completion flag. For Karamja's Easy, Medium and Hard tiers
    /// the plugin derives it from the individual task flags; for the other
    /// tiers it is the game's own tier-complete variable.
    #[must_use]
    pub const fn complete(&self) -> bool {
        self.complete
    }

    /// One flag per task, in the plugin's task order, or `None` if the file
    /// has no flags for this tier.
    ///
    /// The order follows the OSRS Wiki's task tables, but no task catalogue
    /// in this crate verifies it, so a flag's position must not be read as a
    /// particular task. Counts are independent of the order.
    #[must_use]
    pub fn task_flags(&self) -> Option<&[bool]> {
        self.task_flags.as_deref()
    }
}

/// Tiers recorded for one area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSyncDiaryArea {
    tiers: BTreeMap<DiaryTier, DataSyncDiaryTier>,
}

impl DataSyncDiaryArea {
    /// Recorded tiers. A missing tier is unrecorded.
    #[must_use]
    pub const fn tiers(&self) -> &BTreeMap<DiaryTier, DataSyncDiaryTier> {
        &self.tiers
    }
}

/// A non-fatal finding. Area positions are one-based in lexicographic name order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataSyncDiaryWarning {
    /// An unknown tier was omitted.
    UnknownTier {
        /// Position of the affected area.
        area: usize,
    },
    /// A tier is flagged complete but a task flag is not set.
    CompleteWithIncompleteTask {
        /// Position of the affected area.
        area: usize,
        /// The affected tier.
        tier: DiaryTier,
    },
    /// A tier is flagged incomplete but every task flag is set.
    IncompleteWithAllTasksDone {
        /// Position of the affected area.
        area: usize,
        /// The affected tier.
        tier: DiaryTier,
    },
}

/// Diary observations from one `progress.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSyncDiaries {
    updated: ExportedAt,
    areas: BTreeMap<String, DataSyncDiaryArea>,
    warnings: Vec<DataSyncDiaryWarning>,
}

impl DataSyncDiaries {
    /// The file's `updated` time, which the plugin sets each time it writes
    /// the file.
    #[must_use]
    pub const fn updated(&self) -> &ExportedAt {
        &self.updated
    }

    /// Observed areas by untrusted display name. A missing area is unrecorded.
    #[must_use]
    pub const fn areas(&self) -> &BTreeMap<String, DataSyncDiaryArea> {
        &self.areas
    }

    /// Non-fatal findings in area name order.
    #[must_use]
    pub fn warnings(&self) -> &[DataSyncDiaryWarning] {
        &self.warnings
    }
}

/// Combat achievement progress from one `progress.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSyncCombatAchievements {
    updated: ExportedAt,
    completed_task_ids: Vec<u16>,
}

impl DataSyncCombatAchievements {
    /// The file's `updated` time, which the plugin sets each time it writes
    /// the file.
    #[must_use]
    pub const fn updated(&self) -> &ExportedAt {
        &self.updated
    }

    /// Game task IDs of the completed tasks, ascending and without repeats.
    /// An ID is the number of the completion bit in the game's varps, not a
    /// position in any list.
    #[must_use]
    pub fn completed_task_ids(&self) -> &[u16] {
        &self.completed_task_ids
    }
}

/// Why `progress.json` could not be parsed. Positions are one-based. Errors
/// report static field names and positions without raw input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DataSyncParseError {
    /// The input exceeds the byte limit.
    #[error("progress export exceeds the byte limit")]
    InputTooLarge,
    /// The input ended prematurely.
    #[error("export ended unexpectedly (a write may be in progress)")]
    Truncated,
    /// The input is not valid JSON.
    #[error("export is not valid JSON")]
    InvalidJson,
    /// The top level is not an object.
    #[error("progress export must be an object")]
    UnexpectedShape,
    /// A required field is absent.
    #[error("required field {field} is missing")]
    MissingField {
        /// The field name.
        field: &'static str,
    },
    /// A top-level field or its contents are invalid.
    #[error("field {field} has an invalid value")]
    InvalidField {
        /// The field name.
        field: &'static str,
    },
    /// The area count exceeds the limit.
    #[error("progress export exceeds the area limit")]
    TooManyAreas,
    /// The area name exceeds the byte limit or the area is not an object.
    #[error("diary area {area} is invalid")]
    InvalidArea {
        /// Position of the affected area.
        area: usize,
    },
    /// The area has too many tier keys.
    #[error("diary area {area} exceeds the tier limit")]
    TooManyTiers {
        /// Position of the affected area.
        area: usize,
    },
    /// A tier name exceeds the byte limit.
    #[error("diary tier in area {area} is invalid")]
    InvalidTier {
        /// Position of the affected area.
        area: usize,
    },
    /// A known tier's completion flag is not a boolean.
    #[error("diary area {area} tier {tier:?} flag is invalid")]
    InvalidTierFlag {
        /// Position of the affected area.
        area: usize,
        /// The affected tier.
        tier: DiaryTier,
    },
    /// An area's task flags are not an object of limited size.
    #[error("diary area {area} task flags are invalid")]
    InvalidTaskFlags {
        /// Position of the affected area.
        area: usize,
    },
    /// A known tier's task flags are not a bounded string of `0` and `1`.
    #[error("diary area {area} tier {tier:?} task flags are invalid")]
    InvalidTierTaskFlags {
        /// Position of the affected area.
        area: usize,
        /// The affected tier.
        tier: DiaryTier,
    },
}

impl DataSyncParseError {
    /// Whether retrying shortly may succeed if the export was being written.
    #[must_use]
    pub const fn is_transient(self) -> bool {
        matches!(self, Self::Truncated)
    }
}

impl From<EnvelopeError> for DataSyncParseError {
    fn from(error: EnvelopeError) -> Self {
        match error {
            EnvelopeError::InputTooLarge => Self::InputTooLarge,
            EnvelopeError::Truncated => Self::Truncated,
            EnvelopeError::InvalidJson => Self::InvalidJson,
            EnvelopeError::UnexpectedShape => Self::UnexpectedShape,
            EnvelopeError::MissingField { field } => Self::MissingField { field },
            EnvelopeError::InvalidField { field } => Self::InvalidField { field },
        }
    }
}

/// Parses the diary datasets (`diaries` and `diaryTasks`) of `progress.json`
/// without I/O. Everything else in the file is ignored, including the account
/// name.
///
/// `diaries` is required. `diaryTasks` is optional: without it every tier has
/// no task flags, which is unrecorded rather than "no task done". A region in
/// `diaryTasks` that is not in `diaries` is ignored. Limits are 64 areas, 16
/// tier keys per area, 128 task flags per tier and 128 UTF-8 bytes for area
/// and tier keys.
///
/// # Errors
///
/// Returns [`DataSyncParseError`] on unsupported structure, malformed input or
/// a limit violation. Disagreement between observations is recorded as
/// warnings.
pub fn parse_data_sync_diaries(bytes: &[u8]) -> Result<DataSyncDiaries, DataSyncParseError> {
    let fields = decode_object(bytes, MAX_DATA_SYNC_PROGRESS_BYTES)?;
    let updated = read_timestamp(&fields, "updated")?;
    let diaries = required(&fields, "diaries")?
        .as_object()
        .ok_or(DataSyncParseError::InvalidField { field: "diaries" })?;
    let task_flags = optional_object(&fields, "diaryTasks")?;
    let mut warnings = Vec::new();
    let areas = read_areas(diaries, task_flags, &mut warnings)?;
    Ok(DataSyncDiaries {
        updated,
        areas,
        warnings,
    })
}

/// Parses the combat achievement dataset (`ca`) of `progress.json` without
/// I/O. Everything else in the file is ignored, including the account name.
///
/// `ca` is required: without it combat achievement progress is unavailable,
/// which is different from an empty list (no task completed). It must hold at
/// most 1024 distinct integers from 0 to 65535.
///
/// # Errors
///
/// Returns [`DataSyncParseError`] on unsupported structure, malformed input or
/// a limit violation.
pub fn parse_data_sync_combat_achievements(
    bytes: &[u8],
) -> Result<DataSyncCombatAchievements, DataSyncParseError> {
    let fields = decode_object(bytes, MAX_DATA_SYNC_PROGRESS_BYTES)?;
    let updated = read_timestamp(&fields, "updated")?;
    let invalid = DataSyncParseError::InvalidField { field: "ca" };
    let ids = required(&fields, "ca")?.as_array().ok_or(invalid)?;
    if ids.len() > MAX_COMBAT_TASK_IDS {
        return Err(invalid);
    }
    let mut completed_task_ids = ids
        .iter()
        .map(|id| id.as_u64().and_then(|id| u16::try_from(id).ok()))
        .collect::<Option<Vec<u16>>>()
        .ok_or(invalid)?;
    completed_task_ids.sort_unstable();
    if completed_task_ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid);
    }
    Ok(DataSyncCombatAchievements {
        updated,
        completed_task_ids,
    })
}

/// A field that may be absent or `null`, but is an object when present.
fn optional_object<'a>(
    fields: &'a Fields,
    field: &'static str,
) -> Result<Option<&'a Fields>, DataSyncParseError> {
    match fields.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(object)) => Ok(Some(object)),
        Some(_) => Err(DataSyncParseError::InvalidField { field }),
    }
}

fn read_areas(
    diaries: &Fields,
    task_flags: Option<&Fields>,
    warnings: &mut Vec<DataSyncDiaryWarning>,
) -> Result<BTreeMap<String, DataSyncDiaryArea>, DataSyncParseError> {
    if diaries.len() > MAX_AREAS {
        return Err(DataSyncParseError::TooManyAreas);
    }
    diaries
        .iter()
        .enumerate()
        .map(|(index, (name, value))| {
            let area = index + 1;
            let tier_flags = value
                .as_object()
                .filter(|_| name.len() <= MAX_LABEL_BYTES)
                .ok_or(DataSyncParseError::InvalidArea { area })?;
            let flags = area_task_flags(task_flags, name, area)?;
            let tiers = read_tiers(tier_flags, flags, area, warnings)?;
            Ok((name.clone(), DataSyncDiaryArea { tiers }))
        })
        .collect()
}

/// The task flags recorded for `name`, if the file has any for that area.
fn area_task_flags<'a>(
    task_flags: Option<&'a Fields>,
    name: &str,
    area: usize,
) -> Result<Option<&'a Fields>, DataSyncParseError> {
    let Some(value) = task_flags.and_then(|flags| flags.get(name)) else {
        return Ok(None);
    };
    value
        .as_object()
        .filter(|tiers| tiers.len() <= MAX_TIERS_PER_AREA)
        .map(Some)
        .ok_or(DataSyncParseError::InvalidTaskFlags { area })
}

fn read_tiers(
    tier_flags: &Fields,
    task_flags: Option<&Fields>,
    area: usize,
    warnings: &mut Vec<DataSyncDiaryWarning>,
) -> Result<BTreeMap<DiaryTier, DataSyncDiaryTier>, DataSyncParseError> {
    if tier_flags.len() > MAX_TIERS_PER_AREA {
        return Err(DataSyncParseError::TooManyTiers { area });
    }
    let mut tiers = BTreeMap::new();
    for (key, value) in tier_flags {
        if key.len() > MAX_LABEL_BYTES {
            return Err(DataSyncParseError::InvalidTier { area });
        }
        let Some(tier) = DiaryTier::from_data_sync_key(key) else {
            warnings.push(DataSyncDiaryWarning::UnknownTier { area });
            continue;
        };
        let complete = value
            .as_bool()
            .ok_or(DataSyncParseError::InvalidTierFlag { area, tier })?;
        let flags = task_flags
            .and_then(|flags| flags.get(key))
            .map(|value| read_task_flags(value, area, tier))
            .transpose()?;
        assess_tier(complete, flags.as_deref(), area, tier, warnings);
        tiers.insert(
            tier,
            DataSyncDiaryTier {
                complete,
                task_flags: flags,
            },
        );
    }
    Ok(tiers)
}

/// Decodes one tier's flag string: one character per task, `1` done and `0`
/// not done.
fn read_task_flags(
    value: &Value,
    area: usize,
    tier: DiaryTier,
) -> Result<Vec<bool>, DataSyncParseError> {
    let invalid = DataSyncParseError::InvalidTierTaskFlags { area, tier };
    let text = value.as_str().ok_or(invalid)?;
    if text.len() > MAX_TASK_FLAGS_PER_TIER {
        return Err(invalid);
    }
    text.bytes()
        .map(|flag| match flag {
            b'1' => Ok(true),
            b'0' => Ok(false),
            _ => Err(invalid),
        })
        .collect()
}

fn assess_tier(
    complete: bool,
    task_flags: Option<&[bool]>,
    area: usize,
    tier: DiaryTier,
    warnings: &mut Vec<DataSyncDiaryWarning>,
) {
    let Some(flags) = task_flags.filter(|flags| !flags.is_empty()) else {
        return;
    };
    let all_done = flags.iter().all(|done| *done);
    if complete && !all_done {
        warnings.push(DataSyncDiaryWarning::CompleteWithIncompleteTask { area, tier });
    } else if !complete && all_done {
        warnings.push(DataSyncDiaryWarning::IncompleteWithAllTasksDone { area, tier });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const PROGRESS: &[u8] =
        include_bytes!("../../tests/fixtures/data_sync/progress.synthetic.json");

    fn export() -> Value {
        serde_json::from_slice(PROGRESS).unwrap()
    }

    fn parse(value: &Value) -> Result<DataSyncDiaries, DataSyncParseError> {
        parse_data_sync_diaries(value.to_string().as_bytes())
    }

    #[test]
    fn tier_flags_and_task_flags_are_read_per_area() {
        let parsed = parse_data_sync_diaries(PROGRESS).unwrap();

        assert_eq!(parsed.updated().text(), "2026-11-03T18:04:12.345Z");
        let karamja = parsed.areas()["Karamja"].tiers();
        assert!(karamja[&DiaryTier::Easy].complete());
        let medium = &karamja[&DiaryTier::Medium];
        assert!(!medium.complete());
        assert_eq!(medium.task_flags(), Some(&[true, false, true, false][..]));
        assert_eq!(parsed.areas()["Example Region"].tiers().len(), 2);
    }

    #[test]
    fn an_incomplete_tier_with_some_tasks_done_raises_no_warning() {
        let parsed = parse_data_sync_diaries(PROGRESS).unwrap();

        assert_eq!(parsed.warnings(), []);
    }

    #[test]
    fn the_account_name_and_unrelated_datasets_are_never_read_or_reported() {
        let mut input = export();
        input["player"] = json!("PRIVATE-NAME");
        input["quests"] = json!("not even an object");
        input["skills"] = json!(7);

        let parsed = parse(&input).unwrap();

        assert!(!format!("{parsed:?}").contains("PRIVATE-NAME"));
    }

    #[test]
    fn missing_task_flags_are_unrecorded_not_empty_or_incomplete() {
        let mut input = export();
        input.as_object_mut().unwrap().remove("diaryTasks");
        let parsed = parse(&input).unwrap();
        assert!(
            parsed.areas()["Karamja"]
                .tiers()
                .values()
                .all(|tier| tier.task_flags().is_none())
        );

        input["diaryTasks"] = json!({"Karamja": {"Easy": ""}});
        let parsed = parse(&input).unwrap();
        let karamja = parsed.areas()["Karamja"].tiers();
        assert_eq!(karamja[&DiaryTier::Easy].task_flags(), Some(&[][..]));
        assert_eq!(karamja[&DiaryTier::Medium].task_flags(), None);
    }

    #[test]
    fn disagreeing_tier_and_task_flags_are_warned_about_and_preserved() {
        let mut input = export();
        input["diaries"] = json!({"Example Region": {"Easy": true, "Medium": false}});
        input["diaryTasks"] = json!({"Example Region": {"Easy": "101", "Medium": "11"}});

        let parsed = parse(&input).unwrap();

        assert_eq!(
            parsed.warnings(),
            &[
                DataSyncDiaryWarning::CompleteWithIncompleteTask {
                    area: 1,
                    tier: DiaryTier::Easy
                },
                DataSyncDiaryWarning::IncompleteWithAllTasksDone {
                    area: 1,
                    tier: DiaryTier::Medium
                },
            ]
        );
        let tiers = parsed.areas()["Example Region"].tiers();
        assert!(tiers[&DiaryTier::Easy].complete());
        assert!(!tiers[&DiaryTier::Medium].complete());
    }

    #[test]
    fn unknown_tiers_warn_without_exposing_or_interpreting_the_key() {
        let mut input = export();
        input["diaries"] = json!({"Example Region": {"UNTRUSTED-TIER": true}});

        let parsed = parse(&input).unwrap();

        assert!(parsed.areas()["Example Region"].tiers().is_empty());
        assert_eq!(
            parsed.warnings(),
            &[DataSyncDiaryWarning::UnknownTier { area: 1 }]
        );
        assert!(!format!("{:?}", parsed.warnings()).contains("UNTRUSTED-TIER"));
    }

    #[test]
    fn task_flags_for_an_area_missing_from_diaries_are_ignored() {
        let mut input = export();
        input["diaryTasks"]["Elsewhere"] = json!("not even an object");

        assert_eq!(parse(&input).unwrap().areas().len(), 2);
    }

    #[test]
    fn rejects_excessive_input_before_json_and_distinguishes_truncation() {
        assert_eq!(
            parse_data_sync_diaries(&vec![b'!'; MAX_DATA_SYNC_PROGRESS_BYTES + 1]),
            Err(DataSyncParseError::InputTooLarge)
        );
        assert_eq!(
            parse_data_sync_diaries(b"{"),
            Err(DataSyncParseError::Truncated)
        );
        assert!(DataSyncParseError::Truncated.is_transient());
        assert!(!DataSyncParseError::InvalidJson.is_transient());
        assert_eq!(
            parse_data_sync_diaries(b"{]"),
            Err(DataSyncParseError::InvalidJson)
        );
        assert_eq!(
            parse_data_sync_diaries(b"[]"),
            Err(DataSyncParseError::UnexpectedShape)
        );
    }

    #[test]
    fn the_updated_time_and_diaries_are_required_and_validated() {
        let mut input = export();
        input["updated"] = json!("yesterday");
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::InvalidField { field: "updated" })
        );
        input.as_object_mut().unwrap().remove("updated");
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::MissingField { field: "updated" })
        );

        let mut input = export();
        input["diaries"] = json!([]);
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::InvalidField { field: "diaries" })
        );
        input.as_object_mut().unwrap().remove("diaries");
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::MissingField { field: "diaries" })
        );
    }

    #[test]
    fn area_and_tier_counts_are_bounded() {
        let mut input = export();
        input["diaries"] = Value::Object(
            (0..65)
                .map(|index| (format!("Region {index}"), json!({})))
                .collect(),
        );
        assert_eq!(parse(&input), Err(DataSyncParseError::TooManyAreas));

        input["diaries"] = json!({"Example Region": Value::Object((0..17).map(|index| (format!("Tier {index}"), json!(true))).collect())});
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::TooManyTiers { area: 1 })
        );
    }

    #[test]
    fn malformed_flags_are_typed_without_input_values() {
        let mut input = export();
        input["diaries"] = json!({"Example Region": {"Easy": "MARKER"}});
        let error = parse(&input).unwrap_err();
        assert_eq!(
            error,
            DataSyncParseError::InvalidTierFlag {
                area: 1,
                tier: DiaryTier::Easy
            }
        );
        assert!(!format!("{error:?} {error}").contains("MARKER"));

        input["diaries"] = json!({"Example Region": {"Easy": true}});
        for invalid in [json!("10MARKER"), json!(5), json!("1".repeat(129))] {
            input["diaryTasks"] = json!({"Example Region": {"Easy": invalid}});
            let error = parse(&input).unwrap_err();
            assert_eq!(
                error,
                DataSyncParseError::InvalidTierTaskFlags {
                    area: 1,
                    tier: DiaryTier::Easy
                }
            );
            assert!(!format!("{error:?} {error}").contains("MARKER"));
        }
        input["diaryTasks"] = json!({"Example Region": {"Easy": "1".repeat(128)}});
        assert!(parse(&input).is_ok());

        input["diaryTasks"] = json!({"Example Region": "MARKER"});
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::InvalidTaskFlags { area: 1 })
        );
        input["diaryTasks"] = json!([]);
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::InvalidField {
                field: "diaryTasks"
            })
        );
    }

    #[test]
    fn invalid_areas_and_long_keys_are_rejected() {
        let mut input = export();
        input["diaries"] = json!({"Example Region": true});
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::InvalidArea { area: 1 })
        );

        input["diaries"] = json!({"x".repeat(129): {}});
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::InvalidArea { area: 1 })
        );

        input["diaries"] = json!({"Example Region": {"x".repeat(129): true}});
        assert_eq!(
            parse(&input),
            Err(DataSyncParseError::InvalidTier { area: 1 })
        );
    }

    #[test]
    fn completed_combat_task_ids_are_read_sorted_whatever_the_file_order() {
        let mut input = export();
        input["ca"] = json!([654, 7, 0, 640]);

        let parsed = parse_data_sync_combat_achievements(input.to_string().as_bytes()).unwrap();

        assert_eq!(parsed.completed_task_ids(), [0, 7, 640, 654]);
        assert_eq!(parsed.updated().text(), "2026-11-03T18:04:12.345Z");
    }

    #[test]
    fn an_empty_ca_list_is_no_task_completed_but_a_missing_one_is_unavailable() {
        let mut input = export();
        input["ca"] = json!([]);
        let parsed = parse_data_sync_combat_achievements(input.to_string().as_bytes()).unwrap();
        assert_eq!(parsed.completed_task_ids(), Vec::<u16>::new());

        input.as_object_mut().unwrap().remove("ca");
        assert_eq!(
            parse_data_sync_combat_achievements(input.to_string().as_bytes()),
            Err(DataSyncParseError::MissingField { field: "ca" })
        );
    }

    #[test]
    fn malformed_ca_lists_are_rejected_without_quoting_values() {
        let invalid = DataSyncParseError::InvalidField { field: "ca" };
        let too_many: Vec<u32> = (0..1025).collect();
        let cases = [
            json!("MARKER"),
            json!([1, "MARKER"]),
            json!([-1]),
            json!([1.5]),
            json!([65_536]),
            json!([4, 9, 4]),
            json!(too_many),
        ];
        for ca in cases {
            let mut input = export();
            input["ca"] = ca;
            let result = parse_data_sync_combat_achievements(input.to_string().as_bytes());
            assert_eq!(result, Err(invalid), "{input}");
        }
        let mut input = export();
        input["ca"] = json!((0..1024).collect::<Vec<u32>>());
        assert!(parse_data_sync_combat_achievements(input.to_string().as_bytes()).is_ok());
    }

    #[test]
    fn combat_achievements_ignore_a_malformed_diary_dataset_and_vice_versa() {
        let mut input = export();
        input["diaries"] = json!("MARKER");
        input["ca"] = json!([1]);
        assert!(parse_data_sync_combat_achievements(input.to_string().as_bytes()).is_ok());

        let mut input = export();
        input["ca"] = json!("MARKER");
        assert!(parse(&input).is_ok());
    }

    #[test]
    fn combat_achievement_input_limits_and_timestamp_are_checked() {
        assert_eq!(
            parse_data_sync_combat_achievements(&vec![b'!'; MAX_DATA_SYNC_PROGRESS_BYTES + 1]),
            Err(DataSyncParseError::InputTooLarge)
        );
        assert_eq!(
            parse_data_sync_combat_achievements(b"{"),
            Err(DataSyncParseError::Truncated)
        );
        let mut input = export();
        input["updated"] = json!("yesterday");
        assert_eq!(
            parse_data_sync_combat_achievements(input.to_string().as_bytes()),
            Err(DataSyncParseError::InvalidField { field: "updated" })
        );
    }
}
