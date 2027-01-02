//! Command-line entry point.
//!
//! Stdout is reserved for program output and MCP protocol traffic; usage and
//! diagnostics go to stderr. In particular `serve` must never write anything
//! but protocol messages to stdout.

use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;
use osrs_mcp::BuildInfo;
use osrs_mcp::gaps::commands as gap_commands;
use osrs_mcp::metrics;
use osrs_mcp::settings;
use osrs_mcp::wiki::commands::{self, CommandError};
use osrs_mcp::wiki::queue_commands;

use osrs_mcp::cli::{
    self, Cli, Command, EvalOutput, GapsCommand, MetricsCommand, QueueCommand, WikiCommand,
};

/// Exit code for incorrect command-line usage, which is also what the parser
/// reports for its own errors.
const USAGE_ERROR: u8 = 2;

fn main() -> ExitCode {
    let info = osrs_mcp::build_info();

    // `args_os` rather than `args`: the latter panics on non-Unicode input.
    let cli = match Cli::try_parse_from(std::env::args_os()) {
        Ok(cli) => cli,
        Err(error) => {
            // Best effort: there is nowhere left to report a failure to write.
            let _ = error.print();
            return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(USAGE_ERROR));
        }
    };
    match cli.command {
        Command::Serve => run_server(info),
        Command::Wiki { command } => run_wiki(command),
        Command::Metrics { command } => run_metrics(command),
        Command::Gaps { command } => run_gaps(command),
    }
}

/// Renders an error followed by its chain of causes, for example
/// `MCP initialization failed: connection closed`.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text.push_str(": ");
        text.push_str(&next.to_string());
        cause = next.source();
    }
    text
}

/// Runs the MCP server on stdio, reporting progress and failures on stderr.
fn run_server(info: BuildInfo) -> ExitCode {
    let mut stderr = io::stderr().lock();
    // Best effort: diagnostics must never take the server down.
    let _ = writeln!(
        stderr,
        "{} {} serving MCP on stdio",
        info.name, info.version
    );

    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("failed to start async runtime: {error}"))
        .and_then(|runtime| {
            runtime
                .block_on(osrs_mcp::mcp::serve_stdio())
                .map_err(|error| describe(&error))
        });

    match result {
        Ok(()) => {
            let _ = writeln!(stderr, "{} stopped: client disconnected", info.name);
            ExitCode::SUCCESS
        }
        Err(message) => {
            let _ = writeln!(stderr, "{} failed: {message}", info.name);
            ExitCode::FAILURE
        }
    }
}

/// Runs a Wiki command: the result goes to stdout, failures to stderr.
fn run_wiki(command: WikiCommand) -> ExitCode {
    match command {
        WikiCommand::Import(args) => {
            finish(commands::import(&args.request()).map(|report| cli::render::import(&report)))
        }
        WikiCommand::Search(args) => match args.request() {
            Ok(request) => {
                finish(commands::search(&request).map(|report| cli::render::search(&report)))
            }
            Err(error) => {
                let _ = writeln!(io::stderr().lock(), "osrs-mcp: {error}");
                ExitCode::from(USAGE_ERROR)
            }
        },
        WikiCommand::Eval(args) => {
            let output = args.output();
            match args.request() {
                Ok(request) => finish(commands::evaluate(&request).map(|report| match output {
                    EvalOutput::Report => cli::render::eval(&report),
                    EvalOutput::MissingTitles => cli::render::missing_titles(&report),
                })),
                Err(error) => {
                    let _ = writeln!(io::stderr().lock(), "osrs-mcp: {error}");
                    ExitCode::from(USAGE_ERROR)
                }
            }
        }
        WikiCommand::Queue { command } => run_queue(command),
        WikiCommand::Page(args) => match commands::page(&args.request()) {
            Ok(report) => match cli::render::page(&report) {
                Ok(text) => print(&text),
                Err(message) => {
                    let _ = writeln!(io::stderr().lock(), "osrs-mcp: {message}");
                    ExitCode::FAILURE
                }
            },
            Err(error) => failure(&error),
        },
    }
}

fn run_metrics(command: MetricsCommand) -> ExitCode {
    let Some(path) = settings::metrics::default_path() else {
        return report_failure(&io::Error::other("metrics home directory unavailable"));
    };
    let result = match command {
        MetricsCommand::Summary { since } => {
            metrics::summary(&path, std::time::SystemTime::now(), since)
                .map(|rows| cli::render::metrics(since, &rows))
        }
        MetricsCommand::Clear => {
            metrics::clear(&path).map(|()| "Local metrics cleared.\n".to_owned())
        }
    };
    match result {
        Ok(text) => print(&text),
        Err(error) => {
            // Only the top-level diagnostic is safe to display for local metrics.
            let _ = writeln!(io::stderr().lock(), "osrs-mcp: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs a gaps command: the result goes to stdout, failures to stderr.
fn run_gaps(command: GapsCommand) -> ExitCode {
    use cli::render::gaps as render;

    let result = match command {
        GapsCommand::List(args) => {
            gap_commands::list(&args.request()).map(|gaps| render::list(&gaps))
        }
        GapsCommand::Dismiss(args) => {
            let request = args.request();
            gap_commands::dismiss(&request).map(|()| render::dismissed(&request.ids))
        }
    };
    match result {
        Ok(text) => print(&text),
        Err(error) => report_failure(&error),
    }
}

/// Runs a queue command: the result goes to stdout, failures to stderr.
fn run_queue(command: QueueCommand) -> ExitCode {
    use cli::render::queue as render;

    let result = match command {
        QueueCommand::Add(args) => {
            queue_commands::add(&args.request()).map(|change| render::added(&change))
        }
        QueueCommand::Refresh(args) => {
            queue_commands::refresh(&args.request()).map(|change| render::refreshed(&change))
        }
        QueueCommand::Dismiss(args) => {
            queue_commands::dismiss(&args.request()).map(|change| render::dismissed(&change))
        }
        QueueCommand::List(args) => {
            let include_closed = args.include_closed();
            queue_commands::list(&args.request(), include_closed)
                .map(|listing| render::list(&listing))
        }
        QueueCommand::Titles(args) => {
            queue_commands::export_titles(&args.request()).map(|titles| render::titles(&titles))
        }
        QueueCommand::Reconcile(args) => {
            queue_commands::reconcile(&args.request()).map(|report| render::reconcile(&report))
        }
    };
    match result {
        Ok(text) => print(&text),
        Err(error) => report_failure(&error),
    }
}

/// Prints a successful result, or reports the failure.
fn finish(result: Result<String, CommandError>) -> ExitCode {
    match result {
        Ok(text) => print(&text),
        Err(error) => failure(&error),
    }
}

fn print(text: &str) -> ExitCode {
    match io::stdout().lock().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn failure(error: &CommandError) -> ExitCode {
    report_failure(error)
}

fn report_failure(error: &dyn std::error::Error) -> ExitCode {
    // Best effort: there is nowhere left to report a failure to write.
    let _ = writeln!(io::stderr().lock(), "osrs-mcp: {}", describe(error));
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_appends_the_cause_of_a_serve_error() {
        let error =
            osrs_mcp::mcp::ServeError::Initialize(Box::new(io::Error::other("pipe closed")));
        assert_eq!(describe(&error), "MCP initialization failed: pipe closed");
    }

    #[test]
    fn describe_appends_the_cause_of_a_command_error_without_a_path() {
        let error = CommandError::ExportFile(io::Error::other("os says /secret/path"));
        assert_eq!(
            describe(&error),
            "the export file could not be opened: os says /secret/path"
        );
    }
}
