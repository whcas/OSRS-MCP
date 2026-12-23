//! The opt-in `report_gap` tool: record that a task needed something this
//! server could not supply.
//!
//! With `request_wiki_pages` this is one of the two tools that write, and it is
//! only registered when the server is started with gap reports on (see
//! [`GapReportSetting`](crate::gaps::GapReportSetting)); `server_info` then
//! names it as a write tool. Everything it does is
//! [`gaps::commands::report`](crate::gaps::commands::report), the same store
//! `osrs-mcp gaps` reads, so the rules cannot drift. Here a call becomes a
//! bounded request and an error becomes a fixed, safe status.
//!
//! A report is a short note kept in a local file: nothing is sent anywhere, no
//! issue is filed and no Wiki page is requested. It may be about a missing
//! capability or a Wiki retrieval problem; a page that is simply not imported
//! is a request in the Wiki queue, not a gap report.
//!
//! The text is chosen by the client, so it is bounded and checked before it is
//! stored, and never echoed back. Tool names must be tools this server lists.

use jiff::Timestamp;
use rmcp::{
    handler::server::{tool::schema_for_output, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, ErrorData},
    schemars::JsonSchema,
    serde_json, tool, tool_router,
};
use serde::{Deserialize, Serialize};

use super::OsrsMcpServer;
use crate::gaps::commands::{self, GapCommandError, ReportRequest};
use crate::gaps::{
    GapKind, GapReport, GapStoreError, MAX_TEXT_CHARS, MAX_TOOLS, MissingCapability,
    RetrievalProblem,
};

/// The tool's name, as listed to clients and by `server_info`.
pub(super) const TOOL_NAME: &str = "report_gap";

/// Longest raw text accepted per field, in characters, before it is
/// normalised. Collapsing whitespace can only shorten text, so this only stops
/// an absurd value from being processed.
const MAX_RAW_CHARS: usize = 4 * MAX_TEXT_CHARS;

const NEXT_STEPS: &str = "The report is kept in a local file for the person to review. Nothing \
was sent anywhere, no issue was filed and no Wiki page was requested. Carry on answering the \
person's question; do not report the same gap again in this task.";

/// What kind of gap is being reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub enum GapKindInput {
    /// A task the tools could not finish. Give `task`, `needed` and,
    /// optionally, `tools`.
    MissingCapability,
    /// A search that missed an imported page's answer. Give `query`, `page`
    /// and, optionally, `section`.
    RetrievalProblem,
}

impl From<GapKindInput> for GapKind {
    fn from(kind: GapKindInput) -> Self {
        match kind {
            GapKindInput::MissingCapability => Self::MissingCapability,
            GapKindInput::RetrievalProblem => Self::RetrievalProblem,
        }
    }
}

/// Arguments of `report_gap`. The fields of the other kind must be absent.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct ReportGapInput {
    /// `missing_capability` or `retrieval_problem`.
    kind: GapKindInput,
    /// `missing_capability` only. What you were trying to do, in one short line
    /// of at most 200 characters. No names, account details, item holdings or
    /// quoted chat.
    task: Option<String>,
    /// `missing_capability` only. Names of this server's tools that could supply
    /// part of the task, at most 8. May be empty or absent.
    tools: Option<Vec<String>>,
    /// `missing_capability` only. What was still needed, in one short line of at
    /// most 200 characters. The same wording for the same gap is counted once.
    needed: Option<String>,
    /// `retrieval_problem` only. The search that failed to surface the answer,
    /// at most 200 characters.
    query: Option<String>,
    /// `retrieval_problem` only. The title of the imported page that held the
    /// answer, as `wiki_page` takes it.
    page: Option<String>,
    /// `retrieval_problem` only. The section that held the answer, at most 200
    /// characters, if known.
    section: Option<String>,
}

/// Always `ok`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub enum GapOk {
    /// The call succeeded.
    Ok,
}

/// Successful result of `report_gap`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct GapReported {
    /// Always `ok`.
    pub status: GapOk,
    /// The kind of gap recorded.
    pub kind: GapKindInput,
    /// True if no one had reported this gap before.
    pub is_new: bool,
    /// How many times this gap has been reported, this call included.
    pub times_reported: u64,
    /// What happens next, and what this tool did not do.
    pub next_steps: String,
}

/// Which way a `report_gap` call can fail, as a fixed status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub enum GapFailureStatus {
    /// `OSRS_MCP_GAP_REPORTS` is unset or empty, so there is nowhere to record.
    NotConfigured,
    /// The file is not at a version this server writes. Nothing was recorded.
    ReportsNotCurrent,
    /// The file already holds as many open reports as it may and this gap is
    /// new. Nothing was recorded.
    ReportsFull,
    /// The report could not be recorded. Nothing was changed.
    ReportsError,
}

/// A failed `report_gap` call, sent as the text of an error result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct GapFailure {
    /// What went wrong.
    pub status: GapFailureStatus,
    /// Fixed explanatory text, safe to show. It never quotes a report.
    pub message: String,
}

impl GapFailure {
    fn new(status: GapFailureStatus, message: &str) -> Self {
        Self {
            status,
            message: format!("{message} Carry on answering without it."),
        }
    }

    fn not_configured() -> Self {
        Self::new(
            GapFailureStatus::NotConfigured,
            "No gap report file is configured. Set OSRS_MCP_GAP_REPORTS to the file reports \
             should be kept in; it is created if it does not exist.",
        )
    }
}

#[tool_router(router = gap_report_router, vis = "pub(super)")]
impl OsrsMcpServer {
    /// Records a gap in a local file.
    #[tool(
        name = "report_gap",
        description = "WRITES a short note to a local file for the person to review (this server \
                       offers it only because the person enabled it). Use it only after you fell \
                       back to another source and now know what this server was missing, and at \
                       most once per gap in a task. Kinds: `missing_capability` (task, needed, \
                       optional tools) for something no tool could do, and `retrieval_problem` \
                       (query, page, optional section) when an imported page held the answer but \
                       search did not surface it. For a page that is not imported at all use \
                       `request_wiki_pages` instead. Keep every field to one short line: no \
                       names, account details, item holdings, quoted chat or tool output. Same \
                       wording for the same gap is counted once, not stored again. Nothing is \
                       sent anywhere and no issue is filed. Whether it succeeds or fails, keep \
                       answering the person.",
        annotations(
            title = "Report a gap",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        ),
        output_schema = schema_for_output::<GapReported>()
    )]
    async fn report_gap(
        &self,
        Parameters(input): Parameters<ReportGapInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let kind = input.kind;
        let report = self
            .gap_report(input)
            .map_err(|message| ErrorData::invalid_params(message, None))?;
        let Some(reports) = self.gap_source.writable_reports() else {
            return into_result(Err(GapFailure::not_configured()));
        };
        let request = ReportRequest {
            reports: reports.to_path_buf(),
            report,
            at: Timestamp::now(),
        };
        let outcome = tokio::task::spawn_blocking(move || commands::report(&request))
            .await
            .map_err(|_| ErrorData::internal_error("the report write task failed", None))?;
        into_result(
            outcome
                .map_err(|error| failure(&error))
                .map(|recorded| GapReported {
                    status: GapOk::Ok,
                    kind,
                    is_new: recorded.is_new,
                    times_reported: recorded.count.get(),
                    next_steps: NEXT_STEPS.to_owned(),
                }),
        )
    }
}

impl OsrsMcpServer {
    /// The report the arguments describe, or fixed text saying which rule they
    /// break. The text never quotes an argument.
    fn gap_report(&self, input: ReportGapInput) -> Result<GapReport, String> {
        check_raw_lengths(&input)?;
        match input.kind {
            GapKindInput::MissingCapability => self.missing_capability(input),
            GapKindInput::RetrievalProblem => retrieval_problem(input),
        }
    }

    fn missing_capability(&self, input: ReportGapInput) -> Result<GapReport, String> {
        let ReportGapInput {
            task,
            tools,
            needed,
            query,
            page,
            section,
            ..
        } = input;
        if query.is_some() || page.is_some() || section.is_some() {
            return Err(
                "a missing_capability report takes task, needed and tools, not query, page or \
                 section"
                    .to_owned(),
            );
        }
        let task = task.ok_or("a missing_capability report needs a task")?;
        let needed = needed.ok_or("a missing_capability report needs needed")?;
        let tools = tools.unwrap_or_default();
        if tools.len() > MAX_TOOLS {
            return Err(format!("at most {MAX_TOOLS} tools may be listed"));
        }
        if tools.iter().any(|tool| !self.lists_tool(tool)) {
            return Err("tools must name tools this server lists".to_owned());
        }
        MissingCapability::new(&task, tools.iter().map(String::as_str), &needed)
            .map(GapReport::MissingCapability)
            .map_err(|error| error.to_string())
    }

    fn lists_tool(&self, name: &str) -> bool {
        self.tool_router.has_route(name)
    }
}

fn retrieval_problem(input: ReportGapInput) -> Result<GapReport, String> {
    let ReportGapInput {
        task,
        tools,
        needed,
        query,
        page,
        section,
        ..
    } = input;
    if task.is_some() || tools.is_some() || needed.is_some() {
        return Err(
            "a retrieval_problem report takes query, page and section, not task, tools or needed"
                .to_owned(),
        );
    }
    let query = query.ok_or("a retrieval_problem report needs a query")?;
    let page = page.ok_or("a retrieval_problem report needs a page")?;
    RetrievalProblem::new(&query, &page, section.as_deref())
        .map(GapReport::RetrievalProblem)
        .map_err(|error| error.to_string())
}

/// Refuses an absurdly long field before it is processed.
fn check_raw_lengths(input: &ReportGapInput) -> Result<(), String> {
    let texts = [
        &input.task,
        &input.needed,
        &input.query,
        &input.page,
        &input.section,
    ];
    let too_long = texts
        .into_iter()
        .flatten()
        .any(|text| text.chars().count() > MAX_RAW_CHARS);
    if too_long {
        return Err(format!(
            "every field must be at most {MAX_TEXT_CHARS} characters"
        ));
    }
    Ok(())
}

fn failure(error: &GapCommandError) -> GapFailure {
    match error {
        GapCommandError::Store(GapStoreError::TooManyOpenReports) => GapFailure::new(
            GapFailureStatus::ReportsFull,
            "The report file already holds as many open reports as it may. Nothing was \
             recorded.",
        ),
        GapCommandError::Store(
            GapStoreError::UnsupportedSchema { .. }
            | GapStoreError::NotCurrentSchema { .. }
            | GapStoreError::Corrupt { what: "schema" },
        ) => GapFailure::new(
            GapFailureStatus::ReportsNotCurrent,
            "The report file is not at a version this server can write. Nothing was recorded.",
        ),
        _ => GapFailure::new(
            GapFailureStatus::ReportsError,
            "The report could not be recorded. Nothing was changed.",
        ),
    }
}

/// Serialises the outcome: a failure is an error result whose text is the
/// failure as JSON, with no structured content.
fn into_result(outcome: Result<GapReported, GapFailure>) -> Result<CallToolResult, ErrorData> {
    let internal = |_| ErrorData::internal_error("the result could not be serialised", None);
    match outcome {
        Ok(output) => serde_json::to_value(output)
            .map(CallToolResult::structured)
            .map_err(internal),
        Err(failure) => serde_json::to_string(&failure)
            .map(|text| CallToolResult::error(vec![ContentBlock::text(text)]))
            .map_err(internal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_failures_map_to_fixed_statuses_that_quote_nothing() {
        let full = failure(&GapCommandError::Store(GapStoreError::TooManyOpenReports));
        assert_eq!(full.status, GapFailureStatus::ReportsFull);
        let old = failure(&GapCommandError::Store(GapStoreError::NotCurrentSchema {
            found: 0,
            required: 1,
        }));
        assert_eq!(old.status, GapFailureStatus::ReportsNotCurrent);
        let other = failure(&GapCommandError::FileMissing);
        assert_eq!(other.status, GapFailureStatus::ReportsError);
        for failure in [full, old, other] {
            assert!(failure.message.ends_with("Carry on answering without it."));
        }
    }
}
