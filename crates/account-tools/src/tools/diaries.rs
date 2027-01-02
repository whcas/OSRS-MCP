//! The `diary_status` tool: achievement diary observations from the local
//! Character Exporter file or the OSRS Data Sync `progress.json`.
//!
//! [`DiaryStatusTool`] implements the shared [`McpTool`] contract and depends
//! only on those two sources.
//!
//! This module only adapts. Reading is [`LocalExportSource`]
//! or [`DataSyncSource`] and parsing is
//! [`parse_diary_export`](character_data::parse_diary_export) or
//! [`parse_data_sync_diaries`](character_data::parse_data_sync_diaries).
//! Character Exporter reports three independent observations per tier: a
//! completion flag, a count of done tasks and an optional list of named tasks
//! with their own flags. They often disagree, so they are reported side by
//! side and never reconciled, and nothing here claims that a diary is
//! complete. OSRS Data Sync reports a tier flag and unnamed task flags; only
//! counts of those flags are returned, because no task catalogue verifies
//! their order. Area names are untrusted text; nothing maps tasks to Wiki
//! pages or requirements.

use std::collections::BTreeMap;

use jiff::Timestamp;
use mcp_tool_contract::{McpTool, ToolFailure, ToolMetadata};
use rmcp::{model::ToolAnnotations, schemars::JsonSchema};
use serde::{Deserialize, Serialize};

use super::containers::ContentsStatus;
use super::export_output::{
    DATA_SYNC_UPDATED_MEANING, ExportFailure, ObservationTime, Page, bounded, bounded_name_to,
    invalid_value, read_data_sync, read_export,
};
use character_data::{
    DATA_SYNC_PROGRESS_FILE_NAME, DIARY_FILE_NAME, DataSyncDiaries, DataSyncDiaryWarning,
    DataSyncSource, DiaryProgress, DiaryTask, DiaryTier, DiaryWarning, ExportedAt,
    LocalExportSource,
};

/// Areas returned when `limit` is not given.
const DEFAULT_LIMIT: usize = 25;
/// Most areas one call can return, the parser's own area bound.
const MAX_LIMIT: usize = 64;
/// Longest area or task name returned, in characters. Names come from the file.
const MAX_NAME_CHARS: usize = 64;
/// Longest `area` filter accepted, in bytes.
const MAX_AREA_FILTER_BYTES: usize = 128;
/// Most warnings returned.
const MAX_WARNINGS: usize = 64;

/// A diary tier as recorded by the exporter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub(super) enum DiaryTierOutput {
    /// Easy diary.
    Easy,
    /// Medium diary.
    Medium,
    /// Hard diary.
    Hard,
    /// Elite diary.
    Elite,
}

impl From<DiaryTier> for DiaryTierOutput {
    fn from(tier: DiaryTier) -> Self {
        match tier {
            DiaryTier::Easy => Self::Easy,
            DiaryTier::Medium => Self::Medium,
            DiaryTier::Hard => Self::Hard,
            DiaryTier::Elite => Self::Elite,
        }
    }
}

/// The local file a diary result was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub(super) enum DiarySourceOutput {
    /// The `RuneLite` Character Exporter plugin's `diaries.json`.
    CharacterExporter,
    /// The OSRS Data Sync plugin's `progress.json`.
    OsrsDataSync,
}

/// Arguments of the `diary_status` tool.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub struct DiaryStatusInput {
    /// Which file to read. Defaults to `osrs_data_sync` when this server has an
    /// OSRS Data Sync directory configured and to `character_exporter` otherwise.
    source: Option<DiarySourceOutput>,
    /// Only this area, matched exactly but ignoring case. The counts in the
    /// response ignore this filter.
    area: Option<String>,
    /// Only this tier within each area.
    tier: Option<DiaryTierOutput>,
    /// Also return each tier's named tasks. Allowed only together with `area`,
    /// so a response cannot carry every task of every diary. Defaults to false.
    /// OSRS Data Sync has no task names, so its tasks stay null.
    include_tasks: Option<bool>,
    /// Matching areas to skip, in name order. Defaults to 0.
    offset: Option<u32>,
    /// Most areas to return, 1 to 64. Defaults to 25.
    limit: Option<u32>,
}

/// A validated request.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Query {
    source: Option<DiarySourceOutput>,
    /// The requested area name, lower-cased for comparison.
    area: Option<String>,
    tier: Option<DiaryTierOutput>,
    include_tasks: bool,
    page: Page,
}

impl DiaryStatusInput {
    fn into_query(self) -> Result<Query, String> {
        let area = self.area.map(|name| name.trim().to_lowercase());
        if area
            .as_deref()
            .is_some_and(|name| name.is_empty() || name.len() > MAX_AREA_FILTER_BYTES)
        {
            return Err(format!(
                "area must be 1 to {MAX_AREA_FILTER_BYTES} bytes after trimming"
            ));
        }
        let include_tasks = self.include_tasks.unwrap_or(false);
        if include_tasks && area.is_none() {
            return Err("include_tasks requires area".to_owned());
        }
        let page = Page::from_arguments(self.offset, self.limit, DEFAULT_LIMIT, MAX_LIMIT)?;
        Ok(Query {
            source: self.source,
            area,
            tier: self.tier,
            include_tasks,
            page,
        })
    }
}

/// Totals over the whole export, whatever the filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub(super) struct DiaryCounts {
    /// Areas present in the export. An area absent from it is unrecorded.
    areas_recorded: usize,
    /// Tiers present across all areas. A missing tier is unrecorded.
    tiers_recorded: usize,
    /// Tiers whose exporter completion flag is set. This counts a flag the
    /// exporter wrote; it is not a verdict that those diaries are complete.
    tiers_flagged_complete: usize,
}

/// One named task as listed by the exporter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub(super) struct DiaryTaskOutput {
    /// Task text from the file, untrusted, cut to 64 characters.
    name: String,
    /// True if `name` was cut short and is therefore not the full name.
    name_truncated: bool,
    /// The exporter's flag for this task.
    complete: bool,
}

/// The exporter's observations for one tier, reported independently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub(super) struct DiaryTierOutputRow {
    /// The tier.
    tier: DiaryTierOutput,
    /// The exporter's tier completion flag. An observation that can disagree
    /// with `tasks_done` and with the listed tasks; not authoritative.
    flagged_complete: bool,
    /// The exporter's count of done tasks. An observation, not authoritative.
    /// Null for OSRS Data Sync, which has no such count.
    tasks_done: Option<u16>,
    /// Number of tasks the file lists for this tier: named tasks for the
    /// Character Exporter, unnamed task flags for OSRS Data Sync. Null when the
    /// file has no list for the tier (unrecorded, not zero).
    tasks_listed: Option<usize>,
    /// How many of the listed tasks carry a complete flag. Null when no list.
    tasks_listed_complete: Option<usize>,
    /// The listed tasks, only with `include_tasks`; null otherwise.
    tasks: Option<Vec<DiaryTaskOutput>>,
}

/// One area and the tiers recorded for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub(super) struct DiaryAreaOutput {
    /// Area name from the file, untrusted, cut to 64 characters.
    name: String,
    /// True if `name` was cut short and is therefore not the full name.
    name_truncated: bool,
    /// Recorded tiers in difficulty order. A tier not listed is unrecorded.
    tiers: Vec<DiaryTierOutputRow>,
}

/// A non-fatal finding. It never changes the observations listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum DiaryWarningOutput {
    /// The tier's `tasks_done` count differs from the listed tasks flagged complete.
    TaskCountMismatch {
        /// The area name, cut to 64 characters.
        area: String,
        /// The tier.
        tier: DiaryTierOutput,
    },
    /// The tier is flagged complete but a listed task is not.
    CompleteWithIncompleteTask {
        /// The area name, cut to 64 characters.
        area: String,
        /// The tier.
        tier: DiaryTierOutput,
    },
    /// OSRS Data Sync only: the tier is flagged incomplete but every task flag
    /// is set.
    IncompleteWithAllTasksDone {
        /// The area name, cut to 64 characters.
        area: String,
        /// The tier.
        tier: DiaryTierOutput,
    },
    /// The area has a tier name this server does not recognise; it is omitted.
    UnknownTier {
        /// The area name, cut to 64 characters.
        area: String,
    },
    /// The file's own summary contradicts its observations.
    SummaryMismatch,
}

/// Successful result of `diary_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct DiaryStatus {
    /// Always `ok`.
    status: ContentsStatus,
    /// The file the observations were read from.
    source: DiarySourceOutput,
    /// Timing of this file only. Other files have their own timestamps and
    /// are not guaranteed to be consistent with this one.
    #[serde(flatten)]
    observed: ObservationTime,
    /// Totals over every recorded area, ignoring all filters and paging.
    counts: DiaryCounts,
    /// The requested page of matching areas, in name order.
    areas: Vec<DiaryAreaOutput>,
    /// Areas matching the `area` and `tier` filters, counted before paging.
    matched: usize,
    /// Matching areas skipped before this page.
    offset: usize,
    /// The page size applied.
    limit: usize,
    /// True if matching areas after this page exist.
    truncated: bool,
    /// Non-fatal findings, at most 64.
    warnings: Vec<DiaryWarningOutput>,
    /// How many warnings the import produced.
    warning_count: usize,
    /// True if `warnings` omits some warnings.
    warnings_truncated: bool,
}

/// The `diary_status` endpoint.
#[derive(Debug)]
pub struct DiaryStatusTool {
    export: LocalExportSource,
    data_sync: DataSyncSource,
}

impl DiaryStatusTool {
    /// `diary_status`, reading either source.
    #[must_use]
    pub const fn new(export: LocalExportSource, data_sync: DataSyncSource) -> Self {
        Self { export, data_sync }
    }
}

impl McpTool for DiaryStatusTool {
    type Request = DiaryStatusInput;
    type Response = DiaryStatus;
    type Failure = ExportFailure;

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "diary_status",
            "Read achievement diary observations from a local export file configured \
                       for this server: OSRS Data Sync's progress.json (osrs_data_sync) or the \
                       RuneLite Character Exporter's diaries.json (character_exporter). The \
                       source argument picks one; by default OSRS Data Sync is used when it is \
                       configured, and the response's source says which file was read. Reads the \
                       file on every call, with its timestamp and import warnings. Per area and \
                       tier it reports independent observations and never reconciles them: \
                       flagged_complete (the tier flag), and for the Character Exporter \
                       tasks_done (its count) and, when the file lists named tasks, tasks_listed \
                       and tasks_listed_complete. OSRS Data Sync has no count and no task \
                       names: tasks_done is null, and tasks_listed and tasks_listed_complete \
                       count its unnamed task flags, whose order is not verified against any \
                       task catalogue, so no individual task is identified. Its Karamja tier \
                       flags are derived from its task flags. None of these is authoritative \
                       completion, and warnings name the disagreements. Optionally filter by \
                       area (exact name, ignoring case) and tier; offset and limit (default 25, \
                       at most 64) page the matching areas in name order. Task names are \
                       returned only with include_tasks, which requires area, and only from the \
                       Character Exporter. counts covers every recorded area and ignores \
                       filters. A missing area, tier or task list is unrecorded, not incomplete. \
                       The timestamp is the last change (Character Exporter) or last write \
                       (OSRS Data Sync) of that file, not the time of reading, and the file is \
                       not consistent with any other export file. A missing file is reported as \
                       file_not_found. Does not check requirements or say which diaries are \
                       available. Failures report a status such as not_configured or \
                       file_not_found.",
            ToolAnnotations::with_title("Diary status")
                .read_only(true)
                .destructive(false)
                .idempotent(true)
                .open_world(false),
        )
    }

    async fn execute(
        &self,
        input: Self::Request,
    ) -> Result<Self::Response, ToolFailure<Self::Failure>> {
        let query = input.into_query().map_err(invalid_value)?;
        match query.source.unwrap_or_else(|| self.default_source()) {
            DiarySourceOutput::OsrsDataSync => {
                read_data_sync(
                    &self.data_sync,
                    DATA_SYNC_PROGRESS_FILE_NAME,
                    DataSyncSource::read_diaries,
                    |diaries, read_at| diary_status(&DiaryReport::from(diaries), &query, read_at),
                )
                .await
            }
            DiarySourceOutput::CharacterExporter => {
                read_export(
                    &self.export,
                    DIARY_FILE_NAME,
                    LocalExportSource::read_diaries,
                    |progress, read_at| diary_status(&DiaryReport::from(progress), &query, read_at),
                )
                .await
            }
        }
    }
}

impl DiaryStatusTool {
    /// OSRS Data Sync when it is configured, because its tier flags are the
    /// more reliable ones; the Character Exporter otherwise.
    const fn default_source(&self) -> DiarySourceOutput {
        if self.data_sync.is_configured() {
            DiarySourceOutput::OsrsDataSync
        } else {
            DiarySourceOutput::CharacterExporter
        }
    }
}

/// Task counts for one tier, from named tasks or unnamed task flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ListedTasks {
    total: usize,
    complete: usize,
}

/// One tier's observations, whichever file they came from.
#[derive(Debug, Clone, Copy)]
struct TierReport<'a> {
    tier: DiaryTier,
    flagged_complete: bool,
    tasks_done: Option<u16>,
    listed: Option<ListedTasks>,
    /// Named tasks, which only the Character Exporter provides.
    named_tasks: Option<&'a [DiaryTask]>,
}

/// The observations of one file, ready to filter and page.
struct DiaryReport<'a> {
    source: DiarySourceOutput,
    exported_at: &'a ExportedAt,
    plugin_version: Option<&'a str>,
    /// Areas by untrusted name, with their recorded tiers in difficulty order.
    areas: BTreeMap<&'a str, Vec<TierReport<'a>>>,
    warnings: Vec<DiaryWarningOutput>,
}

impl<'a> From<&'a DiaryProgress> for DiaryReport<'a> {
    fn from(progress: &'a DiaryProgress) -> Self {
        let area_names: Vec<&String> = progress.areas().keys().collect();
        Self {
            source: DiarySourceOutput::CharacterExporter,
            exported_at: progress.exported_at(),
            plugin_version: progress.plugin_version(),
            areas: progress
                .areas()
                .iter()
                .map(|(name, area)| {
                    let tiers = area
                        .tiers()
                        .iter()
                        .map(|(tier, observed)| {
                            let tasks = observed.tasks.as_deref();
                            TierReport {
                                tier: *tier,
                                flagged_complete: observed.complete,
                                tasks_done: Some(observed.tasks_done),
                                listed: tasks.map(|tasks| ListedTasks {
                                    total: tasks.len(),
                                    complete: tasks.iter().filter(|task| task.complete).count(),
                                }),
                                named_tasks: tasks,
                            }
                        })
                        .collect();
                    (name.as_str(), tiers)
                })
                .collect(),
            warnings: progress
                .warnings()
                .iter()
                .map(|warning| warning_output(*warning, &area_names))
                .collect(),
        }
    }
}

impl<'a> From<&'a DataSyncDiaries> for DiaryReport<'a> {
    fn from(diaries: &'a DataSyncDiaries) -> Self {
        let area_names: Vec<&String> = diaries.areas().keys().collect();
        Self {
            source: DiarySourceOutput::OsrsDataSync,
            exported_at: diaries.updated(),
            plugin_version: None,
            areas: diaries
                .areas()
                .iter()
                .map(|(name, area)| {
                    let tiers = area
                        .tiers()
                        .iter()
                        .map(|(tier, observed)| TierReport {
                            tier: *tier,
                            flagged_complete: observed.complete(),
                            tasks_done: None,
                            listed: observed.task_flags().map(|flags| ListedTasks {
                                total: flags.len(),
                                complete: flags.iter().filter(|done| **done).count(),
                            }),
                            named_tasks: None,
                        })
                        .collect();
                    (name.as_str(), tiers)
                })
                .collect(),
            warnings: diaries
                .warnings()
                .iter()
                .map(|warning| data_sync_warning_output(*warning, &area_names))
                .collect(),
        }
    }
}

/// Builds the response for a parsed export, read at `read_at`.
fn diary_status(report: &DiaryReport<'_>, query: &Query, read_at: Timestamp) -> DiaryStatus {
    // Filtering looks at every area; the page is taken afterwards.
    let matching: Vec<(&str, &[TierReport<'_>])> = report
        .areas
        .iter()
        .filter(|(name, tiers)| matches_filters(name, tiers, query))
        .map(|(name, tiers)| (*name, tiers.as_slice()))
        .collect();
    let (shown, truncated) = query
        .page
        .select(&matching, |(name, tiers)| area_output(name, tiers, query));
    let (warnings, warning_count) = bounded(&report.warnings, MAX_WARNINGS, Clone::clone);

    DiaryStatus {
        status: ContentsStatus::Ok,
        source: report.source,
        observed: observation_time(report, read_at),
        counts: counts(report),
        truncated,
        areas: shown,
        matched: matching.len(),
        offset: query.page.offset,
        limit: query.page.limit,
        warnings_truncated: warning_count > warnings.len(),
        warnings,
        warning_count,
    }
}

fn observation_time(report: &DiaryReport<'_>, read_at: Timestamp) -> ObservationTime {
    let observed = ObservationTime::new(report.exported_at, report.plugin_version, read_at);
    match report.source {
        DiarySourceOutput::CharacterExporter => observed,
        DiarySourceOutput::OsrsDataSync => observed.with_meaning(DATA_SYNC_UPDATED_MEANING),
    }
}

/// Whether `area` passes the `area` and `tier` filters. An area with no
/// tier of the requested kind does not match.
fn matches_filters(name: &str, tiers: &[TierReport<'_>], query: &Query) -> bool {
    let named = query
        .area
        .as_deref()
        .is_none_or(|wanted| name.to_lowercase() == wanted);
    let has_tier = query.tier.is_none_or(|wanted| {
        tiers
            .iter()
            .any(|tier| DiaryTierOutput::from(tier.tier) == wanted)
    });
    named && has_tier
}

fn counts(report: &DiaryReport<'_>) -> DiaryCounts {
    let tiers = || report.areas.values().flatten();
    DiaryCounts {
        areas_recorded: report.areas.len(),
        tiers_recorded: tiers().count(),
        tiers_flagged_complete: tiers().filter(|tier| tier.flagged_complete).count(),
    }
}

fn area_output(name: &str, tiers: &[TierReport<'_>], query: &Query) -> DiaryAreaOutput {
    let (name, name_truncated) = bounded_name_to(name, MAX_NAME_CHARS);
    let tiers = tiers
        .iter()
        .filter(|tier| {
            query
                .tier
                .is_none_or(|wanted| DiaryTierOutput::from(tier.tier) == wanted)
        })
        .map(|tier| tier_output(tier, query.include_tasks))
        .collect();
    DiaryAreaOutput {
        name,
        name_truncated,
        tiers,
    }
}

fn tier_output(tier: &TierReport<'_>, include_tasks: bool) -> DiaryTierOutputRow {
    DiaryTierOutputRow {
        tier: tier.tier.into(),
        flagged_complete: tier.flagged_complete,
        tasks_done: tier.tasks_done,
        tasks_listed: tier.listed.map(|listed| listed.total),
        tasks_listed_complete: tier.listed.map(|listed| listed.complete),
        tasks: tier
            .named_tasks
            .filter(|_| include_tasks)
            .map(|tasks| tasks.iter().map(task_output).collect()),
    }
}

fn task_output(task: &DiaryTask) -> DiaryTaskOutput {
    let (name, name_truncated) = bounded_name_to(&task.display_name, MAX_NAME_CHARS);
    DiaryTaskOutput {
        name,
        name_truncated,
        complete: task.complete,
    }
}

/// The name of the area at a parser's one-based position in name order, cut
/// for output.
fn area_name_at(area_names: &[&String], position: usize) -> String {
    area_names
        .get(position.saturating_sub(1))
        .map_or_else(String::new, |name| bounded_name_to(name, MAX_NAME_CHARS).0)
}

/// Maps a parser warning to its output, naming the area the parser located by
/// its one-based position in name order.
fn warning_output(warning: DiaryWarning, area_names: &[&String]) -> DiaryWarningOutput {
    let area = |position| area_name_at(area_names, position);
    match warning {
        DiaryWarning::TaskCountMismatch {
            area: position,
            tier,
        } => DiaryWarningOutput::TaskCountMismatch {
            area: area(position),
            tier: tier.into(),
        },
        DiaryWarning::CompleteWithIncompleteTask {
            area: position,
            tier,
        } => DiaryWarningOutput::CompleteWithIncompleteTask {
            area: area(position),
            tier: tier.into(),
        },
        DiaryWarning::UnknownTier { area: position } => DiaryWarningOutput::UnknownTier {
            area: area(position),
        },
        DiaryWarning::SummaryMismatch => DiaryWarningOutput::SummaryMismatch,
    }
}

/// As [`warning_output`], for a warning about an OSRS Data Sync file.
fn data_sync_warning_output(
    warning: DataSyncDiaryWarning,
    area_names: &[&String],
) -> DiaryWarningOutput {
    let area = |position| area_name_at(area_names, position);
    match warning {
        DataSyncDiaryWarning::UnknownTier { area: position } => DiaryWarningOutput::UnknownTier {
            area: area(position),
        },
        DataSyncDiaryWarning::CompleteWithIncompleteTask {
            area: position,
            tier,
        } => DiaryWarningOutput::CompleteWithIncompleteTask {
            area: area(position),
            tier: tier.into(),
        },
        DataSyncDiaryWarning::IncompleteWithAllTasksDone {
            area: position,
            tier,
        } => DiaryWarningOutput::IncompleteWithAllTasksDone {
            area: area(position),
            tier: tier.into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::export_output::{data_sync_failure_for, failure_for};
    use super::*;
    use character_data::{ExportReadError, parse_data_sync_diaries, parse_diary_export};

    fn ts(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    /// Alpha has a consistent easy tier and a medium tier whose flag, count and
    /// list disagree; Beta has only an easy tier with no task list; Gamma has
    /// an unknown tier next to a hard tier.
    fn sample() -> DiaryProgress {
        let json = r#"{
          "exported_at": "2026-01-01T12:00:00Z",
          "diaries": {
            "Alpha": {
              "easy": {"complete": true, "tasks_done": 2, "tasks": [
                {"name": "A1", "complete": true}, {"name": "A2", "complete": true}]},
              "medium": {"complete": true, "tasks_done": 5, "tasks": [
                {"name": "M1", "complete": true}, {"name": "M2", "complete": false}]}
            },
            "Beta": { "easy": {"complete": false, "tasks_done": 0} },
            "Gamma": { "hard": {"complete": false, "tasks_done": 1}, "mystery": {"complete": true, "tasks_done": 0} }
          }
        }"#;
        parse_diary_export(json.as_bytes()).unwrap()
    }

    fn query() -> Query {
        Query {
            source: None,
            area: None,
            tier: None,
            include_tasks: false,
            page: Page {
                offset: 0,
                limit: DEFAULT_LIMIT,
            },
        }
    }

    fn input() -> DiaryStatusInput {
        DiaryStatusInput {
            source: None,
            area: None,
            tier: None,
            include_tasks: None,
            offset: None,
            limit: None,
        }
    }

    fn run(query: &Query) -> DiaryStatus {
        diary_status(
            &DiaryReport::from(&sample()),
            query,
            ts("2026-01-01T12:01:00Z"),
        )
    }

    fn names(result: &DiaryStatus) -> Vec<&str> {
        result.areas.iter().map(|area| area.name.as_str()).collect()
    }

    #[test]
    fn the_three_observations_are_reported_side_by_side_without_reconciling() {
        let result = run(&query());

        let medium = &result.areas[0].tiers[1];
        assert_eq!(medium.tier, DiaryTierOutput::Medium);
        assert!(medium.flagged_complete);
        assert_eq!(medium.tasks_done, Some(5));
        assert_eq!(
            (medium.tasks_listed, medium.tasks_listed_complete),
            (Some(2), Some(1))
        );
        assert_eq!(medium.tasks, None);
    }

    #[test]
    fn a_tier_without_a_task_list_has_null_list_counts_not_zero() {
        let result = run(&query());

        let beta = &result.areas[1].tiers[0];
        assert_eq!(
            (beta.tasks_listed, beta.tasks_listed_complete),
            (None, None)
        );
    }

    #[test]
    fn counts_cover_everything_whatever_the_filters_and_page() {
        let filtered = Query {
            area: Some("beta".to_owned()),
            ..query()
        };

        let result = run(&filtered);

        assert_eq!(
            result.counts,
            DiaryCounts {
                areas_recorded: 3,
                tiers_recorded: 4,
                tiers_flagged_complete: 2
            }
        );
        assert_eq!(names(&result), ["Beta"]);
        assert_eq!(result.matched, 1);
    }

    #[test]
    fn tasks_are_returned_only_with_include_tasks_for_a_named_area() {
        let wanted = Query {
            area: Some("alpha".to_owned()),
            include_tasks: true,
            ..query()
        };

        let result = run(&wanted);

        let easy = &result.areas[0].tiers[0];
        let listed: Vec<(&str, bool)> = easy
            .tasks
            .as_ref()
            .unwrap()
            .iter()
            .map(|task| (task.name.as_str(), task.complete))
            .collect();
        assert_eq!(listed, [("A1", true), ("A2", true)]);
    }

    #[test]
    fn the_tier_filter_applies_inside_areas_and_drops_areas_without_it() {
        let hard = Query {
            tier: Some(DiaryTierOutput::Hard),
            ..query()
        };

        let result = run(&hard);

        assert_eq!(names(&result), ["Gamma"]);
        assert_eq!(result.areas[0].tiers.len(), 1);
        assert_eq!(result.areas[0].tiers[0].tier, DiaryTierOutput::Hard);
        assert_eq!(result.matched, 1);
    }

    #[test]
    fn areas_are_filtered_before_paging() {
        let easy = |offset, limit| Query {
            tier: Some(DiaryTierOutput::Easy),
            page: Page { offset, limit },
            ..query()
        };

        let first = run(&easy(0, 1));
        let second = run(&easy(1, 1));

        assert_eq!(
            (names(&first), first.matched, first.truncated),
            (vec!["Alpha"], 2, true)
        );
        assert_eq!(
            (names(&second), second.matched, second.truncated),
            (vec!["Beta"], 2, false)
        );
    }

    #[test]
    fn an_unrecorded_area_is_an_empty_ok_result() {
        let missing = Query {
            area: Some("nowhere".to_owned()),
            ..query()
        };

        let result = run(&missing);

        assert_eq!(result.areas, []);
        assert_eq!((result.matched, result.counts.areas_recorded), (0, 3));
    }

    #[test]
    fn warnings_name_the_area_and_never_change_the_observations() {
        let result = run(&query());

        assert!(
            result
                .warnings
                .contains(&DiaryWarningOutput::TaskCountMismatch {
                    area: "Alpha".to_owned(),
                    tier: DiaryTierOutput::Medium
                })
        );
        assert!(
            result
                .warnings
                .contains(&DiaryWarningOutput::CompleteWithIncompleteTask {
                    area: "Alpha".to_owned(),
                    tier: DiaryTierOutput::Medium
                })
        );
        assert!(result.warnings.contains(&DiaryWarningOutput::UnknownTier {
            area: "Gamma".to_owned()
        }));
        assert_eq!(result.warning_count, result.warnings.len());
        assert!(!result.warnings_truncated);
        // The contradictory tier is still reported exactly as exported.
        assert!(result.areas[0].tiers[1].flagged_complete);
    }

    #[test]
    fn a_future_export_time_gives_no_age() {
        let result = diary_status(
            &DiaryReport::from(&sample()),
            &query(),
            ts("2025-12-31T00:00:00Z"),
        );

        assert_eq!(result.observed.seconds_since_last_change, None);
        assert!(result.observed.exported_at_in_future);
    }

    #[test]
    fn long_names_are_cut_and_flagged() {
        let long = "x".repeat(MAX_NAME_CHARS + 5);
        let json = format!(
            r#"{{"exported_at":"2026-01-01T12:00:00Z","diaries":{{"{long}":{{"easy":{{"complete":false,"tasks_done":0,"tasks":[{{"name":"{long}","complete":false}}]}}}}}}}}"#
        );
        let progress = parse_diary_export(json.as_bytes()).unwrap();
        let wanted = Query {
            area: Some(long),
            include_tasks: true,
            ..query()
        };

        let result = diary_status(
            &DiaryReport::from(&progress),
            &wanted,
            ts("2026-01-01T12:00:00Z"),
        );

        assert!(result.areas[0].name_truncated);
        assert_eq!(result.areas[0].name.chars().count(), MAX_NAME_CHARS);
        let task = &result.areas[0].tiers[0].tasks.as_ref().unwrap()[0];
        assert!(task.name_truncated);
    }

    #[test]
    fn omitted_arguments_browse_the_first_default_page() {
        assert_eq!(input().into_query(), Ok(query()));
    }

    #[test]
    fn include_tasks_without_an_area_is_rejected() {
        let without_area = DiaryStatusInput {
            include_tasks: Some(true),
            ..input()
        };
        let with_area = DiaryStatusInput {
            include_tasks: Some(true),
            area: Some("Alpha".to_owned()),
            ..input()
        };

        assert!(without_area.into_query().is_err());
        assert!(with_area.into_query().is_ok());
    }

    #[test]
    fn empty_oversized_areas_and_bad_limits_are_rejected() {
        let area = |text: &str| DiaryStatusInput {
            area: Some(text.to_owned()),
            ..input()
        };
        assert!(area("  ").into_query().is_err());
        assert!(
            area(&"x".repeat(MAX_AREA_FILTER_BYTES + 1))
                .into_query()
                .is_err()
        );
        for limit in [0, u32::try_from(MAX_LIMIT).unwrap() + 1] {
            let bad = DiaryStatusInput {
                limit: Some(limit),
                ..input()
            };
            assert!(bad.into_query().is_err(), "limit {limit}");
        }
    }

    #[test]
    fn failures_name_diaries_json_and_never_a_path() {
        let failure = failure_for(&ExportReadError::FileNotFound, DIARY_FILE_NAME);

        assert!(
            failure.message.contains("diaries.json"),
            "{}",
            failure.message
        );
    }

    const DATA_SYNC_PROGRESS: &[u8] =
        include_bytes!("../../../character-data/tests/fixtures/data_sync/progress.synthetic.json");

    fn data_sync_run(query: &Query) -> DiaryStatus {
        let diaries = parse_data_sync_diaries(DATA_SYNC_PROGRESS).unwrap();
        diary_status(
            &DiaryReport::from(&diaries),
            query,
            ts("2026-11-03T18:05:12.345Z"),
        )
    }

    fn karamja_medium(result: &DiaryStatus) -> &DiaryTierOutputRow {
        let karamja = result
            .areas
            .iter()
            .find(|area| area.name == "Karamja")
            .unwrap();
        karamja
            .tiers
            .iter()
            .find(|tier| tier.tier == DiaryTierOutput::Medium)
            .unwrap()
    }

    #[test]
    fn data_sync_reports_an_incomplete_tier_with_some_tasks_done_as_incomplete() {
        let result = data_sync_run(&query());

        assert_eq!(result.source, DiarySourceOutput::OsrsDataSync);
        let medium = karamja_medium(&result);
        assert!(!medium.flagged_complete);
        assert_eq!(
            (medium.tasks_listed, medium.tasks_listed_complete),
            (Some(4), Some(2))
        );
        assert_eq!(result.warnings, []);
    }

    #[test]
    fn data_sync_has_no_exporter_count_and_never_names_or_identifies_tasks() {
        let wanted = Query {
            area: Some("karamja".to_owned()),
            include_tasks: true,
            ..query()
        };

        let result = data_sync_run(&wanted);

        for tier in &result.areas[0].tiers {
            assert_eq!(tier.tasks_done, None);
            assert_eq!(tier.tasks, None);
        }
        let json = serde_json::to_string(&result).unwrap();
        assert!(!json.contains("Synthetic Player"), "{json}");
    }

    #[test]
    fn data_sync_counts_and_time_describe_its_own_file() {
        let result = data_sync_run(&query());

        assert_eq!(
            result.counts,
            DiaryCounts {
                areas_recorded: 2,
                tiers_recorded: 6,
                tiers_flagged_complete: 2
            }
        );
        assert_eq!(result.observed.exported_at.text, "2026-11-03T18:04:12.345Z");
        assert_eq!(result.observed.seconds_since_last_change, Some(60));
        assert_eq!(result.observed.plugin_version, None);
        assert_eq!(
            result.observed.exported_at_meaning,
            DATA_SYNC_UPDATED_MEANING
        );
    }

    #[test]
    fn the_exporter_keeps_its_own_time_meaning_and_source() {
        let result = run(&query());

        assert_eq!(result.source, DiarySourceOutput::CharacterExporter);
        assert_ne!(
            result.observed.exported_at_meaning,
            DATA_SYNC_UPDATED_MEANING
        );
    }

    #[test]
    fn data_sync_warnings_name_the_area_and_tier() {
        let json = r#"{
          "updated": "2026-11-03T18:04:12Z",
          "diaries": {"Alpha": {"Easy": true, "Medium": false, "Mystery": true}},
          "diaryTasks": {"Alpha": {"Easy": "10", "Medium": "11"}}
        }"#;
        let diaries = parse_data_sync_diaries(json.as_bytes()).unwrap();

        let result = diary_status(
            &DiaryReport::from(&diaries),
            &query(),
            ts("2026-11-03T18:05:00Z"),
        );

        assert_eq!(
            result.warnings,
            [
                DiaryWarningOutput::CompleteWithIncompleteTask {
                    area: "Alpha".to_owned(),
                    tier: DiaryTierOutput::Easy
                },
                DiaryWarningOutput::IncompleteWithAllTasksDone {
                    area: "Alpha".to_owned(),
                    tier: DiaryTierOutput::Medium
                },
                DiaryWarningOutput::UnknownTier {
                    area: "Alpha".to_owned()
                },
            ]
        );
    }

    #[test]
    fn data_sync_is_the_default_source_only_when_it_is_configured() {
        let tool = |data_sync| DiaryStatusTool {
            export: LocalExportSource::unconfigured(),
            data_sync,
        };

        assert_eq!(
            tool(DataSyncSource::unconfigured()).default_source(),
            DiarySourceOutput::CharacterExporter
        );
        assert_eq!(
            tool(DataSyncSource::new(std::path::PathBuf::from("unused"))).default_source(),
            DiarySourceOutput::OsrsDataSync
        );
    }

    #[test]
    fn an_explicit_source_is_kept_in_the_query() {
        let input = DiaryStatusInput {
            source: Some(DiarySourceOutput::CharacterExporter),
            ..input()
        };

        assert_eq!(
            input.into_query().unwrap().source,
            Some(DiarySourceOutput::CharacterExporter)
        );
    }

    #[test]
    fn data_sync_failures_name_progress_json_and_its_setting() {
        let missing =
            data_sync_failure_for(&ExportReadError::FileNotFound, DATA_SYNC_PROGRESS_FILE_NAME);
        assert!(
            missing.message.contains("progress.json"),
            "{}",
            missing.message
        );

        let unset = data_sync_failure_for(
            &ExportReadError::NotConfigured,
            DATA_SYNC_PROGRESS_FILE_NAME,
        );
        assert!(unset.message.contains("OSRS_MCP_DATA_SYNC_DIR"));
        assert!(!unset.message.contains("RUNELITE"));
    }
}
