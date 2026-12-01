//! The `wiki queue` commands through the built binary: record requests,
//! print the titles to export, import them by hand and reconcile. Everything
//! is local, with synthetic pages.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";

fn export_xml(pages: &[(u64, &str, u64, Option<&str>)]) -> String {
    let mut body = String::new();
    for (id, title, revision, redirect) in pages {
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
    fn new() -> Self {
        Self {
            directory: TempDir::new().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn run(args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
            .args(args)
            .env_remove("OSRS_MCP_WIKI_DB")
            .env_remove("OSRS_MCP_WIKI_QUEUE")
            .output()
            .expect("binary runs")
    }

    fn import(&self, pages: &[(u64, &str, u64, Option<&str>)]) {
        let export = self.path("export.xml");
        fs::write(&export, export_xml(pages)).unwrap();
        let output = Self::run(&[
            "wiki",
            "import",
            export.to_str().unwrap(),
            "--db",
            self.path("wiki.sqlite").to_str().unwrap(),
        ]);
        assert!(output.status.success(), "{output:?}");
    }

    fn queue(&self, args: &[&str]) -> Output {
        let queue = self.path("queue.sqlite");
        let database = self.path("wiki.sqlite");
        let mut all = vec!["wiki", "queue"];
        all.extend_from_slice(args);
        all.extend(["--queue", queue.to_str().unwrap()]);
        all.extend(["--db", database.to_str().unwrap()]);
        Self::run(&all)
    }
}

fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    assert!(!output.status.success());
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn requests_are_recorded_exported_by_hand_imported_and_reconciled() {
    let workspace = Workspace::new();
    workspace.import(&[(1, "Axe", 10, None), (2, "Hatchet", 20, Some("Hand axe"))]);

    let added = workspace.queue(&[
        "add",
        "fairy_rings",
        "Hatchet",
        "Bank",
        "--reason",
        "fast travel",
        "--priority",
        "5",
    ]);
    assert_eq!(
        stdout(&added),
        "Requested 3 pages for Example Wiki:\n  Fairy rings\n  Hatchet\n  Bank\n"
    );
    workspace.queue(&["add", "Bank", "--reason", "banking"]);

    // Paste-ready: titles only, most urgent first.
    assert_eq!(
        stdout(&workspace.queue(&["titles"])),
        "Bank\nFairy rings\nHatchet\n"
    );

    // The redirect's destination replaces the redirect in the list.
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Hatchet -> Hand axe"), "{reconciled}");
    assert_eq!(
        stdout(&workspace.queue(&["titles"])),
        "Bank\nFairy rings\nHand axe\n"
    );

    // A person exports those pages and imports the file.
    workspace.import(&[
        (3, "Fairy rings", 30, None),
        (4, "Hand axe", 40, None),
        (5, "Bank", 50, None),
    ]);
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 3"), "{reconciled}");
    assert!(reconciled.contains("Still to export: 0"), "{reconciled}");
    assert_eq!(stdout(&workspace.queue(&["titles"])), "");

    let listing = stdout(&workspace.queue(&["list", "--all"]));
    assert!(listing.contains("3 requests for Example Wiki"), "{listing}");
    assert!(listing.contains("satisfied by revision 50"), "{listing}");
    assert!(listing.contains("reason: banking"), "{listing}");
    assert_eq!(
        stdout(&workspace.queue(&["list"])),
        "No requests.\n",
        "closed requests are hidden unless asked for"
    );
}

#[test]
fn a_refresh_and_a_dismissal_change_what_is_to_be_exported() {
    let workspace = Workspace::new();
    workspace.import(&[(1, "Axe", 10, None)]);
    workspace.queue(&["add", "Bank", "Mace", "--reason", "wanted"]);

    let refreshed = stdout(&workspace.queue(&["refresh", "axe", "--reason", "stale"]));
    assert!(refreshed.starts_with("Requested a newer revision of 1 page"));
    let dismissed = stdout(&workspace.queue(&["dismiss", "Mace"]));
    assert!(dismissed.starts_with("Dismissed 1 request"));
    assert_eq!(stdout(&workspace.queue(&["titles"])), "Axe\nBank\n");

    workspace.import(&[(1, "Axe", 11, None)]);
    stdout(&workspace.queue(&["reconcile"]));
    assert_eq!(stdout(&workspace.queue(&["titles"])), "Bank\n");
}

#[test]
fn reading_commands_never_create_the_queue_and_failures_name_no_title() {
    let workspace = Workspace::new();
    workspace.import(&[(1, "Axe", 10, None)]);

    for command in ["list", "titles", "reconcile"] {
        let message = stderr(&workspace.queue(&[command]));
        assert!(message.contains("queue file does not exist"), "{message}");
    }
    assert!(!workspace.path("queue.sqlite").exists());

    let refused = stderr(&workspace.queue(&["add", "Secret[title]", "--reason", "private"]));
    assert!(
        !refused.contains("Secret") && !refused.contains("private"),
        "{refused}"
    );
    assert!(!workspace.path("queue.sqlite").exists());
}

#[test]
fn the_queue_file_comes_from_the_environment_when_not_given() {
    let workspace = Workspace::new();
    workspace.import(&[(1, "Axe", 10, None)]);
    let queue = workspace.path("queue.sqlite");
    let database = workspace.path("wiki.sqlite");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
            .args(["wiki", "queue"])
            .args(args)
            .env("OSRS_MCP_WIKI_QUEUE", &queue)
            .env("OSRS_MCP_WIKI_DB", &database)
            .output()
            .unwrap()
    };
    stdout(&run(&["add", "Bank", "--reason", "wanted"]));
    assert_eq!(stdout(&run(&["titles"])), "Bank\n");
    assert!(Path::new(&queue).is_file());
}

#[test]
fn refreshing_an_alias_exports_its_destination_until_a_newer_target_is_imported() {
    let workspace = Workspace::new();
    workspace.import(&[(1, "Target", 10, None), (2, "Alias", 20, Some("Target"))]);

    // The first request against the corpus may be a refresh; it creates the queue.
    assert!(!workspace.path("queue.sqlite").exists());
    let refreshed = stdout(&workspace.queue(&["refresh", "alias", "--reason", "stale"]));
    assert!(refreshed.starts_with("Requested a newer revision of 1 page"));
    assert!(workspace.path("queue.sqlite").is_file());

    // Each command below is a new process reading the queue file from disk.
    let printed = stdout(&workspace.queue(&["titles"]));
    assert_eq!(
        printed, "Target\n",
        "the alias asks for the page it leads to"
    );
    let listing = stdout(&workspace.queue(&["list"]));
    assert!(
        listing.contains("redirect destination \"Target\" must be newer than revision 10"),
        "{listing}"
    );

    // Importing only the alias, even at a newer revision, does not settle it.
    workspace.import(&[(2, "Alias", 21, Some("Target"))]);
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 0"), "{reconciled}");
    assert_eq!(stdout(&workspace.queue(&["titles"])), printed);

    // A person exports exactly the titles that were printed, and the wiki has a
    // strictly newer revision of each. The same revision would not count.
    let page_id = |title: &str| match title {
        "Target" => 1,
        other => panic!("the command printed an unexpected title: {other}"),
    };
    let export = |revision: u64| -> Vec<(u64, &str, u64, Option<&str>)> {
        printed
            .lines()
            .map(|title| (page_id(title), title, revision, None))
            .collect()
    };
    workspace.import(&export(10));
    let same = stdout(&workspace.queue(&["reconcile"]));
    assert!(same.contains("Satisfied: 0"), "{same}");
    assert_eq!(stdout(&workspace.queue(&["titles"])), printed);

    workspace.import(&export(11));
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 1\n  Alias"), "{reconciled}");
    assert_eq!(stdout(&workspace.queue(&["titles"])), "");
    let closed = stdout(&workspace.queue(&["list", "--all"]));
    assert!(closed.contains("satisfied by revision 11"), "{closed}");
}

#[test]
fn a_redirect_that_moves_to_another_page_does_not_satisfy_a_refresh_of_the_old_one() {
    let workspace = Workspace::new();
    workspace.import(&[(1, "A", 10, None), (2, "Alias", 20, Some("A"))]);
    stdout(&workspace.queue(&["refresh", "Alias", "--reason", "stale"]));
    let printed = stdout(&workspace.queue(&["titles"]));
    assert_eq!(printed, "A\n");

    // The wiki moves the alias to B, and B's revision is far higher than A's.
    // A itself is not touched.
    workspace.import(&[(2, "Alias", 21, Some("B")), (3, "B", 500, None)]);
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 0"), "{reconciled}");
    assert!(reconciled.contains("Still to export: 1"), "{reconciled}");
    assert_eq!(
        stdout(&workspace.queue(&["titles"])),
        printed,
        "the request is still for a newer A"
    );
    let listing = stdout(&workspace.queue(&["list"]));
    assert!(
        listing.contains("redirect destination \"A\" must be newer than revision 10"),
        "{listing}"
    );

    // A newer A, exported from the printed title, settles it even though the
    // alias no longer leads there.
    let page_id = |title: &str| match title {
        "A" => 1,
        other => panic!("the command printed an unexpected title: {other}"),
    };
    let export: Vec<(u64, &str, u64, Option<&str>)> = printed
        .lines()
        .map(|title| (page_id(title), title, 11, None))
        .collect();
    workspace.import(&export);
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 1\n  Alias"), "{reconciled}");
    assert_eq!(stdout(&workspace.queue(&["titles"])), "");
    let closed = stdout(&workspace.queue(&["list", "--all"]));
    assert!(closed.contains("satisfied by revision 11"), "{closed}");
}

#[test]
fn an_ordinary_request_follows_a_chain_of_missing_redirect_destinations() {
    let workspace = Workspace::new();
    // Alias leads to A, which has not been imported. Each import below is a
    // separate file built from the title the previous command printed.
    workspace.import(&[(2, "Alias", 20, Some("A"))]);
    stdout(&workspace.queue(&["add", "Alias", "--reason", "needed"]));

    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 0"), "{reconciled}");
    let first = stdout(&workspace.queue(&["titles"]));
    assert_eq!(first, "A\n");

    // A arrives, but it is itself a redirect, to a B that is missing.
    let id = |title: &str| match title {
        "A" => 1,
        "B" => 3,
        other => panic!("the command printed an unexpected title: {other}"),
    };
    let redirect_to = |target: &'static str| -> Vec<(u64, &str, u64, Option<&str>)> {
        first
            .lines()
            .map(|title| (id(title), title, 30, Some(target)))
            .collect()
    };
    workspace.import(&redirect_to("B"));
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 0"), "{reconciled}");
    assert!(reconciled.contains("Alias -> B"), "{reconciled}");
    let second = stdout(&workspace.queue(&["titles"]));
    assert_eq!(
        second, "B\n",
        "the request moved on to the next missing page"
    );
    let listing = stdout(&workspace.queue(&["list"]));
    assert!(
        listing.contains("redirect destination \"B\" is not imported"),
        "{listing}"
    );

    // B arrives as an article: the chain reaches usable content.
    let articles: Vec<(u64, &str, u64, Option<&str>)> = second
        .lines()
        .map(|title| (id(title), title, 40, None))
        .collect();
    workspace.import(&articles);
    let reconciled = stdout(&workspace.queue(&["reconcile"]));
    assert!(reconciled.contains("Satisfied: 1\n  Alias"), "{reconciled}");
    assert_eq!(stdout(&workspace.queue(&["titles"])), "");
    let closed = stdout(&workspace.queue(&["list", "--all"]));
    assert!(closed.contains("satisfied by revision 40"), "{closed}");
}
