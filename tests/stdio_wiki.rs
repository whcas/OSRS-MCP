//! End-to-end check of the Wiki tools through the built binary over stdio, as
//! an MCP client would use them: import a synthetic export with `osrs-mcp wiki
//! import`, serve it with `osrs-mcp serve`, then go from a `wiki_search` hit to
//! the hit's section in `wiki_page` and read the cited text, by default, with an
//! explicit affirmative setting and with excerpts disabled. The
//! request queue is checked the same way: a request made with the command line
//! is listed by `wiki_requests`, settles once its page is imported and
//! reconciled, and the page is then read through `wiki_page`.
//!
//! It uses no network and no real Wiki content.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(20);
const MARKER: &str = "UNIQUE-MARKER-5e7b";
const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";

fn export_xml() -> String {
    let text = format!(
        "The lamp room.\n\n== Lamps ==\nThe brass lantern {MARKER} hangs by the door.\n\n\
         == Oil ==\nOil is kept in the cellar."
    );
    format!(
        "<mediawiki xmlns=\"{NAMESPACE}\" version=\"0.11\" xml:lang=\"en\">\
         <siteinfo><sitename>Example Wiki</sitename><dbname>examplewiki</dbname>\
         <base>https://wiki.example/w/Main_Page</base><generator>MediaWiki 1.45.3</generator>\
         <case>first-letter</case><namespaces><namespace key=\"0\" case=\"first-letter\" />\
         </namespaces></siteinfo><page><title>Lamp room</title><ns>0</ns><id>7</id><revision>\
         <id>70</id><timestamp>2026-03-04T05:06:07Z</timestamp><model>wikitext</model>\
         <format>text/x-wiki</format><text bytes=\"{}\" xml:space=\"preserve\">{text}</text>\
         </revision></page></mediawiki>",
        text.len()
    )
}

/// A running server, killed on drop so a failing test cannot leak it.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    seen: Vec<String>,
}

impl Server {
    fn start(database: &Path, excerpts: Option<&str>) -> Self {
        Self::spawn(database, None, excerpts, None)
    }

    fn start_with_queue(database: &Path, queue: &Path, excerpts: Option<&str>) -> Self {
        Self::spawn(database, Some(queue), excerpts, None)
    }

    fn start_with_queue_writes(database: &Path, queue: &Path, writes: &str) -> Self {
        Self::spawn(database, Some(queue), None, Some(writes))
    }

    fn spawn(
        database: &Path,
        queue: Option<&Path>,
        excerpts: Option<&str>,
        queue_writes: Option<&str>,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"));
        command
            .arg("serve")
            .env("OSRS_MCP_METRICS", "0")
            .env_remove("OSRS_MCP_GAP_REPORTS")
            .env_remove("OSRS_MCP_GAP_REPORT_WRITES")
            .env("OSRS_MCP_WIKI_DB", database)
            .env_remove("OSRS_MCP_WIKI_QUEUE")
            .env_remove("OSRS_MCP_WIKI_EXCERPTS")
            .env_remove("OSRS_MCP_WIKI_QUEUE_WRITES")
            .env_remove("OSRS_MCP_GAP_REPORT_WRITES")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(queue) = queue {
            command.env("OSRS_MCP_WIKI_QUEUE", queue);
        }
        if let Some(value) = excerpts {
            command.env("OSRS_MCP_WIKI_EXCERPTS", value);
        }
        if let Some(value) = queue_writes {
            command.env("OSRS_MCP_WIKI_QUEUE_WRITES", value);
        }
        let mut child = command.spawn().expect("binary should start");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("piped stdout");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
            seen: Vec::new(),
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{message}").expect("write request");
        stdin.flush().expect("flush request");
    }

    /// Sends a request and returns the raw response line and its JSON.
    fn request(&mut self, id: u64, method: &str, params: &Value) -> (String, Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let line = self.lines.recv_timeout(TIMEOUT).expect("server answers");
        self.seen.push(line.clone());
        let message: Value = serde_json::from_str(&line).expect("stdout is JSON");
        assert_eq!(message["jsonrpc"], "2.0");
        assert_eq!(message["id"], id);
        (line, message)
    }

    fn call(&mut self, id: u64, tool: &str, arguments: &Value) -> (String, Value) {
        let (line, message) = self.request(
            id,
            "tools/call",
            &json!({"name": tool, "arguments": arguments}),
        );
        assert_eq!(message["result"]["isError"], false, "{line}");
        let structured = message["result"]["structuredContent"].clone();
        (line, structured)
    }

    /// Calls a tool that is expected to fail and returns its failure JSON.
    fn call_failing(&mut self, id: u64, tool: &str, arguments: &Value) -> Value {
        let (line, message) = self.request(
            id,
            "tools/call",
            &json!({"name": tool, "arguments": arguments}),
        );
        assert_eq!(message["result"]["isError"], true, "{line}");
        let text = message["result"]["content"][0]["text"]
            .as_str()
            .expect("an error result carries text");
        serde_json::from_str(text).expect("the failure is JSON")
    }

    fn initialise(&mut self) {
        self.request(
            1,
            "initialize",
            &json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "smoke", "version": "0"}
            }),
        );
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    }

    fn finish(mut self) -> Vec<String> {
        drop(self.stdin.take());
        let status = self.child.wait().expect("server exits");
        assert!(status.success(), "{status}");
        std::mem::take(&mut self.seen)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn import(directory: &Path) -> std::path::PathBuf {
    let export = directory.join("export.xml");
    fs::write(&export, export_xml()).unwrap();
    let database = directory.join("wiki.sqlite");
    let output = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
        .args(["wiki", "import"])
        .arg(&export)
        .arg("--db")
        .arg(&database)
        .env_remove("OSRS_MCP_WIKI_DB")
        .output()
        .expect("import runs");
    assert!(output.status.success(), "{output:?}");
    database
}

/// Search, then read the hit's own section, and return the raw stdout lines.
fn search_then_read_section(
    database: &Path,
    excerpts: Option<&str>,
) -> (Value, Value, Vec<String>) {
    let mut server = Server::start(database, excerpts);
    server.initialise();

    let (_, search) = server.call(2, "wiki_search", &json!({"query": "brass lantern"}));
    let hit = search["hits"][0].clone();
    assert_eq!(hit["title"], "Lamp room");
    assert_eq!(hit["section_path"], json!(["Lamps"]));

    // The hit, as it came, selects its section.
    let (_, page) = server.call(
        3,
        "wiki_page",
        &json!({"title": hit["title"], "section": hit}),
    );
    let lines = server.finish();
    (search, page, lines)
}

#[test]
fn from_a_search_hit_to_the_cited_section_with_excerpts_explicitly_disabled() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let (search, page, lines) = search_then_read_section(&database, Some("0"));

    assert_eq!(search["excerpts"], "withheld");
    assert!(search["hits"][0].get("excerpt").is_none());
    assert_eq!(page["excerpts"], "withheld");
    assert_eq!(page["selection"], "section");
    assert_eq!(page["total_chunks"], 1);
    assert_eq!(page["chunks"][0]["section_path"], json!(["Lamps"]));
    assert!(page["chunks"][0].get("text").is_none());
    assert_eq!(page["citation"]["page_id"], 7);
    assert_eq!(page["citation"]["revision_id"], 70);
    assert_eq!(
        page["citation"]["revision_url"],
        "https://wiki.example/w/Special:Redirect/revision/70"
    );
    // Nothing the server wrote to stdout carries the passage.
    for line in &lines {
        assert!(!line.contains(MARKER), "{line}");
        assert!(!line.contains("hangs by the door"), "{line}");
    }
}

#[test]
fn from_a_search_hit_to_the_cited_section_with_excerpts_by_default_and_when_enabled() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    for setting in [None, Some("1")] {
        let (search, page, lines) = search_then_read_section(&database, setting);
        for response in [&search, &page] {
            assert!(
                response["content_notice"]
                    .as_str()
                    .unwrap()
                    .contains("untrusted")
            );
            assert_eq!(response["licence"]["terms_verified"], false);
            assert!(
                response["licence"]["guidance"]
                    .as_str()
                    .unwrap()
                    .contains("revision link")
            );
        }
        assert_eq!(search["hits"][0]["citation"]["revision_id"], 70);

        assert_eq!(search["excerpts"], "included");
        assert!(
            search["hits"][0]["excerpt"]
                .as_str()
                .unwrap()
                .contains(MARKER)
        );
        assert_eq!(page["excerpts"], "included");
        assert_eq!(page["total_chunks"], 1);
        let text = page["chunks"][0]["text"].as_str().unwrap();
        assert!(text.contains(MARKER), "{text}");
        assert!(
            !text.contains("cellar"),
            "only the hit's own section: {text}"
        );
        assert_eq!(page["citation"]["revision_id"], 70);
        // The passage is in the structured content and its text copy.
        let page_line = &lines[2];
        assert_eq!(page_line.matches(MARKER).count(), 2, "{page_line}");
    }
}

#[test]
fn a_value_that_is_not_a_true_setting_leaves_excerpts_off() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    for value in ["false", "off", "", "maybe"] {
        let (search, page, lines) = search_then_read_section(&database, Some(value));
        assert_eq!(search["excerpts"], "withheld", "{value:?}");
        assert_eq!(page["excerpts"], "withheld", "{value:?}");
        assert!(lines.iter().all(|line| !line.contains(MARKER)), "{value:?}");
    }
}

/// One synthetic page: id, title, revision and text.
type Page<'a> = (u64, &'a str, u64, String);

fn pages_xml(pages: &[Page<'_>]) -> String {
    let mut body = String::new();
    for (id, title, revision, text) in pages {
        let _ = write!(
            body,
            "<page><title>{title}</title><ns>0</ns><id>{id}</id><revision><id>{revision}</id>\
             <timestamp>2026-03-04T05:06:07Z</timestamp><model>wikitext</model>\
             <format>text/x-wiki</format><text bytes=\"{}\" xml:space=\"preserve\">{text}</text>\
             </revision></page>",
            text.len()
        );
    }
    format!(
        "<mediawiki xmlns=\"{NAMESPACE}\" version=\"0.11\" xml:lang=\"en\">\
         <siteinfo><sitename>Example Wiki</sitename><dbname>examplewiki</dbname>\
         <base>https://wiki.example/w/Main_Page</base><generator>MediaWiki 1.45.3</generator>\
         <case>first-letter</case><namespaces><namespace key=\"0\" case=\"first-letter\" />\
         </namespaces></siteinfo>{body}</mediawiki>"
    )
}

fn import_pages(directory: &Path, database: &Path, pages: &[Page<'_>]) {
    let export = directory.join("more.xml");
    fs::write(&export, pages_xml(pages)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
        .args(["wiki", "import"])
        .arg(&export)
        .arg("--db")
        .arg(database)
        .env_remove("OSRS_MCP_WIKI_DB")
        .output()
        .expect("import runs");
    assert!(output.status.success(), "{output:?}");
}

/// Runs `osrs-mcp wiki queue <args>` against a queue and a database and
/// returns its stdout.
fn queue_cli(args: &[&str], queue: &Path, database: &Path) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
        .args(["wiki", "queue"])
        .args(args)
        .arg("--queue")
        .arg(queue)
        .arg("--db")
        .arg(database)
        .env_remove("OSRS_MCP_WIKI_DB")
        .env_remove("OSRS_MCP_WIKI_QUEUE")
        .output()
        .expect("queue command runs");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_requested_page_is_listed_imported_reconciled_and_then_read() {
    const OIL_MARKER: &str = "OIL-LAMP-MARKER-31c4";
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let queue = directory.path().join("queue.sqlite");

    // The page is missing; a person records the request with the command line.
    queue_cli(
        &["add", "oil_lamp", "--reason", "lighting", "--priority", "3"],
        &queue,
        &database,
    );
    let before = fs::read(&queue).unwrap();

    let mut server = Server::start_with_queue(&database, &queue, Some("1"));
    server.initialise();

    let missing = server.call_failing(2, "wiki_page", &json!({"title": "Oil lamp"}));
    assert_eq!(missing["status"], "page_not_imported");

    let (_, waiting) = server.call(3, "wiki_requests", &json!({}));
    assert_eq!(waiting["queue_state"], "outstanding");
    assert_eq!(waiting["outstanding_total"], 1);
    assert_eq!(waiting["truncated"], false);
    assert_eq!(waiting["source"]["site_name"], "Example Wiki");
    let printed = waiting["paste_text"].as_str().unwrap().to_owned();
    assert_eq!(printed, "Oil lamp\n");
    assert_eq!(waiting["pages"][0]["kind"], "missing_page");
    assert_eq!(waiting["pages"][0]["priority"], 3);
    assert_eq!(waiting["pages"][0]["reasons"], json!(["lighting"]));
    assert_eq!(
        fs::read(&queue).unwrap(),
        before,
        "reading the queue through MCP does not change it"
    );

    // A person exports exactly the printed titles and imports the file; the
    // already running server sees it on its next read.
    let pages: Vec<Page<'_>> = printed
        .lines()
        .map(|title| (8, title, 80, format!("A lit lamp {OIL_MARKER}.")))
        .collect();
    import_pages(directory.path(), &database, &pages);
    let still_listed = server.call(4, "wiki_requests", &json!({})).1;
    assert_eq!(
        still_listed["paste_text"], "Oil lamp\n",
        "importing alone does not settle a request"
    );

    let reconciled = queue_cli(&["reconcile"], &queue, &database);
    assert!(reconciled.contains("Satisfied: 1"), "{reconciled}");

    let (_, done) = server.call(5, "wiki_requests", &json!({}));
    assert_eq!(done["queue_state"], "nothing_outstanding");
    assert_eq!(done["outstanding_total"], 0);
    assert_eq!(done["truncated"], false);
    assert_eq!(done["paste_text"], "");
    assert_eq!(done["pages"], json!([]));

    let (_, page) = server.call(6, "wiki_page", &json!({"title": "Oil lamp"}));
    assert_eq!(page["title"], "Oil lamp");
    assert_eq!(page["citation"]["page_id"], 8);
    assert_eq!(page["citation"]["revision_id"], 80);
    assert!(
        page["chunks"][0]["text"]
            .as_str()
            .unwrap()
            .contains(OIL_MARKER),
        "{page}"
    );
    server.finish();
}

/// The tool names a server lists, from a `tools/list` response.
fn listed_tools(server: &mut Server, id: u64) -> Vec<String> {
    let (_, message) = server.request(id, "tools/list", &json!({}));
    message["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_owned())
        .collect()
}

#[test]
fn false_or_invalid_settings_disable_the_request_tool() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let queue = directory.path().join("queue.sqlite");

    for value in ["0", "false", "off", "", "maybe"] {
        let mut server = Server::start_with_queue_writes(&database, &queue, value);
        server.initialise();
        assert!(
            !listed_tools(&mut server, 2).contains(&"request_wiki_pages".to_owned()),
            "{value:?}"
        );
        let (_, info) = server.call(3, "server_info", &json!({}));
        assert_eq!(info["read_only"], true, "{value:?}");
        assert_eq!(info["write_tools"], json!([]));
        server.finish();
    }
    assert!(!queue.exists(), "a server with writes off creates no queue");
}

#[test]
fn a_page_is_requested_through_mcp_listed_imported_reconciled_and_then_read() {
    const OIL_MARKER: &str = "OIL-LAMP-MARKER-77d2";
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let queue = directory.path().join("queue.sqlite");

    let mut server = Server::start_with_queue(&database, &queue, None);
    server.initialise();
    assert!(listed_tools(&mut server, 2).contains(&"request_wiki_pages".to_owned()));
    let (_, info) = server.call(3, "server_info", &json!({}));
    assert_eq!(info["read_only"], false);
    assert_eq!(
        info["write_tools"],
        json!(["report_gap", "request_wiki_pages"])
    );

    // The page is missing, so the client asks for it.
    let missing = server.call_failing(4, "wiki_page", &json!({"title": "Oil lamp"}));
    assert_eq!(missing["status"], "page_not_imported");
    assert!(missing["hint"].as_str().unwrap().contains("missing_page"));
    let (_, requested) = server.call(
        5,
        "request_wiki_pages",
        &json!({"titles": ["oil_lamp"], "reason": "lighting", "priority": 3}),
    );
    assert_eq!(requested["requested"], json!(["Oil lamp"]));

    let (_, waiting) = server.call(6, "wiki_requests", &json!({}));
    let printed = waiting["paste_text"].as_str().unwrap().to_owned();
    assert_eq!(printed, "Oil lamp\n");
    assert_eq!(waiting["pages"][0]["priority"], 3);

    // A person exports exactly the printed titles by hand and imports the
    // file, then reconciles; the tool did none of that.
    let pages: Vec<Page<'_>> = printed
        .lines()
        .map(|title| (8, title, 80, format!("A lit lamp {OIL_MARKER}.")))
        .collect();
    import_pages(directory.path(), &database, &pages);
    assert_eq!(
        server.call(7, "wiki_requests", &json!({})).1["paste_text"],
        printed
    );
    let reconciled = queue_cli(&["reconcile"], &queue, &database);
    assert!(reconciled.contains("Satisfied: 1"), "{reconciled}");

    let (_, done) = server.call(8, "wiki_requests", &json!({}));
    assert_eq!(done["queue_state"], "nothing_outstanding");
    let (_, page) = server.call(9, "wiki_page", &json!({"title": "Oil lamp"}));
    assert_eq!(page["citation"]["revision_id"], 80);
    server.finish();
}

#[test]
fn a_long_queue_is_cut_and_says_so_while_an_empty_one_does_not() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let queue = directory.path().join("queue.sqlite");
    let titles: Vec<String> = (1..=30).map(|number| format!("Page {number:02}")).collect();
    let mut args = vec!["add"];
    args.extend(titles.iter().map(String::as_str));
    args.extend(["--reason", "bulk"]);
    queue_cli(&args, &queue, &database);

    let mut server = Server::start_with_queue(&database, &queue, None);
    server.initialise();

    let (_, cut) = server.call(2, "wiki_requests", &json!({}));
    assert_eq!(cut["queue_state"], "outstanding");
    assert_eq!(cut["outstanding_total"], 30);
    assert_eq!(cut["returned"], 20);
    assert_eq!(cut["truncated"], true);
    assert_eq!(cut["paste_text"].as_str().unwrap().lines().count(), 20);
    assert_eq!(cut["pages"][0]["title"], "Page 01");

    let (_, all) = server.call(3, "wiki_requests", &json!({"limit": 25}));
    assert_eq!(all["returned"], 25);
    assert_eq!(all["truncated"], true);

    let (_, few) = server.call(4, "wiki_requests", &json!({"limit": 2}));
    assert_eq!(few["paste_text"], "Page 01\nPage 02\n");
    assert_eq!(few["truncated"], true);

    // Dismiss everything: the queue is finished, not cut and not empty.
    let mut dismiss = vec!["dismiss"];
    dismiss.extend(titles.iter().map(String::as_str));
    queue_cli(&dismiss, &queue, &database);
    let (_, finished) = server.call(5, "wiki_requests", &json!({}));
    assert_eq!(finished["queue_state"], "nothing_outstanding");
    assert_eq!(finished["truncated"], false);
    assert_eq!(finished["outstanding_total"], 0);
    server.finish();
}

#[test]
fn an_unconfigured_or_missing_queue_is_a_failure_that_creates_nothing() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());

    let mut unconfigured = Server::start(&database, None);
    unconfigured.initialise();
    let failure = unconfigured.call_failing(2, "wiki_requests", &json!({}));
    assert_eq!(failure["status"], "queue_not_configured");
    unconfigured.finish();

    let queue = directory.path().join("absent.sqlite");
    let mut missing = Server::start_with_queue(&database, &queue, None);
    missing.initialise();
    let failure = missing.call_failing(2, "wiki_requests", &json!({}));
    assert_eq!(failure["status"], "queue_missing");
    missing.finish();
    assert!(!queue.exists(), "reading never creates the queue file");
}

#[test]
fn awkward_titles_and_notes_keep_the_listing_inside_its_size_bound_and_in_order() {
    const BUDGET: usize = 64_000;
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let queue = directory.path().join("queue.sqlite");

    // Multibyte characters, quotes and backslashes: all valid, and all grow
    // when JSON-escaped, which the text copy of the result does twice.
    let title = |number: usize| format!("\"Q{number:02}\" {}", "😀".repeat(55));
    let note = |tag: &str| format!("{tag}\"\\é😀{}", "\"\\😀é".repeat(30));
    let titles: Vec<String> = (1..=30).map(title).collect();
    for tag in ["a", "b"] {
        let reason = note(tag);
        let mut args = vec!["add"];
        args.extend(titles.iter().map(String::as_str));
        args.extend(["--reason", reason.as_str()]);
        queue_cli(&args, &queue, &database);
    }
    // The most urgent page is the last title alphabetically.
    let urgent = title(99);
    queue_cli(
        &["add", &urgent, "--reason", "urgent", "--priority", "9"],
        &queue,
        &database,
    );

    let mut server = Server::start_with_queue(&database, &queue, None);
    server.initialise();
    let (line, listing) = server.call(2, "wiki_requests", &json!({"limit": 25}));

    assert!(line.len() <= BUDGET, "{} bytes on the wire", line.len());
    assert_eq!(listing["outstanding_total"], 31);
    let returned = listing["returned"].as_u64().unwrap();
    assert!((1..=25).contains(&returned), "{returned}");
    assert_eq!(listing["truncated"], true, "31 pages wait");
    assert_eq!(
        listing["cut_for_size"],
        returned < 25,
        "cut for size exactly when fewer than the limit came back"
    );

    // Priority order, and every title complete in both forms.
    let mut expected = vec![urgent];
    expected.extend(titles.iter().cloned());
    expected.truncate(usize::try_from(returned).unwrap());
    let shown: Vec<&str> = listing["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|page| page["title"].as_str().unwrap())
        .collect();
    assert_eq!(shown, expected);
    let pasted: Vec<&str> = listing["paste_text"].as_str().unwrap().lines().collect();
    assert_eq!(pasted, expected);
    server.finish();
}
