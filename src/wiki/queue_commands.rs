//! The operations behind `wiki queue`: record, list, dismiss and reconcile the
//! manual page requests, and print the titles to export next.
//!
//! The queue's rules are in [`queue`](super::queue) and its file in
//! [`request_store`](super::request_store); this module joins them to the
//! Wiki database. Nothing here contacts a site or requests a page: a request
//! is a note for a person, who exports the titles by hand and imports the file.
//!
//! The queue is scoped to one source of the Wiki database, chosen as for the
//! reading commands, so the database must already hold a page from that
//! source. Only the commands that record a change write the queue file, and
//! none of them writes the Wiki database. Reading commands never create the
//! queue file. Errors are fixed text and carry no title or reason.
//!
//! A request is satisfied by [`reconcile`], never by the other commands: it
//! compares each outstanding request with what the database holds now and
//! records the result. Running it again changes nothing further.

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use thiserror::Error;

use super::commands::{CommandError, Corpus, open_corpus};
use super::queue::{QueueError, RequestQueue, RequestStatus, RequestTitle};
use super::request_store::{RequestStore, RequestStoreError};
use super::{Resolution, SourceId, Store, StoreError, TitleMatch};

/// The environment variable that names the queue file when `--queue` is not
/// given and that tells the MCP server where to read it. There is no default
/// location.
pub const QUEUE_ENV: &str = "OSRS_MCP_WIKI_QUEUE";

/// Why a queue operation failed.
#[derive(Debug, Error)]
pub enum QueueCommandError {
    /// The Wiki database could not be read.
    #[error(transparent)]
    Corpus(#[from] CommandError),
    /// The queue file does not exist. Only `add` creates it.
    #[error("the request queue file does not exist; `wiki queue add` creates it")]
    QueueMissing,
    /// The queue file failed or holds something invalid.
    #[error(transparent)]
    Store(#[from] RequestStoreError),
    /// A title or reason was refused by the queue's rules.
    #[error(transparent)]
    Rejected(#[from] QueueError),
    /// `add` was given no titles.
    #[error("no page titles were given")]
    NoTitles,
    /// A refresh needs an imported page to measure a newer revision against.
    #[error("the page is not imported, so there is no revision to refresh; request it instead")]
    NothingToRefresh,
}

impl From<StoreError> for QueueCommandError {
    fn from(error: StoreError) -> Self {
        Self::Corpus(error.into())
    }
}

/// Where the queue is and which corpus it is scoped to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueTarget {
    /// The queue file, chosen by the user.
    pub queue: PathBuf,
    /// The Wiki database, which names the source the queue is scoped to.
    pub corpus: Corpus,
}

/// Why and how urgently a page is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Motive {
    /// A short note on why, kept with the request.
    pub reason: String,
    /// Higher is more urgent; absent is zero.
    pub priority: Option<u8>,
}

/// Records pages that are not yet imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddRequest {
    /// The queue and corpus.
    pub target: QueueTarget,
    /// The titles, in any spelling the queue normalises.
    pub titles: Vec<String>,
    /// Why they are wanted.
    pub motive: Motive,
}

/// Records that an imported page should be exported again for a newer revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshRequest {
    /// The queue and corpus.
    pub target: QueueTarget,
    /// The imported page's title.
    pub title: String,
    /// Why a newer copy is wanted.
    pub motive: Motive,
}

/// Dismisses requests that are no longer wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DismissRequest {
    /// The queue and corpus.
    pub target: QueueTarget,
    /// The titles of existing requests.
    pub titles: Vec<String>,
}

/// Reads the queue. Never writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRequest {
    /// The queue and corpus.
    pub target: QueueTarget,
}

/// One request as a person sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEntry {
    /// The canonical title.
    pub title: RequestTitle,
    /// The highest priority supplied.
    pub priority: u8,
    /// The distinct reasons, in lexical order.
    pub reasons: Vec<String>,
    /// Where the request stands.
    pub status: RequestStatus,
}

/// The queue of one source.
#[derive(Debug)]
pub struct QueueListing {
    /// The source the queue is scoped to.
    pub source: SourceId,
    /// Outstanding requests, most urgent first, then the closed ones.
    pub entries: Vec<QueueEntry>,
}

/// Why a page is to be exported. Later variants take precedence when requests
/// for one page disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExportKind {
    /// A redirect leads here and the page is not imported.
    RedirectDestination,
    /// The page is not imported.
    MissingPage,
    /// The page is imported and a strictly newer revision is wanted.
    NewerRevision,
}

/// One page to export, with the requests that want it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportEntry {
    /// The title to paste into `Special:Export`.
    pub title: RequestTitle,
    /// The highest priority among the requests that want it.
    pub priority: u8,
    /// Why it is wanted.
    pub kind: ExportKind,
    /// Requests made under another title that lead here, in title order: the
    /// aliases whose destination this is.
    pub requested_as: Vec<RequestTitle>,
    /// The distinct reasons of all those requests, in lexical order.
    pub reasons: Vec<String>,
}

/// The pages a person should export next.
#[derive(Debug)]
pub struct ExportTitles {
    /// The source they belong to.
    pub source: SourceId,
    /// Distinct pages, most urgent first.
    pub entries: Vec<ExportEntry>,
    /// How many requests the queue holds in all, outstanding or closed, so an
    /// empty queue can be told from one with nothing left to export.
    pub requests_on_file: usize,
}

impl ExportTitles {
    /// The titles, most urgent first.
    pub fn titles(&self) -> impl ExactSizeIterator<Item = &RequestTitle> {
        self.entries.iter().map(|entry| &entry.title)
    }
}

/// What a change to the queue touched.
#[derive(Debug)]
pub struct QueueChange {
    /// The source the queue is scoped to.
    pub source: SourceId,
    /// The canonical titles changed, in the order given and without repeats.
    pub titles: Vec<RequestTitle>,
}

/// What reconciling the queue with the database found.
#[derive(Debug)]
pub struct ReconcileReport {
    /// The source the queue is scoped to.
    pub source: SourceId,
    /// Requests the database now satisfies.
    pub satisfied: Vec<RequestTitle>,
    /// Requests whose redirect target is not imported, with that target.
    pub awaiting_target: Vec<(RequestTitle, RequestTitle)>,
    /// How many pages remain to export.
    pub still_to_export: usize,
}

/// Adds requests for pages, creating the queue file if needed.
///
/// All titles are checked before anything is written, and they are recorded in
/// one transaction, so a bad title leaves the queue as it was.
///
/// # Errors
///
/// Fails if no title is given, a title or the reason is refused, the queue is
/// full, or the database or queue file cannot be used.
pub fn add(request: &AddRequest) -> Result<QueueChange, QueueCommandError> {
    let titles = parse_titles(&request.titles)?;
    let (_, source) = open_corpus(&request.target.corpus)?;
    let mut store = RequestStore::open(&request.target.queue)?;
    let Motive { reason, priority } = &request.motive;
    store.update(&source, |queue| {
        for title in &titles {
            queue.request(title.clone(), reason, *priority)?;
        }
        Ok(())
    })?;
    Ok(QueueChange { source, titles })
}

/// Requests a newer revision of a page that is already imported, creating the
/// queue file if this is its first request.
///
/// The imported revision is the baseline: only a strictly newer import
/// satisfies the request. A title that is a redirect asks for the page it leads
/// to, since that is where the newer revision would come from; the request
/// stays under the title given, and [`export_titles`] lists the destination.
///
/// # Errors
///
/// Fails if the title does not resolve to an imported page, or anything
/// [`add`] can fail on. Nothing is created in that case.
pub fn refresh(request: &RefreshRequest) -> Result<QueueChange, QueueCommandError> {
    let title = RequestTitle::parse(&request.title)?;
    let (corpus, source) = open_corpus(&request.target.corpus)?;
    let Resolution::Found { page, redirects } = corpus.resolve(&source, title.as_str())? else {
        return Err(QueueCommandError::NothingToRefresh);
    };
    let known = page.revision.as_non_zero();
    let destination = if redirects.is_empty() {
        None
    } else {
        Some(RequestTitle::parse(page.title.as_str())?)
    };
    let mut store = RequestStore::open(&request.target.queue)?;
    let Motive { reason, priority } = &request.motive;
    store.update(&source, |queue| {
        queue.request_refresh(title.clone(), reason, *priority, known)?;
        // The baseline carries over: the request is now for the destination.
        destination.map_or(Ok(()), |destination| {
            queue.mark_unresolved(&title, destination)
        })
    })?;
    Ok(QueueChange {
        source,
        titles: vec![title],
    })
}

/// Dismisses requests. A dismissed request stays on file and `add` reopens it.
///
/// All titles must name existing requests; otherwise nothing is dismissed.
///
/// # Errors
///
/// Fails if a title is refused or has no request, or the queue does not exist.
pub fn dismiss(request: &DismissRequest) -> Result<QueueChange, QueueCommandError> {
    let titles = parse_titles(&request.titles)?;
    let (_, source) = open_corpus(&request.target.corpus)?;
    let mut store = open_for_update(&request.target.queue)?;
    store.update(&source, |queue| {
        titles.iter().try_for_each(|title| queue.dismiss(title))
    })?;
    Ok(QueueChange { source, titles })
}

/// Lists the requests: the outstanding ones, and with `include_closed` the
/// satisfied and dismissed ones after them. Never writes.
///
/// # Errors
///
/// Fails if the database or the queue file does not exist or cannot be read.
pub fn list(
    request: &ReadRequest,
    include_closed: bool,
) -> Result<QueueListing, QueueCommandError> {
    let (source, queue) = read(&request.target)?;
    Ok(QueueListing {
        source,
        entries: entries(&queue, include_closed),
    })
}

/// The titles to paste into `Special:Export`, one per page. Never writes.
///
/// A request whose redirect target is missing contributes the target, since
/// that is the page to export; requests that lead to one title appear once.
///
/// # Errors
///
/// Fails if the database or the queue file does not exist or cannot be read.
pub fn export_titles(request: &ReadRequest) -> Result<ExportTitles, QueueCommandError> {
    let (source, queue) = read(&request.target)?;
    Ok(ExportTitles {
        source,
        entries: export_entries(&queue),
        requests_on_file: queue.iter().len(),
    })
}

/// Compares every outstanding request with the database and records the result.
///
/// Pages that are now imported satisfy their requests, and a redirect whose
/// destination is missing is noted so the destination is exported next. The
/// database is only read. Requests that no longer match anything (a title
/// that is still absent, a redirect loop, an ambiguous title) are left as they
/// were.
///
/// # Errors
///
/// Fails if the database or the queue file does not exist or cannot be used.
pub fn reconcile(request: &ReadRequest) -> Result<ReconcileReport, QueueCommandError> {
    let (corpus, source) = open_corpus(&request.target.corpus)?;
    let mut store = open_for_update(&request.target.queue)?;
    let mut observations = Vec::new();
    for (title, entry) in store.load(&source)?.iter() {
        if exported_title(title, entry.status()).is_some() {
            let observation = observe_request(&corpus, &source, title, entry.status())?;
            observations.push((title.clone(), observation));
        }
    }
    let outcome = store.update(&source, |queue| Ok(apply(queue, observations)))?;
    Ok(ReconcileReport {
        source,
        satisfied: outcome.satisfied,
        awaiting_target: outcome.awaiting_target,
        still_to_export: outcome.still_to_export,
    })
}

fn parse_titles(titles: &[String]) -> Result<Vec<RequestTitle>, QueueCommandError> {
    if titles.is_empty() {
        return Err(QueueCommandError::NoTitles);
    }
    let mut parsed: Vec<RequestTitle> = Vec::with_capacity(titles.len());
    for title in titles {
        let title = RequestTitle::parse(title)?;
        if !parsed.contains(&title) {
            parsed.push(title);
        }
    }
    Ok(parsed)
}

/// Opens an existing queue file for writing; it is never created here.
fn open_for_update(path: &Path) -> Result<RequestStore, QueueCommandError> {
    if !path.is_file() {
        return Err(QueueCommandError::QueueMissing);
    }
    Ok(RequestStore::open(path)?)
}

/// Loads the queue of the corpus's source without writing anything.
fn read(target: &QueueTarget) -> Result<(SourceId, RequestQueue), QueueCommandError> {
    let (_, source) = open_corpus(&target.corpus)?;
    if !target.queue.is_file() {
        return Err(QueueCommandError::QueueMissing);
    }
    let queue = RequestStore::open_existing(&target.queue)?.load(&source)?;
    Ok((source, queue))
}

/// The page a person must export to settle this request, if it is outstanding.
const fn exported_title<'a>(
    title: &'a RequestTitle,
    status: &'a RequestStatus,
) -> Option<&'a RequestTitle> {
    match status {
        RequestStatus::Requested | RequestStatus::RefreshRequested(_) => Some(title),
        RequestStatus::UnresolvedTarget { target, .. } => Some(target),
        RequestStatus::Satisfied(_) | RequestStatus::Dismissed => None,
    }
}

/// Outstanding requests first, then (if wanted) closed ones; each group by
/// descending priority, then title.
fn entries(queue: &RequestQueue, include_closed: bool) -> Vec<QueueEntry> {
    let mut entries: Vec<(bool, QueueEntry)> = queue
        .iter()
        .map(|(title, request)| {
            let outstanding = exported_title(title, request.status()).is_some();
            let entry = QueueEntry {
                title: title.clone(),
                priority: request.priority(),
                reasons: request.reasons().map(str::to_owned).collect(),
                status: request.status().clone(),
            };
            (outstanding, entry)
        })
        .filter(|(outstanding, _)| *outstanding || include_closed)
        .collect();
    // Stable, so equal priorities keep the queue's title order.
    entries.sort_by_key(|(outstanding, entry)| (!outstanding, std::cmp::Reverse(entry.priority)));
    entries.into_iter().map(|(_, entry)| entry).collect()
}

/// Distinct pages to export, most urgent first, then by title. A page wanted
/// by several requests takes the highest priority among them.
fn export_entries(queue: &RequestQueue) -> Vec<ExportEntry> {
    let mut entries: Vec<ExportEntry> = Vec::new();
    for (title, request) in queue.iter() {
        let Some(page) = exported_title(title, request.status()) else {
            continue;
        };
        let kind = export_kind(request.status());
        let index = entries
            .iter()
            .position(|entry| entry.title == *page)
            .unwrap_or_else(|| {
                entries.push(ExportEntry {
                    title: page.clone(),
                    priority: 0,
                    kind,
                    requested_as: Vec::new(),
                    reasons: Vec::new(),
                });
                entries.len() - 1
            });
        let entry = &mut entries[index];
        entry.priority = entry.priority.max(request.priority());
        entry.kind = entry.kind.max(kind);
        if title != page {
            entry.requested_as.push(title.clone());
        }
        for reason in request.reasons() {
            if !entry.reasons.iter().any(|known| known == reason) {
                entry.reasons.push(reason.to_owned());
            }
        }
    }
    for entry in &mut entries {
        entry.reasons.sort();
    }
    entries.sort_by(|left, right| {
        right
            .priority
            .cmp(&left.priority)
            .then_with(|| left.title.cmp(&right.title))
    });
    entries
}

const fn export_kind(status: &RequestStatus) -> ExportKind {
    match status {
        RequestStatus::Requested | RequestStatus::Satisfied(_) | RequestStatus::Dismissed => {
            ExportKind::MissingPage
        }
        RequestStatus::RefreshRequested(_)
        | RequestStatus::UnresolvedTarget {
            newer_than: Some(_),
            ..
        } => ExportKind::NewerRevision,
        RequestStatus::UnresolvedTarget {
            newer_than: None, ..
        } => ExportKind::RedirectDestination,
    }
}

/// What the database says about one outstanding request.
#[derive(Debug, PartialEq, Eq)]
enum Observation {
    /// A page was found. `page` is the title the page has, which the queue
    /// compares with the title the request is waiting for before it looks at
    /// the revision.
    Imported {
        page: RequestTitle,
        revision: NonZeroU64,
    },
    /// The title is a redirect whose destination is not imported.
    MissingTarget(RequestTitle),
    /// Nothing usable: not imported, a loop, too long a chain, ambiguous, or a
    /// title that is not a valid request title.
    Nothing,
}

/// Looks at the page a request is waiting for.
///
/// A request that carries a baseline (a refresh) waits for one particular
/// page, so that page is read by its own title: the alias may since have moved
/// to another page, and that page's revision says nothing about the one that
/// was asked for. A request without a baseline only needs its title to lead to
/// an imported page, so it is followed through redirects.
fn observe_request(
    corpus: &Store,
    source: &SourceId,
    title: &RequestTitle,
    status: &RequestStatus,
) -> Result<Observation, StoreError> {
    // An imported page at the end of the title's redirects meets a request
    // with no baseline, whichever page that is; `meets` is the title the
    // request is waiting for.
    let followed = |meets: &RequestTitle| {
        Ok(observe_resolution(
            &corpus.resolve(source, title.as_str())?,
            meets,
        ))
    };
    match status {
        RequestStatus::Requested => followed(title),
        RequestStatus::RefreshRequested(_) => {
            Ok(own_page(corpus, source, title)?.unwrap_or(Observation::Nothing))
        }
        // A refresh waits for one page's own newer revision, whatever the alias
        // does meanwhile.
        RequestStatus::UnresolvedTarget {
            target,
            newer_than: Some(_),
        } => Ok(own_page(corpus, source, target)?.unwrap_or(Observation::Nothing)),
        // An ordinary request waits for its title to be usable. The destination
        // it recorded may itself be a redirect by now, so the whole chain is
        // read again: it reaches content, or names the next missing page.
        RequestStatus::UnresolvedTarget {
            target,
            newer_than: None,
        } => followed(target),
        RequestStatus::Satisfied(_) | RequestStatus::Dismissed => Ok(Observation::Nothing),
    }
}

/// The page stored under exactly this title, without following redirects.
fn own_page(
    corpus: &Store,
    source: &SourceId,
    title: &RequestTitle,
) -> Result<Option<Observation>, StoreError> {
    let TitleMatch::Unique(page) = corpus.page_by_title(source, title.as_str())? else {
        return Ok(None);
    };
    Ok(RequestTitle::parse(page.title.as_str())
        .ok()
        .map(|found| Observation::Imported {
            page: found,
            revision: page.revision.as_non_zero(),
        }))
}

/// What a title's redirect chain shows. A page found at its end meets the
/// request, so it is reported under the title `meets` that the request waits for.
fn observe_resolution(resolution: &Resolution, meets: &RequestTitle) -> Observation {
    match resolution {
        Resolution::Found { page, .. } => Observation::Imported {
            page: meets.clone(),
            revision: page.revision.as_non_zero(),
        },
        Resolution::MissingTarget { target, .. } => {
            // A redirect may name a section of the destination; the page is
            // what has to be exported.
            let page = target.as_str().split('#').next().unwrap_or_default();
            RequestTitle::parse(page).map_or(Observation::Nothing, Observation::MissingTarget)
        }
        Resolution::Absent
        | Resolution::Loop { .. }
        | Resolution::TooManyRedirects { .. }
        | Resolution::Ambiguous { .. } => Observation::Nothing,
    }
}

struct Reconciled {
    satisfied: Vec<RequestTitle>,
    awaiting_target: Vec<(RequestTitle, RequestTitle)>,
    still_to_export: usize,
}

/// Applies observations to the queue as it is now. A request that is no longer
/// outstanding, or a title the queue lost track of, is skipped.
fn apply(queue: &mut RequestQueue, observations: Vec<(RequestTitle, Observation)>) -> Reconciled {
    let mut satisfied = Vec::new();
    let mut awaiting_target = Vec::new();
    for (title, observation) in observations {
        if queue
            .get(&title)
            .and_then(|request| exported_title(&title, request.status()))
            .is_none()
        {
            continue;
        }
        match observation {
            Observation::Imported { page, revision } => {
                if queue.record_import(&title, &page, revision) == Ok(true) {
                    satisfied.push(title);
                }
            }
            Observation::MissingTarget(target) => {
                if queue.mark_unresolved(&title, target.clone()).is_ok() {
                    awaiting_target.push((title, target));
                }
            }
            Observation::Nothing => {}
        }
    }
    Reconciled {
        satisfied,
        awaiting_target,
        still_to_export: export_entries(queue).len(),
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::fs;

    use tempfile::TempDir;

    use super::*;
    use crate::wiki::commands::{ImportRequest, import};

    const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";

    /// One synthetic page: id, title, revision and redirect target.
    struct Page(u64, &'static str, u64, Option<&'static str>);

    fn export_xml(pages: &[Page]) -> String {
        let mut body = String::new();
        for Page(id, title, revision, redirect) in pages {
            let redirect = redirect.map_or_else(String::new, |target| {
                format!("<redirect title=\"{target}\" />")
            });
            let _ = write!(
                body,
                "<page><title>{title}</title><ns>0</ns><id>{id}</id>{redirect}<revision>\
                 <id>{revision}</id><timestamp>2026-03-04T05:06:07Z</timestamp>\
                 <model>wikitext</model><format>text/x-wiki</format>\
                 <text bytes=\"5\" xml:space=\"preserve\">Words</text></revision></page>"
            );
        }
        format!(
            "<mediawiki xmlns=\"{NAMESPACE}\" version=\"0.11\" xml:lang=\"en\">\
             <siteinfo><sitename>Example Wiki</sitename><dbname>db</dbname>\
             <base>https://wiki.example/w/Main_Page</base><generator>MediaWiki 1.45.3</generator>\
             <case>first-letter</case><namespaces><namespace key=\"0\" case=\"first-letter\" />\
             </namespaces></siteinfo>{body}</mediawiki>"
        )
    }

    struct Workspace {
        directory: TempDir,
    }

    impl Workspace {
        /// A workspace whose database already holds `pages`.
        fn with_pages(pages: &[Page]) -> Self {
            let workspace = Self {
                directory: TempDir::new().unwrap(),
            };
            workspace.import(pages);
            workspace
        }

        fn import(&self, pages: &[Page]) {
            let export = self.directory.path().join("export.xml");
            fs::write(&export, export_xml(pages)).unwrap();
            import(&ImportRequest {
                export,
                database: self.database(),
            })
            .unwrap();
        }

        fn database(&self) -> PathBuf {
            self.directory.path().join("wiki.sqlite")
        }

        fn queue_path(&self) -> PathBuf {
            self.directory.path().join("queue.sqlite")
        }

        fn target(&self) -> QueueTarget {
            QueueTarget {
                queue: self.queue_path(),
                corpus: Corpus {
                    database: self.database(),
                    site: None,
                },
            }
        }

        fn read(&self) -> ReadRequest {
            ReadRequest {
                target: self.target(),
            }
        }

        fn add(
            &self,
            titles: &[&str],
            reason: &str,
            priority: Option<u8>,
        ) -> Result<QueueChange, QueueCommandError> {
            add(&AddRequest {
                target: self.target(),
                titles: titles.iter().map(|title| (*title).to_owned()).collect(),
                motive: Motive {
                    reason: reason.to_owned(),
                    priority,
                },
            })
        }

        fn dismiss(&self, titles: &[&str]) -> Result<QueueChange, QueueCommandError> {
            dismiss(&DismissRequest {
                target: self.target(),
                titles: titles.iter().map(|title| (*title).to_owned()).collect(),
            })
        }

        fn refresh(&self, title: &str) -> Result<QueueChange, QueueCommandError> {
            refresh(&RefreshRequest {
                target: self.target(),
                title: title.to_owned(),
                motive: Motive {
                    reason: "newer please".to_owned(),
                    priority: None,
                },
            })
        }

        fn to_export(&self) -> Vec<String> {
            export_titles(&self.read())
                .unwrap()
                .titles()
                .map(|title| title.as_str().to_owned())
                .collect()
        }

        fn listed(&self, include_closed: bool) -> Vec<(String, u8, String)> {
            list(&self.read(), include_closed)
                .unwrap()
                .entries
                .iter()
                .map(|entry| {
                    (
                        entry.title.as_str().to_owned(),
                        entry.priority,
                        status_word(&entry.status),
                    )
                })
                .collect()
        }
    }

    fn status_word(status: &RequestStatus) -> String {
        match status {
            RequestStatus::Requested => "requested".to_owned(),
            RequestStatus::Satisfied(revision) => format!("satisfied {revision}"),
            RequestStatus::Dismissed => "dismissed".to_owned(),
            RequestStatus::RefreshRequested(revision) => format!("refresh {revision}"),
            RequestStatus::UnresolvedTarget { target, .. } => {
                format!("unresolved {}", target.as_str())
            }
        }
    }

    fn base() -> Workspace {
        Workspace::with_pages(&[Page(1, "Axe", 10, None)])
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn titles_are_normalised_deduplicated_and_merged_into_one_request() {
        let workspace = base();
        let change = workspace
            .add(
                &["fairy_rings", "Fairy rings", "bank"],
                "fast travel",
                Some(3),
            )
            .unwrap();
        assert_eq!(change.titles.len(), 2);
        workspace
            .add(&["Fairy  rings"], "quest route", Some(1))
            .unwrap();

        assert_eq!(
            workspace.listed(false),
            [
                ("Bank".to_owned(), 3, "requested".to_owned()),
                ("Fairy rings".to_owned(), 3, "requested".to_owned()),
            ]
        );
        let listing = list(&workspace.read(), false).unwrap();
        let fairy = listing
            .entries
            .iter()
            .find(|entry| entry.title.as_str() == "Fairy rings")
            .unwrap();
        assert_eq!(fairy.priority, 3, "the highest priority is kept");
        assert_eq!(fairy.reasons, ["fast travel", "quest route"]);
    }

    #[test]
    fn a_bad_title_or_reason_stores_nothing() {
        let workspace = base();
        workspace.add(&["Bank"], "first", None).unwrap();

        let bad_title = workspace.add(&["Mace", "../secret"], "reason", None);
        assert!(matches!(bad_title, Err(QueueCommandError::Rejected(_))));
        let bad_reason = workspace.add(&["Mace"], "two\nlines", None);
        assert!(matches!(
            bad_reason,
            Err(QueueCommandError::Store(RequestStoreError::Queue(_)))
        ));
        let none = workspace.add(&[], "reason", None);
        assert!(matches!(none, Err(QueueCommandError::NoTitles)));

        assert_eq!(workspace.to_export(), ["Bank"]);
    }

    #[test]
    fn export_titles_are_paste_ready_urgent_first_and_deduplicated() {
        let workspace = Workspace::with_pages(&[
            Page(1, "Axe", 10, None),
            Page(2, "Hatchet", 20, Some("Hand axe")),
            Page(3, "Pickaxe", 30, Some("Hand axe")),
        ]);
        workspace
            .add(
                &["Zanaris", "Bank", "Hatchet", "Pickaxe", "Axe"],
                "needed",
                None,
            )
            .unwrap();
        workspace.add(&["Zanaris"], "urgent", Some(9)).unwrap();
        workspace.add(&["Hatchet"], "also", Some(4)).unwrap();
        workspace.dismiss(&["Axe"]).unwrap();
        assert_eq!(
            workspace.to_export(),
            ["Zanaris", "Hatchet", "Bank", "Pickaxe"]
        );

        let report = reconcile(&workspace.read()).unwrap();
        assert_eq!(report.awaiting_target.len(), 2);
        // Both redirects now ask for one destination, which appears once,
        // with the higher of their priorities.
        assert_eq!(workspace.to_export(), ["Zanaris", "Hand axe", "Bank"]);
    }

    #[test]
    fn export_entries_say_why_each_page_is_wanted_and_for_whom() {
        let workspace = Workspace::with_pages(&[
            Page(1, "Axe", 10, None),
            Page(2, "Hatchet", 20, Some("Hand axe")),
            Page(3, "Pickaxe", 30, Some("Hand axe")),
        ]);
        workspace.add(&["Bank"], "fast travel", Some(2)).unwrap();
        workspace.add(&["Hatchet"], "tool", None).unwrap();
        workspace.add(&["Pickaxe"], "mining", None).unwrap();
        reconcile(&workspace.read()).unwrap();
        workspace.refresh("Axe").unwrap();

        let export = export_titles(&workspace.read()).unwrap();
        let shown: Vec<_> = export
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.title.as_str(),
                    entry.priority,
                    entry.kind,
                    entry
                        .requested_as
                        .iter()
                        .map(RequestTitle::as_str)
                        .collect::<Vec<_>>(),
                    entry.reasons.clone(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "Bank",
                    2,
                    ExportKind::MissingPage,
                    vec![],
                    vec!["fast travel".to_owned()]
                ),
                (
                    "Axe",
                    0,
                    ExportKind::NewerRevision,
                    vec![],
                    vec!["newer please".to_owned()]
                ),
                (
                    "Hand axe",
                    0,
                    ExportKind::RedirectDestination,
                    vec!["Hatchet", "Pickaxe"],
                    vec!["mining".to_owned(), "tool".to_owned()]
                ),
            ]
        );
        assert_eq!(export.requests_on_file, 4);
    }

    #[test]
    fn reconcile_satisfies_a_request_once_the_page_is_imported() {
        let workspace = base();
        workspace.add(&["Mace", "Axe"], "weapons", None).unwrap();

        let first = reconcile(&workspace.read()).unwrap();
        assert_eq!(
            first
                .satisfied
                .iter()
                .map(RequestTitle::as_str)
                .collect::<Vec<_>>(),
            ["Axe"]
        );
        assert_eq!(first.still_to_export, 1);

        workspace.import(&[Page(5, "Mace", 50, None)]);
        let second = reconcile(&workspace.read()).unwrap();
        assert_eq!(second.satisfied.len(), 1);
        assert_eq!(second.still_to_export, 0);
        assert_eq!(
            workspace.listed(true),
            [
                ("Axe".to_owned(), 0, "satisfied 10".to_owned()),
                ("Mace".to_owned(), 0, "satisfied 50".to_owned()),
            ]
        );
        assert_eq!(workspace.to_export(), Vec::<String>::new());

        let again = reconcile(&workspace.read()).unwrap();
        assert!(again.satisfied.is_empty() && again.awaiting_target.is_empty());
    }

    #[test]
    fn a_redirect_to_a_missing_page_is_followed_to_its_destination() {
        let workspace = Workspace::with_pages(&[Page(2, "Hatchet", 20, Some("Hand axe#Uses"))]);
        workspace.add(&["Hatchet"], "tool", None).unwrap();

        let report = reconcile(&workspace.read()).unwrap();
        assert_eq!(
            report
                .awaiting_target
                .iter()
                .map(|(title, target)| (title.as_str(), target.as_str()))
                .collect::<Vec<_>>(),
            [("Hatchet", "Hand axe")]
        );
        assert_eq!(report.still_to_export, 1);
        assert_eq!(workspace.to_export(), ["Hand axe"]);
        assert_eq!(
            workspace.listed(false),
            [("Hatchet".to_owned(), 0, "unresolved Hand axe".to_owned())]
        );

        workspace.import(&[Page(3, "Hand axe", 30, None)]);
        let done = reconcile(&workspace.read()).unwrap();
        assert_eq!(done.satisfied.len(), 1);
        assert_eq!(workspace.to_export(), Vec::<String>::new());
    }

    #[test]
    fn a_redirect_that_leads_to_itself_or_loops_changes_nothing() {
        let workspace = Workspace::with_pages(&[
            Page(1, "Loop one", 10, Some("Loop two")),
            Page(2, "Loop two", 20, Some("Loop one")),
            Page(3, "Self", 30, Some("Self")),
        ]);
        workspace
            .add(&["Loop one", "Self"], "cycles", None)
            .unwrap();

        let report = reconcile(&workspace.read()).unwrap();
        assert!(report.satisfied.is_empty() && report.awaiting_target.is_empty());
        assert_eq!(report.still_to_export, 2);
        assert_eq!(
            workspace.listed(false),
            [
                ("Loop one".to_owned(), 0, "requested".to_owned()),
                ("Self".to_owned(), 0, "requested".to_owned()),
            ]
        );
    }

    #[test]
    fn a_refresh_is_satisfied_only_by_a_strictly_newer_revision() {
        let workspace = base();
        workspace.add(&["Axe"], "stale", None).unwrap();
        reconcile(&workspace.read()).unwrap();

        workspace.refresh("axe").unwrap();
        assert_eq!(workspace.to_export(), ["Axe"]);
        let same = reconcile(&workspace.read()).unwrap();
        assert!(
            same.satisfied.is_empty(),
            "revision 10 is not newer than 10"
        );
        assert_eq!(workspace.listed(false)[0].2, "refresh 10");

        workspace.import(&[Page(1, "Axe", 11, None)]);
        let newer = reconcile(&workspace.read()).unwrap();
        assert_eq!(newer.satisfied.len(), 1);
        assert_eq!(workspace.listed(true)[0].2, "satisfied 11");
    }

    #[test]
    fn a_refresh_through_a_redirect_measures_the_destination() {
        let workspace = Workspace::with_pages(&[
            Page(1, "Axe", 10, None),
            Page(2, "Hatchet", 20, Some("Axe")),
        ]);
        workspace.add(&["Hatchet"], "tool", None).unwrap();
        reconcile(&workspace.read()).unwrap();
        workspace.refresh("Hatchet").unwrap();
        assert_eq!(
            workspace.to_export(),
            ["Axe"],
            "a refresh of an alias exports the page it leads to"
        );
        assert_eq!(
            workspace.listed(false),
            [("Hatchet".to_owned(), 0, "unresolved Axe".to_owned())]
        );

        // The redirect page itself is newer, but the destination is what counts.
        workspace.import(&[Page(2, "Hatchet", 99, Some("Axe"))]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied, []);
        workspace.import(&[Page(1, "Axe", 12, None)]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied.len(), 1);
    }

    #[test]
    fn a_first_request_refreshing_an_alias_asks_for_the_destination() {
        let workspace = Workspace::with_pages(&[
            Page(1, "Target", 10, None),
            Page(2, "Alias", 20, Some("Target")),
        ]);
        workspace.refresh("alias").unwrap();
        assert_eq!(workspace.to_export(), ["Target"]);

        // Importing the alias alone does not help; a newer target does.
        workspace.import(&[Page(2, "Alias", 21, Some("Target"))]);
        let alias_only = reconcile(&workspace.read()).unwrap();
        assert_eq!(alias_only.satisfied, []);
        assert_eq!(alias_only.still_to_export, 1);
        assert_eq!(workspace.to_export(), ["Target"]);

        workspace.import(&[Page(1, "Target", 10, None)]);
        assert_eq!(
            reconcile(&workspace.read()).unwrap().satisfied,
            [],
            "same revision"
        );
        workspace.import(&[Page(1, "Target", 11, None)]);
        let done = reconcile(&workspace.read()).unwrap();
        assert_eq!(done.satisfied.len(), 1);
        assert_eq!(workspace.to_export(), Vec::<String>::new());
        assert_eq!(
            workspace.listed(true),
            [("Alias".to_owned(), 0, "satisfied 11".to_owned())]
        );
    }

    #[test]
    fn an_alias_that_moves_does_not_satisfy_a_refresh_of_its_old_destination() {
        let workspace =
            Workspace::with_pages(&[Page(1, "A", 10, None), Page(2, "Alias", 20, Some("A"))]);
        workspace.refresh("Alias").unwrap();

        workspace.import(&[Page(2, "Alias", 21, Some("B")), Page(3, "B", 500, None)]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied, []);
        assert_eq!(workspace.to_export(), ["A"]);
        assert_eq!(
            workspace.listed(false),
            [("Alias".to_owned(), 0, "unresolved A".to_owned())]
        );

        workspace.import(&[Page(1, "A", 11, None)]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied.len(), 1);
        assert_eq!(workspace.to_export(), Vec::<String>::new());
    }

    #[test]
    fn a_refreshed_page_that_becomes_a_redirect_is_measured_by_its_own_revision() {
        let workspace = Workspace::with_pages(&[Page(1, "Axe", 10, None)]);
        workspace.refresh("Axe").unwrap();

        // Axe now redirects to a page with a far higher revision.
        workspace.import(&[Page(2, "Pickaxe", 900, None)]);
        workspace.import(&[Page(1, "Axe", 10, Some("Pickaxe"))]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied, []);
        assert_eq!(workspace.to_export(), ["Axe"]);

        workspace.import(&[Page(1, "Axe", 11, Some("Pickaxe"))]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied.len(), 1);
    }

    #[test]
    fn an_alias_waiting_for_a_missing_destination_is_met_if_it_moves_to_an_imported_page() {
        let workspace = Workspace::with_pages(&[Page(2, "Alias", 20, Some("A"))]);
        workspace.add(&["Alias"], "tool", None).unwrap();
        reconcile(&workspace.read()).unwrap();
        assert_eq!(workspace.to_export(), ["A"]);

        workspace.import(&[Page(2, "Alias", 21, Some("B")), Page(3, "B", 5, None)]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied.len(), 1);
        assert_eq!(workspace.to_export(), Vec::<String>::new());
    }

    #[test]
    fn an_ordinary_request_follows_a_destination_that_turns_out_to_be_a_redirect() {
        let workspace = Workspace::with_pages(&[Page(2, "Alias", 20, Some("A"))]);
        workspace.add(&["Alias"], "needed", None).unwrap();
        reconcile(&workspace.read()).unwrap();
        assert_eq!(workspace.to_export(), ["A"]);

        workspace.import(&[Page(1, "A", 30, Some("B"))]);
        let moved = reconcile(&workspace.read()).unwrap();
        assert_eq!(moved.satisfied, []);
        assert_eq!(workspace.to_export(), ["B"]);

        workspace.import(&[Page(3, "B", 40, None)]);
        assert_eq!(reconcile(&workspace.read()).unwrap().satisfied.len(), 1);
        assert_eq!(workspace.to_export(), Vec::<String>::new());
        assert_eq!(
            workspace.listed(true),
            [("Alias".to_owned(), 0, "satisfied 40".to_owned())]
        );
    }

    #[test]
    fn a_refresh_needs_an_imported_page_and_may_create_the_queue() {
        let workspace = base();
        workspace.add(&["Bank"], "bank", None).unwrap();
        assert!(matches!(
            workspace.refresh("Bank"),
            Err(QueueCommandError::NothingToRefresh)
        ));

        let fresh = base();
        assert!(matches!(
            fresh.refresh("Mace"),
            Err(QueueCommandError::NothingToRefresh)
        ));
        assert!(
            !fresh.queue_path().exists(),
            "a refused refresh creates nothing"
        );
        fresh.refresh("Axe").unwrap();
        assert_eq!(
            fresh.to_export(),
            ["Axe"],
            "the first request may be a refresh"
        );
    }

    #[test]
    fn dismissal_is_all_or_nothing_and_add_reopens_it() {
        let workspace = base();
        workspace.add(&["Bank", "Mace"], "wanted", None).unwrap();

        let unknown = workspace.dismiss(&["Bank", "Never requested"]);
        assert!(matches!(
            unknown,
            Err(QueueCommandError::Store(RequestStoreError::Queue(
                QueueError::UnknownRequest
            )))
        ));
        assert_eq!(workspace.to_export(), ["Bank", "Mace"]);

        workspace.dismiss(&["bank"]).unwrap();
        assert_eq!(workspace.to_export(), ["Mace"]);
        assert_eq!(
            workspace.listed(true),
            [
                ("Mace".to_owned(), 0, "requested".to_owned()),
                ("Bank".to_owned(), 0, "dismissed".to_owned()),
            ]
        );
        workspace.add(&["Bank"], "again", None).unwrap();
        assert_eq!(workspace.to_export(), ["Bank", "Mace"]);
    }

    #[test]
    fn the_queue_persists_between_runs_and_belongs_to_its_source() {
        let workspace = base();
        workspace.add(&["Bank"], "wanted", Some(2)).unwrap();
        // Each call opens the file afresh, so this is what a later run sees.
        assert_eq!(workspace.to_export(), ["Bank"]);

        let other = Workspace::with_pages(&[Page(1, "Axe", 10, None)]);
        let mut elsewhere = other.target();
        elsewhere.queue = workspace.queue_path();
        let listing = list(&ReadRequest { target: elsewhere }, false).unwrap();
        assert_eq!(
            listing.entries.len(),
            1,
            "the same site identity shares the queue"
        );
    }

    #[test]
    fn reading_never_creates_the_queue_file_or_changes_the_database() {
        let workspace = base();
        let before = fs::read(workspace.database()).unwrap();

        for result in [
            list(&workspace.read(), true).map(|_| ()),
            export_titles(&workspace.read()).map(|_| ()),
            reconcile(&workspace.read()).map(|_| ()),
            workspace.dismiss(&["Axe"]).map(|_| ()),
        ] {
            assert!(matches!(result, Err(QueueCommandError::QueueMissing)));
        }
        assert!(!workspace.queue_path().exists());

        workspace.add(&["Bank"], "wanted", None).unwrap();
        reconcile(&workspace.read()).unwrap();
        list(&workspace.read(), true).unwrap();
        assert_eq!(fs::read(workspace.database()).unwrap(), before);
    }

    #[test]
    fn a_missing_database_is_reported_before_the_queue_is_created() {
        let directory = TempDir::new().unwrap();
        let target = QueueTarget {
            queue: directory.path().join("queue.sqlite"),
            corpus: Corpus {
                database: directory.path().join("absent.sqlite"),
                site: None,
            },
        };
        let result = add(&AddRequest {
            target,
            titles: strings(&["Bank"]),
            motive: Motive {
                reason: "wanted".to_owned(),
                priority: None,
            },
        });
        assert!(matches!(
            result,
            Err(QueueCommandError::Corpus(CommandError::DatabaseMissing))
        ));
        assert!(!directory.path().join("queue.sqlite").exists());
    }

    #[test]
    fn errors_never_quote_the_title_or_reason() {
        let workspace = base();
        let error = workspace
            .add(&["Secret[title]"], "private reason", None)
            .unwrap_err();
        let shown = error.to_string();
        assert!(
            !shown.contains("Secret") && !shown.contains("private"),
            "{shown}"
        );
    }
}
