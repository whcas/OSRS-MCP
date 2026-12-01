//! Plain-text output of the Wiki commands. Every function is pure: it returns
//! the text to print and leaves printing and exit codes to the caller.
//!
//! Wiki content is untrusted, and a terminal acts on control characters, so
//! everything taken from an export is passed through [`plain`] first.

use std::fmt::Write as _;

use std::time::Duration;

use crate::eval::run::{CorpusKind, SearchOutcome};
use crate::eval::scorer::ScoringTier;
use crate::eval::summary::{
    Costs, Coverage, CutoffSummary, Group, GroupSummary, Means, TitleResolution, ViewMeans,
};
use crate::wiki::commands::{EvalReport, ImportReport, PageReport, SearchReport};
use crate::wiki::{ChunkKind, Loss, Matching, Resolution, SearchHit, StoredPage};

/// How many characters of a chunk a search hit shows.
const SNIPPET_CHARS: usize = 240;

/// Text for the `wiki import` report.
#[must_use]
pub fn import(report: &ImportReport) -> String {
    let mut text = format!("Imported pages from {}\n", plain(report.source.site_name()));
    let export = &report.export;
    let _ = writeln!(
        text,
        "In the export: {} pages, {} of them redirects",
        export.pages_imported, export.redirects_imported
    );
    let stored = &report.stored;
    let _ = writeln!(
        text,
        "Stored: {} added, {} replaced, {} unchanged",
        stored.added, stored.replaced, stored.unchanged
    );
    if export.total_pages_skipped() > 0 {
        let _ = writeln!(text, "Skipped as invalid: {}", export.total_pages_skipped());
        for (kind, count) in &export.pages_skipped {
            let _ = writeln!(text, "  {kind}: {count}");
        }
    }
    text
}

/// Text for the `wiki search` report.
#[must_use]
pub fn search(report: &SearchReport) -> String {
    if report.hits.is_empty() {
        return "No matches.\n".to_owned();
    }
    let mut text = String::new();
    if report.matching == Matching::AnyContentWord {
        text.push_str("No hit matched every word; showing hits that match any content word, one chunk per section.\n");
    }
    for (index, hit) in report.hits.iter().enumerate() {
        let _ = write!(text, "{}. ", index + 1);
        write_hit(&mut text, hit);
        if report.matching == Matching::AnyContentWord {
            write_section_identity(&mut text, hit);
        }
    }
    text
}

/// Where a broadened hit sits, and how many matching chunks of its section were
/// left out, so a reader can go back for the rest of the section.
fn write_section_identity(text: &mut String, hit: &SearchHit) {
    let _ = writeln!(
        text,
        "   section #{} (occurrence {}), chunk {}, source bytes {}..{}; {} more matching chunk(s) of this section seen but not shown",
        hit.chunk.section,
        hit.chunk.section_occurrence,
        hit.chunk.index,
        hit.chunk.source.start,
        hit.chunk.source.end,
        hit.additional_matching_chunks_seen,
    );
}

fn write_hit(text: &mut String, hit: &SearchHit) {
    let mut place = plain(hit.title.as_str());
    for heading in &hit.chunk.section_path {
        let _ = write!(place, " > {}", plain(heading));
    }
    let _ = writeln!(
        text,
        "{place}\n   page {}, revision {}, {}{}",
        hit.page.get(),
        hit.revision.get(),
        hit.timestamp.as_str(),
        markers(hit),
    );
    let _ = writeln!(text, "   {}", snippet(&hit.chunk.text));
}

/// Notes that change how far a hit can be trusted to be the whole story.
fn markers(hit: &SearchHit) -> String {
    let mut notes = Vec::new();
    if hit.chunk.kind == ChunkKind::TemplateOnly {
        notes.push("only unexpanded templates".to_owned());
    }
    if !hit.chunk.losses.is_empty() {
        let kinds: Vec<&str> = hit
            .chunk
            .losses
            .iter()
            .map(|loss| loss_name(*loss))
            .collect();
        notes.push(format!("cut: {}", kinds.join(", ")));
    }
    if notes.is_empty() {
        String::new()
    } else {
        format!(" [{}]", notes.join("; "))
    }
}

const fn loss_name(loss: Loss) -> &'static str {
    match loss {
        Loss::CutLine => "line",
        Loss::SplitMarkup => "markup",
        Loss::SplitTable => "table",
        Loss::SplitCaveat => "caveat",
    }
}

/// Text for the `wiki eval` report.
///
/// Page and section figures are shown under both denominators: end-to-end
/// counts unavailable targets as not found, conditional leaves them out.
/// Dataset and corpus text is passed through [`plain`].
#[must_use]
pub fn eval(report: &EvalReport) -> String {
    let mut text = eval_header(report);
    for tier in [ScoringTier::Reviewed, ScoringTier::Provisional] {
        for group in report
            .summary
            .groups
            .iter()
            .filter(|group| group.tier == tier)
        {
            write_group(&mut text, group);
        }
    }
    write_unscored(&mut text, report);
    write_titles(&mut text, report.summary.titles);
    write_material(&mut text, report);
    write_query_lines(&mut text, report);
    text
}

fn eval_header(report: &EvalReport) -> String {
    let kind = match report.config.corpus_kind() {
        CorpusKind::Real => "real",
        CorpusKind::Synthetic => "synthetic",
    };
    format!(
        "Retrieval evaluation: {} {}\n\
         Corpus: {kind}, source {}\n\
         Search: strict AND over literal words{}; top {} hits per query\n\
         Figures are provisional unless listed under Reviewed: grades come from the dataset \
         author and are not human-checked.\n",
        plain(&report.dataset_id),
        plain(&report.dataset_version),
        plain(report.source.site_name()),
        if report.config.zero_hit_fallback() {
            ", then OR over content words when strict finds nothing"
        } else {
            ""
        },
        report.config.k(),
    )
}

fn write_group(text: &mut String, group: &GroupSummary) {
    let tier = match group.tier {
        ScoringTier::Reviewed => "Reviewed",
        ScoringTier::Provisional | ScoringTier::Excluded => "Provisional",
    };
    let _ = writeln!(
        text,
        "\n{tier}, {}: {} queries",
        group_name(&group.group),
        group.queries
    );
    write_coverage(text, group.coverage);
    for cutoff in &group.cutoffs {
        write_cutoff(text, cutoff);
    }
    if let Some(costs) = &group.costs {
        write_costs(text, costs);
    }
}

fn group_name(group: &Group) -> String {
    match group {
        Group::Overall => "overall".to_owned(),
        Group::Category(name) => format!("category {}", plain(name)),
        Group::Mode(name) => format!("mode {}", plain(name)),
    }
}

fn write_coverage(text: &mut String, coverage: Coverage) {
    let _ = writeln!(
        text,
        "  Essential targets available: {} of {} (page missing {}, redirect target missing {}, \
         section missing {}, template only {}, unknown {}); revision mismatches {}",
        coverage.available,
        coverage.judgements,
        coverage.page_missing,
        coverage.redirect_target_missing,
        coverage.section_missing,
        coverage.template_only,
        coverage.unknown,
        coverage.revision_mismatches,
    );
}

fn write_cutoff(text: &mut String, cutoff: &CutoffSummary) {
    for (level, view) in [("page", cutoff.page), ("section", cutoff.section)] {
        if let Some(view) = view {
            let _ = writeln!(text, "  @{:<2} {level:<7} {}", cutoff.k, view_text(view));
        }
    }
    if let Some((queries, ndcg)) = cutoff.ndcg {
        let _ = writeln!(text, "  @{:<2} nDCG {ndcg:.3} (n={queries})", cutoff.k);
    }
}

fn view_text(view: ViewMeans) -> String {
    let conditional = view.conditional.map_or_else(
        || "conditional: no query has an available target".to_owned(),
        |means| format!("conditional {}", means_text(means)),
    );
    format!("end-to-end {}; {conditional}", means_text(view.end_to_end))
}

fn means_text(means: Means) -> String {
    format!(
        "recall {:.3} hit {:.3} MRR {:.3} (n={})",
        means.recall, means.hit_rate, means.mrr, means.queries
    )
}

fn write_costs(text: &mut String, costs: &Costs) {
    let _ = writeln!(
        text,
        "  Cost over {} searches: response mean {:.0} chars, max {}; latency median {}, p95 {} \
         (one pass, warm process)",
        costs.searched,
        costs.mean_response_chars,
        costs.max_response_chars,
        milliseconds(costs.median_latency),
        milliseconds(costs.p95_latency),
    );
}

fn milliseconds(duration: Duration) -> String {
    format!("{:.2} ms", duration.as_secs_f64() * 1000.0)
}

fn write_unscored(text: &mut String, report: &EvalReport) {
    let summary = &report.summary;
    if !summary.excluded.is_empty() {
        let _ = writeln!(
            text,
            "\nNot scored (ambiguous or unresolved evidence): {}",
            summary.excluded.join(", ")
        );
    }
    if !summary.rejected.is_empty() {
        let _ = writeln!(
            text,
            "\nScored as misses because the query text has no searchable word: {}",
            summary.rejected.join(", ")
        );
    }
}

fn write_titles(text: &mut String, titles: TitleResolution) {
    let _ = writeln!(
        text,
        "\nTitles used by exact-name and redirect queries: {} lead to the canonical page, {} to \
         another page, {} to a redirect whose target is missing, {} are absent, {} unresolved",
        titles.canonical, titles.elsewhere, titles.target_missing, titles.absent, titles.unknown
    );
}

fn write_material(text: &mut String, report: &EvalReport) {
    let _ = writeln!(
        text,
        "\nMissing pages to consider requesting: {} (list them with --missing-titles; the command \
         never requests or queues anything)",
        report.missing_pages.len()
    );
    if report.template_only.is_empty() {
        return;
    }
    let _ = writeln!(
        text,
        "Imported pages whose judged section is only template calls (a limit of the article, \
         not a title to request):"
    );
    for (page, section) in &report.template_only {
        let _ = writeln!(text, "  {} > {}", plain(page), plain(section));
    }
}

fn write_query_lines(text: &mut String, report: &EvalReport) {
    let _ = writeln!(text, "\nPer query at k = {}:", report.config.k());
    for line in &report.queries {
        let state = match (line.tier, line.search) {
            (ScoringTier::Excluded, _) => "not scored".to_owned(),
            (_, SearchOutcome::Rejected(_)) => "unsearchable".to_owned(),
            _ if line.broadened => format!("{} hits (broadened)", line.hits),
            _ => format!("{} hits", line.hits),
        };
        let _ = writeln!(
            text,
            "  {} {state}; page recall {}; section recall {}",
            plain(&line.id),
            recall_text(line.page_recall),
            recall_text(line.section_recall),
        );
    }
}

fn recall_text(recall: Option<f64>) -> String {
    recall.map_or_else(|| "n/a".to_owned(), |value| format!("{value:.3}"))
}

/// The titles to request, one per line, ready to paste. Empty when none is
/// missing, so a pipe gets nothing rather than a sentence.
#[must_use]
pub fn missing_titles(report: &EvalReport) -> String {
    let mut text = String::new();
    for title in &report.missing_pages {
        let _ = writeln!(text, "{}", plain(title));
    }
    text
}

/// Text for the `wiki page` report: the page on success, or a message saying
/// why the title did not lead to one.
///
/// # Errors
///
/// The `Err` text is the message for a title that is missing, loops or is
/// ambiguous; the caller reports it as a failure.
pub fn page(report: &PageReport) -> Result<String, String> {
    let via: Vec<String> = report
        .redirects
        .iter()
        .map(|title| plain(title.as_str()))
        .collect();
    let followed = if via.is_empty() {
        String::new()
    } else {
        format!(" (redirected from {})", via.join(" -> "))
    };
    match &report.resolution {
        Resolution::Found { page, .. } => Ok(page_text(page, &followed)),
        Resolution::Absent => Err("No page has that title.".to_owned()),
        Resolution::MissingTarget { target, .. } => Err(format!(
            "The redirect{followed} points at \"{}\", which is not in the database.",
            plain(target.as_str())
        )),
        Resolution::Loop { .. } => Err(format!(
            "The redirects{followed} lead back to a page already followed."
        )),
        Resolution::TooManyRedirects { .. } => Err(format!(
            "The redirects{followed} are longer than the chain this tool follows."
        )),
        Resolution::Ambiguous { pages, .. } => {
            let ids: Vec<String> = pages.iter().map(|id| id.get().to_string()).collect();
            Err(format!(
                "Several stored pages have that title (page ids {}); the database cannot tell which is current.",
                ids.join(", ")
            ))
        }
    }
}

fn page_text(page: &StoredPage, followed: &str) -> String {
    format!(
        "{title}{followed}\npage {id}, revision {revision}, {time}\n\n{body}\n",
        title = plain(page.title.as_str()),
        id = page.id.get(),
        revision = page.revision.get(),
        time = page.timestamp.as_str(),
        body = plain(&page.text),
    )
}

/// The start of a chunk on one line.
fn snippet(text: &str) -> String {
    let collapsed = plain(text).split_whitespace().collect::<Vec<_>>().join(" ");
    let mut characters = collapsed.chars();
    let head: String = characters.by_ref().take(SNIPPET_CHARS).collect();
    if characters.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

/// `text` with control characters other than line breaks and tabs replaced, so
/// that content from an export cannot move the cursor, change colours or set a
/// title in the terminal it is printed to.
fn plain(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() && !matches!(character, '\n' | '\t') {
                '\u{FFFD}'
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::wiki::{PageId, PageTitle, RevisionId, RevisionTimestamp, SourceId, StoredChunk};

    use super::*;

    fn title(text: &str) -> PageTitle {
        PageTitle::new(text.to_owned()).unwrap()
    }

    fn source() -> SourceId {
        SourceId::new(
            "Example Wiki".to_owned(),
            None,
            "https://wiki.example/w/Main_Page".to_owned(),
        )
        .unwrap()
    }

    fn stored_page(text: &str) -> StoredPage {
        StoredPage {
            id: PageId::new(7).unwrap(),
            namespace: 0,
            title: title("Axe"),
            revision: RevisionId::new(70).unwrap(),
            timestamp: RevisionTimestamp::parse("2026-03-04T05:06:07Z").unwrap(),
            hash: None,
            redirect_target: None,
            text: text.to_owned(),
        }
    }

    fn hit(kind: ChunkKind, losses: Vec<Loss>, text: &str) -> SearchHit {
        SearchHit {
            page: PageId::new(7).unwrap(),
            title: title("Axe"),
            revision: RevisionId::new(70).unwrap(),
            timestamp: RevisionTimestamp::parse("2026-03-04T05:06:07Z").unwrap(),
            additional_matching_chunks_seen: 0,
            chunk: StoredChunk {
                section: 1,
                section_path: vec!["Uses".to_owned(), "Trees".to_owned()],
                section_occurrence: 1,
                section_level: 3,
                index: 0,
                source: 0..text.len(),
                kind,
                losses,
                templates: Vec::new(),
                link_targets: Vec::new(),
                text: text.to_owned(),
            },
        }
    }

    fn page_report(resolution: Resolution, redirects: &[&str]) -> PageReport {
        PageReport {
            source: source(),
            resolution,
            redirects: redirects.iter().map(|text| title(text)).collect(),
        }
    }

    #[test]
    fn a_search_lists_each_hit_with_its_citation_and_section_path() {
        let report = SearchReport {
            source: source(),
            hits: vec![hit(ChunkKind::Prose, Vec::new(), "Chops\ntrees.")],
            matching: Matching::AllWords,
        };
        assert_eq!(
            search(&report),
            "1. Axe > Uses > Trees\n   page 7, revision 70, 2026-03-04T05:06:07Z\n   Chops trees.\n"
        );
    }

    #[test]
    fn a_broadened_hit_names_its_section_and_the_chunks_left_out() {
        let mut shown = hit(ChunkKind::Prose, Vec::new(), "Chops trees.");
        shown.additional_matching_chunks_seen = 3;
        let report = SearchReport {
            source: source(),
            hits: vec![shown],
            matching: Matching::AnyContentWord,
        };

        let text = search(&report);

        assert!(text.starts_with("No hit matched every word"), "{text}");
        assert!(
            text.contains(
                "section #1 (occurrence 1), chunk 0, source bytes 0..12; 3 more matching chunk(s)"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_hit_says_when_its_chunk_is_only_templates_or_was_cut() {
        let report = SearchReport {
            source: source(),
            hits: vec![hit(
                ChunkKind::TemplateOnly,
                vec![Loss::SplitTable, Loss::SplitCaveat],
                "{{Infobox}}",
            )],
            matching: Matching::AllWords,
        };
        let text = search(&report);
        assert!(
            text.contains("[only unexpanded templates; cut: table, caveat]"),
            "{text}"
        );
    }

    #[test]
    fn a_search_without_hits_says_so() {
        let report = SearchReport {
            source: source(),
            hits: Vec::new(),
            matching: Matching::AllWords,
        };
        assert_eq!(search(&report), "No matches.\n");
    }

    #[test]
    fn a_found_page_shows_its_provenance_and_the_redirects_followed() {
        let report = page_report(
            Resolution::Found {
                page: stored_page("Body text."),
                redirects: vec![PageId::new(2).unwrap()],
            },
            &["Hatchet"],
        );
        assert_eq!(
            page(&report).unwrap(),
            "Axe (redirected from Hatchet)\npage 7, revision 70, 2026-03-04T05:06:07Z\n\nBody text.\n"
        );
    }

    #[test]
    fn each_failed_resolution_has_its_own_message() {
        let id = |value| PageId::new(value).unwrap();
        let message = |resolution, via: &[&str]| page(&page_report(resolution, via)).unwrap_err();
        assert_eq!(message(Resolution::Absent, &[]), "No page has that title.");
        let missing = message(
            Resolution::MissingTarget {
                target: title("Gone page"),
                redirects: vec![id(2)],
            },
            &["Hatchet"],
        );
        assert!(
            missing.contains("\"Gone page\", which is not in the database"),
            "{missing}"
        );
        assert!(
            message(
                Resolution::Loop {
                    redirects: vec![id(1)]
                },
                &["A"]
            )
            .contains("lead back")
        );
        assert!(
            message(
                Resolution::TooManyRedirects {
                    redirects: vec![id(1)]
                },
                &["A"]
            )
            .contains("longer than")
        );
        let ambiguous = message(
            Resolution::Ambiguous {
                pages: vec![id(3), id(9)],
                redirects: Vec::new(),
            },
            &[],
        );
        assert!(ambiguous.contains("page ids 3, 9"), "{ambiguous}");
    }

    #[test]
    fn page_text_is_cleaned_of_control_characters() {
        let report = page_report(
            Resolution::Found {
                page: stored_page("safe\u{1b}[2Jtext"),
                redirects: Vec::new(),
            },
            &[],
        );
        let text = page(&report).unwrap();
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }

    #[test]
    fn control_characters_are_replaced_but_text_layout_is_kept() {
        assert_eq!(
            plain("a\u{1b}[31mb\u{7}\tc\nd\u{0}"),
            "a\u{FFFD}[31mb\u{FFFD}\tc\nd\u{FFFD}"
        );
        assert_eq!(plain("é☕ plain"), "é☕ plain");
    }

    #[test]
    fn a_snippet_is_one_line_and_bounded() {
        assert_eq!(snippet("one\n\n  two\tthree"), "one two three");
        let long = "x".repeat(SNIPPET_CHARS + 10);
        let shown = snippet(&long);
        assert_eq!(shown.chars().count(), SNIPPET_CHARS + 3);
        assert!(shown.ends_with("..."));
        assert_eq!(snippet(&"y".repeat(SNIPPET_CHARS)).len(), SNIPPET_CHARS);
    }

    #[test]
    fn a_snippet_cuts_on_character_boundaries() {
        let text = "é".repeat(SNIPPET_CHARS + 5);
        assert!(snippet(&text).starts_with('é'));
    }

    fn means(queries: usize, recall: f64) -> Means {
        Means {
            queries,
            recall,
            hit_rate: 0.5,
            mrr: 0.25,
        }
    }

    fn eval_report(dataset_id: &str) -> EvalReport {
        use std::num::NonZeroU32;

        use crate::eval::run::RunConfig;
        use crate::eval::summary::Summary;
        use crate::wiki::commands::QueryLine;

        let k = NonZeroU32::new(10).unwrap();
        let cutoff = CutoffSummary {
            k,
            page: Some(ViewMeans {
                end_to_end: means(4, 0.5),
                conditional: Some(means(3, 0.75)),
            }),
            section: Some(ViewMeans {
                end_to_end: means(2, 0.0),
                conditional: None,
            }),
            ndcg: Some((2, 0.125)),
        };
        EvalReport {
            source: source(),
            dataset_id: dataset_id.to_owned(),
            dataset_version: "1.0.0".to_owned(),
            config: RunConfig::new(k, CorpusKind::Synthetic).unwrap(),
            summary: Summary {
                groups: vec![GroupSummary {
                    tier: ScoringTier::Provisional,
                    group: Group::Overall,
                    queries: 4,
                    coverage: Coverage {
                        judgements: 5,
                        available: 3,
                        page_missing: 1,
                        template_only: 1,
                        ..Coverage::default()
                    },
                    cutoffs: vec![cutoff],
                    costs: Some(Costs {
                        searched: 4,
                        mean_response_chars: 120.4,
                        max_response_chars: 300,
                        median_latency: Duration::from_micros(1500),
                        p95_latency: Duration::from_micros(2500),
                    }),
                }],
                excluded: vec!["q006".to_owned()],
                rejected: vec!["q007".to_owned()],
                titles: TitleResolution {
                    canonical: 2,
                    target_missing: 1,
                    ..TitleResolution::default()
                },
            },
            missing_pages: vec!["Orchard".to_owned(), "Bad\u{1b}[2Jtitle".to_owned()],
            template_only: vec![("Workshop".to_owned(), "Notes".to_owned())],
            queries: vec![QueryLine {
                id: "q001".to_owned(),
                tier: ScoringTier::Provisional,
                search: SearchOutcome::Searched,
                hits: 3,
                page_recall: Some(1.0),
                section_recall: None,
                broadened: false,
            }],
        }
    }

    #[test]
    fn an_evaluation_shows_both_denominators_coverage_and_costs() {
        let text = eval(&eval_report("synthetic-run"));
        assert!(text.starts_with("Retrieval evaluation: synthetic-run 1.0.0\n"));
        assert!(text.contains("Corpus: synthetic, source Example Wiki"));
        assert!(text.contains("top 10 hits per query"));
        assert!(text.contains("Provisional, overall: 4 queries"));
        assert!(text.contains("Essential targets available: 3 of 5 (page missing 1,"));
        assert!(text.contains(
            "@10 page    end-to-end recall 0.500 hit 0.500 MRR 0.250 (n=4); \
             conditional recall 0.750 hit 0.500 MRR 0.250 (n=3)"
        ));
        assert!(text.contains("conditional: no query has an available target"));
        assert!(text.contains("nDCG 0.125 (n=2)"));
        assert!(
            text.contains("response mean 120 chars, max 300; latency median 1.50 ms, p95 2.50 ms")
        );
        assert!(text.contains("Not scored (ambiguous or unresolved evidence): q006"));
        assert!(text.contains("no searchable word: q007"));
        assert!(text.contains("2 lead to the canonical page"));
        assert!(text.contains("Workshop > Notes"));
        assert!(text.contains("q001 3 hits; page recall 1.000; section recall n/a"));
    }

    #[test]
    fn evaluation_text_from_the_dataset_or_corpus_is_sanitised() {
        let report = eval_report("run\u{1b}[31m");
        assert!(!eval(&report).contains('\u{1b}'));
        assert!(!missing_titles(&report).contains('\u{1b}'));
    }

    #[test]
    fn missing_titles_are_one_per_line_with_nothing_else() {
        let mut report = eval_report("x");
        assert_eq!(missing_titles(&report), "Orchard\nBad\u{FFFD}[2Jtitle\n");
        report.missing_pages.clear();
        assert_eq!(missing_titles(&report), "");
    }
}
