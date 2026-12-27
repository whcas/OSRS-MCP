//! Command-line grammar and output, the adapter between the terminal and the
//! library. It is public for the binary and the tests, not a stable interface.
//!
//! Parsing is separate from execution: this module turns
//! arguments into plain requests for [`osrs_mcp::wiki::commands`] and knows
//! nothing about databases, printing or exit codes, and no `clap` type leaves
//! it.

pub mod gaps;
pub mod queue;
pub mod render;

use std::path::PathBuf;

use crate::eval::run::{CorpusKind, RunConfig};
use crate::wiki::commands::{
    Corpus, DATABASE_ENV, EvalRequest, ImportRequest, PageRequest, SearchRequest,
};
use crate::wiki::{InvalidSearch, SearchQuery};
use std::num::NonZeroU32;

use clap::{Args, Parser, Subcommand, ValueEnum};

pub use gaps::GapsCommand;
pub use queue::QueueCommand;

/// Advisory MCP server for Old School `RuneScape` Hardcore worlds and local tools.
#[derive(Debug, Parser)]
#[command(name = "osrs-mcp", version, subcommand_required = true)]
pub struct Cli {
    /// The command to run.
    #[command(subcommand)]
    pub command: Command,
}

/// A top-level command.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Serve MCP over stdio (for MCP clients).
    Serve,
    /// Work with a local Wiki database built from manual exports.
    Wiki {
        /// The Wiki command to run.
        #[command(subcommand)]
        command: WikiCommand,
    },
    /// Inspect or clear local MCP tool usage.
    Metrics {
        /// The metrics command to run.
        #[command(subcommand)]
        command: MetricsCommand,
    },
    /// Triage what clients reported they could not get from the server.
    ///
    /// Reports stay in a local file. Nothing is sent anywhere or filed as an
    /// issue; `dismiss` is the only command that writes.
    Gaps {
        /// The gaps command to run.
        #[command(subcommand)]
        command: GapsCommand,
    },
}

/// Commands operating on the local tool usage history.
#[derive(Clone, Copy, Debug, Subcommand)]
pub enum MetricsCommand {
    /// Show counts, latency and result sizes by tool.
    Summary {
        /// Rolling window in whole days, from 1d to 90d.
        #[arg(long, default_value = "30d", value_parser = parse_days, value_name = "Nd")]
        since: u32,
    },
    /// Permanently remove all local tool usage history.
    Clear,
}

fn parse_days(value: &str) -> Result<u32, String> {
    use crate::metrics::RETENTION_DAYS;

    value
        .strip_suffix('d')
        .filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .filter(|days| (1..=RETENTION_DAYS).contains(days))
        .ok_or_else(|| format!("expected a duration from 1d to {RETENTION_DAYS}d"))
}

/// A Wiki command. All of them are offline; `import` and `queue` write, each
/// only its own file.
#[derive(Debug, Subcommand)]
pub enum WikiCommand {
    /// Import a Special:Export XML file into the database, creating it if needed.
    ///
    /// The whole file is one transaction: if any part of it fails, nothing is
    /// stored. Importing the same file again changes nothing.
    Import(ImportArgs),
    /// Search the imported pages for words; every word must match.
    Search(SearchArgs),
    /// Show a page by title, following redirects.
    Page(PageArgs),
    /// Score keyword search against an evaluation dataset, offline.
    ///
    /// Prints figures for a person to read. Every figure is provisional
    /// unless the dataset's queries were reviewed. Nothing is fetched,
    /// queued or written.
    Eval(EvalArgs),
    /// Keep a list of pages to export by hand, in a file of its own.
    ///
    /// Nothing is fetched: the queue only records what to export. Only `add`,
    /// `refresh`, `dismiss` and `reconcile` write, and only the queue file.
    Queue {
        /// The queue command to run.
        #[command(subcommand)]
        command: QueueCommand,
    },
}

/// Which database to use.
#[derive(Debug, Args)]
pub struct DatabaseArgs {
    /// The database file.
    #[arg(long, env = DATABASE_ENV, value_name = "PATH")]
    db: PathBuf,
}

/// Which source of a database to read, for databases that hold several.
#[derive(Debug, Args)]
pub struct SiteArgs {
    /// The site name of the source to read; only needed when the database
    /// holds more than one.
    #[arg(long, value_name = "SITE_NAME")]
    site: Option<String>,
}

/// Arguments of `wiki import`.
#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The export file.
    #[arg(value_name = "EXPORT_XML")]
    export: PathBuf,
    #[command(flatten)]
    database: DatabaseArgs,
}

/// Arguments of `wiki search`.
#[derive(Debug, Args)]
pub struct SearchArgs {
    /// The words to search for; operators and punctuation are searched as text.
    #[arg(required = true, value_name = "WORD")]
    words: Vec<String>,
    /// The most hits to show.
    #[arg(long, default_value_t = 10, value_name = "N")]
    limit: usize,
    #[command(flatten)]
    database: DatabaseArgs,
    #[command(flatten)]
    site: SiteArgs,
}

/// Arguments of `wiki page`.
#[derive(Debug, Args)]
pub struct PageArgs {
    /// The page title; spaces and underscores are the same.
    #[arg(value_name = "TITLE")]
    title: String,
    #[command(flatten)]
    database: DatabaseArgs,
    #[command(flatten)]
    site: SiteArgs,
}

/// What kind of corpus an evaluation runs over, recorded with its results.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CorpusKindArg {
    /// Pages a person exported from the real Wiki.
    Real,
    /// Invented pages written for a test.
    Synthetic,
}

/// Arguments of `wiki eval`.
#[derive(Debug, Args)]
pub struct EvalArgs {
    /// The evaluation dataset file.
    #[arg(long, value_name = "PATH")]
    dataset: PathBuf,
    /// What kind of corpus the database holds, recorded in the output.
    #[arg(long, value_enum, value_name = "KIND")]
    corpus_kind: CorpusKindArg,
    /// The most hits kept per query.
    #[arg(long, default_value_t = 10, value_name = "K")]
    k: u32,
    /// Print only the titles to request, one per line, instead of the report.
    #[arg(long)]
    missing_titles: bool,
    #[command(flatten)]
    database: DatabaseArgs,
    #[command(flatten)]
    site: SiteArgs,
}

/// How an evaluation's results are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalOutput {
    /// The full report.
    Report,
    /// Only the titles of missing pages, one per line.
    MissingTitles,
}

impl ImportArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> ImportRequest {
        ImportRequest {
            export: self.export,
            database: self.database.db,
        }
    }
}

impl SearchArgs {
    /// The request these arguments describe.
    ///
    /// # Errors
    ///
    /// Fails if the words or the limit are outside the search bounds.
    pub fn request(self) -> Result<SearchRequest, InvalidSearch> {
        let query = SearchQuery::new(&self.words.join(" "), self.limit)?;
        Ok(SearchRequest {
            corpus: corpus(self.database, self.site),
            query,
        })
    }
}

impl PageArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> PageRequest {
        PageRequest {
            corpus: corpus(self.database, self.site),
            title: self.title,
        }
    }
}

impl EvalArgs {
    /// What to print once the evaluation has run.
    #[must_use]
    pub const fn output(&self) -> EvalOutput {
        if self.missing_titles {
            EvalOutput::MissingTitles
        } else {
            EvalOutput::Report
        }
    }

    /// The request these arguments describe.
    ///
    /// # Errors
    ///
    /// Fails if `k` is zero or more than a search returns.
    pub fn request(self) -> Result<EvalRequest, InvalidSearch> {
        let k = NonZeroU32::new(self.k).ok_or(InvalidSearch::ZeroLimit)?;
        let kind = match self.corpus_kind {
            CorpusKindArg::Real => CorpusKind::Real,
            CorpusKindArg::Synthetic => CorpusKind::Synthetic,
        };
        Ok(EvalRequest {
            corpus: corpus(self.database, self.site),
            dataset: self.dataset,
            config: RunConfig::new(k, kind)?,
        })
    }
}

fn corpus(database: DatabaseArgs, site: SiteArgs) -> Corpus {
    Corpus {
        database: database.db,
        site: site.site,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use clap::error::ErrorKind;

    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("osrs-mcp").chain(args.iter().copied()))
    }

    fn kind(args: &[&str]) -> ErrorKind {
        parse(args).unwrap_err().kind()
    }

    #[test]
    fn metrics_window_requires_whole_days_within_retention() {
        for window in ["1d", "90d"] {
            parse(&["metrics", "summary", "--since", window]).unwrap();
        }
        for window in ["0d", "91d", "1", "2h", "1.5d", "+2d", "9999999999999d"] {
            assert_eq!(
                kind(&["metrics", "summary", "--since", window]),
                ErrorKind::ValueValidation
            );
        }
        assert_eq!(
            kind(&["metrics", "clear", "--since", "1d"]),
            ErrorKind::UnknownArgument
        );
    }

    #[test]
    fn serve_takes_no_arguments() {
        assert!(matches!(parse(&["serve"]).unwrap().command, Command::Serve));
        assert_eq!(kind(&["serve", "extra"]), ErrorKind::UnknownArgument);
    }

    #[test]
    fn a_command_is_required_and_unknown_ones_are_refused() {
        assert_eq!(
            kind(&[]),
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        );
        assert_eq!(kind(&["--no-such-flag"]), ErrorKind::UnknownArgument);
        assert_eq!(
            kind(&["wiki"]),
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        );
        assert_eq!(kind(&["wiki", "frobnicate"]), ErrorKind::InvalidSubcommand);
    }

    #[test]
    fn version_and_help_are_handled_by_the_parser() {
        assert_eq!(kind(&["--version"]), ErrorKind::DisplayVersion);
        assert_eq!(kind(&["-V"]), ErrorKind::DisplayVersion);
        assert_eq!(kind(&["--help"]), ErrorKind::DisplayHelp);
        assert_eq!(kind(&["wiki", "search", "--help"]), ErrorKind::DisplayHelp);
    }

    #[test]
    fn import_needs_a_file_and_a_database() {
        let Command::Wiki {
            command: WikiCommand::Import(args),
        } = parse(&["wiki", "import", "export.xml", "--db", "wiki.sqlite"])
            .unwrap()
            .command
        else {
            panic!("expected import");
        };
        let request = args.request();
        assert_eq!(request.export, PathBuf::from("export.xml"));
        assert_eq!(request.database, PathBuf::from("wiki.sqlite"));
        assert_eq!(
            kind(&["wiki", "import", "--db", "wiki.sqlite"]),
            ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn search_joins_its_words_and_applies_the_limit_and_site() {
        let Command::Wiki {
            command: WikiCommand::Search(args),
        } = parse(&[
            "wiki",
            "search",
            "fairy",
            "ring",
            "--limit",
            "3",
            "--db",
            "w.sqlite",
            "--site",
            "Example Wiki",
        ])
        .unwrap()
        .command
        else {
            panic!("expected search");
        };
        let request = args.request().unwrap();
        assert_eq!(request.query.limit(), 3);
        assert_eq!(request.corpus.site.as_deref(), Some("Example Wiki"));
        assert_eq!(request.corpus.database, PathBuf::from("w.sqlite"));
    }

    #[test]
    fn search_words_that_look_like_options_can_follow_a_double_dash() {
        let Command::Wiki {
            command: WikiCommand::Search(args),
        } = parse(&["wiki", "search", "--db", "w.sqlite", "--", "--limit", "x"])
            .unwrap()
            .command
        else {
            panic!("expected search");
        };
        assert_eq!(args.request().unwrap().query.limit(), 10);
    }

    #[test]
    fn search_bounds_are_checked_when_the_request_is_built() {
        let args = |extra: &[&str]| {
            let mut all = vec!["wiki", "search", "word", "--db", "w.sqlite"];
            all.extend_from_slice(extra);
            match parse(&all).unwrap().command {
                Command::Wiki {
                    command: WikiCommand::Search(args),
                } => args,
                other => panic!("expected search, got {other:?}"),
            }
        };
        assert_eq!(
            args(&["--limit", "0"]).request().unwrap_err(),
            InvalidSearch::ZeroLimit
        );
        assert_eq!(
            args(&["--limit", "51"]).request().unwrap_err(),
            InvalidSearch::LimitTooLarge
        );
        assert_eq!(
            kind(&["wiki", "search", "--db", "w.sqlite"]),
            ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn page_takes_one_title() {
        let Command::Wiki {
            command: WikiCommand::Page(args),
        } = parse(&["wiki", "page", "Dragon axe", "--db", "w.sqlite"])
            .unwrap()
            .command
        else {
            panic!("expected page");
        };
        assert_eq!(args.request().title, "Dragon axe");
        assert_eq!(
            kind(&["wiki", "page", "A", "B", "--db", "w.sqlite"]),
            ErrorKind::UnknownArgument
        );
    }

    fn eval_args(extra: &[&str]) -> EvalArgs {
        let mut all = vec!["wiki", "eval", "--db", "w.sqlite"];
        all.extend_from_slice(extra);
        match parse(&all).unwrap().command {
            Command::Wiki {
                command: WikiCommand::Eval(args),
            } => args,
            other => panic!("expected eval, got {other:?}"),
        }
    }

    #[test]
    fn eval_needs_a_dataset_and_a_corpus_kind() {
        assert_eq!(
            kind(&["wiki", "eval", "--db", "w", "--corpus-kind", "real"]),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            kind(&["wiki", "eval", "--db", "w", "--dataset", "d.json"]),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            kind(&[
                "wiki",
                "eval",
                "--db",
                "w",
                "--dataset",
                "d.json",
                "--corpus-kind",
                "imaginary"
            ]),
            ErrorKind::InvalidValue
        );
    }

    #[test]
    fn eval_describes_its_corpus_k_and_output() {
        let args = eval_args(&["--dataset", "d.json", "--corpus-kind", "synthetic"]);
        assert_eq!(args.output(), EvalOutput::Report);
        let request = args.request().unwrap();
        assert_eq!(request.dataset, PathBuf::from("d.json"));
        assert_eq!(request.config.k().get(), 10);
        assert_eq!(request.config.corpus_kind(), CorpusKind::Synthetic);

        let args = eval_args(&[
            "--dataset",
            "d.json",
            "--corpus-kind",
            "real",
            "--k",
            "5",
            "--missing-titles",
            "--site",
            "Example Wiki",
        ]);
        assert_eq!(args.output(), EvalOutput::MissingTitles);
        let request = args.request().unwrap();
        assert_eq!(request.config.k().get(), 5);
        assert_eq!(request.config.corpus_kind(), CorpusKind::Real);
        assert_eq!(request.corpus.site.as_deref(), Some("Example Wiki"));
    }

    #[test]
    fn eval_bounds_on_k_are_checked_when_the_request_is_built() {
        let base = ["--dataset", "d.json", "--corpus-kind", "real"];
        let with_k = |k: &'static str| {
            let mut all = base.to_vec();
            all.extend(["--k", k]);
            eval_args(&all).request().unwrap_err()
        };
        assert_eq!(with_k("0"), InvalidSearch::ZeroLimit);
        assert_eq!(with_k("51"), InvalidSearch::LimitTooLarge);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_unicode_argument_is_a_usage_error_not_a_panic() {
        use std::os::unix::ffi::OsStringExt;

        let args = [
            OsString::from("osrs-mcp"),
            OsString::from_vec(b"--\xff".to_vec()),
        ];
        assert!(Cli::try_parse_from(args).is_err());
    }
}
