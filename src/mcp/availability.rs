//! Which tools that write are offered, decided once from the supplied sources.
//! Registering their routes is the server's job.

use super::ServerSources;

/// The tools that write which this configuration allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WriteTools {
    /// Whether `request_wiki_pages` is offered.
    pub(super) request_wiki_pages: bool,
    /// What `report_gap` can record, or `None` if it is not offered.
    pub(super) report_gap: Option<ReportKinds>,
}

/// The destinations `report_gap` can write to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReportKinds {
    /// The report file: `missing_capability` and `retrieval_problem`.
    ReportFile,
    /// The Wiki request queue: `missing_page`.
    Queue,
    /// Both of them.
    Both,
}

impl WriteTools {
    /// A missing page goes to the Wiki queue, so it needs whatever
    /// `request_wiki_pages` needs. The gap report opt-out covers it too.
    pub(super) fn allowed_by(sources: &ServerSources) -> Self {
        let request_wiki_pages = sources.wiki.can_add_requests();
        let report_file = sources.gaps.writable_reports().is_some();
        let queue = sources.gaps.writes().allows_reports() && request_wiki_pages;
        Self {
            request_wiki_pages,
            report_gap: ReportKinds::new(report_file, queue),
        }
    }
}

impl ReportKinds {
    const fn new(report_file: bool, queue: bool) -> Option<Self> {
        match (report_file, queue) {
            (true, true) => Some(Self::Both),
            (true, false) => Some(Self::ReportFile),
            (false, true) => Some(Self::Queue),
            (false, false) => None,
        }
    }

    /// Whether `missing_capability` and `retrieval_problem` can be recorded.
    pub(super) const fn reports(self) -> bool {
        matches!(self, Self::ReportFile | Self::Both)
    }

    /// Whether `missing_page` can be recorded.
    pub(super) const fn missing_pages(self) -> bool {
        matches!(self, Self::Queue | Self::Both)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gaps::{GapReportSetting, GapReportSource};
    use crate::wiki::{LocalWikiSource, QueueWriteSetting};

    const NOTHING: WriteTools = WriteTools {
        request_wiki_pages: false,
        report_gap: None,
    };

    fn allowed(gaps: &GapReportSource, wiki: &LocalWikiSource) -> WriteTools {
        WriteTools::allowed_by(&ServerSources {
            gaps: gaps.clone(),
            wiki: wiki.clone(),
            ..ServerSources::default()
        })
    }

    fn report_file() -> GapReportSource {
        GapReportSource::new("gaps.sqlite".into())
    }

    fn database() -> LocalWikiSource {
        LocalWikiSource::new("wiki.sqlite".into())
    }

    fn writable_queue() -> LocalWikiSource {
        database().with_queue("queue.sqlite".into())
    }

    /// Every way the Wiki source can fall short of accepting a request.
    fn unwritable_queues() -> [LocalWikiSource; 4] {
        [
            LocalWikiSource::unconfigured(),
            database(),
            LocalWikiSource::unconfigured().with_queue("queue.sqlite".into()),
            writable_queue().with_queue_writes(QueueWriteSetting::Off),
        ]
    }

    #[test]
    fn without_a_writable_queue_only_a_report_file_offers_a_write() {
        let file_only = WriteTools {
            request_wiki_pages: false,
            report_gap: Some(ReportKinds::ReportFile),
        };
        for wiki in unwritable_queues() {
            assert_eq!(
                allowed(&GapReportSource::unconfigured(), &wiki),
                NOTHING,
                "{wiki:?}"
            );
            assert_eq!(allowed(&report_file(), &wiki), file_only, "{wiki:?}");
        }
    }

    #[test]
    fn a_writable_queue_takes_page_requests_and_missing_page_reports() {
        for (gaps, kinds) in [
            (GapReportSource::unconfigured(), ReportKinds::Queue),
            (report_file(), ReportKinds::Both),
        ] {
            assert_eq!(
                allowed(&gaps, &writable_queue()),
                WriteTools {
                    request_wiki_pages: true,
                    report_gap: Some(kinds),
                },
                "{gaps:?}"
            );
        }
    }

    #[test]
    fn the_gap_report_opt_out_withdraws_every_report_and_leaves_page_requests() {
        for gaps in [GapReportSource::unconfigured(), report_file()] {
            let off = gaps.with_writes(GapReportSetting::Off);
            assert_eq!(
                allowed(&off, &writable_queue()),
                WriteTools {
                    request_wiki_pages: true,
                    report_gap: None,
                },
                "{off:?}"
            );
            for wiki in unwritable_queues() {
                assert_eq!(allowed(&off, &wiki), NOTHING, "{off:?} {wiki:?}");
            }
        }
    }

    #[test]
    fn each_destination_allows_its_own_kinds() {
        for (kinds, reports, missing_pages) in [
            (ReportKinds::ReportFile, true, false),
            (ReportKinds::Queue, false, true),
            (ReportKinds::Both, true, true),
        ] {
            assert_eq!(kinds.reports(), reports, "{kinds:?}");
            assert_eq!(kinds.missing_pages(), missing_pages, "{kinds:?}");
        }
    }
}
