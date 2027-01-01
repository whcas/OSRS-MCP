//! Guidance returned when typed argument decoding rejects a call (#208).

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
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Policy {
    Unknown,
    Percent { rate: u32, cap: Option<u64> },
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
    by_number: BTreeMap<u32, bool>,
    policy: Option<Policy>,
    mode: Option<Mode>,
    child: Option<Box<Self>>,
}

#[tokio::test]
async fn nested_failures_name_published_fields_and_positions() {
    check::<NestedRequest>(vec![
        (
            json!({"lines": [{"unitPrice": 1}, {}]}),
            guidance("missing required field `unitPrice` somewhere within `lines[1]`"),
        ),
        (
            json!({"lines": [{"unitPrice": SENTINEL}]}),
            guidance("`lines[0].unitPrice` must be a non-negative integer"),
        ),
        (
            json!({"lines": [{"unitPrice": 1, SENTINEL: 1}]}),
            guidance("unrecognised field in `lines[0]`"),
        ),
        (
            json!({"lines": [{"unitPrice": 1, "kind": SENTINEL}]}),
            guidance("`lines[0].kind` must be one of: `note`, `report`"),
        ),
        (
            json!({"lines": SENTINEL}),
            guidance("`lines` must be an array"),
        ),
        (
            json!({"lines": [SENTINEL]}),
            guidance("`lines[0]` must be an object"),
        ),
        (
            json!({"child": {"child": {"lines": [{}]}}}),
            guidance("missing required field `unitPrice` somewhere within `child.child.lines[0]`"),
        ),
    ])
    .await;
}

#[tokio::test]
async fn dynamic_map_keys_are_never_named() {
    check::<NestedRequest>(vec![
        (
            json!({"by_name": {SENTINEL: {}}}),
            guidance("missing required field `unitPrice` somewhere within `by_name`"),
        ),
        // A caller's key that looks like a published field is still a map key.
        (
            json!({"by_name": {"unitPrice": {"unitPrice": "x"}}}),
            guidance("a value in `by_name` must be a non-negative integer"),
        ),
        (
            json!({"by_name": {SENTINEL: {"unitPrice": 1, "kind": SENTINEL}}}),
            guidance("a value in `by_name` must be one of: `note`, `report`"),
        ),
        // The key, not the map, should have been an integer.
        (
            json!({"by_number": {SENTINEL: true}}),
            guidance("invalid value in `by_number`"),
        ),
    ])
    .await;
}

#[tokio::test]
async fn enum_representations_are_explained_only_as_far_as_they_are_located() {
    check::<NestedRequest>(vec![
        (
            json!({"policy": {"kind": SENTINEL}}),
            guidance("`policy.kind` must be one of: `unknown`, `percent`"),
        ),
        (
            json!({"policy": {"rate": 1}}),
            guidance("missing required field `kind` somewhere within `policy`"),
        ),
        (
            json!({"policy": {"kind": "percent"}}),
            guidance("missing required field `rate` somewhere within `policy`"),
        ),
        // Serde buffers the variant's fields, which loses their position.
        (
            json!({"policy": {"kind": "percent", "rate": SENTINEL}}),
            guidance("invalid value in `policy`"),
        ),
        (
            json!({"policy": {"kind": "percent", "rate": 1, SENTINEL: 1}}),
            guidance("unrecognised field in `policy`"),
        ),
        (
            json!({"mode": {"detailed": {"level": 200}}}),
            guidance("`mode.detailed.level` must be an integer from -128 to 127"),
        ),
        (
            json!({"mode": {"pair": [1, SENTINEL]}}),
            guidance("`mode.pair[1]` must be true or false"),
        ),
        (
            json!({"mode": {"only": {}}}),
            guidance("missing required field `unitPrice` somewhere within `mode.only`"),
        ),
        (
            json!({"mode": "detailed"}),
            guidance("invalid value in `mode`"),
        ),
        (
            json!({"mode": {"detailed": {}}}),
            guidance("missing required field `level` somewhere within `mode.detailed`"),
        ),
        // Strings are not the only permitted form, so a list would mislead.
        (
            json!({"mode": SENTINEL}),
            guidance("invalid value in `mode`"),
        ),
    ])
    .await;
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(untagged)]
enum Either {
    Count { count: u32 },
    Kind { kind: Destination },
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct AmbiguousRequest {
    either: Option<Either>,
    #[serde(default, alias = "total")]
    amount: u32,
    #[serde(flatten)]
    line: Option<BTreeMap<String, u32>>,
}

#[tokio::test]
async fn ambiguous_failures_do_not_guess() {
    check::<AmbiguousRequest>(vec![
        // Every alternative failed; none of their reasons is the reason.
        (json!({"either": {"count": SENTINEL}}), FALLBACK.to_owned()),
        (json!({"either": {"kind": SENTINEL}}), FALLBACK.to_owned()),
        (json!({"amount": 1, "total": 2}), FALLBACK.to_owned()),
    ])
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
    let narrowings: [(Refinement, &String); 10] = [
        (
            |schema| narrow_kind(schema, json!({"const": "note"})),
            &only_note,
        ),
        (
            |schema| {
                let kind = json!({"$ref": "#/$defs/Destination", "enum": ["note"]});
                narrow_kind(schema, kind);
            },
            &only_note,
        ),
        (
            |schema| {
                let kind = json!({"allOf": [{"$ref": "#/$defs/Destination"}, {"const": "note"}]});
                narrow_kind(schema, kind);
            },
            &only_note,
        ),
        (
            |schema| {
                let narrowed = json!([{"properties": {"kind": {"enum": ["note"]}}}]);
                schema.insert("allOf".into(), narrowed);
            },
            &only_note,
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

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ParityRequest {
    nested: Option<NestedRequest>,
    ambiguous: Option<AmbiguousRequest>,
    float: Option<f64>,
    letter: Option<char>,
    unit: Option<()>,
    tuple: Option<(u8, String)>,
    any: Option<Value>,
    non_zero: Option<NonZeroU64>,
    wide: Option<i128>,
}

// The adapter only observes serde_json's decoder, so both must always agree.
#[tokio::test]
async fn decoding_accepts_and_produces_exactly_what_serde_json_does() {
    let line = json!({"unitPrice": 1, "kind": "note"});
    let inputs = [
        json!({}),
        json!({"unknown": {"is": ["ignored"]}}),
        json!({"nested": {"lines": [line, [2, "report"], [3]]}}),
        json!({"nested": {"lines": [[2, "report", 3]]}}),
        json!({"nested": {"by_name": {"a": line}, "by_number": {"7": true}}}),
        json!({"nested": {"by_number": {"x": true}}}),
        json!({"nested": {"policy": {"kind": "unknown"}}}),
        json!({"nested": {"policy": {"rate": 5, "kind": "percent"}}}),
        json!({"nested": {"policy": ["percent", 5, null]}}),
        json!({"nested": {"mode": "simple"}}),
        json!({"nested": {"mode": {"simple": null}}}),
        json!({"nested": {"mode": {"simple": 1}}}),
        json!({"nested": {"mode": {"detailed": {"level": -3}}}}),
        json!({"nested": {"mode": {"detailed": [4]}}}),
        json!({"nested": {"mode": {"pair": [1, true]}}}),
        json!({"nested": {"mode": {"pair": [1, true, 2]}}}),
        json!({"nested": {"mode": {"only": line}}}),
        json!({"nested": {"child": {"child": null}}}),
        json!({"ambiguous": {"either": {"count": 1}, "total": 4, "other": 5}}),
        json!({"ambiguous": {"either": {"kind": "report"}}}),
        json!({"ambiguous": {"other": "x"}}),
        json!({"float": 1}),
        json!({"float": "1"}),
        json!({"letter": "é"}),
        json!({"letter": "ab"}),
        json!({"unit": null}),
        json!({"tuple": [1, "a"]}),
        json!({"tuple": [1]}),
        json!({"any": {"a": [1, -2, 0.5, null, true, "s", {}]}}),
        json!({"non_zero": 1}),
        json!({"non_zero": 0}),
        json!({"wide": -5}),
    ];
    let mut server = Harness::new();
    server.add(Probe::<ParityRequest> {
        refine: |_| (),
        calls: Arc::default(),
        request: std::marker::PhantomData,
    });
    let (client, running) = connect(server).await;
    let mut accepted = 0;
    for input in &inputs {
        let expected = serde_json::from_value::<ParityRequest>(input.clone())
            .map(|request| serde_json::to_value(request).unwrap());
        let result = call(&client, "probe", Some(input.clone())).await.unwrap();
        assert_eq!(result.is_error != Some(true), expected.is_ok(), "{input}");
        if let Ok(expected) = expected {
            accepted += 1;
            assert_eq!(
                serde_json::from_str::<Value>(text(&result)).unwrap(),
                expected
            );
        }
    }
    // Guards against a fixture that makes every comparison trivially equal.
    assert!((15..inputs.len() - 5).contains(&accepted), "{accepted}");
    finish(client, running).await;
}
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct Owner {
    name: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RecordDetails {
    Item { name: Option<String>, owner: Owner },
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct TaggedRequest {
    record: RecordDetails,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct FlattenedRequest {
    name: Option<String>,
    #[serde(flatten)]
    details: Details,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct Details {
    owner: Owner,
}

#[tokio::test]
async fn buffered_missing_fields_do_not_blame_a_same_named_outer_field() {
    let mut tagged = Vec::new();
    let mut flattened = Vec::new();
    for mut details in [
        json!({"name": "supplied", "owner": {}}),
        json!({"owner": {}}),
    ] {
        flattened.push((
            details.clone(),
            guidance("missing required field `name` somewhere within the request"),
        ));
        details["kind"] = json!("item");
        tagged.push((
            json!({"record": details}),
            guidance("missing required field `name` somewhere within `record`"),
        ));
    }
    check::<TaggedRequest>(tagged).await;
    check::<FlattenedRequest>(flattened).await;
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

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct AdjacentBody {
    #[serde(rename = "type")]
    item_type: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum Adjacent {
    Item(AdjacentBody),
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct AdjacentRequest {
    adj: Adjacent,
}

#[tokio::test]
async fn buffered_content_does_not_blame_the_supplied_tag() {
    check::<AdjacentRequest>(vec![(
        json!({"adj": {"type": "item", "data": {}}}),
        guidance("missing required field `type` somewhere within `adj`"),
    )])
    .await;
}

#[tokio::test]
async fn missing_fields_below_an_unnamed_map_entry_use_the_fallback() {
    check::<BTreeMap<String, Line>>(vec![(json!({SENTINEL: {}}), FALLBACK.to_owned())]).await;
}

#[tokio::test]
async fn integers_too_large_for_json_integer_storage_get_range_guidance() {
    check::<NestedRequest>(vec![
        (json!({"lines": [{"unitPrice": 18_446_744_073_709_551_616.0}]}),
         guidance("`lines[0].unitPrice` must be a non-negative integer no greater than 18446744073709551615")),
        (json!({"mode": {"detailed": {"level": -9_223_372_036_854_775_809.0}}}),
         guidance("`mode.detailed.level` must be an integer from -128 to 127")),
    ]).await;
}
