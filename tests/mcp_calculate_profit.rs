//! What a client observes of `calculate_profit`, on both supported MCP
//! lifecycles: its discovery entry, result text, errors and which arguments it
//! accepts. A change here is a change to the public wire behaviour.

use osrs_mcp::mcp::OsrsMcpServer;
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, ServiceExt,
    model::{CallToolRequestParams, ProtocolVersion},
    service::{RoleClient, RunningService},
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

type Client = RunningService<RoleClient, ()>;

const VERSIONS: [ProtocolVersion; 2] =
    [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28];

const NOTE: &str = "Arithmetic on the prices you supplied. It does not predict fills, \
    realised profit, fill rate or GP/hour. fees_gp, net_profit_gp and roi_basis_points are null \
    when the fee policy is unknown; roi_basis_points is also null when the acquisition cost is zero.";

async fn connect(version: &ProtocolVersion) -> (Client, JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(async move {
        OsrsMcpServer::new()
            .expect("server should be configured")
            .serve(server_io)
            .await
            .expect("server should initialise")
            .waiting()
            .await
            .expect("server should shut down cleanly");
    });
    let lifecycle = if *version == ProtocolVersion::V_2026_07_28 {
        ClientLifecycleMode::Discover {
            preferred_versions: vec![version.clone()],
        }
    } else {
        ClientLifecycleMode::Initialize
    };
    let client =
        ().serve_with_lifecycle(client_io, lifecycle)
            .await
            .expect("client should initialise");
    let negotiated = &client.peer_info().expect("server info").protocol_version;
    assert_eq!(negotiated, version);
    (client, server)
}

/// The whole result as the client received it. `None` omits the arguments.
async fn call(client: &Client, arguments: Option<&Value>) -> Value {
    let mut request = CallToolRequestParams::new("calculate_profit");
    if let Some(arguments) = arguments {
        request = request.with_arguments(arguments.as_object().expect("object").clone());
    }
    let result = client.call_tool(request).await.expect("a tool result");
    serde_json::to_value(result).expect("result serialises")
}

/// Adds what the newer lifecycle puts on every result.
fn negotiated(mut result: Value, version: &ProtocolVersion) -> Value {
    if *version == ProtocolVersion::V_2026_07_28 {
        result["resultType"] = json!("complete");
    }
    result
}

/// A successful result whose text fallback is exactly `text`.
fn success(text: &str) -> Value {
    let text = text.replace("{note}", NOTE);
    let structured: Value = serde_json::from_str(&text).expect("expected text is JSON");
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": false,
    })
}

fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

fn trade(buy: u64, sell: u64, quantity: u64) -> Value {
    json!({ "buy_price_gp": buy, "sell_price_gp": sell, "quantity": quantity })
}

fn line(unit_price_gp: u64, quantity: u64) -> Value {
    json!({ "unit_price_gp": unit_price_gp, "quantity": quantity })
}

fn percent(rate_basis_points: u64) -> Value {
    json!({ "kind": "percent_of_sale", "rate_basis_points": rate_basis_points })
}

fn none() -> Value {
    json!({ "kind": "none" })
}

/// `trade(100, 150, 10)` with no fees.
const NO_FEE_TRADE: &str = r#"{"acquisition_cost_gp":1000,"fees":{"kind":"none"},"fees_gp":0,"gross_profit_gp":500,"gross_revenue_gp":1500,"net_profit_gp":500,"note":"{note}","roi_basis_points":5000}"#;

#[tokio::test]
async fn discovery_entry_is_unchanged() {
    let expected: Value =
        serde_json::from_str(include_str!("fixtures/calculate_profit/tool.json")).unwrap();

    for version in VERSIONS {
        let (client, server) = connect(&version).await;
        let tools = client.list_all_tools().await.expect("tools/list");
        let tool = tools
            .iter()
            .find(|tool| tool.name == "calculate_profit")
            .expect("calculate_profit is registered");

        assert_eq!(serde_json::to_value(tool).unwrap(), expected, "{version:?}");
        drop(client);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn successful_results_keep_their_structured_content_and_text() {
    let cases = [
        (
            json!({ "trade": trade(100, 150, 10), "fees": none() }),
            NO_FEE_TRADE,
        ),
        (
            json!({ "trade": trade(100, 150, 10), "fees": { "kind": "unknown" } }),
            r#"{"acquisition_cost_gp":1000,"fees":{"kind":"unknown"},"fees_gp":null,"gross_profit_gp":500,"gross_revenue_gp":1500,"net_profit_gp":null,"note":"{note}","roi_basis_points":null}"#,
        ),
        (
            json!({ "trade": trade(0, 99, 10), "fees": percent(200) }),
            r#"{"acquisition_cost_gp":0,"fees":{"cap_per_unit_gp":null,"kind":"percent_of_sale","rate_basis_points":200},"fees_gp":10,"gross_profit_gp":990,"gross_revenue_gp":990,"net_profit_gp":980,"note":"{note}","roi_basis_points":null}"#,
        ),
        (
            json!({
                "trade": trade(1_200, 1_000, 10),
                "fees": { "kind": "percent_of_sale", "rate_basis_points": 200, "cap_per_unit_gp": 5 }
            }),
            r#"{"acquisition_cost_gp":12000,"fees":{"cap_per_unit_gp":5,"kind":"percent_of_sale","rate_basis_points":200},"fees_gp":50,"gross_profit_gp":-2000,"gross_revenue_gp":10000,"net_profit_gp":-2050,"note":"{note}","roi_basis_points":-1708}"#,
        ),
        (
            json!({
                "recipe": { "inputs": [line(100, 2), line(50, 1)], "outputs": [line(200, 3)] },
                "fees": percent(200)
            }),
            r#"{"acquisition_cost_gp":250,"fees":{"cap_per_unit_gp":null,"kind":"percent_of_sale","rate_basis_points":200},"fees_gp":12,"gross_profit_gp":350,"gross_revenue_gp":600,"net_profit_gp":338,"note":"{note}","roi_basis_points":13520}"#,
        ),
    ];

    for version in VERSIONS {
        let (client, server) = connect(&version).await;
        for (arguments, text) in &cases {
            assert_eq!(
                call(&client, Some(arguments)).await,
                negotiated(success(text), &version),
                "{version:?} {arguments}"
            );
        }
        drop(client);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn semantic_errors_keep_their_text_and_stay_tool_errors() {
    const TOO_LARGE: u64 = 1 << 53;
    const LARGEST: u64 = TOO_LARGE - 1;
    let both_or_neither = "provide exactly one of `trade` and `recipe`";
    let recipe = |inputs: Value, outputs: Value| json!({ "recipe": { "inputs": inputs, "outputs": outputs }, "fees": none() });
    let traded = |trade: Value| json!({ "trade": trade, "fees": none() });
    let lines = |count: usize| Value::from(vec![line(1, 1); count]);
    let input_range = |field: &str| {
        format!("`{field}` must be at most 9007199254740991 so it is represented exactly")
    };
    let result_range = |field: &str| {
        format!(
            "`{field}` is outside ±9007199254740991, so it cannot be returned exactly; \
             use smaller prices or quantities"
        )
    };

    let cases = [
        (json!({ "fees": none() }), both_or_neither.to_owned()),
        (
            json!({ "trade": null, "recipe": null, "fees": none() }),
            both_or_neither.to_owned(),
        ),
        (
            json!({
                "trade": trade(1, 2, 1),
                "recipe": { "inputs": [line(1, 1)], "outputs": [line(2, 1)] },
                "fees": none()
            }),
            both_or_neither.to_owned(),
        ),
        (
            recipe(lines(51), lines(1)),
            "`inputs` must have at most 50 lines".to_owned(),
        ),
        (
            recipe(lines(1), lines(51)),
            "`outputs` must have at most 50 lines".to_owned(),
        ),
        (traded(trade(TOO_LARGE, 2, 1)), input_range("buy_price_gp")),
        (traded(trade(1, TOO_LARGE, 1)), input_range("sell_price_gp")),
        (traded(trade(1, 2, TOO_LARGE)), input_range("quantity")),
        (
            recipe(json!([line(TOO_LARGE, 1)]), lines(1)),
            input_range("unit_price_gp"),
        ),
        (
            json!({
                "trade": trade(1, 2, 1),
                "fees": {
                    "kind": "percent_of_sale",
                    "rate_basis_points": 200,
                    "cap_per_unit_gp": TOO_LARGE
                }
            }),
            input_range("cap_per_unit_gp"),
        ),
        (
            traded(trade(1, 2, 0)),
            "quantity must be at least one".to_owned(),
        ),
        (
            json!({ "trade": trade(1, 2, 1), "fees": percent(10_001) }),
            "`rate_basis_points` must be at most 10000 (100%)".to_owned(),
        ),
        (
            recipe(json!([]), lines(1)),
            "transaction has no inputs".to_owned(),
        ),
        (
            recipe(lines(1), json!([])),
            "transaction has no outputs".to_owned(),
        ),
        (
            traded(trade(LARGEST, LARGEST, LARGEST)),
            "amount overflows a signed 64-bit GP value".to_owned(),
        ),
        (
            traded(trade(0, 4_000_000_000_000_000, 4)),
            result_range("gross_revenue_gp"),
        ),
        (
            traded(trade(1, LARGEST - 1, 1)),
            result_range("roi_basis_points"),
        ),
    ];

    for version in VERSIONS {
        let (client, server) = connect(&version).await;
        for (arguments, message) in &cases {
            assert_eq!(
                call(&client, Some(arguments)).await,
                negotiated(tool_error(message), &version),
                "{version:?} {arguments}"
            );
        }
        drop(client);
        server.await.unwrap();
    }
}

// Only the shape of these errors is pinned, not their text.
#[tokio::test]
async fn malformed_arguments_are_rejected_as_one_text_tool_error() {
    let with_fees = |fees: Value| Some(json!({ "trade": trade(1, 2, 1), "fees": fees }));
    let with_trade = |trade: Value| Some(json!({ "trade": trade, "fees": none() }));
    let cases = [
        None,
        Some(json!({})),
        Some(json!({ "trade": trade(1, 2, 1) })),
        Some(json!({ "trade": trade(1, 2, 1), "fees": none(), "extra": 1 })),
        with_fees(Value::Null),
        with_fees(json!("none")),
        with_fees(json!({ "kind": "standard_tax" })),
        with_fees(json!({ "none": null })),
        with_fees(json!({ "kind": "percent_of_sale" })),
        with_fees(json!({ "kind": "percent_of_sale", "rate_basis_points": 200, "extra": 1 })),
        with_fees(json!({ "kind": "percent_of_sale", "rate_basis_points": "200" })),
        with_fees(percent(1 << 32)),
        with_trade(json!(5)),
        with_trade(json!({ "sell_price_gp": 2, "quantity": 1 })),
        with_trade(json!({ "buy_price_gp": -1, "sell_price_gp": 2, "quantity": 1 })),
        with_trade(json!({ "buy_price_gp": "1", "sell_price_gp": 2, "quantity": 1 })),
        with_trade(json!({ "buy_price_gp": 1, "sell_price_gp": 2, "quantity": 1.5 })),
        with_trade(json!({ "buy_price_gp": 1, "sell_price_gp": 2, "quantity": 1, "extra": 1 })),
        Some(json!({ "recipe": { "inputs": [line(1, 1)] }, "fees": none() })),
        Some(json!({
            "recipe": { "inputs": [line(1, 1)], "outputs": [line(2, 1)], "extra": 1 },
            "fees": none()
        })),
        Some(json!({
            "recipe": {
                "inputs": [{ "unit_price_gp": 1, "quantity": 1, "extra": 1 }],
                "outputs": [line(2, 1)]
            },
            "fees": none()
        })),
    ];

    for version in VERSIONS {
        let (client, server) = connect(&version).await;
        for arguments in &cases {
            let result = call(&client, arguments.as_ref()).await;
            let context = format!("{version:?} {arguments:?}: {result}");

            assert_eq!(result["isError"], true, "{context}");
            assert_eq!(result.get("structuredContent"), None, "{context}");
            let blocks = result["content"].as_array().expect("content");
            assert_eq!(blocks.len(), 1, "{context}");
            assert_eq!(blocks[0]["type"], "text", "{context}");
        }
        drop(client);
        server.await.unwrap();
    }
}

// Lenient decoding the schema does not advertise, but which clients can rely on.
#[tokio::test]
async fn leniently_decoded_arguments_stay_accepted() {
    let traded = trade(100, 150, 10);
    let cases = [
        json!({ "trade": traded, "recipe": null, "fees": none() }),
        json!({ "trade": traded, "fees": { "kind": "none", "extra": 1 } }),
        json!({ "trade": traded, "fees": { "kind": "none", "rate_basis_points": 1 } }),
        json!({ "trade": [100, 150, 10], "fees": none() }),
        json!({ "trade": traded, "fees": ["none"] }),
    ];

    for version in VERSIONS {
        let (client, server) = connect(&version).await;
        for arguments in &cases {
            assert_eq!(
                call(&client, Some(arguments)).await,
                negotiated(success(NO_FEE_TRADE), &version),
                "{version:?} {arguments}"
            );
        }
        drop(client);
        server.await.unwrap();
    }
}
