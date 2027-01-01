//! What a client observes of `calculate_profit`, on both supported MCP
//! lifecycles: its discovery entry, result text, errors and which arguments it
//! accepts. A change here is a change to the public wire behaviour.

use mcp_tool_contract_testkit::{
    Client, Failure, TestServer, VERSIONS, call_tool, check_discovery_entry, check_malformed,
    negotiated, tool_error, wire_result,
};
use profit_tools::CalculateProfit;
use rmcp::model::{CallToolResult, ProtocolVersion};
use serde_json::{Value, json};

const NOTE: &str = "Arithmetic on the prices you supplied. It does not predict fills, \
    realised profit, fill rate or GP/hour. fees_gp, net_profit_gp and roi_basis_points are null \
    when the fee policy is unknown; roi_basis_points is also null when the acquisition cost is zero.";

async fn connect(version: &ProtocolVersion) -> Result<Client, Failure> {
    let mut server = TestServer::default();
    server.register(CalculateProfit)?;
    mcp_tool_contract_testkit::connect(server, version).await
}

async fn call(client: &Client, arguments: Option<&Value>) -> Result<Value, Failure> {
    wire_result(client, "calculate_profit", arguments).await
}

fn success(text: &str) -> Result<Value, Failure> {
    mcp_tool_contract_testkit::success(&text.replace("{note}", NOTE))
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
    for version in VERSIONS {
        let client = connect(&version).await.unwrap();
        check_discovery_entry(
            &client,
            "calculate_profit",
            include_str!("fixtures/calculate_profit/tool.json"),
        )
        .await
        .unwrap();
        client.close().await.unwrap();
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
        let client = connect(&version).await.unwrap();
        for (arguments, text) in &cases {
            assert_eq!(
                call(&client, Some(arguments)).await.unwrap(),
                negotiated(success(text).unwrap(), &version),
                "{version:?} {arguments}"
            );
        }
        client.close().await.unwrap();
    }
}

fn input_range(field: &str) -> String {
    format!("`{field}` must be at most 9007199254740991 so it is represented exactly")
}

fn result_range(field: &str) -> String {
    format!(
        "`{field}` is outside ±9007199254740991, so it cannot be returned exactly; \
         use smaller prices or quantities"
    )
}

#[tokio::test]
async fn semantic_errors_keep_their_text_and_stay_tool_errors() {
    const TOO_LARGE: u64 = 1 << 53;
    const LARGEST: u64 = TOO_LARGE - 1;
    let both_or_neither = "provide exactly one of `trade` and `recipe`";
    let recipe = |inputs: Value, outputs: Value| json!({ "recipe": { "inputs": inputs, "outputs": outputs }, "fees": none() });
    let traded = |trade: Value| json!({ "trade": trade, "fees": none() });
    let lines = |count: usize| Value::from(vec![line(1, 1); count]);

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
            recipe(json!([line(1, TOO_LARGE)]), lines(1)),
            input_range("quantity"),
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
            traded(trade(4_000_000_000_000_000, 0, 4)),
            result_range("acquisition_cost_gp"),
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
        let client = connect(&version).await.unwrap();
        for (arguments, message) in &cases {
            assert_eq!(
                call(&client, Some(arguments)).await.unwrap(),
                negotiated(tool_error(message), &version),
                "{version:?} {arguments}"
            );
        }
        client.close().await.unwrap();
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
        let client = connect(&version).await.unwrap();
        check_malformed(&client, "calculate_profit", &cases)
            .await
            .unwrap();
        client.close().await.unwrap();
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
        let client = connect(&version).await.unwrap();
        for arguments in &cases {
            assert_eq!(
                call(&client, Some(arguments)).await.unwrap(),
                negotiated(success(NO_FEE_TRADE).unwrap(), &version),
                "{version:?} {arguments}"
            );
        }
        client.close().await.unwrap();
    }
}

/// The result of a call that must reach the endpoint.
async fn result_of(client: &Client, arguments: &Value) -> Result<CallToolResult, Failure> {
    call_tool(client, "calculate_profit", Some(arguments)).await
}

#[tokio::test]
async fn tool_is_discoverable_read_only_closed_world_and_describes_its_input() {
    for version in VERSIONS {
        let client = connect(&version).await.unwrap();

        let tools = client.list_all_tools().await.expect("tools/list");
        client.close().await.unwrap();

        let tool = tools
            .iter()
            .find(|tool| tool.name == "calculate_profit")
            .expect("calculate_profit is registered");
        let annotations = tool.annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only_hint, Some(true));
        assert_eq!(annotations.destructive_hint, Some(false));
        assert_eq!(annotations.idempotent_hint, Some(true));
        assert_eq!(annotations.open_world_hint, Some(false));
        let schema = Value::Object((*tool.input_schema).clone());
        assert_eq!(schema["required"], json!(["fees"]));
        assert!(tool.output_schema.is_some(), "typed output schema");
    }
}

#[tokio::test]
async fn a_call_returns_structured_results_for_a_loss_and_for_unknown_fees() {
    for version in VERSIONS {
        let client = connect(&version).await.unwrap();

        let loss = result_of(
            &client,
            &json!({
                "trade": { "buy_price_gp": 120, "sell_price_gp": 100, "quantity": 5 },
                "fees": { "kind": "none" }
            }),
        )
        .await
        .unwrap();
        let unknown = result_of(
            &client,
            &json!({
                "trade": { "buy_price_gp": 100, "sell_price_gp": 120, "quantity": 5 },
                "fees": { "kind": "unknown" }
            }),
        )
        .await
        .unwrap();
        client.close().await.unwrap();

        let loss = loss.structured_content.expect("structured content");
        assert_eq!(loss["net_profit_gp"], -100);
        assert_eq!(loss["roi_basis_points"], -1_666);
        let unknown = unknown.structured_content.expect("structured content");
        assert_eq!(unknown["gross_profit_gp"], 100);
        assert_eq!(unknown["net_profit_gp"], Value::Null);
        assert_eq!(unknown["fees"], json!({ "kind": "unknown" }));
    }
}

#[tokio::test]
async fn a_recipe_is_evaluated_over_the_wire_and_both_forms_together_are_an_error() {
    for version in VERSIONS {
        let client = connect(&version).await.unwrap();
        let recipe = json!({
            "inputs": [{ "unit_price_gp": 100, "quantity": 2 }],
            "outputs": [{ "unit_price_gp": 300, "quantity": 1 }]
        });

        let result = result_of(
            &client,
            &json!({ "recipe": recipe, "fees": { "kind": "none" } }),
        )
        .await
        .unwrap();
        let both = result_of(
            &client,
            &json!({
                "recipe": recipe,
                "trade": { "buy_price_gp": 1, "sell_price_gp": 2, "quantity": 1 },
                "fees": { "kind": "none" }
            }),
        )
        .await
        .unwrap();
        client.close().await.unwrap();

        let structured = result.structured_content.expect("structured content");
        assert_eq!(structured["acquisition_cost_gp"], 200);
        assert_eq!(structured["net_profit_gp"], 100);
        assert_eq!(structured["roi_basis_points"], 5_000);
        assert_eq!(both.is_error, Some(true));
    }
}

#[tokio::test]
async fn percentage_fees_are_accepted_over_the_wire() {
    for version in VERSIONS {
        let client = connect(&version).await.unwrap();

        let result = result_of(
            &client,
            &json!({
                "trade": { "buy_price_gp": 0, "sell_price_gp": 1_000, "quantity": 10 },
                "fees": { "kind": "percent_of_sale", "rate_basis_points": 200, "cap_per_unit_gp": 5 }
            }),
        )
        .await
        .unwrap();
        client.close().await.unwrap();

        let structured = result.structured_content.expect("structured content");
        assert_eq!(structured["fees_gp"], 50);
    }
}

#[tokio::test]
async fn malformed_arguments_get_fixed_text_that_echoes_nothing() {
    for version in VERSIONS {
        let client = connect(&version).await.unwrap();

        let result = result_of(
            &client,
            &json!({ "fees": { "kind": "none" }, "private_field": "private value" }),
        )
        .await
        .unwrap();
        client.close().await.unwrap();

        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            negotiated(
                json!({
                    "content": [{ "type": "text", "text": "failed to deserialize parameters" }],
                    "isError": true
                }),
                &version
            )
        );
    }
}

#[tokio::test]
async fn invalid_requests_are_tool_errors_not_results() {
    for version in VERSIONS {
        let client = connect(&version).await.unwrap();
        let valid_trade = json!({ "buy_price_gp": 1, "sell_price_gp": 2, "quantity": 1 });

        for arguments in [
            // Missing fees: no fee rule is assumed.
            json!({ "trade": valid_trade }),
            // Missing price: never read as zero.
            json!({ "trade": { "sell_price_gp": 2, "quantity": 1 }, "fees": { "kind": "none" } }),
            // Negative price.
            json!({ "trade": { "buy_price_gp": -1, "sell_price_gp": 2, "quantity": 1 },
                    "fees": { "kind": "none" } }),
            // Unknown fee kind.
            json!({ "trade": valid_trade, "fees": { "kind": "standard_tax" } }),
            // Zero quantity, rate above 100%, and an out-of-range price.
            json!({ "trade": { "buy_price_gp": 1, "sell_price_gp": 2, "quantity": 0 },
                    "fees": { "kind": "none" } }),
            json!({ "trade": valid_trade,
                    "fees": { "kind": "percent_of_sale", "rate_basis_points": 10_001 } }),
            json!({ "trade": { "buy_price_gp": 9_007_199_254_740_992_u64, "sell_price_gp": 2,
                               "quantity": 1 }, "fees": { "kind": "none" } }),
        ] {
            let result = result_of(&client, &arguments).await.unwrap();
            assert_eq!(result.is_error, Some(true), "{arguments}: {result:?}");
        }
        client.close().await.unwrap();
    }
}
