//! Public contract tests: each check accepts a conforming synthetic endpoint
//! and rejects a deliberately wrong one.

use std::borrow::Cow;
use std::fmt::Debug;
use std::future::{Future, pending, ready};
use std::time::Duration;

use mcp_tool_contract::{McpTool, ToolFailure, ToolMetadata};
use mcp_tool_contract_testkit::{
    Failure, TestServer, VERSIONS, call_tool, check_all_tools_called, check_discovery_entry,
    check_malformed, check_result, connect, error_text, negotiated, protocol_error, success,
    tool_error, wire_result,
};
use rmcp::{
    ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
        ProtocolVersion, ServerCapabilities, ServerConfig, ToolAnnotations,
    },
    schemars::JsonSchema,
    service::{RequestContext, RoleServer},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

// ---- synthetic endpoints ----

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct GreetRequest {
    name: String,
}

#[derive(Serialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct Greeting {
    greeting: String,
}

fn metadata(name: &'static str, description: &'static str) -> ToolMetadata {
    ToolMetadata::new(
        name,
        description,
        ToolAnnotations::with_title("Synthetic")
            .read_only(true)
            .destructive(false)
            .idempotent(true)
            .open_world(false),
    )
}

struct Greet {
    name: &'static str,
    word: &'static str,
}

const GREET: Greet = Greet {
    name: "greet",
    word: "Hello",
};

impl McpTool for Greet {
    type Request = GreetRequest;
    type Response = Greeting;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        metadata(self.name, "Greets someone")
    }

    fn execute(
        &self,
        request: GreetRequest,
    ) -> impl Future<Output = Result<Greeting, ToolFailure<()>>> + Send {
        ready(match request.name.as_str() {
            "nobody" => Err(ToolFailure::Text("nobody to greet".to_owned())),
            "reserved" => Err(ToolFailure::Protocol(ErrorData::invalid_params(
                "name is reserved",
                None,
            ))),
            name => Ok(Greeting {
                greeting: format!("{} {name}", self.word),
            }),
        })
    }
}

/// Wrong on purpose: it accepts any object.
struct Lenient;

impl McpTool for Lenient {
    type Request = Map<String, Value>;
    type Response = Greeting;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        metadata("lenient", "Accepts anything")
    }

    fn execute(
        &self,
        _: Self::Request,
    ) -> impl Future<Output = Result<Greeting, ToolFailure<()>>> + Send {
        ready(Ok(Greeting {
            greeting: "Hello".to_owned(),
        }))
    }
}

/// Never answers, like a fake that cannot serve a request.
struct Silent;

impl McpTool for Silent {
    type Request = Map<String, Value>;
    type Response = Greeting;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        metadata("silent", "Never answers")
    }

    fn execute(
        &self,
        _: Self::Request,
    ) -> impl Future<Output = Result<Greeting, ToolFailure<()>>> + Send {
        pending()
    }
}

/// A hand-written SDK server returning a result no contract endpoint can.
struct Canned {
    result: CallToolResult,
    versions: &'static [ProtocolVersion],
}

impl Canned {
    const fn returning(result: CallToolResult) -> Self {
        Self {
            result,
            versions: ProtocolVersion::KNOWN_VERSIONS,
        }
    }
}

impl ServerHandler for Canned {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(self.versions)
    }

    fn call_tool(
        &self,
        _: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + Send + '_ {
        ready(Ok(self.result.clone().into()))
    }
}

// ---- helpers ----

fn server_with<T: McpTool>(tool: T) -> TestServer {
    let mut server = TestServer::default();
    assert_eq!(server.register(tool), Ok(()));
    server
}

/// The message of a check that has to fail.
fn problem<T: Debug>(outcome: Result<T, Failure>) -> String {
    assert!(outcome.is_err(), "the check should fail: {outcome:?}");
    outcome
        .err()
        .map_or_else(String::new, |failure| failure.to_string())
}

/// A failure names the broken guarantee, the tool and the lifecycle.
#[track_caller]
fn assert_names(message: &str, tool: &str, version: &ProtocolVersion, guarantee: &str) {
    for part in [&format!("`{tool}`"), version.as_str(), guarantee] {
        assert!(message.contains(part), "no {part:?} in: {message}");
    }
}

fn name(name: &str) -> Value {
    json!({ "name": name })
}

const HELLO: &str = r#"{"greeting":"Hello Ada"}"#;

const GREET_ENTRY: &str = r#"{
    "name": "greet",
    "description": "Greets someone",
    "inputSchema": {
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "additionalProperties": false,
        "properties": { "name": { "type": "string" } },
        "required": ["name"],
        "type": "object"
    },
    "outputSchema": {
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "properties": { "greeting": { "type": "string" } },
        "required": ["greeting"],
        "type": "object"
    },
    "annotations": {
        "title": "Synthetic",
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    }
}"#;

// ---- the test server ----

#[tokio::test]
async fn a_test_server_offers_only_the_endpoints_it_was_given() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();
        let tools = client.list_all_tools().await.unwrap();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        assert_eq!(names, ["greet"], "{version}");
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_test_server_refuses_a_taken_name_and_keeps_the_first_endpoint() {
    let mut server = server_with(GREET);
    let message = problem(server.register(Greet {
        word: "Goodbye",
        ..GREET
    }));
    assert!(
        message.contains("`greet` is already registered"),
        "{message}"
    );

    let client = connect(server, &VERSIONS[0]).await.unwrap();
    check_result(
        &client,
        "greet",
        Some(&name("Ada")),
        &success(HELLO).unwrap(),
    )
    .await
    .unwrap();
}

#[test]
fn a_test_server_refuses_an_endpoint_the_contract_rejects() {
    let message = problem(TestServer::default().register(Greet {
        name: "not a name",
        ..GREET
    }));
    assert!(message.contains("invalid MCP tool name"), "{message}");
}

// ---- connections ----

// Consumers loop over `VERSIONS`, so a missing lifecycle would go unnoticed.
#[test]
fn both_supported_lifecycles_are_listed() {
    assert_eq!(
        VERSIONS.each_ref().map(ProtocolVersion::as_str),
        ["2025-11-25", "2026-07-28"]
    );
}

#[tokio::test]
async fn each_lifecycle_is_negotiated_and_remembered() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();
        assert_eq!(client.version(), &version);
        assert_eq!(client.peer_info().unwrap().protocol_version, version);
        client.list_all_tools().await.unwrap();
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_connection_that_negotiates_another_version_is_refused() {
    let server = Canned {
        versions: &[ProtocolVersion::V_2025_06_18],
        ..Canned::returning(CallToolResult::success(Vec::new()))
    };
    let version = ProtocolVersion::V_2025_11_25;
    let message = problem(connect(server, &version).await);
    for part in ["2025-11-25", "negotiated 2025-06-18"] {
        assert!(message.contains(part), "{message}");
    }
}

// The newer lifecycle starts serving at the first request after discovery.
#[tokio::test]
async fn closing_reports_a_server_that_did_not_end_cleanly() {
    let version = ProtocolVersion::V_2026_07_28;
    let client = connect(server_with(GREET), &version).await.unwrap();
    let message = problem(client.close().await);
    assert!(message.contains("2026-07-28"), "{message}");
    assert!(message.contains("server"), "{message}");
}

#[tokio::test]
async fn closing_reports_a_server_task_that_was_ended() {
    let client = connect(server_with(GREET), &VERSIONS[0]).await.unwrap();
    client.server_abort_handle().abort();
    let message = problem(client.close().await);
    assert!(message.contains("the server task failed"), "{message}");
}

#[tokio::test]
async fn ending_the_server_fails_a_call_that_would_never_be_answered() {
    for version in VERSIONS {
        let client = connect(server_with(Silent), &version).await.unwrap();
        let server = client.server_abort_handle();
        let (outcome, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(call_tool(&client, "silent", None), async {
                tokio::task::yield_now().await;
                server.abort();
            })
        })
        .await
        .expect("the call must not hang");

        assert_names(&problem(outcome), "silent", &version, "no result");
    }
}

// ---- results ----

#[tokio::test]
async fn a_conforming_result_is_returned_whole_and_passes() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();
        let expected = success(HELLO).unwrap();
        check_result(&client, "greet", Some(&name("Ada")), &expected)
            .await
            .unwrap();
        assert_eq!(
            wire_result(&client, "greet", Some(&name("Ada")))
                .await
                .unwrap(),
            negotiated(expected, &version)
        );
        client.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_different_result_is_rejected() {
    for version in VERSIONS {
        let wrong = Greet {
            word: "Goodbye",
            ..GREET
        };
        let client = connect(server_with(wrong), &version).await.unwrap();
        let expected = success(HELLO).unwrap();
        let message = problem(check_result(&client, "greet", Some(&name("Ada")), &expected).await);
        assert_names(&message, "greet", &version, "the result differs");
        for part in ["Ada", "Hello Ada", "Goodbye Ada"] {
            assert!(message.contains(part), "no {part:?} in: {message}");
        }
    }
}

#[tokio::test]
async fn every_part_of_a_result_is_compared() {
    let returned = |text: &str, structured: Value, is_error: bool| {
        let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
        result.structured_content = Some(structured);
        result.is_error = Some(is_error);
        Canned::returning(result)
    };
    let greeting = || json!({ "greeting": "Hello Ada" });
    let expected = success(HELLO).unwrap();
    let version = &VERSIONS[0];

    for wrong in [
        returned("other text", greeting(), false),
        returned(HELLO, json!({ "greeting": "other" }), false),
        returned(HELLO, greeting(), true),
    ] {
        let client = connect(wrong, version).await.unwrap();
        let message = problem(check_result(&client, "canned", None, &expected).await);
        assert_names(&message, "canned", version, "the result differs");
    }

    let right = returned(HELLO, greeting(), false);
    let client = connect(right, version).await.unwrap();
    check_result(&client, "canned", None, &expected)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_text_error_is_read_and_passes_as_a_whole_result() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();
        let arguments = name("nobody");
        let result = call_tool(&client, "greet", Some(&arguments)).await.unwrap();
        assert_eq!(error_text(&result).unwrap(), "nobody to greet");

        check_result(
            &client,
            "greet",
            Some(&arguments),
            &tool_error("nobody to greet"),
        )
        .await
        .unwrap();
        let message = problem(
            check_result(
                &client,
                "greet",
                Some(&arguments),
                &tool_error("other text"),
            )
            .await,
        );
        assert_names(&message, "greet", &version, "the result differs");
    }
}

#[test]
fn only_a_tool_error_with_text_has_error_text() {
    for result in [
        CallToolResult::success(vec![ContentBlock::text("fine")]),
        CallToolResult::error(Vec::new()),
    ] {
        let message = problem(error_text(&result));
        assert!(
            message.contains("tool error with a text block"),
            "{message}"
        );
    }
}

#[test]
fn an_expected_success_needs_json_text() {
    let message = problem(success("not JSON"));
    assert!(message.contains("expected text is not JSON"), "{message}");
}

#[tokio::test]
async fn arguments_must_be_a_json_object() {
    let client = connect(server_with(GREET), &VERSIONS[0]).await.unwrap();
    let message = problem(wire_result(&client, "greet", Some(&json!(["Ada"]))).await);
    assert_names(&message, "greet", &VERSIONS[0], "not a JSON object");
}

// ---- protocol errors ----

#[tokio::test]
async fn a_protocol_error_is_returned_as_received() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();
        assert_eq!(
            protocol_error(&client, "greet", Some(&name("reserved")))
                .await
                .unwrap(),
            json!({ "code": -32602, "message": "name is reserved" })
        );
    }
}

#[tokio::test]
async fn a_result_and_a_protocol_error_are_not_interchangeable() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();

        let message = problem(protocol_error(&client, "greet", Some(&name("Ada"))).await);
        assert_names(&message, "greet", &version, "expected a protocol error");

        let message = problem(wire_result(&client, "greet", Some(&name("reserved"))).await);
        assert_names(&message, "greet", &version, "no result");
        assert!(message.contains("name is reserved"), "{message}");
    }
}

// ---- discovery ----

#[tokio::test]
async fn a_discovery_entry_matching_its_fixture_passes() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();
        check_discovery_entry(&client, "greet", GREET_ENTRY)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_different_missing_or_unreadable_discovery_entry_is_rejected() {
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();

        for (part, other) in [
            ("Greets someone", "Greets anyone"),
            (r#""required": ["name"]"#, r#""required": []"#),
            (r#""required": ["greeting"]"#, r#""required": []"#),
            (r#""readOnlyHint": true"#, r#""readOnlyHint": false"#),
        ] {
            let changed = GREET_ENTRY.replace(part, other);
            assert_ne!(changed, GREET_ENTRY, "{part}");
            let message = problem(check_discovery_entry(&client, "greet", &changed).await);
            assert_names(&message, "greet", &version, "discovery entry differs");
        }

        let message = problem(check_discovery_entry(&client, "absent", GREET_ENTRY).await);
        assert_names(&message, "absent", &version, "not listed");

        let message = problem(check_discovery_entry(&client, "greet", "{").await);
        assert_names(&message, "greet", &version, "fixture is not JSON");
    }
}

// ---- malformed arguments ----

#[tokio::test]
async fn arguments_rejected_as_one_text_error_pass() {
    let cases = [
        None,
        Some(json!({ "name": 1 })),
        Some(json!({ "name": "Ada", "extra": 1 })),
    ];
    for version in VERSIONS {
        let client = connect(server_with(GREET), &version).await.unwrap();
        check_malformed(&client, "greet", &cases).await.unwrap();
    }
}

#[tokio::test]
async fn an_endpoint_that_accepts_malformed_arguments_is_rejected() {
    let cases = [Some(json!({ "surprise": 1 }))];
    for version in VERSIONS {
        let client = connect(server_with(Lenient), &version).await.unwrap();
        let message = problem(check_malformed(&client, "lenient", &cases).await);
        assert_names(
            &message,
            "lenient",
            &version,
            "not rejected as a tool error",
        );
        assert!(message.contains("surprise"), "{message}");
    }
}

#[tokio::test]
async fn every_malformed_case_is_checked() {
    let cases = [Some(json!({ "name": 1 })), Some(name("Ada"))];
    let version = &VERSIONS[0];
    let client = connect(server_with(GREET), version).await.unwrap();
    let message = problem(check_malformed(&client, "greet", &cases).await);
    assert_names(&message, "greet", version, "not rejected as a tool error");
    assert!(message.contains("Ada"), "{message}");
}

#[tokio::test]
async fn every_part_of_a_rejection_is_checked() {
    let text = || ContentBlock::text("rejected");
    let mut structured = CallToolResult::error(vec![text()]);
    structured.structured_content = Some(json!({}));
    let wrong = [
        (structured, "structured content"),
        (CallToolResult::error(Vec::new()), "one content block"),
        (
            CallToolResult::error(vec![text(), text()]),
            "one content block",
        ),
        (
            CallToolResult::error(vec![ContentBlock::image("aGk=", "image/png")]),
            "text block",
        ),
    ];
    let version = &VERSIONS[0];
    for (result, guarantee) in wrong {
        let client = connect(Canned::returning(result), version).await.unwrap();
        let message = problem(check_malformed(&client, "canned", &[None]).await);
        assert_names(&message, "canned", version, guarantee);
    }

    let right = Canned::returning(CallToolResult::error(vec![text()]));
    let client = connect(right, version).await.unwrap();
    check_malformed(&client, "canned", &[None]).await.unwrap();
}

// ---- coverage ----

fn two_tools() -> TestServer {
    let mut server = server_with(GREET);
    let welcome = Greet {
        name: "welcome",
        word: "Welcome",
    };
    assert_eq!(server.register(welcome), Ok(()));
    server
}

#[tokio::test]
async fn coverage_passes_once_every_listed_tool_has_succeeded() {
    for version in VERSIONS {
        let client = connect(two_tools(), &version).await.unwrap();
        call_tool(&client, "greet", Some(&name("Ada")))
            .await
            .unwrap();
        wire_result(&client, "welcome", Some(&name("Ada")))
            .await
            .unwrap();
        check_all_tools_called(&client).await.unwrap();
    }
}

#[tokio::test]
async fn a_checked_result_counts_towards_coverage() {
    let client = connect(server_with(GREET), &VERSIONS[0]).await.unwrap();
    let expected = success(HELLO).unwrap();
    check_result(&client, "greet", Some(&name("Ada")), &expected)
        .await
        .unwrap();
    check_all_tools_called(&client).await.unwrap();
}

#[tokio::test]
async fn coverage_names_the_listed_tools_that_never_succeeded() {
    for version in VERSIONS {
        let client = connect(two_tools(), &version).await.unwrap();
        let message = problem(check_all_tools_called(&client).await);
        assert!(message.contains(version.as_str()), "{message}");
        assert!(message.ends_with("greet, welcome"), "{message}");

        // Neither a tool error, a protocol error nor a call made outside the
        // testkit counts.
        call_tool(&client, "welcome", Some(&name("nobody")))
            .await
            .unwrap();
        protocol_error(&client, "welcome", Some(&name("reserved")))
            .await
            .unwrap();
        client
            .call_tool(
                CallToolRequestParams::new("welcome")
                    .with_arguments(name("Ada").as_object().unwrap().clone()),
            )
            .await
            .unwrap();
        call_tool(&client, "greet", Some(&name("Ada")))
            .await
            .unwrap();

        let message = problem(check_all_tools_called(&client).await);
        assert!(
            message.ends_with("no successful call: welcome"),
            "{message}"
        );
    }
}

#[tokio::test]
async fn coverage_belongs_to_one_connection() {
    let first = connect(server_with(GREET), &VERSIONS[0]).await.unwrap();
    call_tool(&first, "greet", Some(&name("Ada")))
        .await
        .unwrap();
    let second = connect(server_with(GREET), &VERSIONS[0]).await.unwrap();

    check_all_tools_called(&first).await.unwrap();
    let message = problem(check_all_tools_called(&second).await);
    assert!(message.ends_with("greet"), "{message}");
}
