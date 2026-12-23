//! Plain-text output of the `gaps` commands. Pure, like its parent.
//!
//! Reports are text a client chose, so everything is passed through [`plain`]
//! even though the report rules already refuse control characters: the file is
//! one a person can edit.

use std::fmt::Write as _;

use super::plain;
use crate::gaps::{GapId, GapReport, GapStatus, StoredGap, ToolName};

/// Text for `gaps list`.
#[must_use]
pub fn list(gaps: &[StoredGap]) -> String {
    if gaps.is_empty() {
        return "No gap reports.\n".to_owned();
    }
    let mut text = format!(
        "{} gap {}, most reported first\n",
        gaps.len(),
        if gaps.len() == 1 { "report" } else { "reports" }
    );
    for gap in gaps {
        entry(&mut text, gap);
    }
    text
}

/// Text for `gaps dismiss`.
#[must_use]
pub fn dismissed(ids: &[GapId]) -> String {
    let listed: Vec<String> = ids.iter().map(|id| format!("#{}", id.get())).collect();
    format!("Dismissed {}\n", listed.join(", "))
}

fn entry(text: &mut String, gap: &StoredGap) {
    let _ = writeln!(
        text,
        "\n#{} {}, reported {} {}{}",
        gap.id.get(),
        kind(&gap.report),
        gap.count,
        if gap.count.get() == 1 {
            "time"
        } else {
            "times"
        },
        match gap.status {
            GapStatus::Open => "",
            GapStatus::Dismissed => " (dismissed)",
        }
    );
    let _ = writeln!(
        text,
        "  first seen {}, last seen {}",
        gap.first_seen, gap.last_seen
    );
    match &gap.report {
        GapReport::MissingCapability(report) => {
            let _ = writeln!(text, "  needed: {}", plain(report.needed().as_str()));
            let _ = writeln!(text, "  task: {}", plain(report.task().as_str()));
            if !report.tools().is_empty() {
                let tools: Vec<&str> = report.tools().iter().map(ToolName::as_str).collect();
                let _ = writeln!(text, "  tools: {}", plain(&tools.join(", ")));
            }
        }
        GapReport::RetrievalProblem(report) => {
            let _ = writeln!(text, "  query: {}", plain(report.query().as_str()));
            let _ = writeln!(text, "  page: {}", plain(report.page().as_str()));
            if let Some(section) = report.section() {
                let _ = writeln!(text, "  section: {}", plain(section.as_str()));
            }
        }
    }
}

const fn kind(report: &GapReport) -> &'static str {
    match report {
        GapReport::MissingCapability(_) => "missing capability",
        GapReport::RetrievalProblem(_) => "retrieval problem",
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use jiff::Timestamp;

    use super::*;
    use crate::gaps::{MissingCapability, RetrievalProblem};

    fn stored(id: u64, report: GapReport, count: u64, status: GapStatus) -> StoredGap {
        StoredGap {
            id: GapId::new(NonZeroU64::new(id).unwrap()),
            report,
            status,
            count: NonZeroU64::new(count).unwrap(),
            first_seen: Timestamp::from_second(0).unwrap(),
            last_seen: Timestamp::from_second(86_400).unwrap(),
        }
    }

    fn capability() -> GapReport {
        GapReport::MissingCapability(
            MissingCapability::new(
                "screen alchs for a 100-item batch",
                ["item_price", "wiki_page"],
                "screen candidates by price and volume",
            )
            .unwrap(),
        )
    }

    #[test]
    fn an_empty_list_says_so() {
        assert_eq!(list(&[]), "No gap reports.\n");
    }

    #[test]
    fn a_missing_capability_shows_its_need_task_tools_and_dates() {
        let text = list(&[stored(4, capability(), 3, GapStatus::Open)]);
        assert_eq!(
            text,
            "1 gap report, most reported first\n\
             \n\
             #4 missing capability, reported 3 times\n  \
             first seen 1970-01-01T00:00:00Z, last seen 1970-01-02T00:00:00Z\n  \
             needed: screen candidates by price and volume\n  \
             task: screen alchs for a 100-item batch\n  \
             tools: item_price, wiki_page\n"
        );
    }

    #[test]
    fn a_retrieval_problem_shows_its_query_page_and_optional_section() {
        let with_section = GapReport::RetrievalProblem(
            RetrievalProblem::new("fairy ring code", "fairy_rings", Some("Codes")).unwrap(),
        );
        let without_section = GapReport::RetrievalProblem(
            RetrievalProblem::new("fairy ring code", "Bank", None).unwrap(),
        );
        let text = list(&[
            stored(1, with_section, 1, GapStatus::Open),
            stored(2, without_section, 2, GapStatus::Dismissed),
        ]);
        assert!(text.contains("#1 retrieval problem, reported 1 time\n"));
        assert!(text.contains("  query: fairy ring code\n  page: Fairy rings\n  section: Codes\n"));
        assert!(text.contains("#2 retrieval problem, reported 2 times (dismissed)\n"));
        assert!(text.contains("  page: Bank\n"));
        assert!(!text.contains("  section: Codes\n  tools"));
    }

    #[test]
    fn a_capability_without_tools_has_no_tools_line() {
        let report =
            GapReport::MissingCapability(MissingCapability::new("task", [], "need").unwrap());
        assert!(!list(&[stored(1, report, 1, GapStatus::Open)]).contains("tools:"));
    }

    #[test]
    fn dismissing_names_each_id() {
        let ids = [3, 9].map(|id| GapId::new(NonZeroU64::new(id).unwrap()));
        assert_eq!(dismissed(&ids), "Dismissed #3, #9\n");
    }
}
