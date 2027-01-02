//! Public contract tests with real SDK routing over an in-memory transport.

use std::collections::BTreeSet;
use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use mcp_tool_contract::{
    McpTool, NoArgs, RegistrationError, ToolFailure, ToolMetadata, into_route,
};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, ServerHandler, ServiceError, ServiceExt,
    handler::server::router::tool::{ToolRoute, ToolRouter},
    model::{
        CallToolRequestParams, CallToolResult, ErrorCode, ErrorData, JsonObject, ProtocolVersion,
        ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
    },
    schemars::JsonSchema,
    service::{RoleClient, RunningService},
    tool_handler,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

type Client = RunningService<RoleClient, ()>;

#[derive(Debug, Clone)]
struct Harness {
    router: ToolRouter<Self>,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "rmcp generates the async routing methods"
)]
#[tool_handler(router = self.router)]
impl ServerHandler for Harness {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}

impl Harness {
    fn new() -> Self {
        Self {
            router: ToolRouter::new(),
        }
    }

    // Server-side ownership: the SDK insertion itself replaces by name.
    fn register(&mut self, route: ToolRoute<Self>) -> Result<(), &'static str> {
        if self.router.map.contains_key(route.name()) {
            return Err("duplicate tool name");
        }
        self.router.add_route(route);
        Ok(())
    }

    #[expect(clippy::unwrap_used, reason = "fixture registration must succeed")]
    fn add<T: McpTool>(&mut self, tool: T) {
        self.register(into_route(tool).unwrap()).unwrap();
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "fixture server must initialise and stop cleanly"
)]
fn start(server: Harness, server_io: tokio::io::DuplexStream) -> JoinHandle<()> {
    tokio::spawn(async move {
        server
            .serve(server_io)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    })
}

#[expect(clippy::unwrap_used, reason = "fixture client must initialise")]
async fn connect(server: Harness) -> (Client, JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(16 * 1024);
    let running = start(server, server_io);
    (().serve(client_io).await.unwrap(), running)
}

// Each version uses its own real SDK lifecycle and result conversion.
#[expect(
    clippy::unwrap_used,
    reason = "fixture client must negotiate the requested version"
)]
async fn connect_with_version(
    server: Harness,
    version: &ProtocolVersion,
) -> (Client, JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(16 * 1024);
    let running = start(server, server_io);
    let lifecycle = if *version == ProtocolVersion::V_2026_07_28 {
        ClientLifecycleMode::Discover {
            preferred_versions: vec![version.clone()],
        }
    } else {
        ClientLifecycleMode::Initialize
    };
    let client = tokio::time::timeout(
        Duration::from_secs(5),
        ().serve_with_lifecycle(client_io, lifecycle),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(client.peer_info().unwrap().protocol_version, *version);
    (client, running)
}

#[expect(
    clippy::unwrap_used,
    reason = "fixture shutdown must finish within its deadline"
)]
async fn finish(client: Client, running: JoinHandle<()>) {
    drop(client);
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap();
}

async fn call(
    client: &Client,
    name: &'static str,
    arguments: Option<Value>,
) -> Result<CallToolResult, ServiceError> {
    let mut request = CallToolRequestParams::new(name);
    if let Some(Value::Object(object)) = arguments {
        request = request.with_arguments(object);
    }
    client.call_tool(request).await
}

fn annotations(title: &str, reads: bool) -> ToolAnnotations {
    ToolAnnotations::with_title(title)
        .read_only(reads)
        .destructive(false)
        .idempotent(reads)
        .open_world(false)
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct ScaleRequest {
    #[serde(rename = "amount")]
    #[schemars(range(min = 1, max = 10))]
    value: u32,
    #[serde(default)]
    bonus: u32,
}

#[derive(Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ScaleResponse {
    total: u64,
    label: Option<String>,
}

struct Scale {
    name: &'static str,
    offset: u32,
    calls: Arc<AtomicUsize>,
}

impl McpTool for Scale {
    type Request = ScaleRequest;
    type Response = ScaleResponse;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            self.name,
            "Add a configured offset",
            annotations("Scale", true),
        )
    }

    fn execute(
        &self,
        request: Self::Request,
    ) -> impl Future<Output = Result<Self::Response, ToolFailure<()>>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        ready(if (1..=10).contains(&request.value) {
            Ok(ScaleResponse {
                total: u64::from(request.value) + u64::from(request.bonus) + u64::from(self.offset),
                label: None,
            })
        } else {
            Err(ToolFailure::Text("amount must be between 1 and 10".into()))
        })
    }
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
enum Kind {
    Note,
    Report,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct RecordRequest {
    kind: Kind,
    number: u32,
}

#[derive(Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct RecordResponse {
    written: u32,
}

#[derive(Serialize)]
struct RecordFailure {
    status: &'static str,
}

struct Record {
    reports: bool,
    writes: Arc<AtomicUsize>,
}

impl McpTool for Record {
    type Request = RecordRequest;
    type Response = RecordResponse;
    type Failure = RecordFailure;

    fn metadata(&self) -> ToolMetadata {
        let description = if self.reports {
            "Record notes and reports"
        } else {
            "Record notes only"
        };
        ToolMetadata::new("record", description, annotations("Record", false))
    }

    fn refine_input_schema(&self, schema: &mut JsonObject) -> Result<(), RegistrationError> {
        if !self.reports {
            let kind = schema
                .get_mut("properties")
                .and_then(|value| value.get_mut("kind"))
                .ok_or(RegistrationError::InvalidInputSchema)?;
            // The generated property admits both enum values; narrow that one
            // property when a report destination is not configured.
            *kind = json!({"type": "string", "enum": ["note"]});
        }
        Ok(())
    }

    async fn execute(
        &self,
        request: Self::Request,
    ) -> Result<Self::Response, ToolFailure<Self::Failure>> {
        tokio::task::yield_now().await;
        if matches!(request.kind, Kind::Report) && !self.reports {
            return Err(ToolFailure::Payload(RecordFailure {
                status: "unavailable",
            }));
        }
        match request.number {
            0 => Err(ToolFailure::Payload(RecordFailure {
                status: "invalid_number",
            })),
            1 => Err(ToolFailure::Protocol(ErrorData::invalid_params(
                "number is reserved",
                None,
            ))),
            2 => Err(ToolFailure::Protocol(ErrorData::internal_error(
                "record task failed",
                None,
            ))),
            written => {
                self.writes.fetch_add(1, Ordering::SeqCst);
                Ok(RecordResponse { written })
            }
        }
    }
}

// Scalar output exercises SDK compatibility for old protocol versions.
struct Status;

impl McpTool for Status {
    type Request = NoArgs;
    type Response = u32;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new("status", "Static status", annotations("Status", true))
    }

    fn execute(
        &self,
        _: Self::Request,
    ) -> impl Future<Output = Result<Self::Response, ToolFailure<()>>> + Send {
        ready(Ok(7))
    }
}

#[derive(JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct BrokenResponse {}

impl Serialize for BrokenResponse {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("PRIVATE_SENTINEL"))
    }
}

struct Broken {
    payload: bool,
}

impl McpTool for Broken {
    type Request = NoArgs;
    type Response = BrokenResponse;
    type Failure = BrokenResponse;

    fn metadata(&self) -> ToolMetadata {
        let name = if self.payload {
            "broken_failure"
        } else {
            "broken_success"
        };
        ToolMetadata::new(
            name,
            "Synthetic encoding failure",
            annotations("Broken", true),
        )
    }

    fn execute(
        &self,
        _: NoArgs,
    ) -> impl Future<Output = Result<BrokenResponse, ToolFailure<BrokenResponse>>> + Send {
        ready(if self.payload {
            Err(ToolFailure::Payload(BrokenResponse {}))
        } else {
            Ok(BrokenResponse {})
        })
    }
}

struct RegistrationTool {
    metadata: ToolMetadata,
    refinement: Result<(), RegistrationError>,
}

impl McpTool for RegistrationTool {
    type Request = NoArgs;
    type Response = u32;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        self.metadata.clone()
    }

    fn refine_input_schema(&self, _: &mut JsonObject) -> Result<(), RegistrationError> {
        self.refinement
    }

    fn execute(&self, _: NoArgs) -> impl Future<Output = Result<u32, ToolFailure<()>>> + Send {
        ready(Ok(0))
    }
}

struct BadInput;

impl McpTool for BadInput {
    type Request = u32;
    type Response = u32;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "bad_input",
            "Invalid input schema",
            annotations("Bad", true),
        )
    }

    fn execute(&self, request: u32) -> impl Future<Output = Result<u32, ToolFailure<()>>> + Send {
        ready(Ok(request))
    }
}

// Always fails with the configured protocol error.
struct Rejecting {
    error: ErrorData,
}

impl McpTool for Rejecting {
    type Request = NoArgs;
    type Response = u32;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "rejecting",
            "Synthetic protocol failure",
            annotations("Rejecting", true),
        )
    }

    fn execute(&self, _: NoArgs) -> impl Future<Output = Result<u32, ToolFailure<()>>> + Send {
        ready(Err(ToolFailure::Protocol(self.error.clone())))
    }
}

// Overwrites one root keyword of an otherwise valid generated schema.
struct Refined {
    keyword: &'static str,
    value: Value,
}

impl McpTool for Refined {
    type Request = NoArgs;
    type Response = u32;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "refined",
            "Synthetic schema refinement",
            annotations("Refined", true),
        )
    }

    fn refine_input_schema(&self, schema: &mut JsonObject) -> Result<(), RegistrationError> {
        schema.insert(self.keyword.into(), self.value.clone());
        Ok(())
    }

    fn execute(&self, _: NoArgs) -> impl Future<Output = Result<u32, ToolFailure<()>>> + Send {
        ready(Ok(0))
    }
}

struct Fixture {
    server: Harness,
    calls: Arc<AtomicUsize>,
    writes: Arc<AtomicUsize>,
}

fn fixture(record: Option<bool>) -> Fixture {
    let calls = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));
    let mut server = Harness::new();
    server.add(Scale {
        name: "scale",
        offset: 10,
        calls: Arc::clone(&calls),
    });
    server.add(Status);
    if let Some(reports) = record {
        server.add(Record {
            reports,
            writes: Arc::clone(&writes),
        });
    }
    Fixture {
        server,
        calls,
        writes,
    }
}

#[expect(clippy::unwrap_used, reason = "assertion helper requires text content")]
fn text(result: &CallToolResult) -> &str {
    &result.content.first().unwrap().as_text().unwrap().text
}

fn assert_tool_error(result: &CallToolResult) {
    assert_eq!(result.is_error, Some(true));
    assert!(result.structured_content.is_none());
    assert!(!text(result).contains("PRIVATE_SENTINEL"));
}

#[expect(
    clippy::panic,
    reason = "assertion helper reports incorrect error category"
)]
fn assert_protocol_error(error: &ServiceError, expected: ErrorCode) {
    let ServiceError::McpError(data) = error else {
        panic!("not a protocol error: {error:?}");
    };
    assert_eq!(data.code, expected);
    assert!(!data.message.contains("PRIVATE_SENTINEL"));
    assert!(data.data.is_none());
}

#[expect(
    clippy::unwrap_used,
    reason = "assertion helper requires a discovered tool"
)]
fn find_tool<'a>(tools: &'a [Tool], name: &str) -> &'a Tool {
    tools.iter().find(|tool| tool.name == name).unwrap()
}

// Shared assertions take consumer-owned fixtures, not a particular endpoint's
// private implementation. These deliberately return a diagnostic for the
// negative conformance check instead of catching a panic.
fn check_success(result: &CallToolResult, expected: &Value) -> Result<(), &'static str> {
    check_result(result, Some(expected), expected)
}

fn check_result(
    result: &CallToolResult,
    structured: Option<&Value>,
    expected: &Value,
) -> Result<(), &'static str> {
    if result.is_error == Some(true) {
        return Err("success was classified as an error");
    }
    if result.structured_content.as_ref() != structured {
        return Err("structured result differs from contract");
    }
    if serde_json::from_str::<Value>(text(result)).as_ref().ok() != Some(expected) {
        return Err("text fallback differs from contract");
    }
    Ok(())
}

fn check_metadata(tool: &Tool, description: &str, expected: &ToolAnnotations) {
    assert_eq!(tool.description.as_deref(), Some(description));
    assert_eq!(tool.annotations.as_ref(), Some(expected));
    assert_eq!(tool.input_schema.get("type"), Some(&json!("object")));
}

// What one endpoint supplies for the shared checks.
struct ConformanceCase {
    name: &'static str,
    description: &'static str,
    annotations: ToolAnnotations,
    check_schemas: fn(&Tool),
    // Every entry is called and must produce `expected`.
    arguments: Vec<Option<Value>>,
    expected: Value,
}

// Coverage is recorded only after a tool's checks and a call have succeeded,
// then compared with discovery, so neither side can be listed by hand.
#[expect(clippy::unwrap_used, reason = "fixture service must answer")]
async fn check_registry(client: &Client, cases: &[ConformanceCase]) -> Result<(), String> {
    let tools = client.list_all_tools().await.unwrap();
    let version = &client.peer_info().unwrap().protocol_version;
    let mut covered = BTreeSet::new();
    for case in cases {
        // The SDK gives legacy peers neither schema nor structured content for
        // non-object output, only the text fallback.
        let structured = (case.expected.is_object() || *version == ProtocolVersion::V_2026_07_28)
            .then_some(&case.expected);
        let tool = find_tool(&tools, case.name);
        assert_eq!(tool.output_schema.is_some(), structured.is_some());
        check_metadata(tool, case.description, &case.annotations);
        (case.check_schemas)(tool);
        for arguments in &case.arguments {
            let result = call(client, case.name, arguments.clone()).await.unwrap();
            check_result(&result, structured, &case.expected)
                .map_err(|problem| format!("{}: {problem}", case.name))?;
            covered.insert(case.name);
        }
    }
    let uncovered: Vec<_> = tools
        .iter()
        .map(|tool| tool.name.as_ref())
        .filter(|name| !covered.contains(name))
        .collect();
    if uncovered.is_empty() {
        Ok(())
    } else {
        Err(format!("no conformance call for: {}", uncovered.join(", ")))
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "assertion helper requires an output schema"
)]
fn check_scale_schemas(tool: &Tool) {
    let properties = &tool.input_schema["properties"];
    assert_eq!(
        tool.input_schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(properties["amount"]["minimum"], 1);
    assert_eq!(properties["amount"]["maximum"], 10);
    assert_eq!(tool.input_schema["required"], json!(["amount"]));
    assert_eq!(tool.input_schema["additionalProperties"], false);
    assert_eq!(properties["bonus"]["default"], 0);
    assert_eq!(
        tool.output_schema.as_ref().unwrap()["properties"]["total"]["type"],
        "integer"
    );
}

// The SDK's own empty input schema, which it publishes for an argumentless tool.
fn check_status_schemas(tool: &Tool) {
    assert_eq!(
        Value::Object(tool.input_schema.as_ref().clone()),
        json!({"type": "object", "properties": {}})
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "assertion helper requires a resolvable reference"
)]
fn check_record_kinds(tool: &Tool, expected: &Value) {
    // Schemars may place the enum in a local schema definition.
    let schema = Value::Object(tool.input_schema.as_ref().clone());
    let kind = &schema["properties"]["kind"];
    let kind = kind["$ref"].as_str().map_or(kind, |reference| {
        schema
            .pointer(reference.strip_prefix('#').unwrap())
            .unwrap()
    });
    assert_eq!(kind["enum"], *expected);
}

fn scale_case() -> ConformanceCase {
    ConformanceCase {
        name: "scale",
        description: "Add a configured offset",
        annotations: annotations("Scale", true),
        check_schemas: check_scale_schemas,
        arguments: vec![Some(json!({"amount": 3}))],
        expected: json!({"total": 13, "label": null}),
    }
}

fn status_case() -> ConformanceCase {
    ConformanceCase {
        name: "status",
        description: "Static status",
        annotations: annotations("Status", true),
        check_schemas: check_status_schemas,
        arguments: vec![None, Some(json!({}))],
        expected: json!(7),
    }
}

fn record_case(reports: bool) -> ConformanceCase {
    let (description, check_schemas): (_, fn(&Tool)) = if reports {
        ("Record notes and reports", |tool| {
            check_record_kinds(tool, &json!(["note", "report"]));
        })
    } else {
        ("Record notes only", |tool| {
            check_record_kinds(tool, &json!(["note"]));
        })
    };
    ConformanceCase {
        name: "record",
        description,
        annotations: annotations("Record", false),
        check_schemas,
        arguments: vec![Some(json!({"kind": "note", "number": 3}))],
        expected: json!({"written": 3}),
    }
}

#[expect(clippy::unwrap_used, reason = "fixture service must answer")]
async fn check_configured_registry(reports: Option<bool>, version: &ProtocolVersion) {
    let Fixture {
        server,
        calls,
        writes,
    } = fixture(reports);
    let (client, running) = connect_with_version(server, version).await;
    client.list_all_tools().await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(writes.load(Ordering::SeqCst), 0);

    let mut cases = vec![scale_case(), status_case()];
    cases.extend(reports.map(record_case));
    assert_eq!(check_registry(&client, &cases).await, Ok(()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        writes.load(Ordering::SeqCst),
        usize::from(reports.is_some())
    );

    if reports.is_none() {
        let tools = client.list_all_tools().await.unwrap();
        assert!(tools.iter().all(|tool| tool.name != "record"));
        let arguments = Some(json!({"kind": "note", "number": 3}));
        assert!(call(&client, "record", arguments).await.is_err());
    }
    finish(client, running).await;
}

#[tokio::test]
async fn discovery_and_conformance_cover_the_configured_registry() {
    for version in [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28] {
        for reports in [None, Some(false), Some(true)] {
            check_configured_registry(reports, &version).await;
        }
    }
}

#[tokio::test]
async fn conformance_coverage_detects_tools_that_were_not_exercised() {
    let (client, running) = connect(fixture(Some(true)).server).await;
    let uncalled_status = ConformanceCase {
        arguments: Vec::new(),
        ..status_case()
    };
    for (cases, uncovered) in [
        (vec![scale_case(), status_case()], "record"),
        (vec![scale_case(), record_case(true)], "status"),
        (
            vec![scale_case(), uncalled_status, record_case(true)],
            "status",
        ),
    ] {
        assert_eq!(
            check_registry(&client, &cases).await,
            Err(format!("no conformance call for: {uncovered}"))
        );
    }
    finish(client, running).await;
}

#[tokio::test]
async fn typed_calls_are_isolated_and_can_run_concurrently() {
    let Fixture {
        server,
        calls,
        writes,
    } = fixture(Some(true));
    let (client, running) = connect(server).await;
    for amount in [1, 10] {
        let (scale, record) = tokio::join!(
            call(
                &client,
                "scale",
                Some(json!({"amount": amount, "bonus": 2}))
            ),
            call(
                &client,
                "record",
                Some(json!({"kind": "report", "number": 4}))
            ),
        );
        check_success(
            &scale.unwrap(),
            &json!({"total": amount + 12, "label": null}),
        )
        .unwrap();
        check_success(&record.unwrap(), &json!({"written": 4})).unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(writes.load(Ordering::SeqCst), 2);
    finish(client, running).await;
    assert_eq!(Arc::strong_count(&calls), 1);
    assert_eq!(Arc::strong_count(&writes), 1);
}

#[tokio::test]
async fn structural_rejections_never_invoke_the_endpoint() {
    let Fixture {
        server,
        calls,
        writes,
    } = fixture(Some(false));
    let (client, running) = connect(server).await;
    for args in [
        None,
        Some(json!({})),
        Some(json!({"amount": "PRIVATE_SENTINEL"})),
        Some(json!({"amount": -1})),
        Some(json!({"amount": 1, "PRIVATE_SENTINEL": 2})),
    ] {
        let result = call(&client, "scale", args).await.unwrap();
        assert_tool_error(&result);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let invalid = call(
        &client,
        "record",
        Some(json!({"kind": "PRIVATE_SENTINEL", "number": 3})),
    )
    .await
    .unwrap();
    assert_tool_error(&invalid);
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    finish(client, running).await;
}

#[tokio::test]
async fn semantic_failures_keep_their_wire_categories_without_writes() {
    let Fixture { server, writes, .. } = fixture(Some(false));
    let (client, running) = connect(server).await;
    for amount in [0, 11] {
        let result = call(&client, "scale", Some(json!({"amount": amount})))
            .await
            .unwrap();
        assert_tool_error(&result);
        assert_eq!(text(&result), "amount must be between 1 and 10");
    }
    for (kind, number, status) in [("report", 3, "unavailable"), ("note", 0, "invalid_number")] {
        let result = call(
            &client,
            "record",
            Some(json!({"kind": kind, "number": number})),
        )
        .await
        .unwrap();
        assert_tool_error(&result);
        assert_eq!(
            serde_json::from_str::<Value>(text(&result)).unwrap(),
            json!({"status": status})
        );
    }
    for (number, code) in [
        (1, ErrorCode::INVALID_PARAMS),
        (2, ErrorCode::INTERNAL_ERROR),
    ] {
        let error = call(
            &client,
            "record",
            Some(json!({"kind": "note", "number": number})),
        )
        .await
        .unwrap_err();
        assert_protocol_error(&error, code);
    }
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    finish(client, running).await;
}

#[tokio::test]
async fn encoding_failures_are_safe_internal_protocol_errors() {
    let mut server = Harness::new();
    server.add(Broken { payload: false });
    server.add(Broken { payload: true });
    let (client, running) = connect(server).await;
    for name in ["broken_failure", "broken_success"] {
        assert_protocol_error(
            &call(&client, name, None).await.unwrap_err(),
            ErrorCode::INTERNAL_ERROR,
        );
    }
    finish(client, running).await;
}

#[tokio::test]
async fn invalid_route_construction_and_duplicate_names_do_not_replace_a_tool() {
    let Fixture {
        mut server, calls, ..
    } = fixture(None);
    for name in ["", "bad name", "bad/name"] {
        let route = into_route::<Harness, _>(Scale {
            name,
            offset: 0,
            calls: Arc::clone(&calls),
        });
        assert!(matches!(route, Err(RegistrationError::InvalidName)));
    }
    assert!(matches!(
        into_route::<Harness, _>(BadInput),
        Err(RegistrationError::InvalidInputSchema)
    ));
    assert_eq!(
        server.register(
            into_route(Scale {
                name: "scale",
                offset: 99,
                calls: Arc::clone(&calls),
            })
            .unwrap()
        ),
        Err("duplicate tool name")
    );
    let (client, running) = connect(server).await;
    assert_eq!(client.list_all_tools().await.unwrap().len(), 2);
    check_success(
        &call(&client, "scale", Some(json!({"amount": 1})))
            .await
            .unwrap(),
        &json!({"total": 11, "label": null}),
    )
    .unwrap();
    finish(client, running).await;
}

#[test]
fn registration_accepts_names_up_to_128_characters() {
    const TOO_LONG: &str = concat!(
        "abcdefghijklmnopqrstuvwxyz012345",
        "abcdefghijklmnopqrstuvwxyz012345",
        "abcdefghijklmnopqrstuvwxyz012345",
        "abcdefghijklmnopqrstuvwxyz012345",
        "x",
    );
    let route = |name| {
        into_route::<Harness, _>(Scale {
            name,
            offset: 0,
            calls: Arc::new(AtomicUsize::new(0)),
        })
    };
    let (limit, _) = TOO_LONG.split_at(128);
    assert_eq!(TOO_LONG.len(), 129);
    assert!(route("a").is_ok());
    assert!(route(limit).is_ok());
    assert!(matches!(
        route(TOO_LONG),
        Err(RegistrationError::InvalidName)
    ));
}

#[test]
fn registration_rejects_incomplete_metadata() {
    let complete = annotations("Example", true);
    let mut missing_title = complete.clone();
    missing_title.title = None;
    let mut missing_read_only = complete.clone();
    missing_read_only.read_only_hint = None;
    let mut missing_destructive = complete.clone();
    missing_destructive.destructive_hint = None;
    let mut missing_idempotent = complete.clone();
    missing_idempotent.idempotent_hint = None;
    let mut missing_open_world = complete.clone();
    missing_open_world.open_world_hint = None;

    for (case, description, hints) in [
        ("blank description", "  ", complete),
        ("missing title", "Example", missing_title),
        ("blank title", "Example", annotations(" ", true)),
        ("read-only", "Example", missing_read_only),
        ("destructive", "Example", missing_destructive),
        ("idempotent", "Example", missing_idempotent),
        ("open-world", "Example", missing_open_world),
    ] {
        let route = into_route::<Harness, _>(RegistrationTool {
            metadata: ToolMetadata::new("example", description, hints),
            refinement: Ok(()),
        });
        assert!(
            matches!(route, Err(RegistrationError::IncompleteMetadata)),
            "{case}"
        );
    }
}

#[test]
fn registration_propagates_refinement_failure_even_with_a_valid_schema() {
    let route = into_route::<Harness, _>(RegistrationTool {
        metadata: ToolMetadata::new("example", "Example", annotations("Example", true)),
        refinement: Err(RegistrationError::InvalidInputSchema),
    });
    assert!(matches!(route, Err(RegistrationError::InvalidInputSchema)));
}

// A request type with only optional fields is not `NoArgs`, so it keeps the
// dialect key its generated schema carries.
#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct OptionalRequest {
    #[serde(default)]
    limit: u32,
}

struct OptionalArguments;

impl McpTool for OptionalArguments {
    type Request = OptionalRequest;
    type Response = u32;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new(
            "optional_arguments",
            "Synthetic optional arguments",
            annotations("Optional", true),
        )
    }

    fn execute(
        &self,
        request: Self::Request,
    ) -> impl Future<Output = Result<u32, ToolFailure<()>>> + Send {
        ready(Ok(request.limit))
    }
}

#[test]
fn request_without_required_fields_keeps_its_generated_dialect_key() {
    let route = into_route::<Harness, _>(OptionalArguments).unwrap();
    assert_eq!(
        route.attr.input_schema.get("$schema"),
        Some(&json!("https://json-schema.org/draft/2020-12/schema"))
    );
    assert_eq!(
        route.attr.input_schema["properties"]["limit"]["type"],
        "integer"
    );
}

#[test]
fn malformed_refined_schema_keywords_are_rejected_at_registration() {
    for (keyword, value) in [
        ("type", json!("string")),
        ("type", json!(["object"])),
        ("properties", json!(42)),
        ("properties", json!(null)),
        ("properties", json!({"field": 42})),
        ("required", json!("field")),
        ("required", json!([1])),
        ("additionalProperties", json!(42)),
        ("additionalProperties", json!(null)),
        ("$defs", json!([])),
        ("$defs", json!({"Field": "string"})),
    ] {
        let route = into_route::<Harness, _>(Refined {
            keyword,
            value: value.clone(),
        });
        assert!(
            matches!(route, Err(RegistrationError::InvalidInputSchema)),
            "accepted {keyword}: {value}"
        );
    }
}

#[test]
fn well_formed_refined_schema_keywords_are_discovered_unchanged() {
    for (keyword, value) in [
        (
            "properties",
            json!({"any": true, "text": {"type": "string"}}),
        ),
        ("required", json!(["field"])),
        ("additionalProperties", json!(false)),
        ("additionalProperties", json!({"type": "string"})),
        ("$defs", json!({"Field": {"type": "string"}})),
    ] {
        let route = into_route::<Harness, _>(Refined {
            keyword,
            value: value.clone(),
        })
        .unwrap();
        assert_eq!(route.attr.input_schema.get(keyword), Some(&value));
    }
}

#[tokio::test]
async fn conformance_check_detects_an_intentionally_wrong_implementation() {
    let mut server = Harness::new();
    server.add(Scale {
        name: "scale",
        offset: 99,
        calls: Arc::new(AtomicUsize::new(0)),
    });
    let (client, running) = connect(server).await;
    let result = call(&client, "scale", Some(json!({"amount": 1})))
        .await
        .unwrap();
    assert_eq!(
        check_success(&result, &json!({"total": 11, "label": null})),
        Err("structured result differs from contract")
    );
    finish(client, running).await;
}

// Both real SDK lifecycle modes exercise protocol-specific result conversion.
#[tokio::test]
async fn sdk_preserves_legacy_text_fallback_and_current_structured_scalar() {
    for version in [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28] {
        let (client, running) = connect_with_version(fixture(Some(false)).server, &version).await;

        let result = call(&client, "status", None).await.unwrap();
        assert_ne!(result.is_error, Some(true));
        assert_eq!(text(&result), "7");
        if version == ProtocolVersion::V_2026_07_28 {
            assert_eq!(result.structured_content, Some(json!(7)));
        } else {
            assert!(result.structured_content.is_none());
        }
        let error = call(
            &client,
            "record",
            Some(json!({"kind": "note", "number": 1})),
        )
        .await
        .unwrap_err();
        assert_protocol_error(&error, ErrorCode::INVALID_PARAMS);
        finish(client, running).await;
    }
}

#[expect(
    clippy::panic,
    reason = "assertion helper reports a lost protocol classification"
)]
async fn received_protocol_error(error: ErrorData, version: &ProtocolVersion) -> ErrorData {
    let mut server = Harness::new();
    server.add(Rejecting { error });
    let (client, running) = connect_with_version(server, version).await;
    let outcome = call(&client, "rejecting", None).await;
    finish(client, running).await;
    match outcome {
        Err(ServiceError::McpError(received)) => received,
        other => panic!("not a protocol error: {other:?}"),
    }
}

// The pinned SDK router turns invalid-params errors with its own argument
// decoding prefix into tool errors, whichever layer raised them.
#[tokio::test]
async fn protocol_failures_with_the_sdk_reserved_prefix_stay_protocol_errors() {
    for version in [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28] {
        for data in [None, Some(json!({"field": "amount"}))] {
            let error = ErrorData::invalid_params(
                "failed to deserialize parameters: reserved",
                data.clone(),
            );
            assert_eq!(
                received_protocol_error(error, &version).await,
                ErrorData::invalid_params(
                    "invalid parameters: failed to deserialize parameters: reserved",
                    data,
                )
            );
        }
    }
}

#[tokio::test]
async fn other_protocol_failures_reach_the_client_unchanged() {
    for version in [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28] {
        for error in [
            ErrorData::invalid_params("number is reserved", Some(json!({"number": 1}))),
            ErrorData::invalid_params("failed to deserialize parameters", None),
            ErrorData::invalid_params("note: failed to deserialize parameters: x", None),
            ErrorData::internal_error("failed to deserialize parameters: x", None),
        ] {
            assert_eq!(
                received_protocol_error(error.clone(), &version).await,
                error
            );
        }
    }
}
