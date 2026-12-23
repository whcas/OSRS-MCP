//! The opt-in `request_wiki_pages` tool: add Wiki page titles to the local
//! request queue.
//!
//! This is the one tool that writes, and it is only registered when the server
//! is started with queue writes on (see
//! [`QueueWriteSetting`](crate::wiki::QueueWriteSetting)); `server_info` then
//! names it as a write tool. Everything it does is
//! [`queue_commands::add`], the operation behind `osrs-mcp wiki queue add`, so
//! titles, reasons, priorities and repeated requests follow the queue's rules
//! and the two cannot drift. Here a request becomes a bounded call and an
//! error becomes a fixed, safe status.
//!
//! A request is a note for a person: nothing is exported, imported or fetched,
//! no site is contacted, and neither the Wiki database nor any request already
//! on file is deleted. A repeated title merges its reason and keeps the highest
//! priority; a dismissed request is reopened.

use rmcp::{
    handler::server::{tool::schema_for_output, wrapper::Parameters},
    model::{CallToolResult, ErrorData},
    schemars::JsonSchema,
    tool, tool_router,
};
use serde::{Deserialize, Serialize};

use super::OsrsMcpServer;
use super::export_output::bounded_name_to;
use super::wiki::{
    MAX_SITE_CHARS, MAX_TITLE_CHARS, WikiFailure, WikiFailureStatus, WikiOk, WikiSourceOutput,
    into_wiki_result, source_output,
};
use crate::wiki::queue::QueueError;
use crate::wiki::queue_commands::{self, AddRequest, Motive, QueueChange, QueueCommandError};
use crate::wiki::request_store::RequestStoreError;

/// The tool's name, as listed to clients and by `server_info`.
pub(super) const TOOL_NAME: &str = "request_wiki_pages";

/// Most titles one call may request.
const MAX_TITLES: usize = 25;
/// Longest title accepted, in characters. The queue's own limit (255 bytes) is
/// stricter; this only keeps an absurd value from reaching it.
const MAX_TITLE_INPUT_CHARS: usize = 255;
/// Longest reason accepted, in characters; the queue's own limit is 512 bytes.
const MAX_REASON_INPUT_CHARS: usize = 512;

const NEXT_STEPS: &str = "The titles are now requests in the local queue; nothing was exported, \
fetched or imported. `wiki_requests` lists what is waiting. A person pastes those titles into \
Special:Export on the Wiki, imports the XML with `osrs-mcp wiki import`, then runs \
`osrs-mcp wiki queue reconcile`.";

/// Arguments of `request_wiki_pages`.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct RequestWikiPagesInput {
    /// The page titles to request, 1 to 25. Spaces and underscores are the
    /// same, and a title repeated in this or an earlier call is one request.
    /// Each at most 255 bytes; titles containing `#`, brackets, `|`, `%`, `\`
    /// or control characters are refused.
    titles: Vec<String>,
    /// Why the pages are wanted: one non-empty line of at most 512 bytes,
    /// kept with each request.
    reason: String,
    /// How urgent the request is, 0 to 255; higher is exported first. Absent
    /// is 0. A request keeps the highest priority it was given.
    priority: Option<u8>,
    /// The site name of the source the queue is for, as `wiki_status` lists
    /// it. Only needed when the database holds more than one source.
    site: Option<String>,
}

/// Successful result of `request_wiki_pages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct WikiPagesRequested {
    /// Always `ok`.
    pub status: WikiOk,
    /// The source whose queue was changed.
    pub source: WikiSourceOutput,
    /// The titles now requested, as the queue spells them (underscores as
    /// spaces, first letter capitalised) and without repeats, in the order
    /// given. A title that was already requested is listed too: its reason is
    /// merged and its priority is the higher of the two.
    pub requested: Vec<String>,
    /// How many titles are in `requested`.
    pub requested_count: usize,
    /// What happens next, and what this tool did not do.
    pub next_steps: String,
}

#[tool_router(router = wiki_request_pages_router, vis = "pub(super)")]
impl OsrsMcpServer {
    /// Adds pages to the local request queue.
    #[tool(
        name = "request_wiki_pages",
        description = "WRITES the local Wiki request queue (this server's only write tool; it \
                       exists only because the person enabled it). Records up to 25 page titles \
                       as requests with a one-line reason and an optional priority, so a person \
                       can export them by hand. It adds or merges requests (a repeated title \
                       keeps all its reasons and its highest priority; a dismissed request is \
                       reopened) and never deletes a request, a page or the Wiki database. It \
                       exports, fetches and imports nothing and contacts no site: `wiki_requests` \
                       then lists what is waiting. Titles with #, brackets, |, % or backslashes \
                       are refused. Needs OSRS_MCP_WIKI_DB and OSRS_MCP_WIKI_QUEUE, and creates \
                       the queue file if it does not exist.",
        annotations(
            title = "Request Wiki pages",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        ),
        output_schema = schema_for_output::<WikiPagesRequested>()
    )]
    async fn request_wiki_pages(
        &self,
        Parameters(input): Parameters<RequestWikiPagesInput>,
    ) -> Result<CallToolResult, ErrorData> {
        input
            .validate()
            .map_err(|message| ErrorData::invalid_params(message, None))?;
        if self.wiki_source.corpus(None).is_none() {
            return into_wiki_result::<WikiPagesRequested>(Err(WikiFailure::not_configured()));
        }
        let RequestWikiPagesInput {
            titles,
            reason,
            priority,
            site,
        } = input;
        let motive = Motive { reason, priority };
        let Some(request) = self.wiki_source.add_request(site, titles, motive) else {
            return into_wiki_result::<WikiPagesRequested>(Err(queue_unavailable()));
        };
        let outcome = blocking(request).await?;
        into_wiki_result(outcome.map(|change| requested_output(&change)))
    }
}

impl RequestWikiPagesInput {
    fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_TITLES).contains(&self.titles.len()) {
            return Err(format!(
                "titles must hold between 1 and {MAX_TITLES} titles"
            ));
        }
        if self
            .titles
            .iter()
            .any(|title| title.chars().count() > MAX_TITLE_INPUT_CHARS)
        {
            return Err(format!(
                "each title must be at most {MAX_TITLE_INPUT_CHARS} characters"
            ));
        }
        if self.reason.chars().count() > MAX_REASON_INPUT_CHARS {
            return Err(format!(
                "reason must be at most {MAX_REASON_INPUT_CHARS} characters"
            ));
        }
        if self
            .site
            .as_deref()
            .is_some_and(|site| site.chars().count() > MAX_SITE_CHARS)
        {
            return Err(format!("site must be at most {MAX_SITE_CHARS} characters"));
        }
        Ok(())
    }
}

/// Writes the queue off the async runtime.
pub(super) async fn blocking(
    request: AddRequest,
) -> Result<Result<QueueChange, WikiFailure>, ErrorData> {
    tokio::task::spawn_blocking(move || queue_commands::add(&request))
        .await
        .map(|result| result.map_err(|error| add_failure(&error)))
        .map_err(|_| ErrorData::internal_error("the queue write task failed", None))
}

pub(super) fn queue_unavailable() -> WikiFailure {
    WikiFailure::new(
        WikiFailureStatus::QueueNotConfigured,
        "No request queue is configured. Set OSRS_MCP_WIKI_QUEUE to the queue file this tool \
         should add to; it is created if it does not exist.",
    )
}

pub(super) fn add_failure(error: &QueueCommandError) -> WikiFailure {
    match error {
        QueueCommandError::Corpus(error) => WikiFailure::from(error),
        QueueCommandError::Rejected(error)
        | QueueCommandError::Store(RequestStoreError::Queue(error)) => refused(*error),
        QueueCommandError::NoTitles => refused(QueueError::InvalidTitle),
        QueueCommandError::Store(
            RequestStoreError::UnsupportedSchema { .. }
            | RequestStoreError::NotCurrentSchema { .. }
            | RequestStoreError::Corrupt { what: "schema" },
        ) => WikiFailure::new(
            WikiFailureStatus::QueueNotCurrent,
            "The request queue file is not at a version this server can write. Nothing was \
             recorded; use a queue made by this version.",
        ),
        _ => WikiFailure::new(
            WikiFailureStatus::QueueError,
            "The request could not be recorded. Nothing was changed.",
        ),
    }
}

/// A request the queue's rules refuse. The message names the rule, never the
/// title or reason, and the queue is left as it was.
fn refused(error: QueueError) -> WikiFailure {
    let message = match error {
        QueueError::TitleTooLong => "A title is longer than 255 bytes.",
        QueueError::InvalidTitle => {
            "A title is empty or holds a character the queue refuses (#, brackets, |, %, a \
             backslash or a control character)."
        }
        QueueError::InvalidReason => {
            "The reason must be one non-empty line of at most 512 bytes with no control \
             characters."
        }
        QueueError::TooManyReasons => {
            "A requested page already has eight distinct reasons; reuse one of them."
        }
        QueueError::TooManyRequests => "The queue already holds 1,000 requests for this source.",
        _ => "The queue's rules refuse this request.",
    };
    WikiFailure::new(
        WikiFailureStatus::RequestRefused,
        &format!("{message} Nothing was recorded."),
    )
}

fn requested_output(change: &QueueChange) -> WikiPagesRequested {
    let requested: Vec<String> = change
        .titles
        .iter()
        .map(|title| bounded_name_to(title.as_str(), MAX_TITLE_CHARS).0)
        .collect();
    WikiPagesRequested {
        status: WikiOk::Ok,
        source: source_output(&change.source),
        requested_count: requested.len(),
        requested,
        next_steps: NEXT_STEPS.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiki::SourceId;
    use crate::wiki::queue::RequestTitle;

    fn input(titles: Vec<String>, reason: &str) -> RequestWikiPagesInput {
        RequestWikiPagesInput {
            titles,
            reason: reason.to_owned(),
            priority: None,
            site: None,
        }
    }

    fn titles(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("Page {index}")).collect()
    }

    #[test]
    fn the_number_of_titles_is_bounded_at_both_ends() {
        assert!(input(titles(1), "a note").validate().is_ok());
        assert!(input(titles(MAX_TITLES), "a note").validate().is_ok());
        assert!(input(Vec::new(), "a note").validate().is_err());
        assert!(input(titles(MAX_TITLES + 1), "a note").validate().is_err());
    }

    #[test]
    fn title_reason_and_site_lengths_are_bounded_in_characters() {
        let at = |text: &str, length: usize| text.repeat(length);
        assert!(input(vec![at("é", 255)], "a note").validate().is_ok());
        assert!(input(vec![at("é", 256)], "a note").validate().is_err());
        assert!(input(titles(1), &at("é", 512)).validate().is_ok());
        assert!(input(titles(1), &at("é", 513)).validate().is_err());
        let mut sited = input(titles(1), "a note");
        sited.site = Some(at("é", MAX_SITE_CHARS));
        assert!(sited.validate().is_ok());
        sited.site = Some(at("é", MAX_SITE_CHARS + 1));
        assert!(sited.validate().is_err());
    }

    #[test]
    fn each_rule_has_its_own_message_that_says_nothing_was_recorded() {
        let rules = [
            QueueError::TitleTooLong,
            QueueError::InvalidTitle,
            QueueError::InvalidReason,
            QueueError::TooManyReasons,
            QueueError::TooManyRequests,
            QueueError::UnknownRequest,
        ];
        let messages: Vec<String> = rules.iter().map(|rule| refused(*rule).message).collect();
        for message in &messages {
            assert!(message.ends_with("Nothing was recorded."), "{message}");
        }
        let mut distinct = messages.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), messages.len());
    }

    #[test]
    fn a_rule_refused_inside_the_store_is_a_refusal_too() {
        let direct = add_failure(&QueueCommandError::Rejected(QueueError::InvalidReason));
        let stored = add_failure(&QueueCommandError::Store(RequestStoreError::Queue(
            QueueError::InvalidReason,
        )));
        assert_eq!(direct, stored);
        assert_eq!(direct.status, WikiFailureStatus::RequestRefused);
    }

    #[test]
    fn the_output_lists_the_canonical_titles_and_the_source() {
        let source = SourceId::new(
            "Example Wiki".to_owned(),
            None,
            "https://wiki.example/w/Main_Page".to_owned(),
        )
        .unwrap();
        let change = QueueChange {
            source,
            titles: vec![RequestTitle::parse("fairy_rings").unwrap()],
        };
        let output = requested_output(&change);
        assert_eq!(output.requested, ["Fairy rings"]);
        assert_eq!(output.requested_count, 1);
        assert_eq!(output.source.site_name, "Example Wiki");
    }
}
