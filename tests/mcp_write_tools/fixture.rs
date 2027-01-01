//! Synthetic local stores in a temporary directory, and servers built on them.

// As in `common`: `unreachable_pub` rejects `pub` in a test crate's module.
#![expect(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub forbids plain `pub` in a test-crate module, so `pub(crate)` is the only form"
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use jiff::Timestamp;
use osrs_mcp::gaps::commands::{ListRequest, ReportRequest, list, report};
use osrs_mcp::gaps::{GapReport, GapReportSetting, GapReportSource, MissingCapability, StoredGap};
use osrs_mcp::mcp::{OsrsMcpServer, ServerSources};
use osrs_mcp::wiki::commands::{Corpus, ImportRequest, import};
use osrs_mcp::wiki::queue_commands::{self, AddRequest, Motive, QueueTarget, ReadRequest};
use osrs_mcp::wiki::{LocalWikiSource, QueueWriteSetting};
use rmcp::model::ProtocolVersion;
use tempfile::TempDir;
use tokio::task::JoinHandle;

use crate::wire::{self, Client};

const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";

/// One imported page, redirects whose target is or is not a page, and two
/// redirects that loop: title, redirect target and text.
const PAGES: [(&str, Option<&str>, &str); 6] = [
    ("Workshop", None, "The workshop opens at dawn."),
    ("Shed", Some("Garden shed"), "#REDIRECT [[Garden shed]]"),
    ("Loop A", Some("Loop B"), "#REDIRECT [[Loop B]]"),
    ("Loop B", Some("Loop A"), "#REDIRECT [[Loop A]]"),
    (
        "Shed plans",
        Some("Garden shed#Plans"),
        "#REDIRECT [[Garden shed#Plans]]",
    ),
    ("Section only", Some("#Plans"), "#REDIRECT [[#Plans]]"),
];

/// The write tools and report kinds a server can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Config {
    /// No write tool: only a database.
    ReadOnly,
    /// `request_wiki_pages` alone: gap reports are switched off.
    PageRequests,
    /// `report_gap` alone, writing the report file: there is no queue.
    ReportFile,
    /// Both tools, with `report_gap` taking missing pages only.
    Queue,
    /// Both tools, with every report kind.
    Both,
}

pub(crate) const CONFIGS: [Config; 5] = [
    Config::ReadOnly,
    Config::PageRequests,
    Config::ReportFile,
    Config::Queue,
    Config::Both,
];

/// The configurations that offer `report_gap`.
pub(crate) const REPORTING: [Config; 3] = [Config::ReportFile, Config::Queue, Config::Both];

impl Config {
    /// The write tools this configuration offers, sorted.
    pub(crate) const fn write_tools(self) -> &'static [&'static str] {
        match self {
            Self::ReadOnly => &[],
            Self::PageRequests => &["request_wiki_pages"],
            Self::ReportFile => &["report_gap"],
            Self::Queue | Self::Both => &["report_gap", "request_wiki_pages"],
        }
    }
}

/// A Wiki database, and the paths where a queue and a report file would be.
pub(crate) struct Stores {
    directory: TempDir,
}

impl Stores {
    /// Imports the synthetic pages. Neither the queue nor the report file
    /// exists yet.
    pub(crate) fn new() -> Self {
        let stores = Self::empty();
        stores.import_site("Example Wiki", "https://wiki.example/w/Main_Page");
        stores
    }

    /// A directory with no database at all.
    pub(crate) fn empty() -> Self {
        Self {
            directory: TempDir::with_prefix("osrs-mcp-write-tools-").unwrap(),
        }
    }

    pub(crate) fn import_site(&self, site: &str, base: &str) {
        let export = self.path(&format!("{site}.xml"));
        fs::write(&export, export_xml(site, base)).unwrap();
        import(&ImportRequest {
            export,
            database: self.database(),
        })
        .expect("synthetic import");
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    pub(crate) fn database(&self) -> PathBuf {
        self.path("wiki.sqlite")
    }

    pub(crate) fn queue(&self) -> PathBuf {
        self.path("queue.sqlite")
    }

    pub(crate) fn reports(&self) -> PathBuf {
        self.path("gaps.sqlite")
    }

    /// The database and the queue.
    pub(crate) fn wiki(&self) -> LocalWikiSource {
        LocalWikiSource::new(self.database()).with_queue(self.queue())
    }

    pub(crate) fn report_file(&self) -> GapReportSource {
        GapReportSource::new(self.reports())
    }

    pub(crate) fn sources(&self, config: Config) -> ServerSources {
        let database = LocalWikiSource::new(self.database());
        let off = self.report_file().with_writes(GapReportSetting::Off);
        let (wiki, gaps) = match config {
            Config::ReadOnly => (database, GapReportSource::unconfigured()),
            Config::PageRequests => (self.wiki(), off),
            Config::ReportFile => (database, self.report_file()),
            Config::Queue => (self.wiki(), GapReportSource::unconfigured()),
            Config::Both => (self.wiki(), self.report_file()),
        };
        ServerSources {
            wiki,
            gaps,
            ..ServerSources::default()
        }
    }

    /// As [`Self::sources`] for [`Config::Both`], with queue writes off.
    pub(crate) fn queue_writes_off(&self) -> ServerSources {
        ServerSources {
            wiki: self.wiki().with_queue_writes(QueueWriteSetting::Off),
            gaps: self.report_file(),
            ..ServerSources::default()
        }
    }

    fn queue_target(&self, site: Option<&str>) -> QueueTarget {
        QueueTarget {
            queue: self.queue(),
            corpus: Corpus {
                database: self.database(),
                site: site.map(str::to_owned),
            },
        }
    }

    /// Adds to the queue as the command line would.
    pub(crate) fn request(&self, titles: &[&str], reason: &str) {
        queue_commands::add(&AddRequest {
            target: self.queue_target(None),
            titles: titles.iter().map(|title| (*title).to_owned()).collect(),
            motive: Motive {
                reason: reason.to_owned(),
                priority: None,
            },
        })
        .expect("request added");
    }

    /// Records a missing capability as the command behind the tool would.
    pub(crate) fn report(&self, needed: &str) {
        let report_ = MissingCapability::new("task", [], needed).unwrap();
        report(&ReportRequest {
            reports: self.reports(),
            report: GapReport::MissingCapability(report_),
            at: Timestamp::from_second(1).unwrap(),
        })
        .expect("report recorded");
    }

    /// Gives both writable stores some content, so that a stray write would
    /// change them.
    pub(crate) fn seed(&self) {
        self.request(&["Seeded page"], "seeded");
        self.report("seeded");
    }

    /// The queued titles and their reasons, where there is one Wiki source.
    pub(crate) fn queued(&self) -> Vec<(String, Vec<String>)> {
        self.queued_for(None)
    }

    /// As [`Self::queued`], for the source named `site`.
    pub(crate) fn queued_for(&self, site: Option<&str>) -> Vec<(String, Vec<String>)> {
        if !self.queue().exists() {
            return Vec::new();
        }
        let request = ReadRequest {
            target: self.queue_target(site),
        };
        queue_commands::list(&request, true)
            .expect("queue readable")
            .entries
            .into_iter()
            .map(|entry| (entry.title.as_str().to_owned(), entry.reasons))
            .collect()
    }

    pub(crate) fn reported(&self) -> Vec<StoredGap> {
        list(&ListRequest {
            reports: self.reports(),
            include_dismissed: true,
        })
        .expect("report file readable")
    }

    /// Every file in the directory with its bytes, so that any write or new
    /// file shows.
    pub(crate) fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(self.directory.path())
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }
}

fn export_xml(site: &str, base: &str) -> String {
    let mut body = String::new();
    for (id, (title, redirect, text)) in (1..).zip(PAGES) {
        let redirect = redirect.map_or_else(String::new, |target| {
            format!("<redirect title=\"{target}\" />")
        });
        let _ = write!(
            body,
            "<page><title>{title}</title><ns>0</ns><id>{id}</id>{redirect}<revision>\
             <id>1{id}</id><timestamp>2026-03-04T05:06:07Z</timestamp><model>wikitext</model>\
             <format>text/x-wiki</format><text bytes=\"{}\" xml:space=\"preserve\">{text}</text>\
             </revision></page>",
            text.len()
        );
    }
    format!(
        "<mediawiki xmlns=\"{NAMESPACE}\" version=\"0.11\" xml:lang=\"en\">\
         <siteinfo><sitename>{site}</sitename><dbname>examplewiki</dbname>\
         <base>{base}</base><generator>MediaWiki 1.45.3</generator>\
         <case>first-letter</case><namespaces><namespace key=\"0\" case=\"first-letter\" />\
         </namespaces></siteinfo>{body}</mediawiki>"
    )
}

pub(crate) async fn connect(
    sources: ServerSources,
    version: &ProtocolVersion,
) -> (Client, JoinHandle<()>) {
    let server = OsrsMcpServer::new(sources).expect("server should be configured");
    wire::connect(server, version).await
}

pub(crate) async fn shut_down(client: Client, server: JoinHandle<()>) {
    drop(client);
    server.await.expect("server task");
}
