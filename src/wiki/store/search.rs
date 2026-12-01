//! Bounded keyword search over the stored chunks.
//!
//! Search runs on a full-text index of each chunk's page title, section path
//! and **wikitext** (not rendered text), so template and parameter names in
//! the markup are searchable too; [`ChunkKind`](crate::wiki::ChunkKind) on a
//! hit says when a chunk is mostly unexpanded templates. Results come from the
//! requested source only and are never mixed with another's.
//!
//! The user's words are never passed to the index as query syntax: each one
//! becomes a quoted term, so operators, column filters and prefix marks in the
//! input are searched for as words, and all terms must match (in any order).
//! Order is by the index's `bm25` relevance with equal column weights, then by
//! page id, section index and chunk index, so the same database and query
//! always give the same list. The equal weights are a starting point to be
//! tuned against the evaluation dataset, not a measured choice.
//!
//! **Ranking scope.** The `source` argument filters which hits are returned,
//! but the index is shared by every source in the database, so its `bm25`
//! statistics (term rarity and average length) are corpus-wide. Importing
//! another source can change the relative order of hits in this one. To compare
//! rankings, as the evaluation runner does, use a database that holds only the
//! source under test, and keep it fixed between runs.

use std::collections::HashMap;

use rusqlite::params;
use thiserror::Error;

use super::{
    ChunkColumns, Operation, PageId, PageTitle, RevisionId, RevisionTimestamp, SourceId, Store,
    StoreError, StoredChunk, find_source, stored_chunk, stored_page_id, stored_revision_id,
    stored_revision_time, stored_title,
};

/// The longest query text accepted, in bytes.
pub const MAX_QUERY_BYTES: usize = 512;
/// The most words one query may have.
pub const MAX_QUERY_TERMS: usize = 16;
/// The most hits one search may ask for.
pub const MAX_RESULTS: usize = 50;
/// The most content words a broadened search matches.
pub const MAX_BROADENED_TERMS: usize = 8;
/// The most hits a broadened search returns, whatever the query's limit.
///
/// Five, not ten, because on the real-corpus trial `q027` ("what happens to my
/// character when I die on a hardcore world") had both of its judged sections
/// (`Hardcore Worlds > Death > Reset` and `Death > Transfer`) at ranks 4 and 5,
/// and cap 3 lost them. A measured choice on 18 exploratory queries, not a
/// tuned optimum.
pub const MAX_BROADENED_HITS: usize = 5;
/// The most ranked chunks a broadened search examines before it keeps one per
/// section and applies [`MAX_BROADENED_HITS`].
///
/// A section with many matching chunks can fill the head of the ranking, so
/// the cap alone would be spent on one section. Fifty is the most any single
/// search may return.
pub const MAX_BROADENED_CANDIDATES: usize = MAX_RESULTS;

/// Function and question words that carry no topic. A broadened search drops
/// them so a match on "the" or "how" cannot stand in for the topic.
const STOPWORDS: [&str; 53] = [
    "a", "an", "the", "of", "to", "in", "on", "at", "for", "and", "or", "but", "is", "are", "was",
    "were", "be", "do", "does", "did", "how", "what", "which", "when", "where", "why", "who",
    "can", "could", "should", "would", "will", "i", "my", "me", "we", "you", "your", "it", "its",
    "that", "this", "with", "by", "from", "as", "if", "so", "than", "then", "about", "each",
    "into",
];

/// How a search matched its hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matching {
    /// Every word of the query matched.
    AllWords,
    /// Strict matching found nothing, so the hits match any of the query's
    /// content words.
    AnyContentWord,
}

/// Why a search was refused before it ran. Never carries the query text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InvalidSearch {
    /// The query has no words.
    #[error("the search query has no words")]
    Empty,
    /// The query is longer than [`MAX_QUERY_BYTES`].
    #[error("the search query is longer than {MAX_QUERY_BYTES} bytes")]
    TooLong,
    /// The query has more than [`MAX_QUERY_TERMS`] words.
    #[error("the search query has more than {MAX_QUERY_TERMS} words")]
    TooManyTerms,
    /// A limit of zero asks for nothing.
    #[error("the result limit is zero")]
    ZeroLimit,
    /// The limit is above [`MAX_RESULTS`].
    #[error("the result limit is above {MAX_RESULTS}")]
    LimitTooLarge,
}

/// A validated keyword search: its words and how many hits to return.
#[derive(Clone, PartialEq, Eq)]
pub struct SearchQuery {
    /// The words, each quoted, ready to hand to the index.
    expression: String,
    /// Any-word expression over the content words, when it would differ from
    /// `expression`.
    broadened: Option<String>,
    limit: usize,
}

impl std::fmt::Debug for SearchQuery {
    /// Shows the limit only: the words are user input.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SearchQuery")
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

impl SearchQuery {
    /// Builds a search for the words of `text`, returning at most `limit`
    /// hits. Whitespace and control characters separate words.
    ///
    /// # Errors
    ///
    /// See [`InvalidSearch`].
    pub fn new(text: &str, limit: usize) -> Result<Self, InvalidSearch> {
        if limit == 0 {
            return Err(InvalidSearch::ZeroLimit);
        }
        if limit > MAX_RESULTS {
            return Err(InvalidSearch::LimitTooLarge);
        }
        if text.len() > MAX_QUERY_BYTES {
            return Err(InvalidSearch::TooLong);
        }
        let words: Vec<&str> = text
            .split(|character: char| character.is_whitespace() || character.is_control())
            .filter(|word| !word.is_empty())
            .collect();
        match words.len() {
            0 => Err(InvalidSearch::Empty),
            count if count > MAX_QUERY_TERMS => Err(InvalidSearch::TooManyTerms),
            _ => Ok(Self {
                expression: words
                    .iter()
                    .map(|word| quoted(word))
                    .collect::<Vec<_>>()
                    .join(" "),
                broadened: broadened_expression(&words),
                limit,
            }),
        }
    }

    /// The most hits this search returns.
    #[must_use]
    pub const fn limit(&self) -> usize {
        self.limit
    }
}

/// An any-word expression over the distinct content words of `words`, at most
/// [`MAX_BROADENED_TERMS`] of them in query order. `None` when it would match
/// exactly what the strict expression matches (one word, nothing dropped) or
/// when every word is a stopword.
fn broadened_expression(words: &[&str]) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut terms: Vec<String> = Vec::new();
    for word in words {
        let folded = word.to_lowercase();
        let bare = folded.trim_matches(|c: char| !c.is_alphanumeric());
        if bare.is_empty() || STOPWORDS.contains(&bare) || seen.contains(&folded) {
            continue;
        }
        if terms.len() == MAX_BROADENED_TERMS {
            break;
        }
        terms.push(quoted(word));
        seen.push(folded);
    }
    if terms.is_empty() || (terms.len() == 1 && words.len() == 1) {
        return None;
    }
    Some(terms.join(" OR "))
}

/// Keeps the first, so highest-ranked, hit of each section, in rank order. A
/// section is a page and a full section path, told apart from another section
/// with the same path by its occurrence. Each kept hit counts the later hits it
/// replaced.
fn best_chunk_per_section(hits: Vec<SearchHit>) -> Vec<SearchHit> {
    let mut position: HashMap<(PageId, Vec<String>, u32), usize> = HashMap::new();
    let mut kept: Vec<SearchHit> = Vec::new();
    for hit in hits {
        let section = (
            hit.page,
            hit.chunk.section_path.clone(),
            hit.chunk.section_occurrence,
        );
        if let Some(&index) = position.get(&section) {
            kept[index].additional_matching_chunks_seen += 1;
        } else {
            position.insert(section, kept.len());
            kept.push(hit);
        }
    }
    kept
}

/// A word as a literal phrase: wrapped in quotes, with quotes inside doubled.
fn quoted(word: &str) -> String {
    format!("\"{}\"", word.replace('"', "\"\""))
}

/// One matching chunk with what a citation needs.
pub struct SearchHit {
    /// The page the chunk belongs to.
    pub page: PageId,
    /// The page's title.
    pub title: PageTitle,
    /// The revision the chunk was cut from.
    pub revision: RevisionId,
    /// When that revision was saved.
    pub timestamp: RevisionTimestamp,
    /// The chunk, with its section, source range and losses.
    pub chunk: StoredChunk,
    /// Further matching chunks of this hit's section that a diversified
    /// search examined and left out, within its candidate window. Zero for a
    /// strict search, which returns every matching chunk it ranks. The count
    /// covers only the examined candidates, so it can understate the section's
    /// matches.
    pub additional_matching_chunks_seen: usize,
}

impl std::fmt::Debug for SearchHit {
    /// Shows identifiers only: title and text are export content.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SearchHit")
            .field("page", &self.page)
            .field("revision", &self.revision)
            .field("chunk", &self.chunk)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// The best chunk matches in `source` for `query`, best first, at most
    /// the query's limit. An unknown source has no matches.
    ///
    /// # Errors
    ///
    /// Fails on a database error or if a stored value is invalid. A query with
    /// no matches is an empty list, not an error.
    pub fn search(
        &self,
        source: &SourceId,
        query: &SearchQuery,
    ) -> Result<Vec<SearchHit>, StoreError> {
        self.search_expression(source, &query.expression, query.limit)
    }

    /// Like [`Store::search`], but when strict matching finds nothing and the
    /// query has content words, retries once matching any of them (at most
    /// [`MAX_BROADENED_TERMS`], stopwords dropped), ordered by the same `bm25`
    /// rank.
    ///
    /// The retry examines the best [`MAX_BROADENED_CANDIDATES`] chunks, keeps
    /// only the highest-ranked chunk of each section (a page and its full
    /// section path, and which of several sections with that path it is), and
    /// then returns at most [`MAX_BROADENED_HITS`] of those. Each hit reports in
    /// [`SearchHit::additional_matching_chunks_seen`] how many more chunks of
    /// its section it replaced.
    /// Diversifying before the cap stops one long section from taking every
    /// place; the cost is that a lower-ranked chunk of a kept section, which may
    /// be the one holding the answer, is not returned.
    ///
    /// A strict match is returned unchanged, so a query that already had hits
    /// keeps its results and order.
    ///
    /// # Errors
    ///
    /// As for [`Store::search`].
    pub fn search_broadening(
        &self,
        source: &SourceId,
        query: &SearchQuery,
    ) -> Result<(Vec<SearchHit>, Matching), StoreError> {
        let strict = self.search_expression(source, &query.expression, query.limit)?;
        if !strict.is_empty() {
            return Ok((strict, Matching::AllWords));
        }
        match &query.broadened {
            Some(expression) => {
                let candidates =
                    self.search_expression(source, expression, MAX_BROADENED_CANDIDATES)?;
                let mut hits = best_chunk_per_section(candidates);
                hits.truncate(query.limit.min(MAX_BROADENED_HITS));
                Ok((hits, Matching::AnyContentWord))
            }
            None => Ok((strict, Matching::AllWords)),
        }
    }

    fn search_expression(
        &self,
        source: &SourceId,
        expression: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, StoreError> {
        let Some(source_key) = find_source(&self.connection, source)? else {
            return Ok(Vec::new());
        };
        let mut statement = self
            .connection
            .prepare(
                "SELECT chunk.page_id AS hit_page_id, page.title AS hit_title,
                        page.revision_id AS hit_revision_id,
                        page.revision_time AS hit_revision_time,
                        chunk.section_index, chunk.chunk_index, chunk.section_path,
                        chunk.section_occurrence, chunk.section_level, chunk.source_start,
                        chunk.source_end, chunk.kind, chunk.losses, chunk.templates,
                        chunk.link_targets, chunk.text
                 FROM chunk_fts
                 JOIN chunk ON chunk.id = chunk_fts.rowid
                 JOIN page ON page.source_id = chunk.source_id AND page.page_id = chunk.page_id
                 WHERE chunk_fts MATCH ?1 AND chunk.source_id = ?2
                 ORDER BY chunk_fts.rank, chunk.page_id, chunk.section_index, chunk.chunk_index
                 LIMIT ?3",
            )
            .map_err(StoreError::database(Operation::Read))?;
        let limit = i64::try_from(limit).map_err(|_| StoreError::IdentifierTooLarge)?;
        let rows = statement
            .query_map(params![expression, source_key, limit], |row| {
                Ok(HitColumns {
                    page_id: row.get("hit_page_id")?,
                    title: row.get("hit_title")?,
                    revision_id: row.get("hit_revision_id")?,
                    revision_time: row.get("hit_revision_time")?,
                    chunk: ChunkColumns::read(row)?,
                })
            })
            .map_err(StoreError::database(Operation::Read))?;
        rows.map(|row| hit(row.map_err(StoreError::database(Operation::Read))?))
            .collect()
    }
}

/// The columns of one search result, as stored and not yet checked.
struct HitColumns {
    page_id: i64,
    title: String,
    revision_id: i64,
    revision_time: String,
    chunk: ChunkColumns,
}

fn hit(columns: HitColumns) -> Result<SearchHit, StoreError> {
    Ok(SearchHit {
        page: stored_page_id(columns.page_id)?,
        title: stored_title(columns.title, "title")?,
        revision: stored_revision_id(columns.revision_id)?,
        timestamp: stored_revision_time(&columns.revision_time)?,
        chunk: stored_chunk(columns.chunk)?,
        additional_matching_chunks_seen: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fixture, import, page, page_id};
    use super::*;
    use crate::wiki::ImportedPage;

    fn query(text: &str) -> SearchQuery {
        SearchQuery::new(text, 10).unwrap()
    }

    fn titled(id: u64, title: &str, text: &str) -> ImportedPage {
        let mut result = page(id, id * 10, text);
        result.title = PageTitle::new(title.to_owned()).unwrap();
        result
    }

    fn store_with(fixture: &Fixture, pages: &[ImportedPage]) -> Store {
        let mut store = fixture.open();
        import(&mut store, &fixture.source, pages);
        store
    }

    fn found_pages(store: &Store, fixture: &Fixture, text: &str) -> Vec<u64> {
        store
            .search(&fixture.source, &query(text))
            .unwrap()
            .iter()
            .map(|hit| hit.page.get())
            .collect()
    }

    #[test]
    fn each_word_becomes_a_quoted_literal_term() {
        assert_eq!(
            SearchQuery::new("  dragon\taxe \n", 5).unwrap().expression,
            "\"dragon\" \"axe\""
        );
        assert_eq!(
            SearchQuery::new("say \"hi\" OR title:x*", 5)
                .unwrap()
                .expression,
            "\"say\" \"\"\"hi\"\"\" \"OR\" \"title:x*\""
        );
        assert_eq!(
            SearchQuery::new("a\u{0}b", 5).unwrap().expression,
            "\"a\" \"b\""
        );
    }

    #[test]
    fn invalid_queries_are_refused_by_kind_without_echoing_the_text() {
        assert_eq!(SearchQuery::new("", 5), Err(InvalidSearch::Empty));
        assert_eq!(SearchQuery::new(" \t\n\u{0}", 5), Err(InvalidSearch::Empty));
        assert_eq!(SearchQuery::new("a", 0), Err(InvalidSearch::ZeroLimit));
        assert_eq!(
            SearchQuery::new("a", MAX_RESULTS + 1),
            Err(InvalidSearch::LimitTooLarge)
        );
        assert_eq!(
            SearchQuery::new(&"a".repeat(MAX_QUERY_BYTES + 1), 5),
            Err(InvalidSearch::TooLong)
        );
        let many = vec!["a"; MAX_QUERY_TERMS + 1].join(" ");
        assert_eq!(SearchQuery::new(&many, 5), Err(InvalidSearch::TooManyTerms));
    }

    #[test]
    fn the_bounds_are_inclusive() {
        assert!(SearchQuery::new(&"a".repeat(MAX_QUERY_BYTES), MAX_RESULTS).is_ok());
        let exact = vec!["a"; MAX_QUERY_TERMS].join(" ");
        assert!(SearchQuery::new(&exact, 1).is_ok());
    }

    #[test]
    fn a_query_debug_shows_the_limit_but_not_the_words() {
        let shown = format!("{:?}", SearchQuery::new("secret words", 7).unwrap());
        assert!(shown.contains('7'), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn a_word_in_the_chunk_text_finds_the_chunk_with_its_citation() {
        let fixture = Fixture::new();
        let store = store_with(
            &fixture,
            &[
                titled(1, "Axe", "Chops trees fast."),
                titled(2, "Pick", "Mines rocks."),
            ],
        );
        let hits = store.search(&fixture.source, &query("trees")).unwrap();
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit.page, page_id(1));
        assert_eq!(hit.title.as_str(), "Axe");
        assert_eq!(hit.revision.get(), 10);
        assert_eq!(hit.timestamp.as_str(), "2026-01-02T03:04:05Z");
        assert_eq!(hit.chunk.text, "Chops trees fast.");
    }

    #[test]
    fn titles_and_section_headings_are_searchable() {
        let fixture = Fixture::new();
        let store = store_with(
            &fixture,
            &[
                titled(1, "Zulrah", "Serpent."),
                titled(2, "Bank", "== Placeholders ==\nSlots."),
            ],
        );
        assert_eq!(found_pages(&store, &fixture, "zulrah"), [1]);
        assert_eq!(found_pages(&store, &fixture, "placeholders"), [2]);
    }

    #[test]
    fn every_word_must_match_in_any_order_ignoring_case_and_accents() {
        let fixture = Fixture::new();
        let store = store_with(
            &fixture,
            &[
                titled(1, "A", "Crème brûlée recipe"),
                titled(2, "B", "recipe only"),
            ],
        );
        assert_eq!(found_pages(&store, &fixture, "RECIPE creme"), [1]);
        let mut both = found_pages(&store, &fixture, "recipe");
        both.sort_unstable();
        assert_eq!(both, [1, 2]);
        assert_eq!(
            found_pages(&store, &fixture, "recipe absent"),
            Vec::<u64>::new()
        );
    }

    #[test]
    fn query_syntax_is_searched_for_not_interpreted() {
        let fixture = Fixture::new();
        let store = store_with(
            &fixture,
            &[
                titled(1, "A", "axe or pick"),
                titled(2, "B", "axe"),
                titled(3, "C", "pick"),
            ],
        );
        // As syntax, `OR` would match page 2 or 3 and `NOT` would exclude.
        assert_eq!(found_pages(&store, &fixture, "axe OR pick"), [1]);
        assert_eq!(
            found_pages(&store, &fixture, "axe NOT pick"),
            Vec::<u64>::new()
        );
        // As syntax, a column filter or prefix mark would match; as words they
        // are the text "title axe" and "ax".
        assert_eq!(
            found_pages(&store, &fixture, "title:axe"),
            Vec::<u64>::new()
        );
        assert_eq!(found_pages(&store, &fixture, "ax*"), Vec::<u64>::new());
    }

    #[test]
    fn hostile_input_never_makes_the_index_fail() {
        let fixture = Fixture::new();
        let store = store_with(&fixture, &[titled(1, "A", "axe")]);
        for text in [
            "\"",
            "\"\"",
            "\"unbalanced",
            "(",
            ")",
            "NEAR(a b)",
            "-axe",
            "^axe",
            "a AND",
            "*",
            "...",
            "'; DROP TABLE chunk; --",
            "{{Template|x}}",
            "[[Link]]",
            "é",
            "\u{1F5E1}",
            "title:",
            "{title body}: axe",
            "OR",
            "NOT",
            "+",
            "a:b:c",
        ] {
            assert!(
                SearchQuery::new(text, 10)
                    .map(|search| store.search(&fixture.source, &search))
                    .is_ok_and(|result| result.is_ok()),
                "{text:?}"
            );
        }
        assert_eq!(found_pages(&store, &fixture, "axe"), [1]);
    }

    #[test]
    fn the_limit_caps_the_hits_and_the_best_ones_are_kept() {
        let fixture = Fixture::new();
        let store = store_with(
            &fixture,
            &[
                titled(1, "A", "needle"),
                titled(2, "B", "needle needle needle"),
                titled(3, "C", "needle"),
            ],
        );
        let one = store
            .search(&fixture.source, &SearchQuery::new("needle", 1).unwrap())
            .unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].page, page_id(2));
    }

    #[test]
    fn equal_matches_are_ordered_by_page_id_and_repeat_exactly() {
        let fixture = Fixture::new();
        let store = store_with(
            &fixture,
            &[
                titled(9, "A", "needle"),
                titled(2, "B", "needle"),
                titled(5, "C", "needle"),
            ],
        );
        assert_eq!(found_pages(&store, &fixture, "needle"), [2, 5, 9]);
        assert_eq!(found_pages(&store, &fixture, "needle"), [2, 5, 9]);
    }

    #[test]
    fn chunks_of_one_page_come_in_document_order_when_equally_relevant() {
        let fixture = Fixture::new();
        let text = "needle one\n\n== Second ==\nneedle two\n\n== Third ==\nneedle six";
        let store = store_with(&fixture, &[titled(1, "A", text)]);
        let order: Vec<usize> = store
            .search(&fixture.source, &query("needle"))
            .unwrap()
            .iter()
            .map(|hit| hit.chunk.section)
            .collect();
        assert_eq!(order, [0, 1, 2]);
    }

    #[test]
    fn a_replaced_revision_is_searchable_by_its_new_text_and_title_only() {
        let fixture = Fixture::new();
        let mut store = store_with(&fixture, &[titled(1, "Old name", "ancient words")]);
        let mut newer = titled(1, "New name", "fresh words");
        newer.revision = RevisionId::new(11).unwrap();
        import(&mut store, &fixture.source, &[newer]);
        assert_eq!(found_pages(&store, &fixture, "ancient"), Vec::<u64>::new());
        assert_eq!(found_pages(&store, &fixture, "old"), Vec::<u64>::new());
        assert_eq!(found_pages(&store, &fixture, "fresh"), [1]);
        assert_eq!(found_pages(&store, &fixture, "new"), [1]);
    }

    #[test]
    fn a_redirect_has_no_chunks_to_find() {
        let fixture = Fixture::new();
        let mut redirect = titled(1, "Short", "#REDIRECT [[Long]]");
        redirect.redirect_target = PageTitle::new("Long".to_owned());
        let store = store_with(&fixture, &[redirect, titled(2, "Long", "body")]);
        assert_eq!(found_pages(&store, &fixture, "short"), Vec::<u64>::new());
        assert_eq!(found_pages(&store, &fixture, "redirect"), Vec::<u64>::new());
    }

    #[test]
    fn results_stay_within_their_source() {
        let fixture = Fixture::new();
        let other = SourceId::new(
            "Other Wiki".to_owned(),
            None,
            "https://other.example/wiki/Main_Page".to_owned(),
        )
        .unwrap();
        let mut store = store_with(&fixture, &[titled(1, "A", "needle")]);
        import(&mut store, &other, &[titled(1, "A", "needle elsewhere")]);
        let here = store.search(&fixture.source, &query("needle")).unwrap();
        assert_eq!(here.len(), 1);
        assert_eq!(here[0].chunk.text, "needle");
        let unknown = SourceId::new(
            "Third".to_owned(),
            None,
            "https://third.example/".to_owned(),
        )
        .unwrap();
        assert_eq!(store.search(&unknown, &query("needle")).unwrap().len(), 0);
    }

    #[test]
    fn the_index_survives_closing_and_reopening_the_database() {
        let fixture = Fixture::new();
        drop(store_with(&fixture, &[titled(1, "A", "needle")]));
        assert_eq!(found_pages(&fixture.open(), &fixture, "needle"), [1]);
    }

    #[test]
    fn a_failed_import_leaves_the_index_as_it_was() {
        let fixture = Fixture::new();
        let mut store = store_with(&fixture, &[titled(1, "A", "needle")]);
        let mut session = store
            .begin_import(&fixture.source, crate::wiki::PrepareLimits::default())
            .unwrap();
        session.add(&titled(2, "B", "needle two")).unwrap();
        drop(session);
        assert_eq!(found_pages(&store, &fixture, "needle"), [1]);
    }

    #[test]
    fn hit_debug_shows_identifiers_but_no_title_or_text() {
        let fixture = Fixture::new();
        let store = store_with(&fixture, &[titled(1, "Secret title", "secret body")]);
        let hits = store.search(&fixture.source, &query("secret")).unwrap();
        let shown = format!("{hits:?}");
        assert!(
            !shown.contains("Secret") && !shown.contains("secret"),
            "{shown}"
        );
    }
}
