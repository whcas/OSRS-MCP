//! Local `report_gap` writes are available for the destinations configured on
//! this server. The report file uses the same operations as `osrs-mcp gaps`.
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

use jiff::Timestamp;
use rmcp::{
    handler::server::{tool::schema_for_output, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, ErrorData},
    schemars::JsonSchema,
    serde_json, tool, tool_router,
};
use serde::{Deserialize, Serialize};

use super::OsrsMcpServer;
use super::export_output::bounded_name_to;
use super::wiki::{
    MAX_SITE_CHARS, MAX_TITLE_CHARS, WikiFailure, WikiFailureStatus, WikiSearch, WikiSourceOutput,
    into_wiki_result, source_output,
};
use super::wiki_page::found_page;
use super::wiki_request_pages::{blocking as add_to_queue, queue_unavailable};
use crate::gaps::commands::{self, GapCommandError, ReportRequest};
use crate::gaps::{
    GapField, GapReport, GapStoreError, GapText, MAX_TEXT_CHARS, MAX_TOOLS, MissingCapability,
    RetrievalProblem,
};
use crate::wiki::commands::{self as wiki_commands, PageRequest};
use crate::wiki::queue_commands::{Motive, QueueChange};
use crate::wiki::{Resolution, queue::RequestTitle};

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

fn report_description(reports: bool, pages: bool) -> String {
    let mut text = String::from(
        "`report_gap` WRITES locally. Use only after falling back to another source, at most once per task for each gap. A search with no hits is not evidence of a gap. Keep each field to one short line without names, account details, item holdings, quoted chat or tool output. Nothing is sent anywhere or filed as an issue. Always keep answering the person.",
    );
    if reports {
        text.push_str(" Record `missing_capability` (task, needed, optional tools) for something no tool could do, or `retrieval_problem` (query, page, optional section) when an imported page held the answer but search missed it. Repeats increment a count in the local report file.");
    }
    if pages {
        text.push_str(" Use `missing_page` (page, task, optional site) after `wiki_page` says an exact title is not imported. It re-checks the title and adds a confirmed miss to the local Wiki request queue like `request_wiki_pages`, without writing a report.");
    }
    text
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
struct ReportGapInput {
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

#[tool_router(router = gap_report_router, vis = "pub(super)")]
impl OsrsMcpServer {
    /// Records a gap in a local file.
    #[tool(
        name = "report_gap",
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
        match input.kind {
            GapKindInput::MissingPage => self.request_missing_page(input).await,
            kind => self.record_gap(kind, input).await,
        }
    }
}

impl OsrsMcpServer {
    /// Both source builders can change the available report kinds.
    pub(super) fn refresh_gap_route(&mut self) {
        self.tool_router.remove_route(TOOL_NAME);
        let reports = self.gap_source.writable_reports().is_some();
        let pages =
            self.gap_source.writes().allows_reports() && self.wiki_source.can_add_requests();
        if !reports && !pages {
            return;
        }
        let mut router = Self::gap_report_router();
        if let Some(route) = router.map.get_mut(TOOL_NAME) {
            route.attr.description = Some(report_description(reports, pages).into());
            let schema = std::sync::Arc::make_mut(&mut route.attr.input_schema);
            if let Some(kinds) = schema
                .get_mut("$defs")
                .and_then(|defs| defs.get_mut("GapKindInput"))
                .and_then(|kind| kind.get_mut("oneOf"))
                .and_then(serde_json::Value::as_array_mut)
            {
                kinds.retain(|kind| {
                    if kind["const"] == "missing_page" {
                        pages
                    } else {
                        reports
                    }
                });
            }
        }
        self.tool_router.merge(router);
    }

    /// Counts a missing-capability or retrieval-problem report in the report
    /// file.
    async fn record_gap(
        &self,
        kind: GapKindInput,
        input: ReportGapInput,
    ) -> Result<CallToolResult, ErrorData> {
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
                    is_new: Some(recorded.is_new),
                    times_reported: Some(recorded.count.get()),
                    requested_page: None,
                    source: None,
                    next_steps: NEXT_STEPS.to_owned(),
                }),
        )
    }

    /// Requests a page the Wiki tools say is not imported, after confirming
    /// against the local database that it really is missing.
    async fn request_missing_page(
        &self,
        input: ReportGapInput,
    ) -> Result<CallToolResult, ErrorData> {
        let ask = Self::missing_page_ask(input)
            .map_err(|message| ErrorData::invalid_params(message, None))?;
        if !self.wiki_source.queue_writes().allows_requests() {
            return into_wiki_result::<GapReported>(Err(WikiFailure::new(
                WikiFailureStatus::QueueWritesDisabled,
                "The person has not enabled Wiki queue writes, so a missing page cannot be \
                 recorded. Nothing was recorded. Carry on answering without it.",
            )));
        }
        let Some(corpus) = self.wiki_source.corpus(ask.site.clone()) else {
            return into_wiki_result::<GapReported>(Err(WikiFailure::not_configured()));
        };
        let lookup = PageRequest {
            corpus,
            title: ask.title.as_str().to_owned(),
        };
        let found = tokio::task::spawn_blocking(move || wiki_commands::page(&lookup))
            .await
            .map_err(|_| ErrorData::internal_error("the page lookup task failed", None))?;
        let report = match found {
            Ok(report) => report,
            Err(error) => {
                return into_wiki_result::<GapReported>(Err(WikiFailure::from(&error)));
            }
        };
        let title = match missing_title(&report.resolution, &ask.title) {
            Ok(title) => title,
            Err(failure) => return into_wiki_result::<GapReported>(Err(failure)),
        };
        let motive = Motive {
            reason: queue_reason(&ask.reason),
            priority: None,
        };
        let Some(request) = self.wiki_source.add_request(ask.site, vec![title], motive) else {
            return into_wiki_result::<GapReported>(Err(queue_unavailable()));
        };
        let outcome = add_to_queue(request).await?;
        into_wiki_result(outcome.map(|change| missing_page_output(&change)))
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

    /// `failure` with the hint to report the page, when this server can: the
    /// failure says an exact title is not imported, `report_gap` is on, and
    /// queue writes are on with a database and queue configured. Other
    /// failures are returned as they are.
    ///
    /// The hint names the title that was looked up: the report re-checks it
    /// and works out which page is missing, including when a redirect leads
    /// to a section of it.
    pub(super) fn with_missing_page_hint(&self, failure: WikiFailure) -> WikiFailure {
        let hintable = matches!(
            failure.status,
            WikiFailureStatus::PageNotImported | WikiFailureStatus::RedirectTargetNotImported
        );
        let can_report =
            self.tool_router.has_route(TOOL_NAME) && self.wiki_source.can_add_requests();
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

    /// Adds the retrieval-problem reminder to a search result, if a report
    /// could be recorded. It is on every result, not only empty ones: the
    /// server cannot tell whether hits answer the question.
    pub(super) fn with_retrieval_hint(&self, mut search: WikiSearch) -> WikiSearch {
        search.hint = self
            .gap_source
            .writable_reports()
            .map(|_| RETRIEVAL_HINT.to_owned());
        search
    }
}

/// What a `missing_page` call asks for, after its arguments are checked.
struct MissingPageAsk {
    title: RequestTitle,
    reason: String,
    site: Option<String>,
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

impl OsrsMcpServer {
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

    fn title(text: &str) -> RequestTitle {
        RequestTitle::parse(text).unwrap()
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
