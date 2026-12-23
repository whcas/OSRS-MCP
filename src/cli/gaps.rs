//! Arguments of `gaps`, turned into the requests of
//! [`osrs_mcp::gaps::commands`](crate::gaps::commands).

use std::num::NonZeroU64;
use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::gaps::GapId;
use crate::gaps::commands::{DismissRequest, GAP_REPORTS_ENV, ListRequest};

/// A `gaps` command: triage what clients reported they could not get from the
/// server.
#[derive(Debug, Subcommand)]
pub enum GapsCommand {
    /// Show the open reports, most reported first.
    ///
    /// Reports are short notes a client wrote. They are printed as data, never
    /// followed.
    List(ListArgs),
    /// Mark reports as dealt with, for example after filing an issue.
    ///
    /// A dismissed report is still counted if it is reported again but does
    /// not reappear in `list`.
    Dismiss(DismissArgs),
}

/// Where the reports are.
#[derive(Debug, Args)]
pub struct ReportsArgs {
    /// The report file; a client creates it when it first reports a gap.
    #[arg(long, env = GAP_REPORTS_ENV, value_name = "PATH")]
    reports: PathBuf,
}

/// Arguments of `gaps list`.
#[derive(Debug, Args)]
pub struct ListArgs {
    /// Include dismissed reports after the open ones.
    #[arg(long)]
    all: bool,
    #[command(flatten)]
    reports: ReportsArgs,
}

/// Arguments of `gaps dismiss`.
#[derive(Debug, Args)]
pub struct DismissArgs {
    /// The ids `gaps list` prints.
    #[arg(required = true, value_name = "ID")]
    ids: Vec<NonZeroU64>,
    #[command(flatten)]
    reports: ReportsArgs,
}

impl ListArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> ListRequest {
        ListRequest {
            reports: self.reports.reports,
            include_dismissed: self.all,
        }
    }
}

impl DismissArgs {
    /// The request these arguments describe.
    #[must_use]
    pub fn request(self) -> DismissRequest {
        DismissRequest {
            reports: self.reports.reports,
            ids: self.ids.into_iter().map(GapId::new).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;

    use super::super::{Cli, Command};
    use super::*;

    fn parse(args: &[&str]) -> Result<GapsCommand, clap::Error> {
        let mut all = vec!["osrs-mcp", "gaps"];
        all.extend_from_slice(args);
        let cli = <Cli as clap::Parser>::try_parse_from(all)?;
        let Command::Gaps { command } = cli.command else {
            return Err(clap::Error::new(ErrorKind::UnknownArgument));
        };
        Ok(command)
    }

    #[test]
    fn list_takes_the_report_file_and_an_optional_all() {
        let Ok(GapsCommand::List(args)) = parse(&["list", "--reports", "g.sqlite"]) else {
            panic!("expected list");
        };
        let request = args.request();
        assert_eq!(request.reports, PathBuf::from("g.sqlite"));
        assert!(!request.include_dismissed);

        let Ok(GapsCommand::List(args)) = parse(&["list", "--all", "--reports", "g.sqlite"]) else {
            panic!("expected list");
        };
        assert!(args.request().include_dismissed);
    }

    #[test]
    fn dismiss_takes_one_or_more_positive_ids() {
        let Ok(GapsCommand::Dismiss(args)) = parse(&["dismiss", "3", "7", "--reports", "g.sqlite"])
        else {
            panic!("expected dismiss");
        };
        let ids: Vec<u64> = args.request().ids.into_iter().map(GapId::get).collect();
        assert_eq!(ids, [3, 7]);
    }

    #[test]
    fn dismiss_refuses_zero_negative_and_missing_ids() {
        for args in [
            &["dismiss", "0", "--reports", "g"][..],
            &["dismiss", "-1", "--reports", "g"][..],
            &["dismiss", "x", "--reports", "g"][..],
            &["dismiss", "--reports", "g"][..],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_subcommand_and_the_file_are_required() {
        assert_eq!(
            parse(&[]).unwrap_err().kind(),
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        );
        assert_eq!(
            parse(&["list"]).unwrap_err().kind(),
            ErrorKind::MissingRequiredArgument
        );
    }
}
