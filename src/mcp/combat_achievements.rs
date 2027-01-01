//! The `combat_achievements` tool: combat achievement progress from OSRS Data
//! Sync's `progress.json`.
//!
//! [`CombatAchievementsTool`] implements the shared [`McpTool`] contract and
//! depends only on the Data Sync source.
//!
//! This module only adapts. Reading is [`DataSyncSource`],
//! parsing is [`parse_data_sync_combat_achievements`](crate::runelite::parse_data_sync_combat_achievements)
//! and resolving IDs to tiers and points is [`crate::combat_achievements`].
//! The Character Exporter is deliberately not a source: it looks completions
//! up by position in a fixed list and can report the wrong tasks.
//!
//! Progress that is unavailable is a failure, never zero. IDs the catalogue
//! does not list are returned, and points computed without them say so.

use jiff::Timestamp;
use mcp_tool_contract::{McpTool, NoArgs, RegistrationError, ToolFailure, ToolMetadata};
use rmcp::{
    model::{JsonObject, ToolAnnotations},
    schemars::JsonSchema,
};
use serde::Serialize;

use super::containers::ContentsStatus;
use super::export_output::{
    DATA_SYNC_UPDATED_MEANING, ExportFailure, ObservationTime, bounded, omit_schema_dialect,
    read_data_sync,
};
use crate::combat_achievements::{Catalogue, CombatAssessment, CombatTier, TierAssessment};
use crate::runelite::{DATA_SYNC_PROGRESS_FILE_NAME, DataSyncCombatAchievements, DataSyncSource};

/// Most unresolved task IDs returned.
const MAX_UNRESOLVED_IDS: usize = 64;

/// Which file the progress was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub enum CombatSourceOutput {
    /// OSRS Data Sync's `progress.json`.
    OsrsDataSync,
}

/// A combat achievement tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub enum CombatTierOutput {
    /// Easy, 1 point per task.
    Easy,
    /// Medium, 2 points per task.
    Medium,
    /// Hard, 3 points per task.
    Hard,
    /// Elite, 4 points per task.
    Elite,
    /// Master, 5 points per task.
    Master,
    /// Grandmaster, 6 points per task.
    Grandmaster,
}

impl From<CombatTier> for CombatTierOutput {
    fn from(tier: CombatTier) -> Self {
        match tier {
            CombatTier::Easy => Self::Easy,
            CombatTier::Medium => Self::Medium,
            CombatTier::Hard => Self::Hard,
            CombatTier::Elite => Self::Elite,
            CombatTier::Master => Self::Master,
            CombatTier::Grandmaster => Self::Grandmaster,
        }
    }
}

/// Resolved progress in one tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct CombatTierOutputRow {
    /// The tier.
    pub tier: CombatTierOutput,
    /// Points one task of this tier is worth.
    pub points_per_task: u32,
    /// Completed tasks of this tier that the catalogue lists.
    pub completed: usize,
    /// Tasks of this tier the catalogue lists. The game may have added more
    /// since the catalogue was taken.
    pub catalogue_tasks: usize,
    /// Catalogued tasks of this tier not completed. Tasks missing from the
    /// catalogue are not counted.
    pub remaining: usize,
}

/// What the task catalogue covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct CombatCatalogueOutput {
    /// Tasks the catalogue lists.
    pub tasks: usize,
    /// The highest game task ID it lists, null if it lists none. A completed
    /// ID above it is newer than the catalogue.
    pub highest_task_id: Option<u16>,
    /// When the catalogue was taken from community datasets (not the game),
    /// as a date.
    pub retrieved: String,
}

/// Successful result of `combat_achievements`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct CombatAchievementStatus {
    /// Always `ok`.
    pub status: ContentsStatus,
    /// The file the progress was read from.
    pub source: CombatSourceOutput,
    /// Timing of this file only; it is not guaranteed consistent with any
    /// other export file.
    #[serde(flatten)]
    pub observed: ObservationTime,
    /// Distinct completed task IDs the file lists.
    pub completed_task_ids: usize,
    /// How many of those the catalogue lists.
    pub resolved_tasks: usize,
    /// Points from the resolved tasks, by each task's tier. A lower bound
    /// unless `points_exact`.
    pub points: u32,
    /// True if every completed task was resolved, so `points` is the total.
    /// False if `unresolved_task_ids` is not empty.
    pub points_exact: bool,
    /// Progress per tier, easiest first.
    pub tiers: Vec<CombatTierOutputRow>,
    /// Completed game task IDs the catalogue does not list, ascending, at
    /// most 64. They count for no tier and no points here.
    pub unresolved_task_ids: Vec<u16>,
    /// How many unresolved IDs there are.
    pub unresolved_count: usize,
    /// True if `unresolved_task_ids` omits some IDs.
    pub unresolved_truncated: bool,
    /// What the catalogue used to resolve IDs covers.
    pub catalogue: CombatCatalogueOutput,
}

/// The `combat_achievements` endpoint.
#[derive(Debug)]
pub(super) struct CombatAchievementsTool {
    pub(super) data_sync: DataSyncSource,
}

impl McpTool for CombatAchievementsTool {
    type Request = NoArgs;
    type Response = CombatAchievementStatus;
    type Failure = ExportFailure;

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "combat_achievements",
            "Read combat achievement progress from the local OSRS Data Sync \
                       progress.json configured for this server (OSRS_MCP_DATA_SYNC_DIR), with \
                       its timestamp. The file lists the game task IDs of completed tasks; each \
                       is resolved to a tier by a built-in task catalogue (not by position in \
                       any list) and points are calculated from the tiers (1 to 6 points per \
                       task). Reports per tier how many catalogued tasks are completed and \
                       remaining, and the points. Completed IDs the catalogue does not list, \
                       for example tasks the game added later, are returned as \
                       unresolved_task_ids and are not counted in any tier or in points, so \
                       points is only a lower bound unless points_exact is true; remaining \
                       ignores tasks the catalogue lacks. Progress that is unavailable (no \
                       file, or a file without combat achievement data) is a failure, never \
                       zero. Reads the file on every call; the timestamp is the plugin's last \
                       write, not the time of reading, and the file is not consistent with any \
                       other export file. Does not name tasks or check requirements. The \
                       Character Exporter is not used. Failures report a status such as \
                       not_configured or file_not_found.",
            ToolAnnotations::with_title("Combat achievements")
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(false),
        )
    }

    fn refine_input_schema(&self, schema: &mut JsonObject) -> Result<(), RegistrationError> {
        omit_schema_dialect(schema);
        Ok(())
    }

    async fn execute(
        &self,
        _: Self::Request,
    ) -> Result<Self::Response, ToolFailure<Self::Failure>> {
        read_data_sync(
            &self.data_sync,
            DATA_SYNC_PROGRESS_FILE_NAME,
            DataSyncSource::read_combat_achievements,
            |progress, read_at| combat_status(progress, &Catalogue::embedded(), read_at),
        )
        .await
    }
}

/// Builds the response for parsed progress, resolved against `catalogue` and
/// read at `read_at`.
fn combat_status(
    progress: &DataSyncCombatAchievements,
    catalogue: &Catalogue,
    read_at: Timestamp,
) -> CombatAchievementStatus {
    let assessment = catalogue.assess(progress.completed_task_ids());
    let (unresolved_task_ids, unresolved_count) =
        bounded(&assessment.unresolved_ids, MAX_UNRESOLVED_IDS, |id| *id);
    CombatAchievementStatus {
        status: ContentsStatus::Ok,
        source: CombatSourceOutput::OsrsDataSync,
        observed: ObservationTime::new(progress.updated(), None, read_at)
            .with_meaning(DATA_SYNC_UPDATED_MEANING),
        completed_task_ids: progress.completed_task_ids().len(),
        resolved_tasks: assessment.resolved_count(),
        points: assessment.points(),
        points_exact: assessment.points_are_exact(),
        tiers: tier_rows(&assessment),
        unresolved_truncated: unresolved_count > unresolved_task_ids.len(),
        unresolved_task_ids,
        unresolved_count,
        catalogue: CombatCatalogueOutput {
            tasks: catalogue.task_count(),
            highest_task_id: catalogue.highest_id(),
            retrieved: CATALOGUE_RETRIEVED.to_owned(),
        },
    }
}

/// The date the embedded catalogue was taken; see its provenance notes.
const CATALOGUE_RETRIEVED: &str = "2026-12-23";

fn tier_rows(assessment: &CombatAssessment) -> Vec<CombatTierOutputRow> {
    assessment.tiers.iter().map(tier_row).collect()
}

fn tier_row(tier: &TierAssessment) -> CombatTierOutputRow {
    CombatTierOutputRow {
        tier: tier.tier.into(),
        points_per_task: tier.tier.points(),
        completed: tier.completed,
        catalogue_tasks: tier.catalogue_tasks,
        remaining: tier.remaining(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runelite::parse_data_sync_combat_achievements;

    fn ts(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn progress(ids: &str) -> DataSyncCombatAchievements {
        let json = format!(r#"{{"updated": "2026-11-03T18:04:12.345Z", "ca": {ids}}}"#);
        parse_data_sync_combat_achievements(json.as_bytes()).unwrap()
    }

    /// Easy 3 and 7 (so 7 is the second easy task by position but ID 7),
    /// medium 5 and 640, grandmaster 654.
    fn catalogue() -> Catalogue {
        Catalogue::from_tiers(&[
            (CombatTier::Easy, &[3, 7]),
            (CombatTier::Medium, &[5, 640]),
            (CombatTier::Grandmaster, &[654]),
        ])
    }

    fn status(ids: &str) -> CombatAchievementStatus {
        combat_status(&progress(ids), &catalogue(), ts("2026-11-03T18:05:12.345Z"))
    }

    #[test]
    fn points_follow_the_tier_of_each_resolved_game_id() {
        let result = status("[7, 640, 654]");

        assert_eq!(result.points, 1 + 2 + 6);
        assert!(result.points_exact);
        assert_eq!((result.completed_task_ids, result.resolved_tasks), (3, 3));
        let completed: Vec<(CombatTierOutput, usize)> = result
            .tiers
            .iter()
            .map(|row| (row.tier, row.completed))
            .collect();
        assert_eq!(
            completed,
            [
                (CombatTierOutput::Easy, 1),
                (CombatTierOutput::Medium, 1),
                (CombatTierOutput::Hard, 0),
                (CombatTierOutput::Elite, 0),
                (CombatTierOutput::Master, 0),
                (CombatTierOutput::Grandmaster, 1),
            ]
        );
    }

    #[test]
    fn unresolved_ids_are_returned_and_make_the_points_inexact() {
        let result = status("[7, 9999, 655]");

        assert_eq!(result.unresolved_task_ids, [655, 9999]);
        assert_eq!(result.unresolved_count, 2);
        assert!(!result.unresolved_truncated);
        assert_eq!(result.resolved_tasks, 1);
        assert_eq!(result.completed_task_ids, 3);
        assert_eq!(result.points, 1);
        assert!(!result.points_exact);
    }

    #[test]
    fn unresolved_ids_are_bounded_but_counted() {
        let ids: Vec<u32> = (1000..1100).collect();

        let result = status(&serde_json::to_string(&ids).unwrap());

        assert_eq!(result.unresolved_task_ids.len(), MAX_UNRESOLVED_IDS);
        assert_eq!(result.unresolved_count, 100);
        assert!(result.unresolved_truncated);
    }

    #[test]
    fn an_empty_list_is_zero_points_with_everything_remaining() {
        let result = status("[]");

        assert_eq!((result.points, result.points_exact), (0, true));
        assert_eq!(result.tiers[0].remaining, 2);
        assert_eq!(result.unresolved_task_ids, Vec::<u16>::new());
    }

    #[test]
    fn the_catalogue_and_timing_are_described() {
        let result = status("[]");

        assert_eq!(result.catalogue.tasks, 5);
        assert_eq!(result.catalogue.highest_task_id, Some(654));
        assert_eq!(result.catalogue.retrieved, CATALOGUE_RETRIEVED);
        assert_eq!(result.observed.seconds_since_last_change, Some(60));
        assert_eq!(result.observed.plugin_version, None);
        assert_eq!(
            result.observed.exported_at_meaning,
            DATA_SYNC_UPDATED_MEANING
        );
    }
}
