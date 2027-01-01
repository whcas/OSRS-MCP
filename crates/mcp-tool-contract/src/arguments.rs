//! Decodes call arguments and words a rejection for the client.
//!
//! `serde-diagnostics` supplies why and where, using names the request type
//! declares. This module decides which of those names and choices the configured
//! instance already publishes in tool discovery, and discloses nothing else.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use rmcp::model::JsonObject;
use serde::de::DeserializeOwned;
use serde_diagnostics::{IntegerRange, Reason, Rejection, Segment, Shape, decode};
use serde_json::Value;

use crate::{ChoiceList, PublishedInput};

/// Used alone whenever nothing more can be established.
const REJECTED: &str = "failed to deserialize parameters";
const MAX_STEPS: usize = 8;
const MAX_PATH_BYTES: usize = 256;
const MAX_NAME_BYTES: usize = 128;
const MAX_CHOICES: usize = 20;
const MAX_CHOICES_BYTES: usize = 512;

impl PublishedInput {
    /// Compares the schema before and after the endpoint refined it.
    pub(super) fn new(generated: &JsonObject, refined: &JsonObject) -> Self {
        let (fields, choices) = published(refined);
        if generated == refined {
            // Nothing was disabled, so it does not matter which list publishes a
            // choice.
            return Self {
                fields,
                choices: BTreeSet::from([choices.into_iter().flatten().collect()]),
                unnarrowed: BTreeSet::new(),
            };
        }
        Self {
            fields,
            choices,
            unnarrowed: published(generated).1,
        }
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
        let (path, complete) = self.location(rejection.path());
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
            Reason::MissingField(field) if self.publishes(field) => {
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
                .choices(accepted)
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

    fn publishes(&self, field: &str) -> bool {
        field.len() <= MAX_NAME_BYTES && self.fields.contains(field)
    }

    /// The longest leading part of a path that is published and fits the limits,
    /// and whether that is all of it.
    fn location(&self, segments: &[Segment]) -> (String, bool) {
        let mut path = String::new();
        for (step, segment) in segments.iter().enumerate() {
            let end = path.len();
            let written = match segment {
                Segment::Index(index) => write!(path, "[{index}]").is_ok(),
                Segment::Field(name) if self.publishes(name) => {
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

    /// The accepted choices that are also published, or `None` if the list would
    /// be empty, too long or possibly wrong.
    fn choices(&self, accepted: &[&str]) -> Option<String> {
        let mut lists = self
            .choices
            .iter()
            .filter(|list| accepted.iter().any(|choice| list.contains(*choice)));
        // With several candidates, one may publish what another has disabled.
        let (Some(list), None) = (lists.next(), lists.next()) else {
            return None;
        };
        // A variant published as a field takes an object, not only a string.
        let takes_object = |choice: &&str| !list.contains(*choice) && self.fields.contains(*choice);
        if self.unnarrowed.contains(list) || accepted.iter().any(takes_object) {
            return None;
        }
        let choices: Vec<_> = accepted
            .iter()
            .filter(|choice| list.contains(**choice))
            .map(|choice| format!("`{choice}`"))
            .collect();
        let text = choices.join(", ");
        (choices.len() <= MAX_CHOICES && text.len() <= MAX_CHOICES_BYTES).then_some(text)
    }
}

/// Collects the field names and choice lists of the subschemas that can apply to
/// an argument. Any other keyword is ignored, so what only it mentions counts as
/// unpublished.
fn published(root: &JsonObject) -> (BTreeSet<String>, BTreeSet<ChoiceList>) {
    let mut fields = BTreeSet::new();
    let mut lists = BTreeSet::new();
    let mut followed = BTreeSet::new();
    let mut pending = vec![(root, false)];
    while let Some((schema, is_alternative)) = pending.pop() {
        let properties = schema.get("properties").and_then(Value::as_object);
        for (name, property) in properties.into_iter().flatten() {
            if *property != Value::Bool(false) {
                fields.insert(name.clone());
                pending.extend(subschema(Some(property)));
            }
        }
        pending.extend(subschema(schema.get("items")));
        pending.extend(subschema(schema.get("additionalProperties")));
        let parts = branches(schema, "allOf").chain(branches(schema, "prefixItems"));
        pending.extend(parts.filter_map(|part| subschema(Some(part))));
        if let Some(name) = definition(schema)
            && followed.insert(name)
        {
            pending.extend(subschema(root.get("$defs").and_then(|all| all.get(name))));
        }

        // Alternatives that are plain choices form one list with each other.
        let mut list = ChoiceList::new();
        if !is_alternative {
            list.extend(own_choices(schema));
        }
        let alternatives = branches(schema, "anyOf").chain(branches(schema, "oneOf"));
        for alternative in alternatives.filter_map(Value::as_object) {
            list.extend(own_choices(alternative));
            pending.push((alternative, true));
        }
        if !list.is_empty() {
            lists.insert(list);
        }
    }
    (fields, lists)
}

fn subschema(schema: Option<&Value>) -> Option<(&JsonObject, bool)> {
    Some((schema?.as_object()?, false))
}

fn definition(schema: &JsonObject) -> Option<&str> {
    schema.get("$ref")?.as_str()?.strip_prefix("#/$defs/")
}

fn branches<'s>(schema: &'s JsonObject, keyword: &str) -> impl Iterator<Item = &'s Value> {
    let branches = schema.get(keyword).and_then(Value::as_array);
    branches.into_iter().flatten()
}

fn own_choices(schema: &JsonObject) -> impl Iterator<Item = String> {
    let choices = branches(schema, "enum").chain(schema.get("const"));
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
