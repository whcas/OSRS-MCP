//! Public contract tests: what is reported, what is never disclosed, and that
//! decoding stays exactly `serde_json`'s.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::num::NonZeroU64;

use serde::de::{DeserializeOwned, Deserializer, Error as _, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_diagnostics::{
    IntegerRange, Reason, Rejection,
    Segment::{self, Entry, Field, Index},
    Shape, decode,
};
use serde_json::{Value, json, value::RawValue};

/// Stands for anything the caller supplies. It must never be reported.
const SENTINEL: &str = "PRIVATE_SENTINEL";
const DESTINATIONS: Reason = Reason::UnknownVariant(&["note", "report"]);

const fn range(min: i128, max: i128) -> IntegerRange {
    IntegerRange { min, max }
}

const U32: IntegerRange = range(0, 4_294_967_295);
const U64: IntegerRange = range(0, 18_446_744_073_709_551_615);
const I8: IntegerRange = range(-128, 127);

const fn integer(range: IntegerRange) -> Reason {
    Reason::Expected(Shape::Integer(range))
}

#[expect(clippy::panic, reason = "assertion helper reports an accepted value")]
fn rejection<T: DeserializeOwned>(input: &Value) -> Rejection {
    let Err(rejection) = decode::<T>(input) else {
        panic!("accepted {input}");
    };
    let visible = format!("{rejection:?} {rejection}");
    assert!(!visible.contains("PRIVATE"), "disclosed input: {visible}");
    rejection
}

/// Checks the exact path and reason of each rejection.
fn check<T: DeserializeOwned>(cases: &[(Value, &[Segment], Reason)]) {
    for (input, path, reason) in cases {
        let rejection = rejection::<T>(input);
        assert_eq!(
            (rejection.path(), rejection.reason()),
            (*path, *reason),
            "{input}"
        );
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scale {
    #[serde(rename = "amount")]
    value: u32,
    #[serde(default)]
    bonus: u32,
}

#[test]
fn scalar_fields_report_the_public_name_and_requirement() {
    let amount: &[Segment] = &[Field("amount")];
    check::<Scale>(&[
        (json!({}), &[], Reason::MissingField("amount")),
        (json!({"amount": SENTINEL}), amount, integer(U32)),
        (json!({"amount": null}), amount, integer(U32)),
        (json!({"amount": {SENTINEL: 1}}), amount, integer(U32)),
        (json!({"amount": 1, SENTINEL: 2}), &[], Reason::UnknownField),
        (json!(SENTINEL), &[], Reason::Expected(Shape::Object)),
    ]);
}

#[test]
fn integers_distinguish_type_range_and_further_rules() {
    check::<u32>(&[
        (json!(1.5), &[], integer(U32)),
        (json!(1.0), &[], integer(U32)),
        (json!(-1), &[], Reason::OutOfRange(U32)),
        (json!(4_294_967_296_u64), &[], Reason::OutOfRange(U32)),
    ]);
    // serde_json holds integers beyond 64 bits as floats.
    check::<u64>(&[
        (
            json!(18_446_744_073_709_551_616.0),
            &[],
            Reason::OutOfRange(U64),
        ),
        (json!(1e300), &[], Reason::OutOfRange(U64)),
    ]);
    check::<i8>(&[
        (json!(200), &[], Reason::OutOfRange(I8)),
        (json!(-129), &[], Reason::OutOfRange(I8)),
        (
            json!(-9_223_372_036_854_775_809.0),
            &[],
            Reason::OutOfRange(I8),
        ),
        (json!("7"), &[], integer(I8)),
    ]);
    // Zero is a non-negative integer, so that cannot be the explanation.
    check::<NonZeroU64>(&[(json!(0), &[], Reason::Unsuitable)]);
}

#[test]
fn every_integer_width_reports_its_own_range() {
    fn limits<T: DeserializeOwned>() -> Reason {
        rejection::<T>(&json!(SENTINEL)).reason()
    }
    assert_eq!(limits::<u8>(), integer(range(0, 255)));
    assert_eq!(limits::<u16>(), integer(range(0, 65_535)));
    assert_eq!(limits::<u32>(), integer(U32));
    assert_eq!(limits::<u64>(), integer(U64));
    assert_eq!(limits::<i8>(), integer(I8));
    assert_eq!(limits::<i16>(), integer(range(-32_768, 32_767)));
    assert_eq!(
        limits::<i32>(),
        integer(range(-2_147_483_648, 2_147_483_647))
    );
    assert_eq!(
        limits::<i64>(),
        integer(range(i64::MIN.into(), i64::MAX.into()))
    );
}

#[test]
fn other_shapes_are_reported() {
    type Reject = fn(&Value) -> Rejection;
    let cases: [(Reject, Shape); 6] = [
        (rejection::<bool>, Shape::Boolean),
        (rejection::<f64>, Shape::Number),
        (rejection::<i128>, Shape::Number),
        (rejection::<Vec<u8>>, Shape::Array),
        (rejection::<(u8, u8)>, Shape::Array),
        (rejection::<BTreeMap<String, u8>>, Shape::Object),
    ];
    for (reject, shape) in cases {
        assert_eq!(reject(&json!(SENTINEL)).reason(), Reason::Expected(shape));
    }
    check::<String>(&[(json!(5), &[], Reason::Expected(Shape::String))]);
    check::<char>(&[
        (json!(5), &[], Reason::Expected(Shape::String)),
        (json!(SENTINEL), &[], Reason::Unsuitable),
    ]);
    check::<()>(&[(json!(SENTINEL), &[], Reason::Unsuitable)]);
    check::<(u8, u8)>(&[
        (json!([1]), &[], Reason::Unsuitable),
        (json!([1, 2, 3]), &[], Reason::Unsuitable),
    ]);
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    #[serde(rename = "unitPrice")]
    price: u64,
    kind: Option<Destination>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Destination {
    Note,
    Report,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Policy {
    Unknown,
    Percent {
        rate: u32,
        cap: Option<u64>,
        to: Option<Destination>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Simple,
    Detailed { level: i8 },
    Pair(u8, bool),
    Only(Line),
    Nothing(),
}

#[derive(Debug, Serialize, Deserialize)]
struct Nested {
    #[serde(default)]
    lines: Vec<Line>,
    #[serde(default)]
    by_name: BTreeMap<String, Line>,
    #[serde(default)]
    by_number: BTreeMap<u32, bool>,
    #[serde(default)]
    by_kind: BTreeMap<Destination, bool>,
    policy: Option<Policy>,
    mode: Option<Mode>,
    child: Option<Box<Self>>,
}

#[test]
fn nested_rejections_report_declared_fields_and_positions() {
    check::<Nested>(&[
        (
            json!({"lines": [{"unitPrice": 1}, {}]}),
            &[Field("lines"), Index(1)],
            Reason::MissingField("unitPrice"),
        ),
        (
            json!({"lines": [{"unitPrice": SENTINEL}]}),
            &[Field("lines"), Index(0), Field("unitPrice")],
            integer(U64),
        ),
        (
            json!({"lines": [{"unitPrice": 1, SENTINEL: 1}]}),
            &[Field("lines"), Index(0)],
            Reason::UnknownField,
        ),
        (
            json!({"lines": [{"unitPrice": 1, "kind": SENTINEL}]}),
            &[Field("lines"), Index(0), Field("kind")],
            DESTINATIONS,
        ),
        (
            json!({"lines": SENTINEL}),
            &[Field("lines")],
            Reason::Expected(Shape::Array),
        ),
        (
            json!({"lines": [SENTINEL]}),
            &[Field("lines"), Index(0)],
            Reason::Expected(Shape::Object),
        ),
        (
            json!({"child": {"child": {"lines": [{}]}}}),
            &[Field("child"), Field("child"), Field("lines"), Index(0)],
            Reason::MissingField("unitPrice"),
        ),
    ]);
}

#[test]
fn map_keys_are_never_reported() {
    check::<Nested>(&[
        (
            json!({"by_name": {SENTINEL: {}}}),
            &[Field("by_name"), Entry],
            Reason::MissingField("unitPrice"),
        ),
        // A caller's key that looks like a declared field is still a map key.
        (
            json!({"by_name": {"unitPrice": {"unitPrice": "x"}}}),
            &[Field("by_name"), Entry, Field("unitPrice")],
            integer(U64),
        ),
        // The key, not the map, should have been a number or a known name.
        (
            json!({"by_number": {SENTINEL: true}}),
            &[Field("by_number")],
            Reason::Unsuitable,
        ),
        (
            json!({"by_kind": {SENTINEL: true}}),
            &[Field("by_kind")],
            Reason::Unsuitable,
        ),
    ]);
    check::<BTreeMap<String, Line>>(&[(
        json!({SENTINEL: {}}),
        &[Entry],
        Reason::MissingField("unitPrice"),
    )]);
}

#[test]
fn externally_tagged_enums_are_located_by_variant() {
    let modes = Reason::UnknownVariant(&["simple", "detailed", "pair", "only", "nothing"]);
    let mode = Field("mode");
    check::<Nested>(&[
        (json!({"mode": SENTINEL}), &[mode], modes),
        (json!({"mode": 5}), &[mode], modes),
        (json!({"mode": {SENTINEL: 1, "b": 2}}), &[mode], modes),
        (json!({"mode": {SENTINEL: 1}}), &[mode], modes),
        (json!({"mode": "detailed"}), &[mode], Reason::Unsuitable),
        (
            json!({"mode": {"simple": SENTINEL}}),
            &[mode, Field("simple")],
            Reason::Unsuitable,
        ),
        (
            json!({"mode": {"detailed": {}}}),
            &[mode, Field("detailed")],
            Reason::MissingField("level"),
        ),
        (
            json!({"mode": {"detailed": {"level": 200}}}),
            &[mode, Field("detailed"), Field("level")],
            Reason::OutOfRange(I8),
        ),
        (
            json!({"mode": {"pair": [1, SENTINEL]}}),
            &[mode, Field("pair"), Index(1)],
            Reason::Expected(Shape::Boolean),
        ),
        (
            json!({"mode": {"pair": SENTINEL}}),
            &[mode, Field("pair")],
            Reason::Expected(Shape::Array),
        ),
        (
            json!({"mode": {"only": {}}}),
            &[mode, Field("only")],
            Reason::MissingField("unitPrice"),
        ),
    ]);
}

#[derive(Debug, Serialize, Deserialize)]
struct Body {
    #[serde(rename = "type")]
    item_type: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum Adjacent {
    Item(Body),
}

#[derive(Debug, Serialize, Deserialize)]
struct Flattened {
    name: Option<u32>,
    #[serde(flatten)]
    line: Priced,
}

#[derive(Debug, Serialize, Deserialize)]
struct Priced {
    price: u32,
    to: Destination,
}

// Serde buffers this content before it reads it, which loses locations.
#[test]
fn buffered_content_is_reported_only_as_far_as_it_is_located() {
    let policy = Field("policy");
    check::<Nested>(&[
        (
            json!({"policy": {"kind": SENTINEL}}),
            &[policy, Entry],
            Reason::UnknownVariant(&["unknown", "percent"]),
        ),
        (
            json!({"policy": {"rate": 1}}),
            &[policy],
            Reason::MissingField("kind"),
        ),
        (
            json!({"policy": {"kind": "percent"}}),
            &[policy],
            Reason::MissingField("rate"),
        ),
        (
            json!({"policy": {"kind": "percent", "rate": SENTINEL}}),
            &[policy],
            Reason::Unsuitable,
        ),
        (
            json!({"policy": {"kind": "percent", "rate": 1, SENTINEL: 1}}),
            &[policy],
            Reason::UnknownField,
        ),
        // The choices belong to `to`, so they must not be given for `policy`.
        (
            json!({"policy": {"kind": "percent", "rate": 1, "to": SENTINEL}}),
            &[policy],
            Reason::Unsuitable,
        ),
    ]);
    check::<Adjacent>(&[
        // The field missing from `data` shares its name with the supplied tag.
        (
            json!({"type": "item", "data": {}}),
            &[],
            Reason::MissingField("type"),
        ),
        (
            json!({"type": SENTINEL, "data": {}}),
            &[Field("type")],
            Reason::UnknownVariant(&["item"]),
        ),
    ]);
    check::<Flattened>(&[
        (json!({"name": SENTINEL}), &[Entry], integer(U32)),
        (json!({}), &[], Reason::MissingField("price")),
        (json!({"price": 1, "to": SENTINEL}), &[], Reason::Unsuitable),
    ]);
}

#[derive(Debug, Serialize, Deserialize)]
struct Owner {
    name: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Record {
    Item { name: Option<String>, owner: Owner },
}

#[derive(Debug, Serialize, Deserialize)]
struct FlattenedOwner {
    name: Option<String>,
    #[serde(flatten)]
    details: Details,
}

#[derive(Debug, Serialize, Deserialize)]
struct Details {
    owner: Owner,
}

// `name` is missing from `owner`. Only the enclosing object is known, whether or
// not it has a field of the same name.
#[test]
fn a_buffered_missing_field_is_reported_for_an_enclosing_object() {
    check::<BTreeMap<String, Record>>(&[
        (
            json!({"a": {"kind": "item", "name": "supplied", "owner": {}}}),
            &[Entry],
            Reason::MissingField("name"),
        ),
        (
            json!({"a": {"kind": "item", "owner": {}}}),
            &[Entry],
            Reason::MissingField("name"),
        ),
    ]);
    check::<FlattenedOwner>(&[
        (
            json!({"name": "supplied", "owner": {}}),
            &[],
            Reason::MissingField("name"),
        ),
        (json!({"owner": {}}), &[], Reason::MissingField("name")),
    ]);
}

fn custom_failure<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    Err(D::Error::custom(format!("PRIVATE_DETAIL: {value}")))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Either {
    Count { count: u32 },
    Kind { kind: Destination },
}

#[derive(Debug, Serialize, Deserialize)]
struct Ambiguous {
    #[serde(default, deserialize_with = "custom_failure")]
    custom: String,
    either: Option<Either>,
    #[serde(default, alias = "total")]
    amount: u32,
}

#[test]
fn ambiguous_and_custom_failures_are_unexplained() {
    check::<Ambiguous>(&[
        (
            json!({"custom": SENTINEL}),
            &[Field("custom")],
            Reason::Unexplained,
        ),
        // The type of the argument is still established by the decoder.
        (
            json!({"custom": 5}),
            &[Field("custom")],
            Reason::Expected(Shape::String),
        ),
        // Every alternative failed; none of their reasons is the reason.
        (
            json!({"either": {"count": SENTINEL}}),
            &[Field("either")],
            Reason::Unexplained,
        ),
        (
            json!({"either": {"kind": SENTINEL}}),
            &[Field("either")],
            Reason::Unexplained,
        ),
        (json!({"amount": 1, "total": 2}), &[], Reason::Unexplained),
    ]);
}

thread_local! {
    static PASSES: Cell<u32> = const { Cell::new(0) };
}

/// Accepts a value only the second time it is read.
#[derive(Debug)]
struct Fickle;

impl<'de> Deserialize<'de> for Fickle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u32::deserialize(deserializer)?;
        PASSES.set(PASSES.get() + 1);
        if PASSES.get() == 1 {
            return Err(D::Error::custom(SENTINEL));
        }
        Ok(Self)
    }
}

/// Behaves differently depending on the text of Serde's errors.
#[derive(Debug, PartialEq, Eq)]
struct ReadsErrors(String);

impl<'de> Deserialize<'de> for ReadsErrors {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(bool::deserialize(deserializer).map_or_else(
            |error| error.to_string(),
            |value| value.to_string(),
        )))
    }
}

#[test]
fn only_serde_json_decides_what_is_accepted() {
    check::<Fickle>(&[(json!(1), &[], Reason::Unexplained)]);
    // One deciding pass and one explaining pass, and no more.
    assert_eq!(PASSES.get(), 2);

    // A successful call is not explained, so it is read once.
    assert!(decode::<Fickle>(&json!(1)).is_ok());
    assert_eq!(PASSES.get(), 3);

    let input = json!(5);
    assert_eq!(
        decode::<ReadsErrors>(&input).ok(),
        serde_json::from_value(input).ok()
    );
}

#[test]
fn raw_json_is_decoded_but_ends_the_explanation() {
    type Raw = (Box<RawValue>, u32);
    let (raw, _) = decode::<Raw>(&json!([{"a": [1]}, 1])).unwrap();
    assert_eq!(raw.get(), r#"{"a":[1]}"#);
    check::<Raw>(&[(json!([{"a": 1}, "x"]), &[Index(0)], Reason::Unexplained)]);
}

#[test]
fn deep_and_large_inputs_are_explained_without_keeping_them() {
    let deep = (0..100).fold(json!({"lines": [{}]}), |inner, _| json!({"child": inner}));
    let rejection = rejection::<Nested>(&deep);
    assert_eq!(rejection.path().len(), 102);
    assert_eq!(rejection.path()[..100], [Field("child"); 100]);
    assert_eq!(rejection.reason(), Reason::MissingField("unitPrice"));

    let long = SENTINEL.repeat(100_000);
    check::<Nested>(&[(
        json!({"by_name": {&long: {"unitPrice": &long}}}),
        &[Field("by_name"), Entry, Field("unitPrice")],
        integer(U64),
    )]);
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Wrapped(u8);

#[derive(Debug, Serialize, Deserialize)]
struct Unit;

/// Reads only the first entry of an object, which `serde_json` allows only if
/// there are no more.
#[derive(Debug)]
struct FirstEntry;

impl<'de> Deserialize<'de> for FirstEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(Self)
    }
}

impl<'de> Visitor<'de> for FirstEntry {
    type Value = Self;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an object with one entry")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
        map.next_entry::<IgnoredAny, IgnoredAny>()?;
        Ok(self)
    }
}

/// Values chosen to meet each rule of `serde_json`'s deserializer, alone and
/// inside arrays, objects and the types below.
fn inputs() -> Vec<Value> {
    let scalars = [
        json!(null),
        json!(true),
        json!(0),
        json!(7),
        json!(-5),
        json!(300),
        json!(1.5),
        json!(1.0),
        json!(u64::MAX),
        json!(i64::MIN),
        json!(1e300),
        json!(""),
        json!("é"),
        json!("note"),
        json!("simple"),
        json!("7"),
    ];
    let keys = [
        "",
        "a",
        "7",
        " 7",
        "7 ",
        "-5",
        "007",
        "1.5",
        "1e2",
        "true",
        "note",
        "300",
        "340282366920938463463374607431768211455",
    ];
    let line = json!({"unitPrice": 1, "kind": "note"});
    let mut inputs = vec![
        json!([]),
        json!({}),
        json!([1, "a", true]),
        json!([1, 2, 3, 4]),
        json!([300]),
        json!([1, true]),
        line.clone(),
        json!({"unitPrice": 1, "extra": 1}),
        json!({"price": 1, "to": "note", "name": null}),
        json!({"price": 1, "to": "note", "name": "x"}),
        json!({"count": 1}),
        json!({"kind": "report"}),
        json!({"kind": "unknown"}),
        json!({"rate": 5, "kind": "percent"}),
        json!(["percent", 5, null, null]),
        json!({"type": "item", "data": {"type": "x"}}),
        json!({"data": {"type": "x"}, "type": "item"}),
        json!({"type": "item"}),
        json!({"lines": [line, [2, "report"], [3]]}),
        json!({"lines": [line, [2, "report", 3]]}),
        json!({"by_name": {"a": line}, "by_number": {"7": true}}),
        json!({"by_number": {"x": true}}),
        json!({"by_kind": {"note": true}}),
        json!({"policy": {"kind": "unknown"}, "child": {"child": null}}),
        json!({"amount": 1, "total": 2}),
        json!({"total": 2, "either": {"kind": "report"}}),
        json!({"amount": 1, "bonus": 2}),
        json!({"simple": null}),
        json!({"simple": 1}),
        json!({"detailed": {"level": -3}}),
        json!({"detailed": [4]}),
        json!({"pair": [1, true]}),
        json!({"pair": [1, true, 2]}),
        json!({"pair": []}),
        json!({"only": line}),
        json!({"nothing": []}),
        json!({"nothing": [1]}),
        json!({"simple": null, "note": null}),
    ];
    for scalar in &scalars {
        inputs.push(json!([scalar]));
        inputs.push(json!({ "a": scalar }));
    }
    for key in keys {
        inputs.push(json!({ key: 1 }));
    }
    inputs.extend(scalars);
    inputs
}

/// Checks that both passes agree about every input.
///
/// The value under test is followed by one that always fails. The explanation
/// must blame the first of the two exactly if `serde_json` rejects it.
fn agreement<T: DeserializeOwned + Debug>(inputs: &[Value]) {
    let name = std::any::type_name::<T>();
    let mut accepted = 0;
    for input in inputs {
        let expected = serde_json::from_value::<T>(input.clone());
        let blamed = Index(usize::from(expected.is_ok()));
        let paired = rejection::<(T, bool)>(&json!([input, SENTINEL]));
        assert_eq!(paired.path().first(), Some(&blamed), "{name}: {input}");

        let decoded = decode::<T>(input);
        assert_eq!(decoded.is_ok(), expected.is_ok(), "{name}: {input}");
        if let (Ok(decoded), Ok(expected)) = (decoded, expected) {
            accepted += 1;
            assert_eq!(format!("{decoded:?}"), format!("{expected:?}"));
        }
    }
    // Guards against inputs that make every comparison trivially equal.
    assert!((1..inputs.len()).contains(&accepted), "{name}: {accepted}");
}

macro_rules! agreement {
    ($inputs:expr; $($type:ty),* $(,)?) => { $(agreement::<$type>($inputs);)* };
}

#[test]
fn both_passes_agree_with_serde_json_for_every_type_and_value() {
    let inputs = inputs();
    agreement![&inputs;
        bool, u8, u16, u32, u64, u128, i8, i16, i32, i64, i128, f32, f64, char, String,
        (), Unit, Wrapped, NonZeroU64, Option<u8>, Option<Option<String>>,
        Vec<u8>, Vec<Value>, Vec<Option<bool>>, [u8; 1], (u8, String, bool), (Value, Value),
        BTreeMap<String, Value>, BTreeMap<String, Option<u8>>, BTreeMap<char, Value>,
        BTreeMap<bool, u8>, BTreeMap<u8, u8>, BTreeMap<u16, u8>, BTreeMap<u32, u8>,
        BTreeMap<u64, u8>, BTreeMap<u128, u8>, BTreeMap<i8, u8>, BTreeMap<i16, u8>,
        BTreeMap<i32, u8>, BTreeMap<i64, u8>, BTreeMap<i128, u8>, BTreeMap<Option<u8>, u8>,
        BTreeMap<Wrapped, u8>, BTreeMap<Destination, u8>,
        Scale, Line, Destination, Policy, Mode, Nested, Adjacent, Flattened, Either, Ambiguous, FirstEntry,
    ];
    // Accepts everything, so the guard in `agreement` does not apply.
    for input in &inputs {
        assert_eq!(decode::<Value>(input).as_ref(), Ok(input));
    }
}
