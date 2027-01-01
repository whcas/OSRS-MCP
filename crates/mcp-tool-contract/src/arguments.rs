//! Decodes call arguments and words a rejection for the client.
//!
//! `serde-diagnostics` supplies why and where, using names the request type
//! declares. This module decides which of those names and choices the configured
//! instance already publishes in tool discovery, and discloses nothing else.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;

use rmcp::model::JsonObject;
use serde::de::DeserializeOwned;
use serde_diagnostics::{IntegerRange, Reason, Rejection, Segment, Shape, decode};
use serde_json::Value;

use crate::{Published, PublishedInput};

/// Used alone whenever nothing more can be established.
const REJECTED: &str = "failed to deserialize parameters";
const MAX_STEPS: usize = 8;
const MAX_PATH_BYTES: usize = 256;
const MAX_NAME_BYTES: usize = 128;
const MAX_CHOICES: usize = 20;
const MAX_CHOICES_BYTES: usize = 512;

/// Published paths kept per tool. What lies beyond them counts as unpublished.
const MAX_PATHS: usize = 1024;

impl PublishedInput {
    /// Compares the schema before and after the endpoint refined it.
    ///
    /// Refinement may narrow choices by keywords that are not read. Once the schema
    /// is refined, a path therefore keeps its choices only if they have changed,
    /// which shows that the endpoint removed the others.
    pub(super) fn new(generated: &JsonObject, refined: &JsonObject) -> Self {
        let mut paths = survey(refined);
        if generated != refined {
            let before = survey(generated);
            for (path, published) in &mut paths {
                if before
                    .get(path)
                    .is_some_and(|before| before.choices == published.choices)
                {
                    published.choices.clear();
                }
            }
        }
        Self(paths)
    }

    /// Decodes one argument object, or explains why it was rejected without
    /// repeating anything the caller supplied.
    pub(super) fn decode<T: DeserializeOwned>(&self, arguments: JsonObject) -> Result<T, String> {
        decode(&Value::Object(arguments)).map_err(|rejection| {
            self.explain(&rejection).map_or_else(
                || REJECTED.to_owned(),
                |detail| format!("{REJECTED}: {detail}"),
            )
        })
    }

    fn explain(&self, rejection: &Rejection) -> Option<String> {
        let segments = rejection.path();
        let (path, complete) = self.name(segments);
        if path.is_empty() && !complete {
            return None;
        }
        let within = if path.is_empty() {
            String::new()
        } else {
            format!(" in `{path}`")
        };
        let requirement = match rejection.reason() {
            Reason::Unexplained => return None,
            Reason::UnknownField => return Some(format!("unrecognised field{within}")),
            // Serde buffers some content, so this scope may not be the parent.
            Reason::MissingField(field) if self.publishes(&key(segments), field) => {
                let scope = if path.is_empty() {
                    "the request".to_owned()
                } else {
                    format!("`{path}`")
                };
                return Some(format!(
                    "missing required field `{field}` somewhere within {scope}"
                ));
            }
            Reason::Expected(shape) => Some(describe_shape(shape).to_owned()),
            Reason::OutOfRange(range) => Some(describe_range(range)),
            Reason::UnknownVariant(accepted) => self
                .choices(segments, accepted)
                .map(|choices| format!("one of: {choices}")),
            Reason::MissingField(_) | Reason::Unsuitable => None,
        };
        if path.is_empty() {
            return None;
        }
        Some(match requirement {
            Some(requirement) if complete => format!("`{path}` must be {requirement}"),
            Some(requirement) => format!("a value in `{path}` must be {requirement}"),
            None => format!("invalid value{within}"),
        })
    }

    fn publishes(&self, path: &str, field: &str) -> bool {
        let published = self.0.get(path);
        field.len() <= MAX_NAME_BYTES && published.is_some_and(|it| it.fields.contains(field))
    }

    /// Writes the longest leading part of a path that is published and fits the
    /// limits, and tells whether that is all of it.
    fn name(&self, segments: &[Segment]) -> (String, bool) {
        let mut path = String::new();
        for (step, segment) in segments.iter().enumerate() {
            let end = path.len();
            let written = match segment {
                Segment::Index(index) => write!(path, "[{index}]").is_ok(),
                Segment::Field(name) if self.publishes(&key(&segments[..step]), name) => {
                    let separator = if path.is_empty() { "" } else { "." };
                    write!(path, "{separator}{name}").is_ok()
                }
                Segment::Field(_) | Segment::Entry => false,
            };
            if !written || step == MAX_STEPS || path.len() > MAX_PATH_BYTES {
                path.truncate(end);
                return (path, false);
            }
        }
        (path, true)
    }

    /// The accepted choices that are published for the value at a path, or `None` if
    /// the list would be empty, too long or possibly wrong.
    fn choices(&self, segments: &[Segment], accepted: &[&str]) -> Option<String> {
        let published = match self.0.get(&key(segments)) {
            Some(published) => published,
            None => self.tag(segments, accepted)?,
        };
        let (listed, unlisted): (Vec<&str>, Vec<&str>) = accepted
            .iter()
            .partition(|choice| published.choices.contains(**choice));
        // A variant published as a field takes an object, not only a string.
        if unlisted
            .iter()
            .any(|choice| published.fields.contains(*choice))
        {
            return None;
        }
        let quoted: Vec<_> = listed.iter().map(|choice| format!("`{choice}`")).collect();
        let text = quoted.join(", ");
        let fits = quoted.len() <= MAX_CHOICES && text.len() <= MAX_CHOICES_BYTES;
        (fits && !text.is_empty()).then_some(text)
    }

    /// Serde does not name an internal enum tag. It is taken to be the only field of
    /// its object that publishes every accepted variant.
    fn tag(&self, segments: &[Segment], accepted: &[&str]) -> Option<&Published> {
        let (Segment::Entry, object) = segments.split_last()? else {
            return None;
        };
        let object = key(object);
        let fields = self.0.get(&object)?.fields.iter();
        let mut tags = fields
            .filter_map(|name| self.0.get(&field_key(&object, name)))
            .filter(|field| {
                accepted
                    .iter()
                    .all(|choice| field.choices.contains(*choice))
            });
        let tag = tags.next()?;
        tags.next().is_none().then_some(tag)
    }
}

/// The key of a path in [`PublishedInput`]. Names are quoted to keep steps apart.
fn key(segments: &[Segment]) -> String {
    segments
        .iter()
        .fold(String::new(), |path, segment| match segment {
            Segment::Field(name) => field_key(&path, name),
            Segment::Index(_) => path + "[]",
            Segment::Entry => path + "*",
        })
}

fn field_key(path: &str, name: &str) -> String {
    format!("{path}{name:?}")
}

/// Finds the paths that a schema publishes, shortest first.
fn survey(root: &JsonObject) -> BTreeMap<String, Published> {
    let mut paths = BTreeMap::new();
    let mut pending = VecDeque::from([(String::new(), 0, vec![root])]);
    while let Some((path, steps, schemas)) = pending.pop_front() {
        let schemas = combine(root, schemas);
        let mut fields: BTreeMap<&String, Vec<&Value>> = BTreeMap::new();
        let properties = schemas.iter().filter_map(|schema| schema.get("properties"));
        for (name, schema) in properties.filter_map(Value::as_object).flatten() {
            fields.entry(name).or_default().push(schema);
        }
        fields.retain(|_, schemas| !schemas.contains(&&Value::Bool(false)));
        let published = Published {
            fields: fields.keys().map(|name| (*name).clone()).collect(),
            choices: schemas.iter().copied().flat_map(own_choices).collect(),
        };

        let mut below = vec![(
            path.clone() + "[]",
            unnamed(&schemas, "items", "prefixItems"),
        )];
        if fields.is_empty() {
            let entries = unnamed(&schemas, "additionalProperties", "patternProperties");
            below.push((path.clone() + "*", entries));
        }
        for (name, schemas) in fields {
            below.push((field_key(&path, name), schemas));
        }
        for (path, schemas) in below {
            let schemas: Vec<_> = schemas.into_iter().filter_map(Value::as_object).collect();
            if steps < MAX_STEPS && !schemas.is_empty() {
                pending.push_back((path, steps + 1, schemas));
            }
        }
        paths.insert(path, published);
        if paths.len() == MAX_PATHS {
            break;
        }
    }
    paths
}

/// The schemas of unnamed values, unless another keyword describes some of them.
fn unnamed<'s>(schemas: &[&'s JsonObject], keyword: &str, other: &str) -> Vec<&'s Value> {
    if schemas.iter().any(|schema| schema.contains_key(other)) {
        return Vec::new();
    }
    schemas
        .iter()
        .filter_map(|schema| schema.get(keyword))
        .collect()
}

/// Adds the references and branches of these schemas, which describe the same value.
/// Any other keyword is ignored, so what only it mentions counts as unpublished.
fn combine<'s>(root: &'s JsonObject, mut pending: Vec<&'s JsonObject>) -> Vec<&'s JsonObject> {
    let mut combined = Vec::new();
    while let Some(schema) = pending.pop() {
        if !combined.contains(&schema) {
            combined.push(schema);
            pending.extend(reference(root, schema));
            for keyword in ["allOf", "anyOf", "oneOf"] {
                pending.extend(array(schema, keyword).filter_map(Value::as_object));
            }
        }
    }
    combined
}

/// Follows the references that schema generation emits.
fn reference<'s>(root: &'s JsonObject, schema: &JsonObject) -> Option<&'s JsonObject> {
    let reference = schema.get("$ref")?.as_str()?;
    if reference == "#" {
        return Some(root);
    }
    let name = reference.strip_prefix("#/$defs/")?;
    root.get("$defs")?.get(name)?.as_object()
}

fn array<'s>(schema: &'s JsonObject, keyword: &str) -> impl Iterator<Item = &'s Value> {
    let values = schema.get(keyword).and_then(Value::as_array);
    values.into_iter().flatten()
}

fn own_choices(schema: &JsonObject) -> impl Iterator<Item = String> {
    let choices = array(schema, "enum").chain(schema.get("const"));
    choices.filter_map(Value::as_str).map(str::to_owned)
}

const fn describe_shape(shape: Shape) -> &'static str {
    match shape {
        Shape::Boolean => "true or false",
        Shape::Integer(IntegerRange { min: 0, .. }) => "a non-negative integer",
        Shape::Integer(_) => "an integer",
        Shape::Number => "a number",
        Shape::String => "a string",
        Shape::Array => "an array",
        Shape::Object => "an object",
    }
}

fn describe_range(IntegerRange { min, max }: IntegerRange) -> String {
    if min == 0 {
        format!("a non-negative integer no greater than {max}")
    } else {
        format!("an integer from {min} to {max}")
    }
}
