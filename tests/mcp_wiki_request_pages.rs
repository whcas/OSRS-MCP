//! In-process MCP tests for the opt-in `request_wiki_pages` tool: a real rmcp
//! client talks to the server over an in-memory pipe, with a database imported
//! from a small synthetic export and a queue file in a temporary directory.
//! No real Wiki content, network or local data is involved.
//!
//! They cover discovery with the setting off and on, the truth of the
//! annotations and `server_info`, invalid input, repeated requests, and that no
//! read-only tool changes the queue.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use osrs_mcp::mcp::OsrsMcpServer;
use osrs_mcp::wiki::commands::{ImportRequest, import};
use osrs_mcp::wiki::queue_commands::{
    DismissRequest, QueueTarget, ReadRequest, dismiss, export_titles, list,
};
use osrs_mcp::wiki::{ExcerptSetting, LocalWikiSource, QueueWriteSetting};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult, Tool},
    service::{RoleClient, RunningService},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::task::JoinHandle;

type Client = RunningService<RoleClient, ()>;

const TOOL: &str = "request_wiki_pages";
const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";

fn export_xml(site: &str, base: &str) -> String {
    let mut body = String::new();
    let text = "The workshop opens at dawn.\n\n== Tools ==\nA hammer hangs by the door.";
    let _ = write!(
        body,
        "<page><title>Workshop</title><ns>0</ns><id>1</id><revision><id>11</id>\
         <timestamp>2026-03-04T05:06:07Z</timestamp><model>wikitext</model>\
         <format>text/x-wiki</format><text bytes=\"{}\" xml:space=\"preserve\">{text}</text>\
         </revision></page>",
        text.len()
    );
    format!(
        "<mediawiki xmlns=\"{NAMESPACE}\" version=\"0.11\" xml:lang=\"en\">\
         <siteinfo><sitename>{site}</sitename><dbname>examplewiki</dbname>\
         <base>{base}</base><generator>MediaWiki 1.45.3</generator>\
         <case>first-letter</case><namespaces><namespace key=\"0\" case=\"first-letter\" />\
         </namespaces></siteinfo>{body}</mediawiki>"
    )
}

fn import_export(directory: &Path, database: &Path, site: &str, base: &str) {
    let export = directory.join(format!("{site}.xml"));
    fs::write(&export, export_xml(site, base)).unwrap();
    import(&ImportRequest {
        export,
        database: database.to_path_buf(),
    })
    .expect("synthetic import");
}

/// A temporary directory with a one-source database and the path where a queue
/// would be. The queue does not exist yet.
struct Fixture {
    directory: TempDir,
    database: PathBuf,
    queue: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = TempDir::with_prefix("osrs-mcp-request-pages-").unwrap();
        let database = directory.path().join("wiki.sqlite");
        import_export(
            directory.path(),
            &database,
            "Example Wiki",
            "https://wiki.example/w/Main_Page",
        );
        let queue = directory.path().join("queue.sqlite");
        Self {
            directory,
            database,
            queue,
        }
    }

    /// The server's source with the database and queue configured and queue
    /// writes set as given.
    fn source(&self, writes: QueueWriteSetting) -> LocalWikiSource {
        LocalWikiSource::new(self.database.clone())
            .with_queue(self.queue.clone())
            .with_queue_writes(writes)
    }

    fn enabled(&self) -> LocalWikiSource {
        self.source(QueueWriteSetting::On)
    }

    fn read_request(&self) -> ReadRequest {
        ReadRequest {
            target: QueueTarget {
                queue: self.queue.clone(),
                corpus: osrs_mcp::wiki::commands::Corpus {
                    database: self.database.clone(),
                    site: None,
                },
            },
        }
    }

    /// The titles the queue says to export, as the command line would print them.
    fn outstanding(&self) -> Vec<String> {
        export_titles(&self.read_request())
            .expect("queue readable")
            .titles()
            .map(|title| title.as_str().to_owned())
            .collect()
    }
}

async fn connect(source: LocalWikiSource) -> (Client, JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(65536);
    let server = tokio::spawn(async move {
        OsrsMcpServer::new()
            .expect("server should be configured")
            .with_wiki_source(source)
            .serve(server_io)
            .await
            .expect("server should initialise")
            .waiting()
            .await
            .expect("clean shutdown");
    });
    let client = ().serve(client_io).await.expect("client should initialise");
    (client, server)
}

async fn shut_down(client: Client, server: JoinHandle<()>) {
    client.cancel().await.expect("client cancels");
    server.await.expect("server task");
}

fn arguments(value: &Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().expect("object arguments")
}

async fn call(client: &Client, tool: &'static str, value: Value) -> CallToolResult {
    client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments(&value)))
        .await
        .unwrap_or_else(|error| panic!("{tool} should be callable: {error}"))
}

/// A call the server refuses as a protocol error before running the tool.
async fn refused(client: &Client, tool: &'static str, value: &Value) -> rmcp::ServiceError {
    client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments(value)))
        .await
        .expect_err("the call should be refused")
}

fn success(result: &CallToolResult) -> &Value {
    assert_ne!(result.is_error, Some(true), "result: {result:?}");
    result.structured_content.as_ref().expect("structured")
}

fn failure(result: &CallToolResult) -> Value {
    assert_eq!(result.is_error, Some(true), "result: {result:?}");
    assert!(result.structured_content.is_none());
    let text = &result.content[0].as_text().expect("failure text").text;
    serde_json::from_str(text).expect("failure text is JSON")
}

async fn tools(client: &Client) -> Vec<Tool> {
    client.list_all_tools().await.expect("tools/list")
}

fn names(tools: &[Tool]) -> Vec<&str> {
    tools.iter().map(|tool| tool.name.as_ref()).collect()
}

fn request(titles: &Value, reason: &str) -> Value {
    json!({"titles": titles, "reason": reason})
}

// ---- discovery ----

#[tokio::test]
async fn by_default_the_tool_is_not_listed_and_cannot_be_called() {
    let fixture = Fixture::new();
    for source in [
        LocalWikiSource::unconfigured(),
        fixture.source(QueueWriteSetting::Off),
        LocalWikiSource::new(fixture.database.clone()),
    ] {
        let (client, server) = connect(source).await;
        let listed = tools(&client).await;
        assert!(!names(&listed).contains(&TOOL), "{:?}", names(&listed));

        let error = refused(&client, TOOL, &request(&json!(["Bank"]), "needed")).await;
        assert!(
            matches!(&error, rmcp::ServiceError::McpError(data) if data.code.0 == -32602),
            "{error:?}"
        );
        shut_down(client, server).await;
    }
    assert!(!fixture.queue.exists(), "a refused call writes nothing");
}

#[tokio::test]
async fn by_default_every_tool_and_server_info_stay_read_only() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.source(QueueWriteSetting::Off)).await;
    for tool in tools(&client).await {
        let annotations = tool.annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only_hint, Some(true), "{}", tool.name);
    }
    let info = call(&client, "server_info", json!({})).await;
    assert_eq!(success(&info)["read_only"], true);
    assert_eq!(success(&info)["write_tools"], json!([]));
    let instructions = client
        .peer_info()
        .and_then(|info| info.instructions.clone())
        .expect("instructions");
    assert!(!instructions.contains(TOOL), "{instructions}");
    shut_down(client, server).await;
}

#[tokio::test]
async fn enabled_the_tool_is_listed_as_a_non_destructive_idempotent_write() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    let listed = tools(&client).await;
    let tool = listed
        .iter()
        .find(|tool| tool.name == TOOL)
        .expect("listed");

    let annotations = tool.annotations.as_ref().expect("annotations");
    assert_eq!(annotations.read_only_hint, Some(false));
    assert_eq!(annotations.destructive_hint, Some(false));
    assert_eq!(annotations.idempotent_hint, Some(true));
    assert_eq!(annotations.open_world_hint, Some(false));
    assert!(tool.output_schema.is_some());
    let description = tool.description.as_deref().expect("description");
    assert!(description.contains("WRITES"), "{description}");

    // The same queue also accepts missing-page reports.
    for other in listed.iter().filter(|other| other.name != TOOL) {
        let annotations = other.annotations.as_ref().expect("annotations");
        assert_eq!(
            annotations.read_only_hint,
            Some(other.name != "report_gap"),
            "{}",
            other.name
        );
    }
    shut_down(client, server).await;
}

#[tokio::test]
async fn enabled_server_info_and_instructions_say_the_server_writes() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    let info = call(&client, "server_info", json!({})).await;
    let info = success(&info);
    assert_eq!(info["read_only"], false);
    assert_eq!(info["write_tools"], json!(["report_gap", TOOL]));
    assert_eq!(info["capabilities"], json!(["tools"]));

    let instructions = client
        .peer_info()
        .and_then(|info| info.instructions.clone())
        .expect("instructions");
    assert!(instructions.contains(TOOL), "{instructions}");
    assert!(instructions.contains("write_tools"), "{instructions}");

    // `server_info` names exactly the tools that discovery marks as writing.
    let writing: Vec<String> = tools(&client)
        .await
        .iter()
        .filter(|tool| {
            tool.annotations
                .as_ref()
                .is_some_and(|annotations| annotations.read_only_hint != Some(true))
        })
        .map(|tool| tool.name.to_string())
        .collect();
    assert_eq!(json!(writing), info["write_tools"]);
    shut_down(client, server).await;
}

// ---- requests ----

#[tokio::test]
async fn titles_are_queued_and_then_listed_by_wiki_requests_ready_to_paste() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;

    let result = call(
        &client,
        TOOL,
        json!({
            "titles": ["fairy_rings", "Dragon axe"],
            "reason": "travel routes",
            "priority": 7,
        }),
    )
    .await;
    let added = success(&result);
    assert_eq!(added["status"], "ok");
    assert_eq!(added["requested"], json!(["Fairy rings", "Dragon axe"]));
    assert_eq!(added["requested_count"], 2);
    assert_eq!(added["source"]["site_name"], "Example Wiki");
    assert!(
        added["next_steps"]
            .as_str()
            .unwrap()
            .contains("nothing was exported")
    );

    let waiting = call(&client, "wiki_requests", json!({})).await;
    let waiting = success(&waiting);
    assert_eq!(waiting["paste_text"], "Dragon axe\nFairy rings\n");
    assert_eq!(waiting["pages"][0]["priority"], 7);
    assert_eq!(waiting["pages"][0]["reasons"], json!(["travel routes"]));
    shut_down(client, server).await;
}

#[tokio::test]
async fn repeated_requests_merge_into_one_with_every_reason_and_the_highest_priority() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;

    let calls = [
        (json!(["fairy_rings"]), "travel", Some(2)),
        (json!(["Fairy rings"]), "travel", Some(9)),
        (json!(["Fairy rings", "fairy_rings"]), "quests", Some(4)),
        (json!(["Fairy rings"]), "quests", None),
    ];
    for (titles, reason, priority) in calls {
        let mut arguments = request(&titles, reason);
        arguments["priority"] = json!(priority);
        let result = call(&client, TOOL, arguments).await;
        assert_eq!(success(&result)["requested"], json!(["Fairy rings"]));
    }

    let queue = list(&fixture.read_request(), true).expect("queue readable");
    assert_eq!(queue.entries.len(), 1, "one request, not four");
    let entry = &queue.entries[0];
    assert_eq!(entry.title.as_str(), "Fairy rings");
    assert_eq!(entry.priority, 9);
    assert_eq!(entry.reasons, ["quests", "travel"]);
    shut_down(client, server).await;
}

#[tokio::test]
async fn repeating_a_request_changes_nothing_further() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    let arguments = json!({"titles": ["Bank", "Axe"], "reason": "needed", "priority": 3});

    call(&client, TOOL, arguments.clone()).await;
    let once = (fs::read(&fixture.queue).unwrap(), fixture.outstanding());
    call(&client, TOOL, arguments).await;
    let twice = (fs::read(&fixture.queue).unwrap(), fixture.outstanding());

    assert_eq!(once.1, twice.1);
    assert_eq!(once.1.len(), 2);
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_dismissed_request_is_reopened_and_nothing_is_ever_deleted() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    call(&client, TOOL, request(&json!(["Bank", "Axe"]), "needed")).await;
    dismiss(&DismissRequest {
        target: fixture.read_request().target,
        titles: vec!["Bank".to_owned()],
    })
    .expect("person dismisses a request");
    assert_eq!(fixture.outstanding(), ["Axe"]);

    call(&client, TOOL, request(&json!(["Bank"]), "needed again")).await;

    let all = list(&fixture.read_request(), true).expect("queue readable");
    assert_eq!(all.entries.len(), 2, "no request was removed");
    assert_eq!(fixture.outstanding().len(), 2, "the dismissed one is open");
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_request_never_changes_the_wiki_database() {
    let fixture = Fixture::new();
    let before = fs::read(&fixture.database).unwrap();
    let (client, server) = connect(fixture.enabled()).await;
    call(&client, TOOL, request(&json!(["Bank"]), "needed")).await;
    shut_down(client, server).await;
    assert_eq!(fs::read(&fixture.database).unwrap(), before);
}

// ---- configuration ----

#[tokio::test]
async fn enabled_without_a_database_or_a_queue_the_tool_says_what_is_missing() {
    let fixture = Fixture::new();
    let (client, server) =
        connect(LocalWikiSource::unconfigured().with_queue_writes(QueueWriteSetting::On)).await;
    let result = call(&client, TOOL, request(&json!(["Bank"]), "needed")).await;
    assert_eq!(failure(&result)["status"], "not_configured");
    shut_down(client, server).await;

    let no_queue =
        LocalWikiSource::new(fixture.database.clone()).with_queue_writes(QueueWriteSetting::On);
    let (client, server) = connect(no_queue).await;
    let result = call(&client, TOOL, request(&json!(["Bank"]), "needed")).await;
    assert_eq!(failure(&result)["status"], "queue_not_configured");
    shut_down(client, server).await;
    assert!(!fixture.queue.exists());
}

#[tokio::test]
async fn a_missing_database_or_an_unknown_site_is_reported_and_nothing_is_created() {
    let fixture = Fixture::new();
    let missing = fixture.directory.path().join("absent.sqlite");
    let source = LocalWikiSource::new(missing)
        .with_queue(fixture.queue.clone())
        .with_queue_writes(QueueWriteSetting::On);
    let (client, server) = connect(source).await;
    let result = call(&client, TOOL, request(&json!(["Bank"]), "needed")).await;
    assert_eq!(failure(&result)["status"], "database_missing");
    shut_down(client, server).await;

    let (client, server) = connect(fixture.enabled()).await;
    let mut arguments = request(&json!(["Bank"]), "needed");
    arguments["site"] = json!("No such wiki");
    let result = call(&client, TOOL, arguments).await;
    assert_eq!(failure(&result)["status"], "unknown_site");
    shut_down(client, server).await;
    assert!(!fixture.queue.exists());
}

// ---- invalid input ----

#[tokio::test]
async fn arguments_outside_the_bounds_are_refused_before_anything_is_read_or_written() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    let too_many: Vec<String> = (0..26).map(|index| format!("Page {index}")).collect();
    let cases = [
        json!({"titles": [], "reason": "needed"}),
        json!({"titles": too_many, "reason": "needed"}),
        json!({"titles": ["x".repeat(256)], "reason": "needed"}),
        json!({"titles": ["Bank"], "reason": "x".repeat(513)}),
        json!({"titles": ["Bank"], "reason": "needed", "site": "x".repeat(201)}),
    ];
    for case in &cases {
        let error = refused(&client, TOOL, case).await;
        assert!(
            matches!(&error, rmcp::ServiceError::McpError(data) if data.code.0 == -32602),
            "{error:?}"
        );
    }
    assert!(!fixture.queue.exists(), "nothing was written");
    shut_down(client, server).await;
}

#[tokio::test]
async fn malformed_arguments_are_errors_that_write_nothing() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    let cases = [
        json!({"reason": "needed"}),
        json!({"titles": ["Bank"]}),
        json!({"titles": "Bank", "reason": "needed"}),
        json!({"titles": ["Bank"], "reason": "needed", "priority": 256}),
        json!({"titles": ["Bank"], "reason": "needed", "priority": -1}),
        json!({"titles": ["Bank"], "reason": "needed", "dismiss": true}),
    ];
    for case in cases {
        let outcome = client
            .call_tool(CallToolRequestParams::new(TOOL).with_arguments(arguments(&case)))
            .await;
        let rejected = match outcome {
            Err(_) => true,
            Ok(result) => result.is_error == Some(true) && result.structured_content.is_none(),
        };
        assert!(rejected, "should be refused: {case}");
    }
    assert!(!fixture.queue.exists(), "nothing was written");
    shut_down(client, server).await;
}

#[tokio::test]
async fn titles_the_queue_refuses_are_a_fixed_failure_that_records_nothing() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    let long_in_bytes = "é".repeat(130);
    for bad in [
        "Bank [[x]]",
        "a|b",
        "100%",
        "back\\slash",
        "..",
        " ",
        "Bank#top",
        &long_in_bytes,
    ] {
        let result = call(&client, TOOL, request(&json!(["Axe", bad]), "needed")).await;
        let refusal = failure(&result);
        assert_eq!(refusal["status"], "request_refused", "{bad:?}");
        let message = refusal["message"].as_str().unwrap();
        assert!(message.ends_with("Nothing was recorded."), "{message}");
        assert!(
            !message.contains(bad.trim()) || bad.trim().is_empty(),
            "{message}"
        );
    }
    assert!(
        !fixture.queue.exists(),
        "a batch with a bad title is refused whole, before the queue is opened"
    );
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_reason_the_queue_refuses_records_nothing_and_leaves_earlier_requests() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    call(&client, TOOL, request(&json!(["Bank"]), "needed")).await;
    let before = fixture.outstanding();

    for bad in ["", "   ", "two\nlines", "tab\there", &"é".repeat(300)] {
        let result = call(&client, TOOL, request(&json!(["Axe"]), bad)).await;
        let refusal = failure(&result);
        assert_eq!(refusal["status"], "request_refused", "{bad:?}");
        assert!(
            refusal["message"]
                .as_str()
                .unwrap()
                .ends_with("Nothing was recorded.")
        );
    }
    assert_eq!(fixture.outstanding(), before);
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_full_queue_refuses_new_titles_and_keeps_what_it_has() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    for start in (0..1000).step_by(25) {
        let titles: Vec<String> = (start..start + 25).map(|n| format!("Page {n}")).collect();
        let result = call(&client, TOOL, request(&json!(titles), "bulk")).await;
        assert_eq!(success(&result)["requested_count"], 25);
    }
    let result = call(&client, TOOL, request(&json!(["One more"]), "bulk")).await;
    let refusal = failure(&result);
    assert_eq!(refusal["status"], "request_refused");
    assert!(refusal["message"].as_str().unwrap().contains("1,000"));
    assert_eq!(fixture.outstanding().len(), 1000);

    // A title already in the queue is still accepted: it merges.
    let result = call(&client, TOOL, request(&json!(["Page 5"]), "again")).await;
    success(&result);
    shut_down(client, server).await;
}

// ---- reads never write ----

#[tokio::test]
async fn read_only_tools_leave_the_queue_exactly_as_it_was() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled().with_excerpts(ExcerptSetting::On)).await;
    call(&client, TOOL, request(&json!(["Bank"]), "needed")).await;
    let before = fs::read(&fixture.queue).unwrap();

    let reads = [
        ("server_info", json!({})),
        ("wiki_status", json!({})),
        ("wiki_search", json!({"query": "workshop"})),
        ("wiki_page", json!({"title": "Workshop"})),
        ("wiki_page", json!({"title": "Bank"})),
        ("wiki_requests", json!({})),
        ("wiki_requests", json!({"limit": 1, "site": "Example Wiki"})),
    ];
    for (tool, arguments) in reads {
        let _ = call(&client, tool, arguments).await;
        assert_eq!(
            fs::read(&fixture.queue).unwrap(),
            before,
            "{tool} changed the queue"
        );
    }
    shut_down(client, server).await;
}

#[tokio::test]
async fn read_only_tools_do_not_create_a_queue_even_when_writes_are_enabled() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    for (tool, arguments) in [
        ("server_info", json!({})),
        ("wiki_status", json!({})),
        ("wiki_search", json!({"query": "workshop"})),
        ("wiki_page", json!({"title": "Workshop"})),
        ("wiki_requests", json!({})),
    ] {
        let _ = call(&client, tool, arguments).await;
    }
    let result = call(&client, "wiki_requests", json!({})).await;
    assert_eq!(failure(&result)["status"], "queue_missing");
    assert!(!fixture.queue.exists());
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_server_with_writes_off_leaves_an_existing_queue_alone() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled()).await;
    call(&client, TOOL, request(&json!(["Bank"]), "needed")).await;
    shut_down(client, server).await;
    let before = fs::read(&fixture.queue).unwrap();

    let (client, server) = connect(fixture.source(QueueWriteSetting::Off)).await;
    let _ = refused(&client, TOOL, &request(&json!(["Axe"]), "needed")).await;
    let waiting = call(&client, "wiki_requests", json!({})).await;
    assert_eq!(success(&waiting)["paste_text"], "Bank\n");
    shut_down(client, server).await;
    assert_eq!(fs::read(&fixture.queue).unwrap(), before);
}
