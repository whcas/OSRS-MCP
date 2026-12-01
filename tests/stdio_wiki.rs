//! End-to-end check of the Wiki tools through the built binary over stdio, as
//! an MCP client would use them: import a synthetic export with `osrs-mcp wiki
//! import`, serve it with `osrs-mcp serve`, then go from a `wiki_search` hit to
//! the hit's section in `wiki_page` and read the cited text, once with only the
//! database configured (excerpts off) and once with excerpts turned on.
//!
//! It uses no network and no real Wiki content.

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
        let mut command = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"));
        command
            .arg("serve")
            .env("OSRS_MCP_WIKI_DB", database)
            .env_remove("OSRS_MCP_WIKI_EXCERPTS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(value) = excerpts {
            command.env("OSRS_MCP_WIKI_EXCERPTS", value);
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
fn from_a_search_hit_to_the_cited_section_with_excerpts_off_by_default() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let (search, page, lines) = search_then_read_section(&database, None);

    assert_eq!(search["excerpts"], "withheld");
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
fn from_a_search_hit_to_the_cited_section_with_excerpts_on() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    let (search, page, lines) = search_then_read_section(&database, Some("1"));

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

#[test]
fn a_value_that_is_not_a_true_setting_leaves_excerpts_off() {
    let directory = TempDir::new().unwrap();
    let database = import(directory.path());
    for value in ["0", "false", "off", "", "maybe"] {
        let (search, _, lines) = search_then_read_section(&database, Some(value));
        assert_eq!(search["excerpts"], "withheld", "{value:?}");
        assert!(lines.iter().all(|line| !line.contains(MARKER)), "{value:?}");
    }
}
