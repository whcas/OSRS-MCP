//! Local `report_gap` writes are available for the destinations configured on
//! this server. The report file uses the same operations as `osrs-mcp gaps`.
//!
//! [`ReportGap`] implements the shared [`McpTool`] contract. It is given the
//! kinds that have a destination, which it alone publishes, and the tool names
//! it may accept.
//!
//! A report is a short note kept in a local file: nothing is sent anywhere and
//! no issue is filed. It may be about a missing capability or a Wiki retrieval
//! problem. A page that is simply not imported is not a gap report but a
//! request in the Wiki queue: `missing_page` re-checks the exact title against
//! the local database and, if it is really missing, hands it to the same
//! operation as `request_wiki_pages`. That needs a writable queue and never
//! writes the report file.
//!
//! The text is chosen by the client, so it is bounded and checked before it is
//! stored, and never echoed back. Tool names must be tools this server lists.
//!
//! The two hints that point the Wiki tools at `report_gap` are here too.

use std::collections::BTreeSet;

use jiff::Timestamp;
use mcp_tool_contract::{McpTool, RegistrationError, ToolFailure, ToolMetadata};
use rmcp::{
    model::{ErrorData, JsonObject, ToolAnnotations},
    schemars::JsonSchema,
    serde_json,
};
use serde::{Deserialize, Serialize};

use super::availability::ReportKinds;
use super::export_output::bounded_name_to;
use super::wiki::{
    MAX_SITE_CHARS, MAX_TITLE_CHARS, WikiFailure, WikiFailureStatus, WikiSearch, WikiSourceOutput,
    source_output,
};
use super::wiki_page::found_page;
use super::wiki_request_pages::{blocking as add_to_queue, queue_unavailable};
use crate::gaps::commands::{self, GapCommandError, ReportRequest};
use crate::gaps::{
    GapField, GapReport, GapReportSource, GapStoreError, GapText, MAX_TEXT_CHARS, MAX_TOOLS,
    MissingCapability, RetrievalProblem,
};
use crate::wiki::commands::{self as wiki_commands, PageRequest};
use crate::wiki::queue_commands::{Motive, QueueChange};
use crate::wiki::{LocalWikiSource, Resolution, queue::RequestTitle};

/// The tool's name, as listed to clients and by `server_info`.
pub(super) const TOOL_NAME: &str = "report_gap";

/// Longest raw text accepted per field, in characters, before it is
/// normalised. Collapsing whitespace can only shorten text, so this only stops
/// an absurd value from being processed.
const MAX_RAW_CHARS: usize = 4 * MAX_TEXT_CHARS;

const PAGE_NEXT_STEPS: &str = "The page is now a request in the local Wiki queue; nothing was \
exported, fetched or imported and no report was written. A person exports it by hand and imports \
it. Carry on answering the person's question; do not report the same gap again in this task.";

const NEXT_STEPS: &str = "The report is kept in a local file for the person to review. Nothing \
was sent anywhere, no issue was filed and no Wiki page was requested. Carry on answering the \
person's question; do not report the same gap again in this task.";

const RETRIEVAL_HINT: &str = "If a fallback confirms that an already-imported page or section \
held the answer but search missed it, call report_gap with kind: \"retrieval_problem\" at most \
once per task for that gap. Zero hits alone prove neither a retrieval problem nor a missing page.";

fn report_description(kinds: ReportKinds) -> String {
    let mut text = String::from(
        "`report_gap` WRITES locally. Use only after falling back to another source, at most once per task for each gap. A search with no hits is not evidence of a gap. Keep each field to one short line without names, account details, item holdings, quoted chat or tool output. Nothing is sent anywhere or filed as an issue. Always keep answering the person.",
    );
    if kinds.reports() {
        text.push_str(" Record `missing_capability` (task, needed, optional tools) for something no tool could do, or `retrieval_problem` (query, page, optional section) when an imported page held the answer but search missed it. Repeats increment a count in the local report file.");
    }
    if kinds.missing_pages() {
        text.push_str(" Use `missing_page` (page, task, optional site) after `wiki_page` says an exact title is not imported. It re-checks the title and adds a confirmed miss to the local Wiki request queue like `request_wiki_pages`, without writing a report.");
    }
    text
}

/// Removes from the input schema the kinds that `kinds` has no destination for.
/// Fails unless the schema lists each kind as a named constant, so a change in
/// how it is generated cannot publish a disabled kind.
fn publish_only(kinds: ReportKinds, schema: &mut JsonObject) -> Result<(), RegistrationError> {
    let published = schema
        .get_mut("$defs")
        .and_then(|defs| defs.get_mut("GapKindInput"))
        .and_then(|kind| kind.get_mut("oneOf"))
        .and_then(serde_json::Value::as_array_mut)
        .filter(|published| published.iter().all(|kind| kind["const"].is_string()))
        .ok_or(RegistrationError::InvalidInputSchema)?;
    published.retain(|kind| {
        if kind["const"] == "missing_page" {
            kinds.missing_pages()
        } else {
            kinds.reports()
        }
    });
    Ok(())
}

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
    /// A page `wiki_page` says is not imported. Give `page`, `task` (why the
    /// page is wanted) and, optionally, `site`. Needs queue writes enabled.
    MissingPage,
}

/// Arguments of `report_gap`. The fields of the other kind must be absent.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(super) struct ReportGapInput {
    /// The kind of report to record at an available destination.
    kind: GapKindInput,
    /// `missing_capability`: what you were trying to do. `missing_page`: why the
    /// page is wanted. One short line of at most 200 characters; no names,
    /// account details, item holdings or quoted chat.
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
    /// `retrieval_problem`: the title of the imported page that held the answer.
    /// `missing_page`: the title `wiki_page` said is not imported. As
    /// `wiki_page` takes it.
    page: Option<String>,
    /// `retrieval_problem` only. The section that held the answer, at most 200
    /// characters, if known.
    section: Option<String>,
    /// `missing_page` only. The site name of the source, as `wiki_status` lists
    /// it. Only needed when the database holds more than one source.
    site: Option<String>,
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
    /// `missing_capability` and `retrieval_problem` only: true if no one had
    /// reported this gap before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_new: Option<bool>,
    /// `missing_capability` and `retrieval_problem` only: how many times this
    /// gap has been reported, this call included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub times_reported: Option<u64>,
    /// `missing_page` only: the page now requested in the local queue, as the
    /// queue spells it. For a redirect whose target is missing, the target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_page: Option<String>,
    /// `missing_page` only: the source whose queue was changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<WikiSourceOutput>,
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

/// The typed `report_gap` failure of the report file, or of the Wiki for a
/// missing page. Each is sent as it is.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum ReportGapFailure {
    Reports(GapFailure),
    Wiki(WikiFailure),
}

const fn reports_failed(failure: GapFailure) -> ToolFailure<ReportGapFailure> {
    ToolFailure::Payload(ReportGapFailure::Reports(failure))
}

const fn wiki_failed(failure: WikiFailure) -> ToolFailure<ReportGapFailure> {
    ToolFailure::Payload(ReportGapFailure::Wiki(failure))
}

/// A protocol error for arguments that decode but break a rule.
fn invalid_values(message: String) -> ToolFailure<ReportGapFailure> {
    ToolFailure::Protocol(ErrorData::invalid_params(message, None))
}

/// A protocol error for a blocking task that did not finish.
fn task_failed(message: &'static str) -> ToolFailure<ReportGapFailure> {
    ToolFailure::Protocol(ErrorData::internal_error(message, None))
}

/// The `report_gap` endpoint.
#[derive(Debug)]
pub(super) struct ReportGap {
    /// The kinds with a destination, which alone are described and published.
    pub(super) kinds: ReportKinds,
    /// The names a missing-capability report may list.
    pub(super) tool_names: BTreeSet<String>,
    pub(super) gaps: GapReportSource,
    pub(super) wiki: LocalWikiSource,
}

impl McpTool for ReportGap {
    type Request = ReportGapInput;
    type Response = GapReported;
    type Failure = ReportGapFailure;

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            TOOL_NAME,
            report_description(self.kinds),
            ToolAnnotations::with_title("Report a gap")
                .read_only(false)
                .destructive(false)
                .idempotent(false)
                .open_world(false),
        )
    }

    fn refine_input_schema(&self, schema: &mut JsonObject) -> Result<(), RegistrationError> {
        publish_only(self.kinds, schema)
    }

    // A kind that is not published can still be sent. It is refused because its
    // source has no destination for it.
    async fn execute(
        &self,
        input: Self::Request,
    ) -> Result<Self::Response, ToolFailure<Self::Failure>> {
        match input.kind {
            GapKindInput::MissingPage => self.request_missing_page(input).await,
            kind => self.record_gap(kind, input).await,
        }
    }
}

impl ReportGap {
    /// Counts a missing-capability or retrieval-problem report in the report
    /// file.
    async fn record_gap(
        &self,
        kind: GapKindInput,
        input: ReportGapInput,
    ) -> Result<GapReported, ToolFailure<ReportGapFailure>> {
        let report = self.gap_report(input).map_err(invalid_values)?;
        let reports = self
            .gaps
            .writable_reports()
            .ok_or_else(|| reports_failed(GapFailure::not_configured()))?;
        let request = ReportRequest {
            reports: reports.to_path_buf(),
            report,
            at: Timestamp::now(),
        };
        let recorded = tokio::task::spawn_blocking(move || commands::report(&request))
            .await
            .map_err(|_| task_failed("the report write task failed"))?
            .map_err(|error| reports_failed(failure(&error)))?;
        Ok(GapReported {
            status: GapOk::Ok,
            kind,
            is_new: Some(recorded.is_new),
            times_reported: Some(recorded.count.get()),
            requested_page: None,
            source: None,
            next_steps: NEXT_STEPS.to_owned(),
        })
    }

    /// Requests a page the Wiki tools say is not imported, after confirming
    /// against the local database that it really is missing.
    async fn request_missing_page(
        &self,
        input: ReportGapInput,
    ) -> Result<GapReported, ToolFailure<ReportGapFailure>> {
        let ask = missing_page_ask(input).map_err(invalid_values)?;
        if !self.wiki.queue_writes().allows_requests() {
            return Err(wiki_failed(WikiFailure::new(
                WikiFailureStatus::QueueWritesDisabled,
                "Wiki queue writes are disabled, so a missing page cannot be \
                 recorded. Nothing was recorded. Carry on answering without it.",
            )));
        }
        let corpus = self
            .wiki
            .corpus(ask.site.clone())
            .ok_or_else(|| wiki_failed(WikiFailure::not_configured()))?;
        let lookup = PageRequest {
            corpus,
            title: ask.title.as_str().to_owned(),
        };
        let found = tokio::task::spawn_blocking(move || wiki_commands::page(&lookup))
            .await
            .map_err(|_| task_failed("the page lookup task failed"))?
            .map_err(|error| wiki_failed(WikiFailure::from(&error)))?;
        let title = missing_title(&found.resolution, &ask.title).map_err(wiki_failed)?;
        let motive = Motive {
            reason: queue_reason(&ask.reason),
            priority: None,
        };
        let request = self
            .wiki
            .add_request(ask.site, vec![title], motive)
            .ok_or_else(|| wiki_failed(queue_unavailable()))?;
        let outcome = add_to_queue(request).await.map_err(ToolFailure::Protocol)?;
        outcome
            .map(|change| missing_page_output(&change))
            .map_err(wiki_failed)
    }

    /// The report the arguments describe, or fixed text saying which rule they
    /// break. The text never quotes an argument.
    fn gap_report(&self, input: ReportGapInput) -> Result<GapReport, String> {
        check_raw_lengths(&input)?;
        match input.kind {
            GapKindInput::MissingCapability => self.missing_capability(input),
            GapKindInput::RetrievalProblem => retrieval_problem(input),
            GapKindInput::MissingPage => {
                Err("a missing_page request is not a gap report".to_owned())
            }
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
            site,
            ..
        } = input;
        if query.is_some() || page.is_some() || section.is_some() || site.is_some() {
            return Err(
                "a missing_capability report takes task, needed and tools, not query, page, \
                 section or site"
                    .to_owned(),
            );
        }
        let task = task.ok_or("a missing_capability report needs a task")?;
        let needed = needed.ok_or("a missing_capability report needs needed")?;
        let tools = tools.unwrap_or_default();
        if tools.len() > MAX_TOOLS {
            return Err(format!("at most {MAX_TOOLS} tools may be listed"));
        }
        if tools.iter().any(|tool| !self.tool_names.contains(tool)) {
            return Err("tools must name tools this server lists".to_owned());
        }
        MissingCapability::new(&task, tools.iter().map(String::as_str), &needed)
            .map(GapReport::MissingCapability)
            .map_err(|error| error.to_string())
    }
}

/// `failure` with the hint to report the page, if `can_report` says this
/// server can record a missing page and the failure says an exact title is not
/// imported. Other failures are returned as they are.
///
/// The hint names the title that was looked up: the report re-checks it and
/// works out which page is missing, including when a redirect leads to a
/// section of it.
pub(super) fn with_missing_page_hint(failure: WikiFailure, can_report: bool) -> WikiFailure {
    let hintable = matches!(
        failure.status,
        WikiFailureStatus::PageNotImported | WikiFailureStatus::RedirectTargetNotImported
    );
    if !(hintable && can_report) {
        return failure;
    }
    failure.with_hint(
        "If the answer had to come from another source, you can record this once with \
         report_gap kind missing_page, page set to the title you asked for, the \
         same site if you gave one, and task saying why the page is \
         wanted. It is re-checked here before it is queued. Do not report it again in this \
         task, and keep answering either way.",
    )
}

/// Adds the retrieval-problem reminder to a search result if `can_report` says
/// one could be recorded. It is on every result, not only empty ones: the
/// server cannot tell whether hits answer the question.
pub(super) fn with_retrieval_hint(mut search: WikiSearch, can_report: bool) -> WikiSearch {
    search.hint = can_report.then(|| RETRIEVAL_HINT.to_owned());
    search
}

/// What a `missing_page` call asks for, after its arguments are checked.
struct MissingPageAsk {
    title: RequestTitle,
    reason: String,
    site: Option<String>,
}

/// The page request the arguments describe, or fixed text saying which
/// rule they break. The text never quotes an argument.
fn missing_page_ask(input: ReportGapInput) -> Result<MissingPageAsk, String> {
    check_raw_lengths(&input)?;
    let ReportGapInput {
        task,
        tools,
        needed,
        query,
        page,
        section,
        site,
        ..
    } = input;
    if tools.is_some() || needed.is_some() || query.is_some() || section.is_some() {
        return Err(
            "a missing_page report takes page, task and site, not tools, needed, query or \
             section"
                .to_owned(),
        );
    }
    if site
        .as_deref()
        .is_some_and(|site| site.chars().count() > MAX_SITE_CHARS)
    {
        return Err(format!("site must be at most {MAX_SITE_CHARS} characters"));
    }
    let page = page.ok_or("a missing_page report needs a page")?;
    let task = task.ok_or("a missing_page report needs a task: why the page is wanted")?;
    let title = RequestTitle::from_redirect_target(&page).map_err(|error| error.to_string())?;
    let reason = GapText::parse(GapField::Task, &task).map_err(|error| error.to_string())?;
    Ok(MissingPageAsk {
        title,
        reason: reason.as_str().to_owned(),
        site,
    })
}

/// The title to request, or why none should be.
///
/// An exact title that is not imported is requested as it is. A redirect that
/// is imported but leads to a title that is not is requested at its target,
/// the page that is actually missing, without any section the redirect names.
/// A title that leads to an imported page
/// is refused, since nothing is missing; the others fail as `wiki_page` does.
fn missing_title(resolution: &Resolution, asked: &RequestTitle) -> Result<String, WikiFailure> {
    match resolution {
        Resolution::Absent => Ok(asked.as_str().to_owned()),
        Resolution::MissingTarget { target, .. } => RequestTitle::from_redirect_target(
            target.as_str(),
        )
        .map(|page| page.as_str().to_owned())
        .map_err(|_| {
            WikiFailure::new(
                WikiFailureStatus::RedirectUnresolvable,
                "The redirect's target names no page that could be requested, so nothing was \
                 recorded.",
            )
        }),
        Resolution::Found { .. } => Err(WikiFailure::new(
            WikiFailureStatus::PageAlreadyImported,
            "The title leads to an imported page, so nothing is missing and nothing was \
             recorded. If that page lacks the answer, it is a retrieval problem, not a missing \
             page.",
        )),
        // `found_page` fails for a loop, a chain that is too long and an
        // ambiguous title, with the same fixed messages `wiki_page` gives.
        Resolution::Loop { .. }
        | Resolution::TooManyRedirects { .. }
        | Resolution::Ambiguous { .. } => Err(found_page(resolution).err().unwrap_or_else(|| {
            WikiFailure::new(
                WikiFailureStatus::DatabaseError,
                "The Wiki database could not be read.",
            )
        })),
    }
}

/// The queue's note for a page an agent reported: attributed, one line, and
/// within the queue's byte limit.
fn queue_reason(task: &str) -> String {
    const PREFIX: &str = "reported by an agent: ";
    const MAX_BYTES: usize = 512;
    let reason = format!("{PREFIX}{task}");
    let end = reason.floor_char_boundary(MAX_BYTES);
    reason[..end].to_owned()
}

fn missing_page_output(change: &QueueChange) -> GapReported {
    let requested = change.titles.first().map_or_else(String::new, |title| {
        bounded_name_to(title.as_str(), MAX_TITLE_CHARS).0
    });
    GapReported {
        status: GapOk::Ok,
        kind: GapKindInput::MissingPage,
        is_new: None,
        times_reported: None,
        requested_page: Some(requested),
        source: Some(source_output(&change.source)),
        next_steps: PAGE_NEXT_STEPS.to_owned(),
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
        site,
        ..
    } = input;
    if task.is_some() || tools.is_some() || needed.is_some() || site.is_some() {
        return Err(
            "a retrieval_problem report takes query, page and section, not task, tools, needed or site"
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

    fn title(text: &str) -> RequestTitle {
        RequestTitle::parse(text).unwrap()
    }

    #[test]
    fn a_schema_that_does_not_list_the_kinds_as_constants_cannot_be_narrowed() {
        for schema in [
            serde_json::json!({}),
            serde_json::json!({ "$defs": { "GapKindInput": { "enum": ["missing_page"] } } }),
            serde_json::json!({ "$defs": { "GapKindInput": { "oneOf": [{ "type": "string" }] } } }),
        ] {
            let mut schema = schema.as_object().unwrap().clone();
            assert_eq!(
                publish_only(ReportKinds::Queue, &mut schema),
                Err(RegistrationError::InvalidInputSchema),
                "{schema:?}"
            );
        }
    }

    #[test]
    fn an_exact_miss_requests_the_title_asked_for_and_a_dangling_redirect_its_target() {
        use crate::wiki::PageTitle;

        let asked = title("Fairy rings");
        assert_eq!(
            missing_title(&Resolution::Absent, &asked).unwrap(),
            "Fairy rings"
        );
        let dangling = Resolution::MissingTarget {
            target: PageTitle::new("Garden shed".to_owned()).unwrap(),
            redirects: Vec::new(),
        };
        assert_eq!(missing_title(&dangling, &asked).unwrap(), "Garden shed");
    }

    #[test]
    fn unusable_chains_fail_as_wiki_page_does() {
        let asked = title("Loop");
        for (resolution, expected) in [
            (
                Resolution::Loop {
                    redirects: Vec::new(),
                },
                WikiFailureStatus::RedirectUnresolvable,
            ),
            (
                Resolution::TooManyRedirects {
                    redirects: Vec::new(),
                },
                WikiFailureStatus::RedirectUnresolvable,
            ),
            (
                Resolution::Ambiguous {
                    pages: Vec::new(),
                    redirects: Vec::new(),
                },
                WikiFailureStatus::AmbiguousPage,
            ),
        ] {
            assert_eq!(
                missing_title(&resolution, &asked).unwrap_err().status,
                expected
            );
        }
    }

    #[test]
    fn the_queue_reason_is_attributed_and_kept_within_the_queue_limit_on_a_char_boundary() {
        assert_eq!(
            queue_reason("fast travel"),
            "reported by an agent: fast travel"
        );
        let long = queue_reason(&"é".repeat(200));
        assert!(long.len() <= 512);
        assert!(long.is_char_boundary(long.len()));
        assert!(long.starts_with("reported by an agent: é"));
    }
}
