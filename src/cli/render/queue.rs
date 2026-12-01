//! Plain-text output of the `wiki queue` commands. Pure, like its parent.
//!
//! Titles are validated by the queue and reasons are free of control
//! characters, but everything is still passed through [`plain`]: the queue
//! file is a file a person can edit.

use std::fmt::Write as _;

use super::plain;
use crate::wiki::queue::{RequestStatus, RequestTitle};
use crate::wiki::queue_commands::{ExportTitles, QueueChange, QueueListing, ReconcileReport};

/// Text for `wiki queue add`.
#[must_use]
pub fn added(change: &QueueChange) -> String {
    changed(
        &format!("Requested {}", count(change.titles.len(), "page")),
        change,
    )
}

/// Text for `wiki queue refresh`.
#[must_use]
pub fn refreshed(change: &QueueChange) -> String {
    changed(
        &format!(
            "Requested a newer revision of {}",
            count(change.titles.len(), "page")
        ),
        change,
    )
}

/// Text for `wiki queue dismiss`.
#[must_use]
pub fn dismissed(change: &QueueChange) -> String {
    changed(
        &format!("Dismissed {}", count(change.titles.len(), "request")),
        change,
    )
}

fn changed(summary: &str, change: &QueueChange) -> String {
    let mut text = format!("{summary} for {}:\n", plain(change.source.site_name()));
    for title in &change.titles {
        let _ = writeln!(text, "  {}", plain(title.as_str()));
    }
    text
}

/// Text for `wiki queue list`.
#[must_use]
pub fn list(listing: &QueueListing) -> String {
    if listing.entries.is_empty() {
        return "No requests.\n".to_owned();
    }
    let mut text = format!(
        "{} for {}\n",
        count(listing.entries.len(), "request"),
        plain(listing.source.site_name())
    );
    for entry in &listing.entries {
        let _ = writeln!(
            text,
            "\n{}\n  {}, priority {}",
            plain(entry.title.as_str()),
            status(&entry.status),
            entry.priority
        );
        for reason in &entry.reasons {
            let _ = writeln!(text, "  reason: {}", plain(reason));
        }
    }
    text
}

/// The titles to paste into `Special:Export`, one per line and nothing else, so
/// an empty queue prints nothing.
#[must_use]
pub fn titles(export: &ExportTitles) -> String {
    let mut text = String::new();
    for title in export.titles() {
        let _ = writeln!(text, "{}", plain(title.as_str()));
    }
    text
}

/// Text for `wiki queue reconcile`.
#[must_use]
pub fn reconcile(report: &ReconcileReport) -> String {
    let mut text = format!(
        "Reconciled the queue for {}\n",
        plain(report.source.site_name())
    );
    let _ = writeln!(text, "Satisfied: {}", report.satisfied.len());
    for title in &report.satisfied {
        let _ = writeln!(text, "  {}", plain(title.as_str()));
    }
    let _ = writeln!(
        text,
        "Waiting on a redirect destination: {}",
        report.awaiting_target.len()
    );
    for (title, target) in &report.awaiting_target {
        let _ = writeln!(
            text,
            "  {} -> {}",
            plain(title.as_str()),
            plain(target.as_str())
        );
    }
    let _ = writeln!(text, "Still to export: {}", report.still_to_export);
    text
}

fn status(status: &RequestStatus) -> String {
    match status {
        RequestStatus::Requested => "requested".to_owned(),
        RequestStatus::Satisfied(revision) => format!("satisfied by revision {revision}"),
        RequestStatus::Dismissed => "dismissed".to_owned(),
        RequestStatus::RefreshRequested(revision) => {
            format!("newer than revision {revision} requested")
        }
        RequestStatus::UnresolvedTarget {
            target,
            newer_than: None,
        } => format!("redirect destination {} is not imported", quoted(target)),
        RequestStatus::UnresolvedTarget {
            target,
            newer_than: Some(revision),
        } => format!(
            "redirect destination {} must be newer than revision {revision}",
            quoted(target)
        ),
    }
}

fn quoted(title: &RequestTitle) -> String {
    format!("\"{}\"", plain(title.as_str()))
}

fn count(number: usize, noun: &str) -> String {
    if number == 1 {
        format!("1 {noun}")
    } else {
        format!("{number} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::*;
    use crate::wiki::SourceId;
    use crate::wiki::queue_commands::{ExportEntry, ExportKind, QueueEntry};

    fn source() -> SourceId {
        SourceId::new(
            "Example Wiki".to_owned(),
            Some("db".to_owned()),
            "https://wiki.example/w/Main_Page".to_owned(),
        )
        .unwrap()
    }

    fn title(text: &str) -> RequestTitle {
        RequestTitle::parse(text).unwrap()
    }

    fn entry(name: &str, priority: u8, status: RequestStatus, reasons: &[&str]) -> QueueEntry {
        QueueEntry {
            title: title(name),
            priority,
            reasons: reasons.iter().map(|reason| (*reason).to_owned()).collect(),
            status,
        }
    }

    fn export_entry(name: &str) -> ExportEntry {
        ExportEntry {
            title: title(name),
            priority: 0,
            kind: ExportKind::MissingPage,
            requested_as: Vec::new(),
            reasons: Vec::new(),
        }
    }

    fn revision(number: u64) -> NonZeroU64 {
        NonZeroU64::new(number).unwrap()
    }

    #[test]
    fn titles_are_bare_lines_with_no_commentary_and_none_when_empty() {
        let export = ExportTitles {
            source: source(),
            entries: vec![export_entry("Fairy rings"), export_entry("Hand axe")],
            requests_on_file: 2,
        };
        assert_eq!(titles(&export), "Fairy rings\nHand axe\n");
        let empty = ExportTitles {
            source: source(),
            entries: Vec::new(),
            requests_on_file: 0,
        };
        assert_eq!(titles(&empty), "");
    }

    #[test]
    fn a_listing_shows_each_request_with_its_status_priority_and_reasons() {
        let listing = QueueListing {
            source: source(),
            entries: vec![
                entry(
                    "Bank",
                    3,
                    RequestStatus::Requested,
                    &["fast travel", "quest"],
                ),
                entry(
                    "Hatchet",
                    0,
                    RequestStatus::UnresolvedTarget {
                        target: title("Hand axe"),
                        newer_than: None,
                    },
                    &["tool"],
                ),
                entry(
                    "Axe",
                    1,
                    RequestStatus::Satisfied(revision(10)),
                    &["weapon"],
                ),
            ],
        };
        assert_eq!(
            list(&listing),
            "3 requests for Example Wiki\n\
             \n\
             Bank\n  requested, priority 3\n  reason: fast travel\n  reason: quest\n\
             \n\
             Hatchet\n  redirect destination \"Hand axe\" is not imported, priority 0\n  reason: tool\n\
             \n\
             Axe\n  satisfied by revision 10, priority 1\n  reason: weapon\n"
        );
    }

    #[test]
    fn an_empty_listing_and_a_single_request_read_naturally() {
        let empty = QueueListing {
            source: source(),
            entries: Vec::new(),
        };
        assert_eq!(list(&empty), "No requests.\n");
        let one = QueueListing {
            source: source(),
            entries: vec![entry("Axe", 0, RequestStatus::Dismissed, &["old"])],
        };
        assert!(list(&one).starts_with("1 request for Example Wiki\n"));
    }

    #[test]
    fn a_refresh_names_the_revision_it_must_beat() {
        assert_eq!(
            status(&RequestStatus::RefreshRequested(revision(7))),
            "newer than revision 7 requested"
        );
    }

    #[test]
    fn a_refreshed_alias_names_its_destination_and_the_revision_to_beat() {
        assert_eq!(
            status(&RequestStatus::UnresolvedTarget {
                target: title("Target"),
                newer_than: Some(revision(10)),
            }),
            "redirect destination \"Target\" must be newer than revision 10"
        );
    }

    #[test]
    fn changes_list_the_canonical_titles() {
        let change = QueueChange {
            source: source(),
            titles: vec![title("fairy_rings"), title("Bank")],
        };
        assert_eq!(
            added(&change),
            "Requested 2 pages for Example Wiki:\n  Fairy rings\n  Bank\n"
        );
        assert!(dismissed(&change).starts_with("Dismissed 2 requests for Example Wiki:"));
        assert!(refreshed(&change).starts_with("Requested a newer revision of 2 pages for "));
    }

    #[test]
    fn a_reconcile_report_counts_each_outcome() {
        let report = ReconcileReport {
            source: source(),
            satisfied: vec![title("Axe")],
            awaiting_target: vec![(title("Hatchet"), title("Hand axe"))],
            still_to_export: 2,
        };
        assert_eq!(
            reconcile(&report),
            "Reconciled the queue for Example Wiki\n\
             Satisfied: 1\n  Axe\n\
             Waiting on a redirect destination: 1\n  Hatchet -> Hand axe\n\
             Still to export: 2\n"
        );
    }
}
