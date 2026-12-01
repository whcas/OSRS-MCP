//! Arguments of `wiki queue`, turned into the requests of
//! [`osrs_mcp::wiki::queue_commands`](crate::wiki::queue_commands).

use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::{DatabaseArgs, SiteArgs, corpus};
use crate::wiki::queue_commands::{
    AddRequest, DismissRequest, Motive, QueueTarget, ReadRequest, RefreshRequest,
};

/// The environment variable that names the queue file when `--queue` is not
/// given. There is no default location.
const QUEUE_ENV: &str = "OSRS_MCP_WIKI_QUEUE";

/// A `wiki queue` command: a list of pages a person has still to export by hand.
#[derive(Debug, Subcommand)]
pub enum QueueCommand {
    /// Record pages to export, creating the queue file if needed.
    ///
    /// Nothing is fetched. A request is only a note: export the pages by hand,
    /// import them, then run `reconcile`.
    Add(AddArgs),
    /// Record that an imported page should be exported again for a newer
    /// revision, creating the queue file if needed.
    ///
    /// For a redirect, the page it leads to is the one to export.
    Refresh(RefreshArgs),
    /// Drop requests that are no longer wanted. `add` reopens one.
    Dismiss(DismissArgs),
    /// Show the requests: the outstanding ones, and with `--all` the closed ones.
    List(ListArgs),
    /// Print the titles to paste into Special:Export, one per line.
    ///
    /// The output is only titles, most urgent first, so it can be pasted as it
    /// is. A request whose redirect destination is missing contributes the
    /// destination.
    Titles(ReadArgs),
    /// Mark the requests the database now satisfies, after an import.
    ///
    /// Reads the Wiki database and writes only the queue file.
    Reconcile(ReadArgs),
}

/// Where the queue is, and the Wiki database that names the source it is for.
#[derive(Debug, Args)]
pub struct QueueArgs {
    /// The queue file; only `add` and `refresh` create it.
    #[arg(long, env = QUEUE_ENV, value_name = "PATH")]
    queue: PathBuf,
    #[command(flatten)]
    database: DatabaseArgs,
    #[command(flatten)]
    site: SiteArgs,
}

/// Why a page is wanted.
#[derive(Debug, Args)]
pub struct MotiveArgs {
    /// A short note on why the page is wanted.
    #[arg(long, value_name = "TEXT")]
    reason: String,
    /// How urgent it is, 0 to 255; higher is exported first.
    #[arg(long, value_name = "N")]
    priority: Option<u8>,
}

/// Arguments of `wiki queue add`.
#[derive(Debug, Args)]
pub struct AddArgs {
    /// The page titles; spaces and underscores are the same.
    #[arg(required = true, value_name = "TITLE")]
    titles: Vec<String>,
    #[command(flatten)]
    motive: MotiveArgs,
    #[command(flatten)]
    queue: QueueArgs,
}

/// Arguments of `wiki queue refresh`.
#[derive(Debug, Args)]
pub struct RefreshArgs {
    /// The title of an imported page.
    #[arg(value_name = "TITLE")]
    title: String,
    #[command(flatten)]
    motive: MotiveArgs,
    #[command(flatten)]
    queue: QueueArgs,
}

/// Arguments of `wiki queue dismiss`.
#[derive(Debug, Args)]
pub struct DismissArgs {
    /// The titles of existing requests.
    #[arg(required = true, value_name = "TITLE")]
    titles: Vec<String>,
    #[command(flatten)]
    queue: QueueArgs,
}

/// Arguments of `wiki queue list`.
#[derive(Debug, Args)]
pub struct ListArgs {
    /// Include satisfied and dismissed requests after the outstanding ones.
    #[arg(long)]
    all: bool,
    #[command(flatten)]
    queue: QueueArgs,
}

/// Arguments of the commands that only name the queue.
#[derive(Debug, Args)]
pub struct ReadArgs {
    #[command(flatten)]
    queue: QueueArgs,
}

impl QueueArgs {
    fn target(self) -> QueueTarget {
        QueueTarget {
            queue: self.queue,
            corpus: corpus(self.database, self.site),
        }
    }
}

impl MotiveArgs {
    fn motive(self) -> Motive {
        Motive {
            reason: self.reason,
            priority: self.priority,
        }
    }
}

impl AddArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> AddRequest {
        AddRequest {
            titles: self.titles,
            motive: self.motive.motive(),
            target: self.queue.target(),
        }
    }
}

impl RefreshArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> RefreshRequest {
        RefreshRequest {
            title: self.title,
            motive: self.motive.motive(),
            target: self.queue.target(),
        }
    }
}

impl DismissArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> DismissRequest {
        DismissRequest {
            titles: self.titles,
            target: self.queue.target(),
        }
    }
}

impl ListArgs {
    /// Whether closed requests are shown too.
    #[must_use]
    pub const fn include_closed(&self) -> bool {
        self.all
    }

    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> ReadRequest {
        ReadRequest {
            target: self.queue.target(),
        }
    }
}

impl ReadArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> ReadRequest {
        ReadRequest {
            target: self.queue.target(),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;

    use super::super::{Cli, Command, WikiCommand};
    use super::*;

    fn parse(args: &[&str]) -> Result<QueueCommand, clap::Error> {
        let mut all = vec!["osrs-mcp", "wiki", "queue"];
        all.extend_from_slice(args);
        let cli = <Cli as clap::Parser>::try_parse_from(all)?;
        let Command::Wiki {
            command: WikiCommand::Queue { command },
        } = cli.command
        else {
            return Err(clap::Error::new(ErrorKind::UnknownArgument));
        };
        Ok(command)
    }

    fn kind(args: &[&str]) -> ErrorKind {
        parse(args).unwrap_err().kind()
    }

    const FILES: [&str; 4] = ["--queue", "q.sqlite", "--db", "w.sqlite"];

    fn with_files<'a>(args: &[&'a str]) -> Vec<&'a str> {
        args.iter().copied().chain(FILES).collect()
    }

    #[test]
    fn add_takes_titles_a_reason_and_an_optional_priority() {
        let Ok(QueueCommand::Add(args)) = parse(&with_files(&[
            "add",
            "Fairy rings",
            "Bank",
            "--reason",
            "fast travel",
            "--priority",
            "7",
            "--site",
            "Example Wiki",
        ])) else {
            panic!("expected add");
        };
        let request = args.request();
        assert_eq!(request.titles, ["Fairy rings", "Bank"]);
        assert_eq!(request.motive.reason, "fast travel");
        assert_eq!(request.motive.priority, Some(7));
        assert_eq!(request.target.queue, PathBuf::from("q.sqlite"));
        assert_eq!(request.target.corpus.database, PathBuf::from("w.sqlite"));
        assert_eq!(request.target.corpus.site.as_deref(), Some("Example Wiki"));
    }

    #[test]
    fn add_needs_a_title_a_reason_and_the_files() {
        assert_eq!(
            kind(&with_files(&["add", "--reason", "why"])),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            kind(&with_files(&["add", "Bank"])),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            kind(&["add", "Bank", "--reason", "why", "--db", "w.sqlite"]),
            ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn a_priority_outside_zero_to_255_is_refused() {
        for value in ["256", "-1", "high"] {
            let priority = format!("--priority={value}");
            assert_eq!(
                kind(&with_files(&["add", "Bank", "--reason", "why", &priority])),
                ErrorKind::ValueValidation,
                "{value}"
            );
        }
    }

    #[test]
    fn list_shows_closed_requests_only_when_asked() {
        let Ok(QueueCommand::List(plain)) = parse(&with_files(&["list"])) else {
            panic!("expected list");
        };
        assert!(!plain.include_closed());
        let Ok(QueueCommand::List(all)) = parse(&with_files(&["list", "--all"])) else {
            panic!("expected list");
        };
        assert!(all.include_closed());
    }

    #[test]
    fn the_other_commands_take_what_they_need() {
        assert!(matches!(
            parse(&with_files(&["titles"])),
            Ok(QueueCommand::Titles(_))
        ));
        assert!(matches!(
            parse(&with_files(&["reconcile"])),
            Ok(QueueCommand::Reconcile(_))
        ));
        assert!(matches!(
            parse(&with_files(&["dismiss", "Bank"])),
            Ok(QueueCommand::Dismiss(_))
        ));
        assert_eq!(
            kind(&with_files(&["dismiss"])),
            ErrorKind::MissingRequiredArgument
        );
        assert!(matches!(
            parse(&with_files(&["refresh", "Axe", "--reason", "old"])),
            Ok(QueueCommand::Refresh(_))
        ));
        assert_eq!(kind(&["frobnicate"]), ErrorKind::InvalidSubcommand);
    }
}
