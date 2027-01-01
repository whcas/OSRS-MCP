//! Guidance returned when typed argument decoding rejects a call (#208).
//!
//! These tests cover what the client sees: wording, publication and limits. What
//! is known about each rejection is tested in `serde-diagnostics`.

use std::collections::BTreeMap;
use std::num::NonZeroU64;

use serde::de::{DeserializeOwned, Deserializer, Error as _};

use super::*;

const FALLBACK: &str = "failed to deserialize parameters";
const SENTINEL: &str = "PRIVATE_SENTINEL";
const VERSIONS: [ProtocolVersion; 2] =
    [ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28];

/// The whole text expected for an actionable failure.
fn guidance(detail: &str) -> String {
    format!("{FALLBACK}: {detail}")
}

// Checks everything the client can see, not only the text.
#[expect(clippy::unwrap_used, reason = "fixture results must serialize")]
fn rejection_text(result: &CallToolResult) -> String {
    assert_tool_error(result);
    assert_eq!(result.content.len(), 1);
    let visible = serde_json::to_string(result).unwrap();
    assert!(!visible.contains("PRIVATE"), "disclosed input: {visible}");
    assert!(text(result).len() <= 1024, "unbounded: {visible}");
    text(result).to_owned()
}

#[expect(clippy::unwrap_used, reason = "fixture service must answer")]
async fn rejected(client: &Client, name: &'static str, arguments: Option<Value>) -> String {
    rejection_text(&call(client, name, arguments).await.unwrap())
}

type Refinement = fn(&mut JsonObject);

/// Echoes a request of any shape, counting executions.
struct Probe<T> {
    refine: Refinement,
    calls: Arc<AtomicUsize>,
    request: std::marker::PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned + Serialize + JsonSchema + Send + 'static> McpTool for Probe<T> {
    type Request = T;
    type Response = Value;
    type Failure = ();

    fn metadata(&self) -> ToolMetadata {
        ToolMetadata::new("probe", "Echo a request", annotations("Probe", true))
    }

    fn refine_input_schema(&self, schema: &mut JsonObject) -> Result<(), RegistrationError> {
        (self.refine)(schema);
        Ok(())
    }

    #[expect(clippy::unwrap_used, reason = "fixture requests must serialize")]
    fn execute(&self, request: T) -> impl Future<Output = Result<Value, ToolFailure<()>>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        ready(Ok(serde_json::to_value(request).unwrap()))
    }
}

/// Calls a probe once per case and checks the exact guidance and zero executions.
async fn check_refined<T>(refine: Refinement, cases: Vec<(Value, String)>)
where
    T: DeserializeOwned + Serialize + JsonSchema + Send + 'static,
{
    let calls = Arc::new(AtomicUsize::new(0));
    let mut server = Harness::new();
    server.add(Probe::<T> {
        refine,
        calls: Arc::clone(&calls),
        request: std::marker::PhantomData,
    });
    for version in VERSIONS {
        let (client, running) = connect_with_version(server.clone(), &version).await;
        for (arguments, expected) in &cases {
            let received = rejected(&client, "probe", Some(arguments.clone())).await;
            assert_eq!(&received, expected, "{arguments}");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        finish(client, running).await;
    }
}

async fn check<T>(cases: Vec<(Value, String)>)
where
    T: DeserializeOwned + Serialize + JsonSchema + Send + 'static,
{
    check_refined::<T>(|_| (), cases).await;
}

#[tokio::test]
async fn scalar_argument_errors_are_actionable_and_correctable() {
    for version in VERSIONS {
        let Fixture { server, calls, .. } = fixture(None);
        let (client, running) = connect_with_version(server, &version).await;
        let missing = guidance("missing required field `amount` somewhere within the request");
        let number = guidance("`amount` must be a non-negative integer");
        let range = guidance("`amount` must be a non-negative integer no greater than 4294967295");
        for (arguments, expected) in [
            (None, &missing),
            (Some(json!({})), &missing),
            (Some(json!({"amount": SENTINEL})), &number),
            (Some(json!({"amount": -1})), &range),
            (Some(json!({"amount": 1.5})), &number),
            (Some(json!({"amount": 4_294_967_296_u64})), &range),
            (Some(json!({"amount": null})), &number),
            (Some(json!({"amount": {SENTINEL: 1}})), &number),
            (
                Some(json!({"amount": 1, SENTINEL: 2})),
                &guidance("unrecognised field"),
            ),
        ] {
            assert_eq!(&rejected(&client, "scale", arguments).await, expected);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let corrected = call(&client, "scale", Some(json!({"amount": 1}))).await;
        check_success(&corrected.unwrap(), &json!({"total": 11, "label": null})).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        finish(client, running).await;
    }
}

#[tokio::test]
async fn invalid_choices_list_only_what_the_configured_instance_publishes() {
    for version in VERSIONS {
        for (reports, expected) in [
            (true, "`kind` must be one of: `note`, `report`"),
            (false, "`kind` must be one of: `note`"),
        ] {
            let Fixture { server, writes, .. } = fixture(Some(reports));
            let (client, running) = connect_with_version(server, &version).await;
            let tools = client.list_all_tools().await.unwrap();
            (record_case(reports).check_schemas)(find_tool(&tools, "record"));
            for kind in [json!(SENTINEL), json!(5), json!({SENTINEL: 1, "b": 2})] {
                let arguments = json!({"kind": kind, "number": 3});
                let received = rejected(&client, "record", Some(arguments)).await;
                assert_eq!(received, guidance(expected));
            }
            assert_eq!(writes.load(Ordering::SeqCst), 0);

            let corrected = json!({"kind": "note", "number": 3});
            let result = call(&client, "record", Some(corrected)).await.unwrap();
            check_success(&result, &json!({"written": 3})).unwrap();
            assert_eq!(writes.load(Ordering::SeqCst), 1);
            finish(client, running).await;
        }
    }
}

#[tokio::test]
async fn a_disabled_choice_that_decodes_keeps_its_endpoint_rejection() {
    for version in VERSIONS {
        let Fixture { server, writes, .. } = fixture(Some(false));
        let (client, running) = connect_with_version(server, &version).await;
        let arguments = json!({"kind": "report", "number": 3});
        let result = call(&client, "record", Some(arguments)).await.unwrap();
        assert_tool_error(&result);
        assert_eq!(text(&result), r#"{"status":"unavailable"}"#);
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        finish(client, running).await;
    }
}

fn custom_failure<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    Err(D::Error::custom(format!("PRIVATE_DETAIL: {value}")))
}

fn misleading_failure<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    String::deserialize(deserializer)?;
    Err(D::Error::missing_field("PRIVATE_FIELD"))
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct CustomRequest {
    #[serde(default, deserialize_with = "custom_failure")]
    custom: String,
    #[serde(default, deserialize_with = "misleading_failure")]
    misleading: String,
    non_zero: Option<NonZeroU64>,
}

#[tokio::test]
async fn unexplained_failures_use_the_fallback_or_only_a_location() {
    check::<CustomRequest>(vec![
        (json!({"custom": SENTINEL}), FALLBACK.to_owned()),
        // The type of the argument is still established by the decoder.
        (json!({"custom": 5}), guidance("`custom` must be a string")),
        // A reported field name that is not published is never repeated.
        (
            json!({"misleading": SENTINEL}),
            guidance("invalid value in `misleading`"),
        ),
        // Zero is a non-negative integer, so that cannot be the explanation.
        (
            json!({"non_zero": 0}),
            guidance("invalid value in `non_zero`"),
        ),
    ])
    .await;
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct Line {
    #[serde(rename = "unitPrice")]
    price: u64,
    kind: Option<Destination>,
}

/// Documented variants are published as separate constants.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
enum Destination {
    /// A short note.
    Note,
    /// A full report.
    Report,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
enum Mode {
    Simple,
    Detailed { level: i8 },
    Pair(u8, bool),
    Only(Line),
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct NestedRequest {
    #[serde(default)]
    lines: Vec<Line>,
    #[serde(default)]
    by_name: BTreeMap<String, Line>,
    #[serde(default)]
    by_number: BTreeMap<u32, f64>,
    mode: Option<Mode>,
    child: Option<Box<Self>>,
}

#[tokio::test]
async fn nested_rejections_are_worded_for_each_kind_of_reason_and_location() {
    let cases = [
        // Every reason.
        (
            json!({"lines": [{"unitPrice": 1}, {}]}),
            "missing required field `unitPrice` somewhere within `lines[1]`",
        ),
        (
            json!({"lines": [{"unitPrice": 1, SENTINEL: 1}]}),
            "unrecognised field in `lines[0]`",
        ),
        (
            json!({"lines": [{"unitPrice": 1, "kind": SENTINEL}]}),
            "`lines[0].kind` must be one of: `note`, `report`",
        ),
        (
            json!({"lines": [{"unitPrice": SENTINEL}]}),
            "`lines[0].unitPrice` must be a non-negative integer",
        ),
        (
            json!({"lines": [{"unitPrice": 18_446_744_073_709_551_616.0}]}),
            "`lines[0].unitPrice` must be a non-negative integer no greater than 18446744073709551615",
        ),
        (json!({"lines": SENTINEL}), "`lines` must be an array"),
        (json!({"lines": [SENTINEL]}), "`lines[0]` must be an object"),
        (
            json!({"mode": {"detailed": {"level": SENTINEL}}}),
            "`mode.detailed.level` must be an integer",
        ),
        (
            json!({"mode": {"detailed": {"level": 200}}}),
            "`mode.detailed.level` must be an integer from -128 to 127",
        ),
        (
            json!({"mode": {"pair": [1, SENTINEL]}}),
            "`mode.pair[1]` must be true or false",
        ),
        // Strings are not the only permitted form, so a list would mislead.
        (json!({"mode": SENTINEL}), "invalid value in `mode`"),
        (json!({"mode": "detailed"}), "invalid value in `mode`"),
        // A map key is not named, even if it looks like a published field.
        (
            json!({"by_name": {SENTINEL: {}}}),
            "missing required field `unitPrice` somewhere within `by_name`",
        ),
        (
            json!({"by_name": {"unitPrice": {"unitPrice": "x"}}}),
            "a value in `by_name` must be a non-negative integer",
        ),
        (
            json!({"by_name": {SENTINEL: {"unitPrice": 1, "kind": SENTINEL}}}),
            "a value in `by_name` must be one of: `note`, `report`",
        ),
        (
            json!({"by_number": {"1": SENTINEL}}),
            "a value in `by_number` must be a number",
        ),
        (
            json!({"by_number": {SENTINEL: 1}}),
            "invalid value in `by_number`",
        ),
    ];
    check::<NestedRequest>(
        cases
            .map(|(arguments, detail)| (arguments, guidance(detail)))
            .into(),
    )
    .await;
    // An unnamed map entry alone gives no usable location.
    check::<BTreeMap<String, Line>>(vec![(json!({SENTINEL: {}}), FALLBACK.to_owned())]).await;
}

macro_rules! single_field {
    ($($name:ident { $field:ident })*) => {$(
        #[derive(Serialize, Deserialize, JsonSchema)]
        #[schemars(crate = "rmcp::schemars")]
        struct $name {
            $field: u8,
        }
    )*};
}

single_field! {
    Listed { in_list }
    Mapped { in_map }
    Paired { in_tuple }
    Chosen { in_variant }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
enum Choice {
    Chosen(Chosen),
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ContainersRequest {
    list: Option<Vec<Listed>>,
    map: Option<BTreeMap<String, Mapped>>,
    tuple: Option<(u8, Paired)>,
    variant: Option<Choice>,
}

#[tokio::test]
async fn names_are_found_in_the_containers_that_schema_generation_uses() {
    let missing = |field, scope| {
        guidance(&format!(
            "missing required field `{field}` somewhere within `{scope}`"
        ))
    };
    check::<ContainersRequest>(vec![
        (json!({"list": [{}]}), missing("in_list", "list[0]")),
        (json!({"map": {SENTINEL: {}}}), missing("in_map", "map")),
        (
            json!({"variant": {"Chosen": {}}}),
            missing("in_variant", "variant.Chosen"),
        ),
        // The elements of a tuple differ, and are not told apart.
        (
            json!({"tuple": [1, {}]}),
            guidance("invalid value in `tuple[1]`"),
        ),
    ])
    .await;
}

/// Shaped like the arguments of the production `calculate_profit`.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct ProfitRequest {
    fees: Fees,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Fees {
    /// The fee rules are not known.
    Unknown,
    /// Selling incurs no fee.
    None,
    /// A percentage of each sale.
    PercentOfSale {
        rate_basis_points: u32,
        cap_per_unit_gp: Option<u64>,
    },
}

// Serde buffers an internally tagged enum, which limits how far a failure inside
// it can be located.
#[tokio::test]
async fn internally_tagged_fees_are_explained_as_far_as_they_are_located() {
    let cases = [
        (
            json!({}),
            "missing required field `fees` somewhere within the request",
        ),
        (json!({"fees": SENTINEL}), "invalid value in `fees`"),
        (
            json!({"fees": {"kind": SENTINEL}}),
            "a value in `fees` must be one of: `unknown`, `none`, `percent_of_sale`",
        ),
        (
            json!({"fees": {"rate_basis_points": 1}}),
            "missing required field `kind` somewhere within `fees`",
        ),
        (
            json!({"fees": {"kind": "percent_of_sale"}}),
            "missing required field `rate_basis_points` somewhere within `fees`",
        ),
        (
            json!({"fees": {"kind": "percent_of_sale", "rate_basis_points": SENTINEL}}),
            "invalid value in `fees`",
        ),
        (
            json!({"fees": {"kind": "percent_of_sale", "rate_basis_points": 1, SENTINEL: 1}}),
            "unrecognised field in `fees`",
        ),
    ];
    check::<ProfitRequest>(
        cases
            .map(|(arguments, detail)| (arguments, guidance(detail)))
            .into(),
    )
    .await;
}

fn narrow_kind(schema: &mut JsonObject, kind: Value) {
    schema["properties"]["kind"] = kind;
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct NarrowedRequest {
    kind: Destination,
    hidden: Option<u32>,
}

#[tokio::test]
async fn refined_schemas_never_reveal_what_they_remove() {
    let only_note = guidance("`kind` must be one of: `note`");
    let unlisted = guidance("invalid value in `kind`");
    let narrowings: [(Refinement, &String); 11] = [
        // Removing choices is how an endpoint disables them: in the property,
        (
            |schema| narrow_kind(schema, json!({"const": "note"})),
            &only_note,
        ),
        // or in place, as production `report_gap` does.
        (
            |schema| {
                let choices = schema["$defs"]["Destination"]["oneOf"].as_array_mut();
                choices
                    .unwrap()
                    .retain(|choice| choice["const"] != "report");
            },
            &only_note,
        ),
        // A restriction laid over the full list still publishes that list. Which
        // of the two applies is not worked out, so neither is quoted.
        (
            |schema| {
                let kind = json!({"$ref": "#/$defs/Destination", "enum": ["note"]});
                narrow_kind(schema, kind);
            },
            &unlisted,
        ),
        (
            |schema| {
                let kind = json!({"allOf": [{"$ref": "#/$defs/Destination"}, {"const": "note"}]});
                narrow_kind(schema, kind);
            },
            &unlisted,
        ),
        (
            |schema| {
                let narrowed = json!([{"properties": {"kind": {"enum": ["note"]}}}]);
                schema.insert("allOf".into(), narrowed);
            },
            &unlisted,
        ),
        // A published choice that the request type would reject is not suggested.
        (
            |schema| narrow_kind(schema, json!({"enum": ["absent", "note"]})),
            &only_note,
        ),
        (
            |schema| narrow_kind(schema, json!({"enum": ["absent"]})),
            &unlisted,
        ),
        // "report" matches both branches, so oneOf excludes it.
        (
            |schema| {
                let kind = json!({"oneOf": [{"enum": ["note", "report"]}, {"const": "report"}]});
                narrow_kind(schema, kind);
            },
            &unlisted,
        ),
        // Restrictions the adapter does not interpret suppress the whole list.
        (
            |schema| {
                let kind = json!({"$ref": "#/$defs/Destination", "not": {"const": "report"}});
                narrow_kind(schema, kind);
            },
            &unlisted,
        ),
        // So do references that cannot be followed, or never end.
        (
            |schema| narrow_kind(schema, json!({"$ref": "#/$defs/Absent"})),
            &unlisted,
        ),
        (
            |schema| {
                narrow_kind(schema, json!({"$ref": "#/$defs/Loop"}));
                // Each visit doubles the work, so a depth limit is not enough.
                let again = json!({"$ref": "#/$defs/Loop"});
                schema["$defs"]["Loop"] = json!({"allOf": [again, again]});
            },
            &unlisted,
        ),
    ];
    for (refine, expected) in narrowings {
        check_refined::<NarrowedRequest>(
            refine,
            vec![(json!({"kind": SENTINEL}), expected.clone())],
        )
        .await;
    }

    // Fields absent from, or forbidden by, the schema are not named either.
    let removals: [Refinement; 2] = [
        |schema| schema["properties"] = json!({"kind": {"$ref": "#/$defs/Destination"}}),
        |schema| {
            schema["properties"]["kind"] = json!(false);
            schema["properties"]["hidden"] = json!(false);
        },
    ];
    for refine in removals {
        check_refined::<NarrowedRequest>(
            refine,
            vec![(json!({"hidden": SENTINEL}), FALLBACK.to_owned())],
        )
        .await;
    }
    check_refined::<NarrowedRequest>(
        |schema| {
            schema.insert("properties".into(), json!({}));
        },
        vec![(json!({}), FALLBACK.to_owned())],
    )
    .await;
}

fn nested_lines(depth: usize) -> Value {
    (0..depth).fold(json!({"lines": [{}]}), |inner, _| json!({"child": inner}))
}

#[tokio::test]
async fn locations_stop_at_eight_steps() {
    let children = |count| vec!["child"; count].join(".");
    check::<NestedRequest>(vec![
        (
            // Six children, `lines` and the index are exactly eight steps.
            nested_lines(6),
            guidance(&format!(
                "missing required field `unitPrice` somewhere within `{}.lines[0]`",
                children(6)
            )),
        ),
        (
            nested_lines(7),
            guidance(&format!("invalid value in `{}.lines`", children(7))),
        ),
        // Close to the nesting limit of the SDK's JSON parser.
        (
            nested_lines(100),
            guidance(&format!("invalid value in `{}`", children(8))),
        ),
    ])
    .await;
}

macro_rules! long_name {
    ($($suffix:literal)?) => {
        concat!(
            "abcdefghijklmnopqrstuvwxyz012345",
            "abcdefghijklmnopqrstuvwxyz012345",
            "abcdefghijklmnopqrstuvwxyz012345",
            "abcdefghijklmnopqrstuvwxyz012345",
            $($suffix)?
        )
    };
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct LongNames {
    #[serde(
        default,
        rename = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345"
    )]
    limit: Option<Box<Self>>,
    #[serde(
        default,
        rename = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345x"
    )]
    over: bool,
    #[serde(default)]
    flag: bool,
}

#[tokio::test]
async fn long_names_and_paths_are_omitted() {
    const LIMIT: &str = long_name!();
    const OVER: &str = long_name!("x");
    assert_eq!((LIMIT.len(), OVER.len()), (128, 129));
    check::<LongNames>(vec![
        (
            json!({LIMIT: 5}),
            guidance(&format!("`{LIMIT}` must be an object")),
        ),
        (json!({OVER: 5}), FALLBACK.to_owned()),
        // 128 + 1 + 4 bytes fit in a path; 128 + 1 + 128 do not.
        (
            json!({LIMIT: {"flag": 5}}),
            guidance(&format!("`{LIMIT}.flag` must be true or false")),
        ),
        (
            json!({LIMIT: {LIMIT: 5}}),
            guidance(&format!("a value in `{LIMIT}` must be an object")),
        ),
    ])
    .await;
}

macro_rules! choices {
    ($name:ident { $($variant:ident)* }) => {
        #[derive(Serialize, Deserialize, JsonSchema)]
        #[schemars(crate = "rmcp::schemars")]
        enum $name { $($variant),* }
    };
}

choices!(AtLimit { A B C D E F G H I J K L M N O P Q R S T });
choices!(OverLimit { A B C D E F G H I J K L M N O P Q R S T U });

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ManyChoices {
    at_limit: Option<AtLimit>,
    over_limit: Option<OverLimit>,
}

#[tokio::test]
async fn long_choice_lists_are_omitted_rather_than_truncated() {
    let listed: Vec<_> = ('A'..='T').map(|choice| format!("`{choice}`")).collect();
    check::<ManyChoices>(vec![
        (
            json!({"at_limit": SENTINEL}),
            guidance(&format!("`at_limit` must be one of: {}", listed.join(", "))),
        ),
        (
            json!({"over_limit": SENTINEL}),
            guidance("invalid value in `over_limit`"),
        ),
    ])
    .await;
}

/// The first four names take 512 bytes as a quoted list; the fifth is one longer.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
enum Wordy {
    #[serde(
        rename = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz011"
    )]
    First,
    #[serde(
        rename = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012"
    )]
    Second,
    #[serde(
        rename = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz03"
    )]
    Third,
    #[serde(
        rename = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz04"
    )]
    Fourth,
    #[serde(
        rename = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz045"
    )]
    Fifth,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct WordyRequest {
    wordy: Wordy,
}

fn publish_wordy(schema: &mut JsonObject, positions: [usize; 4]) {
    let names = schema["$defs"]["Wordy"]["enum"].clone();
    let published = positions.map(|position| names[position].clone());
    schema["properties"]["wordy"] = json!({"enum": published});
}

#[tokio::test]
async fn choice_lists_are_limited_to_512_bytes() {
    let listed = |positions: [usize; 4]| {
        let variants = [
            Wordy::First,
            Wordy::Second,
            Wordy::Third,
            Wordy::Fourth,
            Wordy::Fifth,
        ];
        positions
            .map(|position| match serde_json::to_value(&variants[position]) {
                Ok(Value::String(name)) => format!("`{name}`"),
                other => panic!("not a name: {other:?}"),
            })
            .join(", ")
    };
    assert_eq!(listed([0, 1, 2, 3]).len(), 512);
    assert_eq!(listed([0, 1, 2, 4]).len(), 513);
    check_refined::<WordyRequest>(
        |schema| publish_wordy(schema, [0, 1, 2, 3]),
        vec![(
            json!({"wordy": SENTINEL}),
            guidance(&format!("`wordy` must be one of: {}", listed([0, 1, 2, 3]))),
        )],
    )
    .await;
    check_refined::<WordyRequest>(
        |schema| publish_wordy(schema, [0, 1, 2, 4]),
        vec![(
            json!({"wordy": SENTINEL}),
            guidance("invalid value in `wordy`"),
        )],
    )
    .await;
}

#[tokio::test]
async fn enclosing_object_constraints_suppress_unverified_choices() {
    let refinements: [Refinement; 2] = [
        |schema| {
            schema.insert("enum".into(), json!([{"kind": "note"}]));
        },
        |schema| {
            schema.insert("const".into(), json!({"kind": "note"}));
        },
    ];
    for refine in refinements {
        check_refined::<NarrowedRequest>(
            refine,
            vec![(
                json!({"kind": SENTINEL}),
                guidance("invalid value in `kind`"),
            )],
        )
        .await;
    }
}

choices!(Target { Note Report Page });
choices!(Format { Report Text });

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct Part {
    target: Option<Target>,
    hidden: Option<u8>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct Aliased {
    #[serde(default, alias = "hidden")]
    shown: u8,
}

/// The same names and choices are declared in several places.
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct PlacesRequest {
    target: Option<Target>,
    other: Option<Target>,
    format: Option<Format>,
    part: Option<Part>,
    parts: Option<Vec<Part>>,
    aliased: Option<Aliased>,
    by_name: Option<BTreeMap<String, Part>>,
}

fn at(path: &[&str], choice: &str) -> Value {
    path.iter()
        .rev()
        .fold(json!(choice), |inner, name| json!({ *name: inner }))
}

/// Checks the guidance for an invalid value at each of several paths.
async fn check_places(refine: Refinement, expected: &[(&[&str], &str)]) {
    let cases = expected.iter().map(|(path, detail)| {
        let text = if detail.is_empty() {
            FALLBACK.to_owned()
        } else {
            guidance(detail)
        };
        (at(path, SENTINEL), text)
    });
    check_refined::<PlacesRequest>(refine, cases.collect()).await;
}

#[tokio::test]
async fn a_choice_published_elsewhere_is_never_suggested_where_it_was_removed() {
    // `Report` is removed from `target` only. `Page` goes too, so that the
    // refinement removes something altogether.
    check_places(
        |schema| schema["properties"]["target"] = json!({"enum": ["Note"]}),
        &[
            (&["target"], "`target` must be one of: `Note`"),
            // Still publish their full lists, which might be narrowed by a keyword
            // that is not read.
            (&["other"], "invalid value in `other`"),
            (&["format"], "invalid value in `format`"),
            (&["part", "target"], "invalid value in `part.target`"),
        ],
    )
    .await;
    check_places(
        |schema| {
            schema["properties"]["target"] = json!({"enum": ["Note"]});
            schema["properties"]["format"] = json!({"enum": ["Text"]});
            schema["properties"]["other"]["not"] = json!({"const": "Report"});
        },
        &[
            (&["target"], "`target` must be one of: `Note`"),
            (&["format"], "`format` must be one of: `Text`"),
            (&["other"], "invalid value in `other`"),
        ],
    )
    .await;
    // `target` now publishes none of its choices, but another list does.
    check_places(
        |schema| {
            schema["properties"]["target"] = json!({"enum": ["Absent"]});
            schema["properties"]["format"] = json!({"enum": ["Report"]});
        },
        &[
            (&["target"], "invalid value in `target`"),
            (&["format"], "`format` must be one of: `Report`"),
        ],
    )
    .await;
    // Narrowed in place, the definition applies wherever it is used.
    check_places(
        |schema| schema["$defs"]["Target"]["enum"] = json!(["Note", "Page"]),
        &[
            (&["target"], "`target` must be one of: `Note`, `Page`"),
            (
                &["part", "target"],
                "`part.target` must be one of: `Note`, `Page`",
            ),
            (
                &["by_name", SENTINEL, "target"],
                "a value in `by_name` must be one of: `Note`, `Page`",
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_name_published_elsewhere_is_never_given_where_it_is_not_published() {
    let hidden = "`part.hidden` must be a non-negative integer";
    // `hidden` is published for `part`, but only as an alias in `aliased`.
    check_places(
        |_| (),
        &[
            (&["part", "hidden"], hidden),
            (
                &["aliased", "hidden"],
                "a value in `aliased` must be a non-negative integer",
            ),
        ],
    )
    .await;
    let removals: [Refinement; 2] = [
        |schema| {
            schema["properties"]["by_name"] = json!({"additionalProperties": {"properties": {}}});
        },
        |schema| {
            schema["properties"]["by_name"]["additionalProperties"] = json!({
                "allOf": [{"$ref": "#/$defs/Part"}, {"properties": {"hidden": false}}],
            });
        },
    ];
    for refine in removals {
        check_places(refine, &[(&["part", "hidden"], hidden)]).await;
    }
    check_places(
        |schema| schema["properties"]["part"] = json!({"properties": {"target": true}}),
        &[
            (
                &["part", "hidden"],
                "a value in `part` must be a non-negative integer",
            ),
            (&["part", "target"], "invalid value in `part.target`"),
        ],
    )
    .await;
    check_places(
        |schema| {
            let removed = schema["properties"].as_object_mut().unwrap();
            removed.remove("target").unwrap();
        },
        &[
            (&["target"], ""),
            (&["part", "target"], "invalid value in `part.target`"),
        ],
    )
    .await;
}

#[tokio::test]
async fn choices_that_nothing_disabled_are_listed_in_every_place() {
    let targets = "must be one of: `Note`, `Report`, `Page`";
    check_places(
        |_| (),
        &[
            (&["target"], &format!("`target` {targets}")),
            (&["part", "target"], &format!("`part.target` {targets}")),
            (
                &["by_name", SENTINEL, "target"],
                &format!("a value in `by_name` {targets}"),
            ),
            (&["format"], "`format` must be one of: `Report`, `Text`"),
        ],
    )
    .await;
}
