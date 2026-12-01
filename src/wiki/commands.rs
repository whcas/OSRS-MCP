//! The Wiki operations behind the command line: import an export into a
//! database, search it, and show a page.
//!
//! Each operation takes a plain request and returns a typed report or a
//! [`CommandError`]; nothing here parses arguments, prints or exits, so the
//! operations can be tested without a process and reused by other adapters.
//! Everything is local and offline.
//!
//! A database may hold pages from several sources. Reading operations use the
//! only source it holds, or the one named by [`Corpus::site`]; they never mix
//! sources.

use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::eval::run::{self, EvaluationRun, RunConfig, SearchOutcome};
use crate::eval::scorer::ScoringTier;
use crate::eval::summary::{self, Summary};
use crate::eval::{Dataset, DatasetError};

use super::{
    ExportError, ExportReader, ExportSummary, ImportIssue, ImportLimits, ImportSummary, PageTitle,
    PrepareLimits, Resolution, SearchHit, SearchQuery, SourceId, SourceStats, Store, StoreError,
    StoredChunk,
};

/// Why an operation failed. Messages are fixed text: they carry no path, title
/// or page text.
#[derive(Debug, Error)]
pub enum CommandError {
    /// The export file could not be opened.
    #[error("the export file could not be opened")]
    ExportFile(#[source] io::Error),
    /// The export is not a supported export, or ended with an error. Nothing
    /// from it was stored.
    #[error("the export could not be read: {0}")]
    Export(#[from] ExportError),
    /// The database failed or holds a conflicting page. Nothing from the
    /// import was stored.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The dataset file could not be read.
    #[error("the dataset file could not be read")]
    DatasetFile(#[source] io::Error),
    /// The dataset is not a valid evaluation dataset.
    #[error("the dataset is not valid: {0}")]
    Dataset(#[from] DatasetError),
    /// The database file does not exist. Reading operations never create it.
    #[error("the database file does not exist")]
    DatabaseMissing,
    /// The database has no imported pages.
    #[error("the database holds no imported pages")]
    NoSource,
    /// The database holds several sources and none was chosen.
    #[error("the database holds {count} sources; choose one by its site name")]
    AmbiguousSource {
        /// How many sources the database holds.
        count: usize,
    },
    /// No source in the database has the chosen site name.
    #[error("the database holds no source with that site name")]
    UnknownSite,
}

/// The environment variable that names the Wiki database.
///
/// Shared by the command line and the MCP server so one setting serves both.
/// There is no default location: nothing is read or written unless the user
/// chooses a path.
pub const DATABASE_ENV: &str = "OSRS_MCP_WIKI_DB";

/// A database to read, and which of its sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Corpus {
    /// The database file.
    pub database: PathBuf,
    /// The site name of the source to read. Optional when the database holds
    /// only one source.
    pub site: Option<String>,
}

/// Imports one export file into a database, creating the database if needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRequest {
    /// The `Special:Export` XML file.
    pub export: PathBuf,
    /// The database file.
    pub database: PathBuf,
}

/// What an import read and stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    /// The wiki the export came from.
    pub source: SourceId,
    /// What the database did with the pages.
    pub stored: ImportSummary,
    /// What the export contained, including pages skipped as invalid.
    pub export: ExportSummary,
}

/// A keyword search of one source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequest {
    /// What to search.
    pub corpus: Corpus,
    /// The validated words and limit.
    pub query: SearchQuery,
}

/// The hits of a search, best first.
#[derive(Debug)]
pub struct SearchReport {
    /// The source that was searched.
    pub source: SourceId,
    /// The matching chunks.
    pub hits: Vec<SearchHit>,
}

/// A page to show, following redirects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequest {
    /// What to read.
    pub corpus: Corpus,
    /// The title to look up, in any spelling the store folds together.
    pub title: String,
}

/// Where a title led, with the chunks of the page it reached.
#[derive(Debug)]
pub struct PageChunksReport {
    /// Where the title led.
    pub page: PageReport,
    /// The stored chunks of the page at the end of the chain, in document
    /// order. Empty unless the title resolved to a page.
    pub chunks: Vec<StoredChunk>,
}

/// Where a title led.
#[derive(Debug)]
pub struct PageReport {
    /// The source that was read.
    pub source: SourceId,
    /// What the title resolved to.
    pub resolution: Resolution,
    /// The titles of the redirects followed, in order, so a reader can see how
    /// the page was reached.
    pub redirects: Vec<PageTitle>,
}

/// An evaluation of keyword search over a corpus against a dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalRequest {
    /// What to evaluate.
    pub corpus: Corpus,
    /// The dataset file.
    pub dataset: PathBuf,
    /// How many hits to keep per query, and what kind of corpus this is.
    pub config: RunConfig,
}

/// One query's outcome, for finding which queries behind a mean went wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryLine {
    /// The dataset's query identifier.
    pub id: String,
    /// The tier the query is reported in.
    pub tier: ScoringTier,
    /// Whether the query was searched.
    pub search: SearchOutcome,
    /// How many hits came back.
    pub hits: usize,
    /// End-to-end page recall at `k`, when the query has page targets.
    pub page_recall: Option<f64>,
    /// End-to-end section recall at `k`, when the query judges sections.
    pub section_recall: Option<f64>,
}

/// The results of an evaluation. Every figure is provisional unless it is in
/// the reviewed tier.
#[derive(Debug)]
pub struct EvalReport {
    /// The source that was evaluated.
    pub source: SourceId,
    /// The dataset's identifier.
    pub dataset_id: String,
    /// The dataset's version.
    pub dataset_version: String,
    /// The configuration of the run.
    pub config: RunConfig,
    /// Aggregated figures.
    pub summary: Summary,
    /// Titles to request from the Wiki, for a person to review.
    pub missing_pages: Vec<String>,
    /// Essential sections whose page is imported but whose text is only
    /// template calls, as `(page, section)`.
    pub template_only: Vec<(String, String)>,
    /// One line per dataset query, in dataset order.
    pub queries: Vec<QueryLine>,
}

fn query_lines(evaluation: &EvaluationRun) -> Vec<QueryLine> {
    evaluation
        .queries()
        .iter()
        .filter_map(|query| {
            let at_k = query.scores.last()?;
            Some(QueryLine {
                id: query.id.clone(),
                tier: at_k.score.tier,
                search: query.search,
                hits: query.hits.len(),
                page_recall: at_k.score.page.map(|view| view.end_to_end.recall),
                section_recall: at_k.score.section.map(|view| view.end_to_end.recall),
            })
        })
        .collect()
}

/// Runs the dataset's queries against one source and scores them.
///
/// # Errors
///
/// See [`CommandError`]. A query that cannot be searched is in the report,
/// not an error.
pub fn evaluate(request: &EvalRequest) -> Result<EvalReport, CommandError> {
    let text = fs::read_to_string(&request.dataset).map_err(CommandError::DatasetFile)?;
    let dataset = Dataset::parse(&text)?;
    let (store, source) = open_corpus(&request.corpus)?;
    let evaluation: EvaluationRun = run::run(&store, &source, &dataset, request.config)?;
    Ok(EvalReport {
        source,
        dataset_id: dataset.id().to_owned(),
        dataset_version: dataset.version().to_owned(),
        config: request.config,
        summary: summary::summarise(&dataset, &evaluation),
        missing_pages: evaluation.missing_pages(&dataset),
        template_only: summary::template_only_sections(&dataset, &evaluation),
        queries: query_lines(&evaluation),
    })
}

/// What a database holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRequest {
    /// The database file.
    pub database: PathBuf,
}

/// The sources a database holds, with what each holds.
#[derive(Debug)]
pub struct StatusReport {
    /// Every source, oldest first.
    pub sources: Vec<(SourceId, SourceStats)>,
}

/// Reports the sources a database holds and their counts.
///
/// # Errors
///
/// See [`CommandError`]. A database without sources is an empty report.
pub fn status(request: &StatusRequest) -> Result<StatusReport, CommandError> {
    let store = open_existing(&request.database)?;
    let sources = store
        .sources()?
        .into_iter()
        .map(|source| store.stats(&source).map(|stats| (source, stats)))
        .collect::<Result<_, _>>()?;
    Ok(StatusReport { sources })
}

/// Imports an export in one transaction.
///
/// A stream error, a stale or conflicting revision or a database failure
/// stores nothing. Pages the importer skips as invalid are counted in the
/// report.
///
/// # Errors
///
/// See [`CommandError`].
pub fn import(request: &ImportRequest) -> Result<ImportReport, CommandError> {
    let file = File::open(&request.export).map_err(CommandError::ExportFile)?;
    let mut reader = ExportReader::open(BufReader::new(file), ImportLimits::default())?;
    let source = reader.source().clone();
    let mut store = Store::open(&request.database)?;
    let mut session = store.begin_import(&source, PrepareLimits::default())?;
    for item in reader.by_ref() {
        match item {
            Ok(page) => {
                session.add(&page)?;
            }
            // Counted in the summary; the rest of the file is still usable.
            Err(ImportIssue::Page(_)) => {}
            Err(ImportIssue::Stream(error)) => return Err(error.into()),
        }
    }
    let stored = session.commit()?;
    Ok(ImportReport {
        source,
        stored,
        export: reader.summary().clone(),
    })
}

/// Searches one source.
///
/// # Errors
///
/// See [`CommandError`]. A search with no matches is an empty report.
pub fn search(request: &SearchRequest) -> Result<SearchReport, CommandError> {
    let (store, source) = open_corpus(&request.corpus)?;
    let hits = store.search(&source, &request.query)?;
    Ok(SearchReport { source, hits })
}

/// Looks up a page by title, following redirects.
///
/// # Errors
///
/// See [`CommandError`]. A title that is missing, loops or is ambiguous is a
/// [`Resolution`] in the report, not an error.
pub fn page(request: &PageRequest) -> Result<PageReport, CommandError> {
    let store = open_existing(&request.corpus.database)?;
    store.snapshot(|store| {
        let source = choose_source(store.sources()?, request.corpus.site.as_deref())?;
        resolve_page(store, source, &request.title)
    })
}

/// Looks up a page by title, following redirects, and reads its stored chunks
/// in document order.
///
/// # Errors
///
/// See [`CommandError`]. A title that is missing, loops or is ambiguous is a
/// [`Resolution`] in the report, not an error, and has no chunks.
pub fn page_chunks(request: &PageRequest) -> Result<PageChunksReport, CommandError> {
    let store = open_existing(&request.corpus.database)?;
    // One snapshot, so a concurrent import cannot give a page's chunks from a
    // different revision than the page, its redirects or its citation.
    store.snapshot(|store| {
        let source = choose_source(store.sources()?, request.corpus.site.as_deref())?;
        let page = resolve_page(store, source, &request.title)?;
        let chunks = match &page.resolution {
            Resolution::Found { page: found, .. } => store.chunks(&page.source, found.id)?,
            _ => Vec::new(),
        };
        Ok(PageChunksReport { page, chunks })
    })
}

fn resolve_page(store: &Store, source: SourceId, title: &str) -> Result<PageReport, CommandError> {
    let resolution = store.resolve(&source, title)?;
    let redirects = redirect_titles(store, &source, &resolution)?;
    Ok(PageReport {
        source,
        resolution,
        redirects,
    })
}

fn redirect_titles(
    store: &Store,
    source: &SourceId,
    resolution: &Resolution,
) -> Result<Vec<PageTitle>, StoreError> {
    let followed = match resolution {
        Resolution::Found { redirects, .. }
        | Resolution::MissingTarget { redirects, .. }
        | Resolution::Loop { redirects }
        | Resolution::TooManyRedirects { redirects }
        | Resolution::Ambiguous { redirects, .. } => redirects.as_slice(),
        Resolution::Absent => &[],
    };
    followed
        .iter()
        .filter_map(|id| store.page(source, *id).transpose())
        .map(|stored| stored.map(|page| page.title))
        .collect()
}

fn open_existing(database: &Path) -> Result<Store, CommandError> {
    if !database.is_file() {
        return Err(CommandError::DatabaseMissing);
    }
    Ok(Store::open_existing(database)?)
}

pub(super) fn open_corpus(corpus: &Corpus) -> Result<(Store, SourceId), CommandError> {
    let store = open_existing(&corpus.database)?;
    let source = choose_source(store.sources()?, corpus.site.as_deref())?;
    Ok((store, source))
}

/// The one source a reading operation uses. Pure.
fn choose_source(mut sources: Vec<SourceId>, site: Option<&str>) -> Result<SourceId, CommandError> {
    if let Some(site) = site {
        sources.retain(|source| source.site_name() == site);
        return match sources.len() {
            0 => Err(CommandError::UnknownSite),
            1 => Ok(sources.remove(0)),
            count => Err(CommandError::AmbiguousSource { count }),
        };
    }
    match sources.len() {
        0 => Err(CommandError::NoSource),
        1 => Ok(sources.remove(0)),
        count => Err(CommandError::AmbiguousSource { count }),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;
    use crate::wiki::{PageId, StoreError};

    const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";

    /// One synthetic page: id, title, revision, redirect target and text.
    struct Page(u64, &'static str, u64, Option<&'static str>, &'static str);

    fn export_xml(site: &str, pages: &[Page]) -> String {
        use std::fmt::Write as _;

        let mut body = String::new();
        for Page(id, title, revision, redirect, text) in pages {
            let redirect = redirect.map_or_else(String::new, |target| {
                format!("<redirect title=\"{target}\" />")
            });
            let _ = write!(
                body,
                "<page><title>{title}</title><ns>0</ns><id>{id}</id>{redirect}<revision>\
                     <id>{revision}</id><timestamp>2026-03-04T05:06:07Z</timestamp>\
                     <model>wikitext</model><format>text/x-wiki</format>\
                     <text bytes=\"{}\" xml:space=\"preserve\">{text}</text></revision></page>",
                text.len()
            );
        }
        format!(
            "<mediawiki xmlns=\"{NAMESPACE}\" version=\"0.11\" xml:lang=\"en\">\
             <siteinfo><sitename>{site}</sitename><dbname>db</dbname>\
             <base>https://wiki.example/w/Main_Page</base><generator>MediaWiki 1.45.3</generator>\
             <case>first-letter</case><namespaces><namespace key=\"0\" case=\"first-letter\" />\
             </namespaces></siteinfo>{body}</mediawiki>"
        )
    }

    struct Workspace {
        directory: TempDir,
    }

    impl Workspace {
        fn new() -> Self {
            Self {
                directory: TempDir::new().unwrap(),
            }
        }

        fn database(&self) -> PathBuf {
            self.directory.path().join("wiki.sqlite")
        }

        fn export(&self, name: &str, xml: &str) -> PathBuf {
            let path = self.directory.path().join(name);
            fs::write(&path, xml).unwrap();
            path
        }

        fn import(&self, name: &str, xml: &str) -> Result<ImportReport, CommandError> {
            import(&ImportRequest {
                export: self.export(name, xml),
                database: self.database(),
            })
        }

        fn corpus(&self, site: Option<&str>) -> Corpus {
            Corpus {
                database: self.database(),
                site: site.map(str::to_owned),
            }
        }

        fn search(&self, query: SearchQuery) -> Result<SearchReport, CommandError> {
            search(&SearchRequest {
                corpus: self.corpus(None),
                query,
            })
        }

        fn page(&self, title: &str) -> Result<PageReport, CommandError> {
            page(&PageRequest {
                corpus: self.corpus(None),
                title: title.to_owned(),
            })
        }
    }

    fn words(text: &str) -> SearchQuery {
        SearchQuery::new(text, 10).unwrap()
    }

    fn two_pages() -> String {
        export_xml(
            "Example Wiki",
            &[
                Page(1, "Axe", 10, None, "Chops trees."),
                Page(2, "Hatchet", 20, Some("Axe"), "#REDIRECT [[Axe]]"),
            ],
        )
    }

    #[test]
    fn an_import_reports_what_was_stored_and_a_repeat_changes_nothing() {
        let workspace = Workspace::new();
        let first = workspace.import("a.xml", &two_pages()).unwrap();
        assert_eq!(first.source.site_name(), "Example Wiki");
        assert_eq!(first.stored.added, 2);
        assert_eq!(first.export.pages_imported, 2);
        assert_eq!(first.export.redirects_imported, 1);
        let again = workspace.import("a.xml", &two_pages()).unwrap();
        assert_eq!(again.stored.added, 0);
        assert_eq!(again.stored.unchanged, 2);
    }

    #[test]
    fn an_invalid_page_is_skipped_and_counted_without_stopping_the_import() {
        let workspace = Workspace::new();
        let xml = two_pages().replace("<id>2</id>", "");
        let report = workspace.import("a.xml", &xml).unwrap();
        assert_eq!(report.stored.added, 1);
        assert_eq!(report.export.total_pages_skipped(), 1);
    }

    #[test]
    fn a_missing_export_file_is_refused_before_a_database_is_created() {
        let workspace = Workspace::new();
        let result = import(&ImportRequest {
            export: workspace.directory.path().join("absent.xml"),
            database: workspace.database(),
        });
        assert!(matches!(result, Err(CommandError::ExportFile(_))));
        assert!(!workspace.database().exists());
    }

    #[test]
    fn an_unreadable_export_stores_nothing_and_leaves_the_database_unwritten() {
        let workspace = Workspace::new();
        let result = workspace.import("bad.xml", "this is not an export");
        assert!(matches!(result, Err(CommandError::Export(_))));
        assert!(!workspace.database().exists());
    }

    #[test]
    fn a_truncated_export_stores_nothing_from_the_file() {
        let workspace = Workspace::new();
        let xml = two_pages();
        let cut = &xml[..xml.len() - 40];
        assert!(matches!(
            workspace.import("cut.xml", cut),
            Err(CommandError::Export(_))
        ));
        assert!(matches!(
            workspace.search(words("trees")),
            Err(CommandError::NoSource)
        ));
    }

    #[test]
    fn a_stale_revision_fails_the_whole_file_and_names_no_title() {
        let workspace = Workspace::new();
        workspace.import("a.xml", &two_pages()).unwrap();
        let newer = export_xml(
            "Example Wiki",
            &[
                Page(3, "Pick", 30, None, "Mines rocks."),
                Page(1, "Axe", 5, None, "Older text."),
            ],
        );
        let error = workspace.import("b.xml", &newer).unwrap_err();
        assert!(matches!(
            error,
            CommandError::Store(StoreError::StaleRevision { page: 1, .. })
        ));
        let shown = error.to_string();
        assert!(
            !shown.contains("Axe") && !shown.contains("Older"),
            "{shown}"
        );
        // Page 3 came first in the file but was rolled back with it.
        assert_eq!(workspace.search(words("rocks")).unwrap().hits.len(), 0);
    }

    #[test]
    fn a_search_returns_hits_from_the_imported_source() {
        let workspace = Workspace::new();
        workspace.import("a.xml", &two_pages()).unwrap();
        let report = workspace.search(words("trees")).unwrap();
        assert_eq!(report.source.site_name(), "Example Wiki");
        assert_eq!(report.hits.len(), 1);
        assert_eq!(report.hits[0].title.as_str(), "Axe");
    }

    #[test]
    fn status_lists_each_source_with_its_counts() {
        let workspace = Workspace::new();
        workspace.import("a.xml", &two_pages()).unwrap();
        let report = status(&StatusRequest {
            database: workspace.database(),
        })
        .unwrap();
        assert_eq!(report.sources.len(), 1);
        let (source, stats) = &report.sources[0];
        assert_eq!(source.site_name(), "Example Wiki");
        assert_eq!((stats.pages, stats.redirects), (1, 1));
        assert!(stats.chunks >= 1);
    }

    #[test]
    fn status_of_a_missing_database_fails_without_creating_it() {
        let workspace = Workspace::new();
        let request = StatusRequest {
            database: workspace.database(),
        };
        assert!(matches!(
            status(&request),
            Err(CommandError::DatabaseMissing)
        ));
        assert!(!workspace.database().exists());
    }

    #[test]
    fn page_chunks_reads_the_chunks_of_the_page_a_redirect_leads_to() {
        let workspace = Workspace::new();
        workspace.import("a.xml", &two_pages()).unwrap();
        let request = |title: &str| PageRequest {
            corpus: workspace.corpus(None),
            title: title.to_owned(),
        };
        let report = page_chunks(&request("Hatchet")).unwrap();
        assert_eq!(report.page.redirects.len(), 1);
        assert_eq!(report.chunks.len(), 1);
        assert_eq!(report.chunks[0].text, "Chops trees.");

        let absent = page_chunks(&request("Nothing")).unwrap();
        assert!(matches!(absent.page.resolution, Resolution::Absent));
        assert_eq!(absent.chunks.len(), 0);
    }

    #[test]
    fn page_chunks_never_pairs_a_revision_with_chunks_from_another_while_imports_run() {
        let workspace = Workspace::new();
        let revision_export = |revision: u64| {
            export_xml(
                "Example Wiki",
                &[Page(
                    1,
                    "Axe",
                    revision,
                    None,
                    Box::leak(format!("Text of revision {revision}.").into_boxed_str()),
                )],
            )
        };
        workspace.import("first.xml", &revision_export(1)).unwrap();
        let later: Vec<PathBuf> = (2..=40)
            .map(|revision| {
                workspace.export(&format!("r{revision}.xml"), &revision_export(revision))
            })
            .collect();
        let database = workspace.database();
        let finished = std::sync::atomic::AtomicBool::new(false);
        let imported = std::sync::atomic::AtomicUsize::new(0);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                for export in &later {
                    // A failed import (the reader held the database) is fine:
                    // the point is what the reader sees meanwhile.
                    let stored = import(&ImportRequest {
                        export: export.clone(),
                        database: database.clone(),
                    });
                    if stored.is_ok() {
                        imported.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                finished.store(true, std::sync::atomic::Ordering::Relaxed);
            });
            let mut reads = 0;
            while reads < 20 || !finished.load(std::sync::atomic::Ordering::Relaxed) {
                let report = page_chunks(&PageRequest {
                    corpus: workspace.corpus(None),
                    title: "Axe".to_owned(),
                })
                .unwrap();
                let Resolution::Found { page, .. } = &report.page.resolution else {
                    panic!("the page should resolve");
                };
                assert_eq!(
                    report.chunks[0].text,
                    format!("Text of revision {}.", page.revision.get())
                );
                reads += 1;
            }
        });
        assert!(imported.load(std::sync::atomic::Ordering::Relaxed) > 0);
    }

    #[test]
    fn reading_a_database_that_does_not_exist_does_not_create_it() {
        let workspace = Workspace::new();
        assert!(matches!(
            workspace.search(words("trees")),
            Err(CommandError::DatabaseMissing)
        ));
        assert!(matches!(
            workspace.page("Axe"),
            Err(CommandError::DatabaseMissing)
        ));
        assert!(!workspace.database().exists());
    }

    fn dataset_json(query: &str) -> String {
        serde_json::json!({
            "format_version": 1,
            "dataset_id": "synthetic-commands",
            "dataset_version": "1.0.0",
            "created": "2026-01-01",
            "source": {
                "site": "https://wiki.example",
                "observed_on": "2026-01-01",
                "method": "original fixture",
                "licence_note": "synthetic records"
            },
            "modes": {"mode_independent": "Independent"},
            "grades": {"1": "Supporting", "2": "Essential"},
            "pages": [{
                "title": "Axe",
                "requested_as": ["Hatchet"],
                "oldid": null,
                "last_modified": null,
                "revision_basis": "not_observed",
                "headings_complete": true,
                "observed_sections": ["Overview"],
                "note": null
            }],
            "queries": [{
                "id": "q001",
                "category": "lookup",
                "mode": "mode_independent",
                "query": query,
                "intent": "Exercise evaluate",
                "references": "verified",
                "relevance": "provisional",
                "tags": [],
                "judgements": [{"page": "Axe", "section": null, "grade": 2}],
                "notes": "Synthetic independent judgements"
            }],
            "retired_query_ids": []
        })
        .to_string()
    }

    fn config(k: u32, kind: run::CorpusKind) -> RunConfig {
        RunConfig::new(std::num::NonZeroU32::new(k).unwrap(), kind).unwrap()
    }

    impl Workspace {
        fn evaluate(&self, dataset: &str) -> Result<EvalReport, CommandError> {
            evaluate(&EvalRequest {
                corpus: self.corpus(None),
                dataset: self.export("dataset.json", dataset),
                config: config(10, run::CorpusKind::Synthetic),
            })
        }
    }

    #[test]
    fn an_evaluation_scores_the_dataset_against_the_imported_corpus() {
        let workspace = Workspace::new();
        workspace.import("a.xml", &two_pages()).unwrap();
        let report = workspace.evaluate(&dataset_json("trees")).unwrap();
        assert_eq!(report.dataset_id, "synthetic-commands");
        assert_eq!(report.source.site_name(), "Example Wiki");
        assert_eq!(report.queries.len(), 1);
        assert_eq!(report.queries[0].hits, 1);
        assert_eq!(report.queries[0].page_recall, Some(1.0));
        assert_eq!(report.missing_pages, Vec::<String>::new());
        assert_eq!(report.summary.titles.canonical, 0, "no exact-name query");
    }

    #[test]
    fn an_evaluation_is_read_only_and_needs_an_existing_database() {
        let workspace = Workspace::new();
        assert!(matches!(
            workspace.evaluate(&dataset_json("trees")),
            Err(CommandError::DatabaseMissing)
        ));
        assert!(!workspace.database().exists());
        fs::write(workspace.database(), b"").unwrap();
        assert!(matches!(
            workspace.evaluate(&dataset_json("trees")),
            Err(CommandError::Store(StoreError::NotCurrentSchema { .. }))
        ));
        assert_eq!(fs::metadata(workspace.database()).unwrap().len(), 0);
    }

    #[test]
    fn an_evaluation_reports_a_bad_dataset_before_touching_the_database() {
        let workspace = Workspace::new();
        assert!(matches!(
            workspace.evaluate("{ not json"),
            Err(CommandError::Dataset(DatasetError::Json { .. }))
        ));
        let missing = EvalRequest {
            corpus: workspace.corpus(None),
            dataset: workspace.directory.path().join("absent.json"),
            config: RunConfig::new(std::num::NonZeroU32::MIN, run::CorpusKind::Real).unwrap(),
        };
        assert!(matches!(
            evaluate(&missing),
            Err(CommandError::DatasetFile(_))
        ));
    }

    #[test]
    fn reading_an_existing_file_that_is_not_a_wiki_database_fails_and_leaves_it_alone() {
        let workspace = Workspace::new();
        fs::write(workspace.database(), b"").unwrap();
        for result in [
            workspace.search(words("trees")).map(|_| ()),
            workspace.page("Axe").map(|_| ()),
        ] {
            assert!(matches!(
                result,
                Err(CommandError::Store(StoreError::NotCurrentSchema {
                    found: 0,
                    ..
                }))
            ));
        }
        assert_eq!(fs::metadata(workspace.database()).unwrap().len(), 0);
    }

    #[test]
    fn a_page_follows_a_redirect_and_names_the_redirects_it_followed() {
        let workspace = Workspace::new();
        workspace.import("a.xml", &two_pages()).unwrap();
        let report = workspace.page("hatchet").unwrap();
        let Resolution::Found { page, .. } = &report.resolution else {
            panic!("expected a page");
        };
        assert_eq!(page.id, PageId::new(1).unwrap());
        let titles: Vec<&str> = report.redirects.iter().map(PageTitle::as_str).collect();
        assert_eq!(titles, ["Hatchet"]);
    }

    #[test]
    fn a_redirect_to_a_page_not_imported_reports_the_missing_target() {
        let workspace = Workspace::new();
        let xml = export_xml(
            "Example Wiki",
            &[Page(
                2,
                "Hatchet",
                20,
                Some("Gone page"),
                "#REDIRECT [[Gone page]]",
            )],
        );
        workspace.import("a.xml", &xml).unwrap();
        let report = workspace.page("Hatchet").unwrap();
        assert!(matches!(
            report.resolution,
            Resolution::MissingTarget { target, .. } if target.as_str() == "Gone page"
        ));
    }

    #[test]
    fn several_sources_need_a_site_name_to_choose_between_them() {
        let workspace = Workspace::new();
        workspace.import("a.xml", &two_pages()).unwrap();
        workspace
            .import(
                "b.xml",
                &export_xml("Other Wiki", &[Page(1, "Axe", 10, None, "Elsewhere.")]),
            )
            .unwrap();
        assert!(matches!(
            workspace.search(words("trees")),
            Err(CommandError::AmbiguousSource { count: 2 })
        ));
        let chosen = search(&SearchRequest {
            corpus: workspace.corpus(Some("Other Wiki")),
            query: SearchQuery::new("elsewhere", 10).unwrap(),
        })
        .unwrap();
        assert_eq!(chosen.hits.len(), 1);
        let unknown = search(&SearchRequest {
            corpus: workspace.corpus(Some("Nope")),
            query: SearchQuery::new("trees", 10).unwrap(),
        });
        assert!(matches!(unknown, Err(CommandError::UnknownSite)));
    }

    #[test]
    fn choosing_a_source_is_pure() {
        let source = |name: &str| {
            SourceId::new(name.to_owned(), None, "https://w.example/".to_owned()).unwrap()
        };
        assert!(matches!(
            choose_source(Vec::new(), None),
            Err(CommandError::NoSource)
        ));
        assert!(matches!(
            choose_source(Vec::new(), Some("A")),
            Err(CommandError::UnknownSite)
        ));
        assert_eq!(
            choose_source(vec![source("A")], None).unwrap().site_name(),
            "A"
        );
        assert_eq!(
            choose_source(vec![source("A"), source("B")], Some("B"))
                .unwrap()
                .site_name(),
            "B"
        );
    }
}
