//! In-process MCP tests for the local `report_gap` tool: a real rmcp client
//! talks to the server over an in-memory pipe, with a report file in a
//! temporary directory and, where a test needs one, a database imported from a
//! small synthetic export. No real Wiki content, network or local data is
//! involved.
//!
//! They cover discovery with the setting off and on, the truth of the
//! annotations and `server_info`, both kinds of report, deduplication, invalid
//! input, and that nothing else writes the file.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use osrs_mcp::gaps::commands::{ListRequest, list};
use osrs_mcp::gaps::{GapReport, GapReportSetting, GapReportSource, StoredGap};
use osrs_mcp::mcp::{OsrsMcpServer, ServerSources};
use osrs_mcp::wiki::commands::{ImportRequest, import};
use osrs_mcp::wiki::queue_commands::{QueueTarget, ReadRequest, export_titles};
use osrs_mcp::wiki::{LocalWikiSource, QueueWriteSetting};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult, Tool},
    service::{RoleClient, RunningService},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::task::JoinHandle;

type Client = RunningService<RoleClient, ()>;

const TOOL: &str = "report_gap";
const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";

/// One page with an answer, two redirects whose target is not imported (one
/// names a section of it), and two redirects that loop.
fn export_xml() -> String {
    let text = "The workshop opens at dawn.\n\n== Tools ==\nA hammer hangs by the door.";
    let pages: [(u64, &str, Option<&str>, &str); 6] = [
        (1, "Workshop", None, text),
        (2, "Shed", Some("Garden shed"), "#REDIRECT [[Garden shed]]"),
        (3, "Loop A", Some("Loop B"), "#REDIRECT [[Loop B]]"),
        (4, "Loop B", Some("Loop A"), "#REDIRECT [[Loop A]]"),
        (
            5,
            "Shed plans",
            Some("Garden shed#Plans"),
            "#REDIRECT [[Garden shed#Plans]]",
        ),
        (6, "Section only", Some("#Plans"), "#REDIRECT [[#Plans]]"),
    ];
    let mut body = String::new();
    for (id, title, redirect, text) in pages {
        let redirect = redirect.map_or_else(String::new, |target| {
            format!("<redirect title=\"{target}\" />")
        });
        let _ = write!(
            body,
            "<page><title>{title}</title><ns>0</ns><id>{id}</id>{redirect}<revision>\
             <id>1{id}</id><timestamp>2026-03-04T05:06:07Z</timestamp><model>wikitext</model>\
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

/// A temporary directory with a one-page Wiki database and the path where the
/// report file would be. The report file does not exist yet.
struct Fixture {
    directory: TempDir,
    database: PathBuf,
    reports: PathBuf,
    queue: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = TempDir::with_prefix("osrs-mcp-gap-report-").unwrap();
        let database = directory.path().join("wiki.sqlite");
        let export = directory.path().join("export.xml");
        fs::write(&export, export_xml()).unwrap();
        import(&ImportRequest {
            export,
            database: database.clone(),
        })
        .expect("synthetic import");
        let reports = directory.path().join("gaps.sqlite");
        let queue = directory.path().join("queue.sqlite");
        Self {
            directory,
            database,
            reports,
            queue,
        }
    }

    fn source(&self, writes: GapReportSetting) -> GapReportSource {
        GapReportSource::new(self.reports.clone()).with_writes(writes)
    }

    fn enabled(&self) -> GapReportSource {
        GapReportSource::new(self.reports.clone())
    }

    fn wiki(&self) -> LocalWikiSource {
        LocalWikiSource::new(self.database.clone())
    }

    /// The Wiki source with the request queue configured and queue writes set
    /// as given.
    fn wiki_with_queue(&self, writes: QueueWriteSetting) -> LocalWikiSource {
        self.wiki()
            .with_queue(self.queue.clone())
            .with_queue_writes(writes)
    }

    /// The titles the queue says to export, as the command line would print
    /// them. Empty if there is no queue file.
    fn outstanding(&self) -> Vec<String> {
        if !self.queue.exists() {
            return Vec::new();
        }
        let request = ReadRequest {
            target: QueueTarget {
                queue: self.queue.clone(),
                corpus: osrs_mcp::wiki::commands::Corpus {
                    database: self.database.clone(),
                    site: None,
                },
            },
        };
        export_titles(&request)
            .expect("queue readable")
            .titles()
            .map(|title| title.as_str().to_owned())
            .collect()
    }

    fn stored(&self) -> Vec<StoredGap> {
        list(&ListRequest {
            reports: self.reports.clone(),
            include_dismissed: true,
        })
        .expect("report file readable")
    }

    fn directory(&self) -> &Path {
        self.directory.path()
    }
}

async fn connect(gaps: GapReportSource, wiki: LocalWikiSource) -> (Client, JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(65536);
    let server = tokio::spawn(async move {
        let sources = ServerSources {
            wiki,
            gaps,
            ..ServerSources::default()
        };
        OsrsMcpServer::new(sources)
            .expect("server should be configured")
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

fn is_invalid_params(error: &rmcp::ServiceError) -> bool {
    matches!(error, rmcp::ServiceError::McpError(data) if data.code.0 == -32602)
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

fn capability(needed: &str) -> Value {
    json!({
        "kind": "missing_capability",
        "task": "screen alchs for a 100-item batch",
        "tools": ["item_prices"],
        "needed": needed,
    })
}

// ---- discovery ----

#[tokio::test]
async fn without_a_destination_or_when_disabled_the_tool_is_unavailable() {
    let fixture = Fixture::new();
    for source in [
        GapReportSource::unconfigured(),
        GapReportSource::unconfigured().with_writes(GapReportSetting::On),
        fixture.source(GapReportSetting::Off),
    ] {
        let (client, server) = connect(source, fixture.wiki()).await;
        assert!(!names(&tools(&client).await).contains(&TOOL));
        let error = refused(&client, TOOL, &capability("anything")).await;
        assert!(is_invalid_params(&error), "{error:?}");
        shut_down(client, server).await;
    }
    assert!(!fixture.reports.exists(), "a refused call writes nothing");
}

#[tokio::test]
async fn opting_out_keeps_every_tool_and_server_info_read_only() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.source(GapReportSetting::Off), fixture.wiki()).await;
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
async fn enabled_the_tool_is_listed_as_a_non_destructive_non_idempotent_write() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let listed = tools(&client).await;
    let tool = listed
        .iter()
        .find(|tool| tool.name == TOOL)
        .expect("listed");

    let annotations = tool.annotations.as_ref().expect("annotations");
    assert_eq!(annotations.read_only_hint, Some(false));
    assert_eq!(annotations.destructive_hint, Some(false));
    // A repeat adds to a count, so repeating is not a no-op.
    assert_eq!(annotations.idempotent_hint, Some(false));
    assert_eq!(annotations.open_world_hint, Some(false));
    assert!(tool.output_schema.is_some());
    let description = tool.description.as_deref().expect("description");
    assert!(description.contains("WRITES"), "{description}");

    for other in listed.iter().filter(|other| other.name != TOOL) {
        let annotations = other.annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only_hint, Some(true), "{}", other.name);
    }
    shut_down(client, server).await;
}

#[tokio::test]
async fn enabled_server_info_and_instructions_say_the_server_writes() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let info = call(&client, "server_info", json!({})).await;
    let info = success(&info);
    assert_eq!(info["read_only"], false);
    assert_eq!(info["write_tools"], json!([TOOL]));

    let instructions = client
        .peer_info()
        .and_then(|info| info.instructions.clone())
        .expect("instructions");
    assert!(instructions.contains(TOOL), "{instructions}");
    assert!(
        instructions.contains("at most once per task"),
        "{instructions}"
    );
    assert!(instructions.contains("keep answering"), "{instructions}");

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

#[tokio::test]
async fn with_queue_writes_too_server_info_names_both_write_tools_sorted() {
    let fixture = Fixture::new();
    let queue = fixture.directory().join("queue.sqlite");
    let wiki = fixture.wiki().with_queue(queue);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let info = call(&client, "server_info", json!({})).await;
    assert_eq!(
        success(&info)["write_tools"],
        json!([TOOL, "request_wiki_pages"])
    );
    shut_down(client, server).await;
}

#[tokio::test]
async fn read_only_tools_never_create_the_report_file() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    call(&client, "server_info", json!({})).await;
    call(&client, "wiki_status", json!({})).await;
    call(&client, "wiki_search", json!({"query": "hammer"})).await;
    assert!(!fixture.reports.exists());
    shut_down(client, server).await;
}

// ---- reports ----

#[tokio::test]
async fn a_missing_capability_is_recorded_without_any_wiki_configured() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), LocalWikiSource::unconfigured()).await;
    let result = call(
        &client,
        TOOL,
        capability("screen candidates by price and volume"),
    )
    .await;
    let reported = success(&result);
    assert_eq!(reported["status"], "ok");
    assert_eq!(reported["kind"], "missing_capability");
    assert_eq!(reported["is_new"], true);
    assert_eq!(reported["times_reported"], 1);
    assert!(
        reported["next_steps"]
            .as_str()
            .unwrap()
            .contains("Nothing was sent anywhere")
    );

    let stored = fixture.stored();
    assert_eq!(stored.len(), 1);
    let GapReport::MissingCapability(report) = &stored[0].report else {
        panic!("expected a missing capability");
    };
    assert_eq!(report.task().as_str(), "screen alchs for a 100-item batch");
    assert_eq!(
        report.needed().as_str(),
        "screen candidates by price and volume"
    );
    let tools: Vec<&str> = report
        .tools()
        .iter()
        .map(osrs_mcp::gaps::ToolName::as_str)
        .collect();
    assert_eq!(tools, ["item_prices"]);
    shut_down(client, server).await;
}

#[tokio::test]
async fn an_imported_page_missed_by_search_produces_a_retrieval_report() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;

    // The page is imported and holds the answer, but this search misses it.
    let search = call(&client, "wiki_search", json!({"query": "implements rack"})).await;
    assert_eq!(success(&search)["hits"], json!([]));
    let page = call(&client, "wiki_page", json!({"title": "Workshop"})).await;
    assert_eq!(success(&page)["status"], "ok");

    let result = call(
        &client,
        TOOL,
        json!({
            "kind": "retrieval_problem",
            "query": "implements rack",
            "page": "workshop",
            "section": "Tools",
        }),
    )
    .await;
    let reported = success(&result);
    assert_eq!(reported["kind"], "retrieval_problem");
    assert_eq!(reported["is_new"], true);

    let stored = fixture.stored();
    assert_eq!(stored.len(), 1);
    let GapReport::RetrievalProblem(report) = &stored[0].report else {
        panic!("expected a retrieval problem");
    };
    assert_eq!(report.query().as_str(), "implements rack");
    assert_eq!(report.page().as_str(), "Workshop");
    assert_eq!(
        report.section().map(osrs_mcp::gaps::GapText::as_str),
        Some("Tools")
    );
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_repeat_with_other_wording_of_task_and_tools_is_counted_not_stored_again() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), LocalWikiSource::unconfigured()).await;
    call(&client, TOOL, capability("Screen by volume")).await;
    let again = call(
        &client,
        TOOL,
        json!({
            "kind": "missing_capability",
            "task": "a different task entirely",
            "needed": "  screen BY   volume ",
        }),
    )
    .await;
    assert_eq!(success(&again)["is_new"], false);
    assert_eq!(success(&again)["times_reported"], 2);

    let stored = fixture.stored();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].count.get(), 2);
    let GapReport::MissingCapability(report) = &stored[0].report else {
        panic!("expected a missing capability");
    };
    assert_eq!(report.task().as_str(), "screen alchs for a 100-item batch");

    call(&client, TOOL, capability("a different need")).await;
    assert_eq!(fixture.stored().len(), 2);
    shut_down(client, server).await;
}

// ---- failures ----

#[tokio::test]
async fn invalid_arguments_are_protocol_errors_that_write_nothing() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let nine_tools: Vec<String> = (0..9).map(|n| format!("tool{n}")).collect();
    let cases = [
        (
            "missing task",
            json!({"kind": "missing_capability", "needed": "n"}),
        ),
        (
            "missing needed",
            json!({"kind": "missing_capability", "task": "t"}),
        ),
        (
            "retrieval fields on a capability",
            json!({"kind": "missing_capability", "task": "t", "needed": "n", "page": "Bank"}),
        ),
        (
            "missing query",
            json!({"kind": "retrieval_problem", "page": "Bank"}),
        ),
        (
            "missing page",
            json!({"kind": "retrieval_problem", "query": "q"}),
        ),
        (
            "capability fields on a retrieval problem",
            json!({"kind": "retrieval_problem", "query": "q", "page": "Bank", "needed": "n"}),
        ),
        (
            "a tool this server does not list",
            json!({"kind": "missing_capability", "task": "t", "needed": "n", "tools": ["no_such_tool"]}),
        ),
        (
            "too many tools",
            json!({"kind": "missing_capability", "task": "t", "needed": "n", "tools": nine_tools}),
        ),
        (
            "empty task",
            json!({"kind": "missing_capability", "task": "  ", "needed": "n"}),
        ),
        (
            "control character",
            json!({"kind": "missing_capability", "task": "a\u{1b}[2Jb", "needed": "n"}),
        ),
        (
            "over-long need",
            json!({"kind": "missing_capability", "task": "t", "needed": "x".repeat(201)}),
        ),
        (
            "absurdly long need",
            json!({"kind": "missing_capability", "task": "t", "needed": "x".repeat(100_000)}),
        ),
        (
            "unusable page title",
            json!({"kind": "retrieval_problem", "query": "q", "page": "Bank#Fees"}),
        ),
    ];
    for (name, arguments) in &cases {
        let error = refused(&client, TOOL, arguments).await;
        assert!(is_invalid_params(&error), "{name}: {error:?}");
    }
    assert!(!fixture.reports.exists(), "a refused call writes nothing");
    shut_down(client, server).await;
}

/// Arguments that do not match the schema are refused before the tool runs.
/// The SDK reports that as an error result rather than a protocol error.
#[tokio::test]
async fn arguments_that_do_not_match_the_schema_are_errors_that_write_nothing() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let cases = [
        (
            "unknown kind",
            json!({"kind": "missing_page", "page": "Bank"}),
        ),
        ("no kind", json!({"task": "t", "needed": "n"})),
        (
            "unknown field",
            json!({"kind": "missing_capability", "task": "t", "needed": "n", "extra": 1}),
        ),
        (
            "text of the wrong type",
            json!({"kind": "missing_capability", "task": 7, "needed": "n"}),
        ),
    ];
    for (name, value) in &cases {
        let outcome = client
            .call_tool(CallToolRequestParams::new(TOOL).with_arguments(arguments(value)))
            .await;
        let refused = match outcome {
            Err(_) => true,
            Ok(result) => result.is_error == Some(true) && result.structured_content.is_none(),
        };
        assert!(refused, "{name}");
    }
    assert!(!fixture.reports.exists(), "a refused call writes nothing");
    shut_down(client, server).await;
}

#[tokio::test]
async fn refusals_do_not_quote_the_arguments() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let error = refused(
        &client,
        TOOL,
        &json!({
            "kind": "missing_capability",
            "task": "secret-account-name\u{7}",
            "needed": "n",
            "tools": ["secret_tool"],
        }),
    )
    .await;
    assert!(!format!("{error:?}").contains("secret"), "{error:?}");
    shut_down(client, server).await;
}

#[tokio::test]
async fn queue_only_server_refuses_capability_reports_without_writing() {
    let fixture = Fixture::new();
    let (client, server) = connect(
        GapReportSource::unconfigured(),
        fixture.wiki_with_queue(QueueWriteSetting::On),
    )
    .await;
    let result = call(&client, TOOL, capability("anything")).await;
    let failed = failure(&result);
    assert_eq!(failed["status"], "not_configured");
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("Carry on answering")
    );
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_file_that_is_not_a_gap_store_fails_with_a_status_and_is_left_alone() {
    let fixture = Fixture::new();
    // A database from an older or newer program: reports must not touch it.
    {
        let connection = rusqlite::Connection::open(&fixture.reports).unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
    }
    let before = fs::read(&fixture.reports).unwrap();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let result = call(&client, TOOL, capability("anything")).await;
    assert_eq!(failure(&result)["status"], "reports_not_current");
    assert_eq!(fs::read(&fixture.reports).unwrap(), before);
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_populated_unrelated_database_is_refused_and_left_byte_for_byte_alone() {
    let fixture = Fixture::new();
    // No schema version set, as in most databases made by other programs.
    {
        let connection = rusqlite::Connection::open(&fixture.reports).unwrap();
        connection
            .execute_batch("CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('mine');")
            .unwrap();
    }
    let before = fs::read(&fixture.reports).unwrap();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let result = call(&client, TOOL, capability("anything")).await;
    assert_eq!(failure(&result)["status"], "reports_not_current");
    assert_eq!(fs::read(&fixture.reports).unwrap(), before);
    shut_down(client, server).await;
}

// ---- missing pages ----

fn missing_page(page: &str, task: &str) -> Value {
    json!({"kind": "missing_page", "page": page, "task": task})
}

#[tokio::test]
async fn a_confirmed_missing_page_goes_to_the_existing_queue_and_not_the_report_file() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;

    // The exact-title lookup says it is not imported, and carries the hint.
    let lookup = call(&client, "wiki_page", json!({"title": "fairy_rings"})).await;
    let missed = failure(&lookup);
    assert_eq!(missed["status"], "page_not_imported");
    assert!(missed["hint"].as_str().unwrap().contains("missing_page"));

    let result = call(
        &client,
        TOOL,
        missing_page("fairy_rings", "fast travel routes"),
    )
    .await;
    let reported = success(&result);
    assert_eq!(reported["status"], "ok");
    assert_eq!(reported["kind"], "missing_page");
    assert_eq!(reported["requested_page"], "Fairy rings");
    assert_eq!(reported["source"]["site_name"], "Example Wiki");
    assert!(reported.get("is_new").is_none());
    assert!(reported.get("times_reported").is_none());

    // The same queue, paste-ready titles and reasons as `request_wiki_pages`.
    assert_eq!(fixture.outstanding(), ["Fairy rings"]);
    let waiting = call(&client, "wiki_requests", json!({})).await;
    let waiting = success(&waiting);
    assert_eq!(waiting["paste_text"], "Fairy rings\n");
    assert_eq!(
        waiting["pages"][0]["reasons"],
        json!(["reported by an agent: fast travel routes"])
    );
    assert!(!fixture.reports.exists(), "no gap report is written");
    shut_down(client, server).await;
}

#[tokio::test]
async fn reporting_a_page_twice_merges_into_one_request_like_request_wiki_pages() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    call(&client, TOOL, missing_page("Fairy rings", "first reason")).await;
    call(&client, TOOL, missing_page("fairy_rings", "second reason")).await;
    assert_eq!(fixture.outstanding(), ["Fairy rings"]);
    let waiting = call(&client, "wiki_requests", json!({})).await;
    assert_eq!(
        success(&waiting)["pages"][0]["reasons"],
        json!([
            "reported by an agent: first reason",
            "reported by an agent: second reason"
        ])
    );
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_redirect_to_a_missing_page_requests_the_target_that_is_missing() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;

    let lookup = call(&client, "wiki_page", json!({"title": "Shed"})).await;
    let missed = failure(&lookup);
    assert_eq!(missed["status"], "redirect_target_not_imported");
    assert_eq!(missed["missing_title"], "Garden shed");
    // The report re-checks the title that was looked up, so that is what the
    // hint asks for, not the redirect's target.
    let hint = missed["hint"].as_str().unwrap();
    assert!(hint.contains("the title you asked for"));

    let result = call(&client, TOOL, missing_page("Shed", "shed plans")).await;
    assert_eq!(success(&result)["requested_page"], "Garden shed");
    assert_eq!(fixture.outstanding(), ["Garden shed"]);
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_redirect_to_a_section_of_a_missing_page_requests_the_page_without_the_section() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;

    let lookup = call(&client, "wiki_page", json!({"title": "Shed plans"})).await;
    let missed = failure(&lookup);
    assert_eq!(missed["status"], "redirect_target_not_imported");
    assert_eq!(missed["missing_title"], "Garden shed#Plans");

    // Following the hint: the title that was looked up.
    let result = call(&client, TOOL, missing_page("Shed plans", "shed plans")).await;
    assert_eq!(success(&result)["requested_page"], "Garden shed");
    assert_eq!(fixture.outstanding(), ["Garden shed"]);
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_lookup_with_a_section_is_followed_by_a_report_for_the_page() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;

    // `wiki_page` looks the page up without the section, so this misses.
    let lookup = call(&client, "wiki_page", json!({"title": "garden_shed#Plans"})).await;
    let missed = failure(&lookup);
    assert_eq!(missed["status"], "page_not_imported");
    assert!(missed["hint"].as_str().unwrap().contains("missing_page"));

    // The hint says to pass the title as it was asked, and a missing_title
    // that names a section is safe to pass too.
    for page in ["garden_shed#Plans", "Garden shed#Plans"] {
        let result = call(&client, TOOL, missing_page(page, "shed plans")).await;
        assert_eq!(success(&result)["requested_page"], "Garden shed", "{page}");
    }
    assert_eq!(fixture.outstanding(), ["Garden shed"]);
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_redirect_whose_target_names_no_page_is_refused_and_nothing_is_queued() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let result = call(&client, TOOL, missing_page("Section only", "plans")).await;
    assert_eq!(failure(&result)["status"], "redirect_unresolvable");
    assert!(!fixture.queue.exists());
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_title_that_is_already_imported_is_refused_and_nothing_is_queued() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let result = call(&client, TOOL, missing_page("workshop", "tools")).await;
    assert_eq!(failure(&result)["status"], "page_already_imported");
    assert_eq!(fixture.outstanding(), Vec::<String>::new());
    assert!(
        !fixture.queue.exists(),
        "a refused request creates no queue"
    );
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_redirect_loop_is_refused_with_the_wiki_page_failure() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let result = call(&client, TOOL, missing_page("Loop A", "loops")).await;
    assert_eq!(failure(&result)["status"], "redirect_unresolvable");
    assert!(!fixture.queue.exists());
    shut_down(client, server).await;
}

#[tokio::test]
async fn without_queue_writes_a_missing_page_is_refused_clearly_and_recorded_nowhere() {
    let fixture = Fixture::new();
    for wiki in [
        fixture.wiki().with_queue_writes(QueueWriteSetting::Off),
        fixture.wiki_with_queue(QueueWriteSetting::Off),
    ] {
        let (client, server) = connect(fixture.enabled(), wiki).await;
        let result = call(&client, TOOL, missing_page("Fairy rings", "travel")).await;
        let refused = failure(&result);
        assert_eq!(refused["status"], "queue_writes_disabled");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("Carry on answering")
        );
        shut_down(client, server).await;
    }
    assert!(!fixture.queue.exists());
    assert!(
        !fixture.reports.exists(),
        "not recorded as a gap report either"
    );
}

#[tokio::test]
async fn a_missing_page_needs_a_database_and_a_queue() {
    let fixture = Fixture::new();
    let no_database = LocalWikiSource::unconfigured()
        .with_queue(fixture.queue.clone())
        .with_queue_writes(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), no_database).await;
    let result = call(&client, TOOL, missing_page("Fairy rings", "travel")).await;
    assert_eq!(failure(&result)["status"], "not_configured");
    shut_down(client, server).await;

    let no_queue = fixture.wiki().with_queue_writes(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), no_queue).await;
    let result = call(&client, TOOL, missing_page("Fairy rings", "travel")).await;
    assert_eq!(failure(&result)["status"], "queue_not_configured");
    shut_down(client, server).await;
    assert!(!fixture.queue.exists());
}

#[tokio::test]
async fn a_missing_page_needs_neither_the_report_file_path_nor_writes_to_it() {
    let fixture = Fixture::new();
    let source = GapReportSource::unconfigured();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(source, wiki).await;
    let result = call(&client, TOOL, missing_page("Fairy rings", "travel")).await;
    assert_eq!(success(&result)["requested_page"], "Fairy rings");
    assert_eq!(fixture.outstanding(), ["Fairy rings"]);
    assert!(!fixture.reports.exists());
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_missing_page_request_with_the_wrong_fields_or_a_bad_title_writes_nothing() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let cases = [
        ("no page", json!({"kind": "missing_page", "task": "t"})),
        ("no task", json!({"kind": "missing_page", "page": "Bank"})),
        (
            "capability fields",
            json!({"kind": "missing_page", "page": "Bank", "task": "t", "needed": "n"}),
        ),
        (
            "a query",
            json!({"kind": "missing_page", "page": "Bank", "task": "t", "query": "q"}),
        ),
        (
            "a section and no page",
            json!({"kind": "missing_page", "page": "#Fees", "task": "t"}),
        ),
        (
            "a control character",
            json!({"kind": "missing_page", "page": "Bank", "task": "a\u{1b}b"}),
        ),
        (
            "a site on another kind",
            json!({"kind": "missing_capability", "task": "t", "needed": "n", "site": "Example Wiki"}),
        ),
    ];
    for (name, arguments) in &cases {
        let error = refused(&client, TOOL, arguments).await;
        assert!(is_invalid_params(&error), "{name}: {error:?}");
    }
    assert!(!fixture.queue.exists());
    assert!(!fixture.reports.exists());
    shut_down(client, server).await;
}

#[tokio::test]
async fn a_long_multibyte_reason_is_cut_to_the_queue_limit_not_refused() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let long = "é".repeat(200);
    let result = call(&client, TOOL, missing_page("Fairy rings", &long)).await;
    assert_eq!(success(&result)["status"], "ok");
    shut_down(client, server).await;
}

// ---- the hint ----

#[tokio::test]
async fn the_hint_appears_only_when_a_missing_page_can_actually_be_reported() {
    let fixture = Fixture::new();
    let cases = [
        // (gap reports, queue writes, expect a hint)
        (fixture.enabled(), QueueWriteSetting::On, true),
        (fixture.enabled(), QueueWriteSetting::Off, false),
        (
            fixture.source(GapReportSetting::Off),
            QueueWriteSetting::On,
            false,
        ),
        (
            fixture.source(GapReportSetting::Off),
            QueueWriteSetting::Off,
            false,
        ),
    ];
    for (gaps, writes, expected) in cases {
        let (client, server) = connect(gaps, fixture.wiki_with_queue(writes)).await;
        let lookup = call(&client, "wiki_page", json!({"title": "Not there"})).await;
        let missed = failure(&lookup);
        assert_eq!(missed["status"], "page_not_imported");
        assert_eq!(missed.get("hint").is_some(), expected, "{writes:?}");
        shut_down(client, server).await;
    }
}

#[tokio::test]
async fn no_hint_is_given_while_the_queue_path_is_unset() {
    let fixture = Fixture::new();
    // Both switches are on, but there is nowhere to queue the page, so the
    // call the hint would suggest could only fail.
    let wiki = fixture.wiki().with_queue_writes(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let info = client.peer_info().unwrap();
    let instructions = info.instructions.as_deref().unwrap();
    assert!(!instructions.contains("missing_page"));
    for title in ["Not there", "Shed"] {
        let lookup = call(&client, "wiki_page", json!({"title": title})).await;
        assert!(failure(&lookup).get("hint").is_none(), "{title}");
    }
    shut_down(client, server).await;
}

#[tokio::test]
async fn the_hint_says_to_carry_over_the_site_and_doing_so_works() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki().with_queue(fixture.queue.clone());
    let (client, server) = connect(fixture.enabled(), wiki).await;
    let lookup = call(
        &client,
        "wiki_page",
        json!({"title": "Not there", "site": "Example Wiki"}),
    )
    .await;
    let hint = failure(&lookup)["hint"].as_str().unwrap().to_owned();
    assert!(hint.contains("site"), "{hint}");

    let mut report = missing_page("Not there", "a test");
    report["site"] = json!("Example Wiki");
    let result = call(&client, TOOL, report).await;
    assert_eq!(success(&result)["source"]["site_name"], "Example Wiki");
    assert_eq!(fixture.outstanding(), ["Not there"]);
    shut_down(client, server).await;
}

#[tokio::test]
async fn the_missing_page_hint_is_only_on_exact_title_misses() {
    let fixture = Fixture::new();
    let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
    let (client, server) = connect(fixture.enabled(), wiki).await;

    // A found page, a missing section and a keyword search with no hits do not
    // suggest `missing_page`: none of them shows that an article is missing.
    let found = call(&client, "wiki_page", json!({"title": "Workshop"})).await;
    assert!(!success(&found).to_string().contains("hint"));
    let section = call(
        &client,
        "wiki_page",
        json!({"title": "Workshop", "section": {"section_path": ["No such section"]}}),
    )
    .await;
    assert!(failure(&section).get("hint").is_none());
    let search = call(&client, "wiki_search", json!({"query": "zzzzunknown"})).await;
    assert_eq!(success(&search)["hits"], json!([]));
    assert!(!success(&search).to_string().contains("missing_page"));
    shut_down(client, server).await;
}

/// A search with no hits. The answer, a hammer by the door, is in the imported
/// "Tools" section of "Workshop".
const ZERO_HIT_QUERY: &str = "implements rack";
/// A search that hits only the lead of "Workshop", which lacks that answer.
const NON_ANSWERING_QUERY: &str = "workshop opens";

/// Searches and checks that the result is the case the query stands for.
async fn search_that_misses_the_answer(client: &Client, query: &str) -> Value {
    let result = call(client, "wiki_search", json!({"query": query})).await;
    let output = success(&result).clone();
    let sections: Vec<&Value> = output["hits"]
        .as_array()
        .expect("hits")
        .iter()
        .map(|hit| &hit["section_path"])
        .collect();
    if query == ZERO_HIT_QUERY {
        assert!(sections.is_empty(), "{output}");
    } else {
        assert_eq!(sections, [&json!([])], "{output}");
    }
    output
}

#[tokio::test]
async fn enabled_a_search_that_misses_the_answer_leads_to_a_retrieval_report() {
    for query in [ZERO_HIT_QUERY, NON_ANSWERING_QUERY] {
        let fixture = Fixture::new();
        let database = fs::read(&fixture.database).unwrap();
        let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
        let (client, server) = connect(fixture.enabled(), wiki).await;

        let output = search_that_misses_the_answer(&client, query).await;
        let hint = output["hint"].as_str().expect("hint");
        for expected in [
            "report_gap",
            "retrieval_problem",
            "already-imported page or section",
            "at most once per task",
            "Zero hits alone prove neither a retrieval problem nor a missing page",
        ] {
            assert!(hint.contains(expected), "{query}: {hint}");
        }
        assert!(!fixture.reports.exists(), "searching records nothing");
        assert!(!fixture.queue.exists(), "searching queues nothing");
        assert_eq!(fs::read(&fixture.database).unwrap(), database);

        // The fallback pointed at an imported section, so the hint applies.
        let section = json!({"title": "Workshop", "section": {"section_path": ["Tools"]}});
        let page = call(&client, "wiki_page", section).await;
        assert_eq!(success(&page)["status"], "ok");
        let report = json!({
            "kind": "retrieval_problem",
            "query": query,
            "page": "Workshop",
            "section": "Tools",
        });
        let result = call(&client, TOOL, report).await;
        assert_eq!(success(&result)["is_new"], true, "{query}");
        assert_eq!(fixture.stored().len(), 1, "{query}");
        assert!(!fixture.queue.exists(), "not a missing page");
        shut_down(client, server).await;
    }
}

#[tokio::test]
async fn a_search_carries_no_hint_when_a_retrieval_report_could_not_be_recorded() {
    let fixture = Fixture::new();
    let sources = [
        ("disabled", fixture.source(GapReportSetting::Off)),
        (
            "enabled with no file",
            GapReportSource::unconfigured().with_writes(GapReportSetting::On),
        ),
    ];
    for (name, source) in sources {
        // Queue writes do not matter: they only serve `missing_page`.
        let wiki = fixture.wiki_with_queue(QueueWriteSetting::On);
        let (client, server) = connect(source, wiki).await;
        for query in [ZERO_HIT_QUERY, NON_ANSWERING_QUERY] {
            let output = search_that_misses_the_answer(&client, query).await;
            assert!(output.get("hint").is_none(), "{name}, {query}: {output}");
            assert!(!output.to_string().contains(TOOL), "{name}, {query}");
        }
        shut_down(client, server).await;
    }
}

#[tokio::test]
async fn the_search_hint_does_not_need_queue_writes() {
    let fixture = Fixture::new();
    let (client, server) = connect(fixture.enabled(), fixture.wiki()).await;
    let output = search_that_misses_the_answer(&client, ZERO_HIT_QUERY).await;
    assert!(output["hint"].is_string(), "{output}");
    shut_down(client, server).await;
}

#[tokio::test]
async fn with_queue_writes_the_instructions_name_the_missing_page_kind() {
    let fixture = Fixture::new();
    for (writes, expected) in [
        (QueueWriteSetting::On, true),
        (QueueWriteSetting::Off, false),
    ] {
        let (client, server) = connect(fixture.enabled(), fixture.wiki_with_queue(writes)).await;
        let instructions = client
            .peer_info()
            .and_then(|info| info.instructions.clone())
            .expect("instructions");
        assert_eq!(
            instructions.contains("missing_page"),
            expected,
            "{writes:?}"
        );
        assert!(instructions.contains("not evidence"), "{instructions}");
        shut_down(client, server).await;
    }
}

#[tokio::test]
async fn discovery_advertises_only_kinds_with_an_available_destination() {
    let fixture = Fixture::new();
    for (gaps, writes, reports, pages) in [
        (fixture.enabled(), QueueWriteSetting::Off, true, false),
        (
            GapReportSource::unconfigured(),
            QueueWriteSetting::On,
            false,
            true,
        ),
        (fixture.enabled(), QueueWriteSetting::On, true, true),
        (
            fixture.source(GapReportSetting::Off),
            QueueWriteSetting::On,
            false,
            false,
        ),
    ] {
        let (client, server) = connect(gaps, fixture.wiki_with_queue(writes)).await;
        let listed = tools(&client).await;
        let info = client.peer_info().unwrap();
        let instructions = info.instructions.as_deref().unwrap();
        let tool = listed.iter().find(|t| t.name == TOOL);
        let info = call(&client, "server_info", json!({})).await;
        let write_tools = success(&info)["write_tools"].as_array().unwrap();
        assert_eq!(write_tools.contains(&json!(TOOL)), reports || pages);
        assert_eq!(tool.is_some(), reports || pages);
        assert_eq!(instructions.contains(TOOL), reports || pages);
        for (kind, expected) in [
            ("missing_capability", reports),
            ("retrieval_problem", reports),
            ("missing_page", pages),
        ] {
            assert_eq!(instructions.contains(kind), expected, "{kind}");
            if let Some(tool) = tool {
                assert_eq!(
                    tool.description.as_deref().unwrap().contains(kind),
                    expected,
                    "{kind}"
                );
                let kinds = tool.input_schema["$defs"]["GapKindInput"]["oneOf"]
                    .as_array()
                    .unwrap();
                assert_eq!(kinds.iter().any(|v| v["const"] == kind), expected, "{kind}");
            }
        }
        shut_down(client, server).await;
    }
}
