//! Rules for a gap report: what an agent could not get from this server.
//!
//! A report is a short, bounded note, never a transcript. Every report is built
//! through a constructor that applies the same limits, so a caller cannot hold
//! one that the rules refuse and the store can rebuild every row it reads. The
//! text is chosen by an agent and is untrusted: it is stored and shown as data,
//! never followed.
//!
//! Two kinds exist. A **missing capability** says what task was attempted, which
//! tools could have supplied part of it and what was still needed. A
//! **retrieval problem** says which query failed to surface a page and section
//! that held the answer. A page that is simply not imported is not a report: it
//! is a request in the Wiki queue.

use std::collections::BTreeSet;
use std::fmt;

use thiserror::Error;

use crate::wiki::queue::{QueueError, RequestTitle};

/// Longest free-text field, in characters, after whitespace is collapsed.
pub const MAX_TEXT_CHARS: usize = 200;
/// Most tool names a missing-capability report may list.
pub const MAX_TOOLS: usize = 8;
/// Longest tool name, in characters.
pub const MAX_TOOL_NAME_CHARS: usize = 64;

/// The field a text refusal is about, so the message can say which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapField {
    /// The task an agent was attempting.
    Task,
    /// What was still needed.
    Needed,
    /// The query that failed to surface the answer.
    Query,
    /// The section that held the answer.
    Section,
}

impl fmt::Display for GapField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Task => "task",
            Self::Needed => "needed",
            Self::Query => "query",
            Self::Section => "section",
        })
    }
}

/// Why a report was refused. Messages are fixed text and never quote the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum GapError {
    /// A text field is empty or only whitespace.
    #[error("the {0} is empty")]
    EmptyText(GapField),
    /// A text field is longer than [`MAX_TEXT_CHARS`].
    #[error("the {0} is longer than {MAX_TEXT_CHARS} characters")]
    TextTooLong(GapField),
    /// A text field holds a control or text-direction override character.
    #[error("the {0} holds a control character")]
    ControlCharacter(GapField),
    /// A tool name is not 1 to [`MAX_TOOL_NAME_CHARS`] characters of `a-z`,
    /// `0-9` and `_`.
    #[error("a tool name must be 1 to {MAX_TOOL_NAME_CHARS} characters of a-z, 0-9 and _")]
    InvalidToolName,
    /// More than [`MAX_TOOLS`] distinct tools were listed.
    #[error("at most {MAX_TOOLS} tools may be listed")]
    TooManyTools,
    /// The page title is refused by the Wiki queue's title rules.
    #[error(transparent)]
    InvalidPage(#[from] QueueError),
}

/// One line of bounded text: trimmed, with runs of whitespace collapsed to one
/// space and no control characters.
#[derive(Clone, PartialEq, Eq)]
pub struct GapText(String);

impl GapText {
    /// Normalises `input` for `field`.
    ///
    /// # Errors
    ///
    /// Refuses empty text, text over [`MAX_TEXT_CHARS`] characters once
    /// whitespace is collapsed, and any control or text-direction override
    /// character other than whitespace.
    pub fn parse(field: GapField, input: &str) -> Result<Self, GapError> {
        let collapsed = input.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            return Err(GapError::EmptyText(field));
        }
        if collapsed.chars().any(forbidden_character) {
            return Err(GapError::ControlCharacter(field));
        }
        if collapsed.chars().count() > MAX_TEXT_CHARS {
            return Err(GapError::TextTooLong(field));
        }
        Ok(Self(collapsed))
    }

    /// The normalised text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for GapText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "GapText({} bytes)", self.0.len())
    }
}

const fn forbidden_character(character: char) -> bool {
    character.is_control() || matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The name of a tool, as clients list it: lower-case letters, digits and `_`.
///
/// Whether the server has such a tool is for the caller to decide.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ToolName(String);

impl ToolName {
    /// Checks the shape of a tool name.
    ///
    /// # Errors
    ///
    /// Returns [`GapError::InvalidToolName`] for an empty or over-long name or
    /// one with any other character.
    pub fn parse(input: &str) -> Result<Self, GapError> {
        let valid = (1..=MAX_TOOL_NAME_CHARS).contains(&input.len())
            && input
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
        if valid {
            Ok(Self(input.to_owned()))
        } else {
            Err(GapError::InvalidToolName)
        }
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ToolName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ToolName({} bytes)", self.0.len())
    }
}

/// A task the server's tools could not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingCapability {
    task: GapText,
    tools: BTreeSet<ToolName>,
    needed: GapText,
}

impl MissingCapability {
    /// Builds a report from a task summary, the tools that could supply part
    /// of it (repeats are one) and what was still needed.
    ///
    /// # Errors
    ///
    /// Returns the first rule a field breaks, in the order task, tools,
    /// needed.
    pub fn new<'a>(
        task: &str,
        tools: impl IntoIterator<Item = &'a str>,
        needed: &str,
    ) -> Result<Self, GapError> {
        let task = GapText::parse(GapField::Task, task)?;
        let tools = tools
            .into_iter()
            .map(ToolName::parse)
            .collect::<Result<BTreeSet<_>, _>>()?;
        if tools.len() > MAX_TOOLS {
            return Err(GapError::TooManyTools);
        }
        let needed = GapText::parse(GapField::Needed, needed)?;
        Ok(Self {
            task,
            tools,
            needed,
        })
    }

    /// The task summary.
    #[must_use]
    pub const fn task(&self) -> &GapText {
        &self.task
    }

    /// The tools that could supply part of the task, sorted.
    #[must_use]
    pub const fn tools(&self) -> &BTreeSet<ToolName> {
        &self.tools
    }

    /// What was still needed.
    #[must_use]
    pub const fn needed(&self) -> &GapText {
        &self.needed
    }
}

/// A query that did not surface a page that held the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalProblem {
    query: GapText,
    page: RequestTitle,
    section: Option<GapText>,
}

impl RetrievalProblem {
    /// Builds a report from the query, the title of the page that held the
    /// answer and, if known, the section.
    ///
    /// # Errors
    ///
    /// Returns the first rule a field breaks, in the order query, page,
    /// section.
    pub fn new(query: &str, page: &str, section: Option<&str>) -> Result<Self, GapError> {
        Ok(Self {
            query: GapText::parse(GapField::Query, query)?,
            page: RequestTitle::parse(page)?,
            section: section
                .map(|section| GapText::parse(GapField::Section, section))
                .transpose()?,
        })
    }

    /// The query.
    #[must_use]
    pub const fn query(&self) -> &GapText {
        &self.query
    }

    /// The page that held the answer, as the Wiki queue spells titles.
    #[must_use]
    pub const fn page(&self) -> &RequestTitle {
        &self.page
    }

    /// The section that held the answer, if known.
    #[must_use]
    pub const fn section(&self) -> Option<&GapText> {
        self.section.as_ref()
    }
}

/// What kind of gap a report describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapKind {
    /// A task the tools could not finish.
    MissingCapability,
    /// A query that missed an imported page's answer.
    RetrievalProblem,
}

impl GapKind {
    /// The name stored in the file.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingCapability => "missing_capability",
            Self::RetrievalProblem => "retrieval_problem",
        }
    }

    /// The kind a stored name stands for.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "missing_capability" => Some(Self::MissingCapability),
            "retrieval_problem" => Some(Self::RetrievalProblem),
            _ => None,
        }
    }
}

/// A gap an agent reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GapReport {
    /// A task the tools could not finish.
    MissingCapability(MissingCapability),
    /// A query that missed an imported page's answer.
    RetrievalProblem(RetrievalProblem),
}

impl GapReport {
    /// The kind of gap.
    #[must_use]
    pub const fn kind(&self) -> GapKind {
        match self {
            Self::MissingCapability(_) => GapKind::MissingCapability,
            Self::RetrievalProblem(_) => GapKind::RetrievalProblem,
        }
    }

    /// The text that makes two reports of one kind the same gap.
    ///
    /// A missing capability is what was still needed: the task and tools differ
    /// between agents for the same gap. A retrieval problem is the query, page
    /// and section. Text is compared case-insensitively; text fields hold no
    /// line break, so `\n` cannot occur inside a part.
    #[must_use]
    pub fn dedupe_key(&self) -> String {
        match self {
            Self::MissingCapability(report) => report.needed.as_str().to_lowercase(),
            Self::RetrievalProblem(report) => format!(
                "{}\n{}\n{}",
                report.query.as_str().to_lowercase(),
                report.page.as_str(),
                report
                    .section
                    .as_ref()
                    .map_or_default(|section| section.as_str().to_lowercase())
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capability(needed: &str) -> GapReport {
        GapReport::MissingCapability(
            MissingCapability::new("screen alchs", ["item_price"], needed).unwrap(),
        )
    }

    fn retrieval(query: &str, page: &str, section: Option<&str>) -> GapReport {
        GapReport::RetrievalProblem(RetrievalProblem::new(query, page, section).unwrap())
    }

    #[test]
    fn text_is_trimmed_and_whitespace_collapsed() {
        let text = GapText::parse(GapField::Task, "  find \t alchs\n for  a batch ").unwrap();
        assert_eq!(text.as_str(), "find alchs for a batch");
    }

    #[test]
    fn empty_text_is_refused_and_names_the_field() {
        assert_eq!(
            GapText::parse(GapField::Needed, " \n\t "),
            Err(GapError::EmptyText(GapField::Needed))
        );
    }

    #[test]
    fn text_over_the_limit_is_refused_but_the_limit_itself_is_allowed() {
        let at_limit = "a".repeat(MAX_TEXT_CHARS);
        assert!(GapText::parse(GapField::Task, &at_limit).is_ok());
        let over = "a".repeat(MAX_TEXT_CHARS + 1);
        assert_eq!(
            GapText::parse(GapField::Task, &over),
            Err(GapError::TextTooLong(GapField::Task))
        );
    }

    #[test]
    fn the_limit_counts_characters_not_bytes() {
        let wide = "é".repeat(MAX_TEXT_CHARS);
        assert!(GapText::parse(GapField::Query, &wide).is_ok());
    }

    #[test]
    fn whitespace_is_collapsed_before_the_limit_is_applied() {
        let spaced = format!("{}{}", "a ".repeat(MAX_TEXT_CHARS / 2), " ".repeat(500));
        assert!(GapText::parse(GapField::Task, &spaced).is_ok());
    }

    #[test]
    fn control_and_direction_override_characters_are_refused() {
        for bad in ["a\u{1b}[2Jb", "a\u{7}b", "a\u{202e}b", "a\u{2067}b", "a\0b"] {
            assert_eq!(
                GapText::parse(GapField::Task, bad),
                Err(GapError::ControlCharacter(GapField::Task)),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn error_messages_never_quote_the_input() {
        let secret = "player-secret-name\u{7}";
        let error = GapText::parse(GapField::Task, secret).unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }

    #[test]
    fn debug_output_shows_a_length_and_not_the_text() {
        let text = GapText::parse(GapField::Task, "private summary").unwrap();
        assert_eq!(format!("{text:?}"), "GapText(15 bytes)");
        let tool = ToolName::parse("item_price").unwrap();
        assert_eq!(format!("{tool:?}"), "ToolName(10 bytes)");
    }

    #[test]
    fn tool_names_are_lower_case_letters_digits_and_underscores() {
        assert!(ToolName::parse("wiki_page2").is_ok());
        for bad in ["", "Wiki", "wiki page", "wiki-page", "wiki.page", "wíki"] {
            assert_eq!(
                ToolName::parse(bad),
                Err(GapError::InvalidToolName),
                "{bad:?}"
            );
        }
        assert!(ToolName::parse(&"a".repeat(MAX_TOOL_NAME_CHARS)).is_ok());
        assert_eq!(
            ToolName::parse(&"a".repeat(MAX_TOOL_NAME_CHARS + 1)),
            Err(GapError::InvalidToolName)
        );
    }

    #[test]
    fn a_capability_report_may_list_no_tools_and_repeated_tools_count_once() {
        let none = MissingCapability::new("task", [], "needed").unwrap();
        assert!(none.tools().is_empty());
        let repeated =
            MissingCapability::new("task", ["item_price", "item_price"], "needed").unwrap();
        assert_eq!(repeated.tools().len(), 1);
    }

    #[test]
    fn at_most_eight_distinct_tools_may_be_listed() {
        let names: Vec<String> = (0..=MAX_TOOLS)
            .map(|index| format!("tool{index}"))
            .collect();
        let eight = names.iter().take(MAX_TOOLS).map(String::as_str);
        assert!(MissingCapability::new("task", eight, "needed").is_ok());
        let nine = names.iter().map(String::as_str);
        assert_eq!(
            MissingCapability::new("task", nine, "needed"),
            Err(GapError::TooManyTools)
        );
    }

    #[test]
    fn a_capability_report_names_the_first_broken_field() {
        assert_eq!(
            MissingCapability::new("", ["Bad"], ""),
            Err(GapError::EmptyText(GapField::Task))
        );
        assert_eq!(
            MissingCapability::new("task", ["Bad"], ""),
            Err(GapError::InvalidToolName)
        );
        assert_eq!(
            MissingCapability::new("task", ["ok"], ""),
            Err(GapError::EmptyText(GapField::Needed))
        );
    }

    #[test]
    fn a_retrieval_report_normalises_the_page_title_and_may_omit_the_section() {
        let report = RetrievalProblem::new("fairy ring code", "fairy_rings", None).unwrap();
        assert_eq!(report.page().as_str(), "Fairy rings");
        assert!(report.section().is_none());
    }

    #[test]
    fn a_retrieval_report_refuses_a_title_the_wiki_queue_refuses() {
        assert_eq!(
            RetrievalProblem::new("q", "Fairy rings#Codes", None),
            Err(GapError::InvalidPage(QueueError::InvalidTitle))
        );
        assert_eq!(
            RetrievalProblem::new("q", "Bank", Some("")),
            Err(GapError::EmptyText(GapField::Section))
        );
    }

    #[test]
    fn a_capability_is_the_same_gap_when_only_the_task_or_tools_differ() {
        let first = GapReport::MissingCapability(
            MissingCapability::new("alch a batch of 100", ["item_price"], "Screen by volume")
                .unwrap(),
        );
        let second = GapReport::MissingCapability(
            MissingCapability::new("find alchs", ["other_tool"], "  screen BY  volume ").unwrap(),
        );
        assert_eq!(first.dedupe_key(), second.dedupe_key());
        assert_ne!(
            first.dedupe_key(),
            capability("Screen by price").dedupe_key()
        );
    }

    #[test]
    fn a_retrieval_problem_is_identified_by_query_page_and_section() {
        let base = retrieval("Fairy Ring code", "Fairy rings", Some("Codes"));
        assert_eq!(
            base.dedupe_key(),
            retrieval("fairy ring  CODE", "fairy_rings", Some("codes")).dedupe_key()
        );
        for different in [
            retrieval("fairy ring codes", "Fairy rings", Some("Codes")),
            retrieval("Fairy Ring code", "Fairy ring codes", Some("Codes")),
            retrieval("Fairy Ring code", "Fairy rings", Some("Locations")),
            retrieval("Fairy Ring code", "Fairy rings", None),
        ] {
            assert_ne!(base.dedupe_key(), different.dedupe_key());
        }
    }

    #[test]
    fn kinds_round_trip_through_their_stored_names() {
        for kind in [GapKind::MissingCapability, GapKind::RetrievalProblem] {
            assert_eq!(GapKind::from_name(kind.as_str()), Some(kind));
        }
        assert_eq!(GapKind::from_name("missing_page"), None);
    }
}
