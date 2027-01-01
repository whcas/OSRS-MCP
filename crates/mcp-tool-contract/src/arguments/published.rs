//! Looks up what one tool's published input schema says about a location.
//!
//! This is not a validator: it never sees argument values. It answers which
//! names and string choices a caller can already read in tool discovery, and
//! answers "unknown" for anything it does not interpret.

use rmcp::model::JsonObject;
use serde_json::Value;

use super::{MAX_CHOICES, decode::Step};

/// Schema objects visited by one lookup, and how deeply they may nest. Both
/// bound the work for large schemas and for references that never end.
const MAX_VISITED: usize = 1024;
const MAX_NESTING: usize = 64;

/// Keywords that cannot invalidate a name or a list of choices, or that
/// [`Lookup`] interprets. Any other keyword might narrow the choices.
const UNDERSTOOD: &[&str] = &[
    "$comment",
    "$defs",
    "$ref",
    "$schema",
    "additionalProperties",
    "allOf",
    "anyOf",
    "const",
    "default",
    "deprecated",
    "description",
    "enum",
    "examples",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "format",
    "items",
    "maxItems",
    "maxProperties",
    "maximum",
    "minItems",
    "minProperties",
    "minimum",
    "multipleOf",
    "oneOf",
    "properties",
    "readOnly",
    "required",
    "title",
    "type",
    "uniqueItems",
    "writeOnly",
];

/// The schema's own spelling of the last step's name, if it publishes one.
pub(super) fn name<'s>(schema: &'s JsonObject, path: &[&Step]) -> Option<&'s str> {
    Lookup::new(schema).object(schema, path)?.name
}

/// Every string the schema permits at `path`, if it permits nothing but those
/// strings and `null`.
pub(super) fn choices<'s>(schema: &'s JsonObject, path: &[&Step]) -> Option<Vec<&'s str>> {
    match Lookup::new(schema).object(schema, path)?.choices {
        Choices::Only(choices) => Some(choices),
        Choices::Any | Choices::Unknown => None,
    }
}

/// What a schema says about one location. `None` instead of a site means that
/// the schema does not permit a value there.
struct Site<'s> {
    name: Option<&'s str>,
    choices: Choices<'s>,
}

enum Choices<'s> {
    Any,
    Only(Vec<&'s str>),
    Unknown,
}

impl<'s> Site<'s> {
    const fn with(choices: Choices<'s>) -> Self {
        Self {
            name: None,
            choices,
        }
    }

    fn and(self, other: Self) -> Self {
        Self {
            name: self.name.or(other.name),
            choices: self.choices.and(other.choices),
        }
    }

    fn alternatives(self, other: Self, exclusive: bool) -> Self {
        Self {
            name: self.name.or(other.name),
            choices: self.choices.alternatives(other.choices, exclusive),
        }
    }
}

impl<'s> Choices<'s> {
    fn only(choices: Vec<&'s str>) -> Self {
        if choices.len() > MAX_CHOICES {
            Self::Unknown
        } else {
            Self::Only(choices)
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Any, choices) | (choices, Self::Any) => choices,
            (Self::Only(mut choices), Self::Only(permitted)) => {
                choices.retain(|choice| permitted.contains(choice));
                Self::Only(choices)
            }
        }
    }

    fn alternatives(self, other: Self, exclusive: bool) -> Self {
        match (self, other) {
            (Self::Only(mut choices), Self::Only(more)) => {
                for choice in more {
                    if choices.contains(&choice) {
                        // An overlapping oneOf cannot establish a permitted choice
                        // without evaluating the full branches against the input.
                        if exclusive {
                            return Self::Unknown;
                        }
                    } else {
                        choices.push(choice);
                    }
                }
                Self::only(choices)
            }
            _ => Self::Unknown,
        }
    }
}

struct Lookup<'s> {
    root: &'s JsonObject,
    visited: usize,
    nesting: usize,
}

impl<'s> Lookup<'s> {
    const fn new(root: &'s JsonObject) -> Self {
        Self {
            root,
            visited: 0,
            nesting: 0,
        }
    }

    fn schema(&mut self, schema: &'s Value, path: &[&Step]) -> Option<Site<'s>> {
        match schema {
            Value::Bool(false) => None,
            Value::Bool(true) => Some(Site::with(Choices::Any)),
            Value::Object(schema) => self.object(schema, path),
            _ => Some(Site::with(Choices::Unknown)),
        }
    }

    fn object(&mut self, schema: &'s JsonObject, path: &[&Step]) -> Option<Site<'s>> {
        if self.visited == MAX_VISITED || self.nesting == MAX_NESTING {
            return Some(Site::with(Choices::Unknown));
        }
        self.visited += 1;
        self.nesting += 1;
        let site = self.keywords(schema, path);
        self.nesting -= 1;
        site
    }

    /// Combines everything one schema object says: all of it applies at once.
    fn keywords(&mut self, schema: &'s JsonObject, path: &[&Step]) -> Option<Site<'s>> {
        let mut site = match path.split_first() {
            Some((step, rest)) => self.step(schema, step, rest)?,
            None => Site::with(own_choices(schema)),
        };
        // A constraint on a whole object or array can also restrict a child.
        if (!path.is_empty() && (schema.contains_key("enum") || schema.contains_key("const")))
            || schema
                .keys()
                .any(|keyword| !UNDERSTOOD.contains(&keyword.as_str()))
        {
            site.choices = Choices::Unknown;
        }
        if let Some(reference) = schema.get("$ref") {
            site = site.and(self.reference(reference, path)?);
        }
        for part in branches(schema, "allOf") {
            site = site.and(self.schema(part, path)?);
        }
        for keyword in ["anyOf", "oneOf"] {
            if schema.contains_key(keyword) {
                let permitted = branches(schema, keyword)
                    .iter()
                    .filter_map(|branch| self.schema(branch, path))
                    .reduce(|left, right| left.alternatives(right, keyword == "oneOf"))?;
                site = site.and(permitted);
            }
        }
        Some(site)
    }

    fn step(&mut self, schema: &'s JsonObject, step: &Step, rest: &[&Step]) -> Option<Site<'s>> {
        let (container, name, inner) = match step {
            Step::Index(_) => ("array", None, schema.get("items")),
            Step::Key(key) => {
                let property = key.as_ref().and_then(|key| {
                    schema
                        .get("properties")
                        .and_then(Value::as_object)?
                        .get_key_value(key)
                });
                match property {
                    Some((name, property)) => ("object", Some(name.as_str()), Some(property)),
                    None => ("object", None, schema.get("additionalProperties")),
                }
            }
        };
        if !permits_type(schema, container) {
            return None;
        }
        let mut site = match inner {
            Some(inner) => self.schema(inner, rest)?,
            None => Site::with(Choices::Any),
        };
        if rest.is_empty() {
            site.name = name;
        }
        Some(site)
    }

    /// Follows the references that schema generation emits: to the root or to a
    /// definition directly below it.
    fn reference(&mut self, reference: &Value, path: &[&Step]) -> Option<Site<'s>> {
        let root = self.root;
        let target = reference.as_str().and_then(|reference| {
            reference
                .strip_prefix("#/$defs/")
                .and_then(|name| root.get("$defs")?.get(name))
        });
        match target {
            Some(target) => self.schema(target, path),
            None if reference == "#" => self.object(root, path),
            None => Some(Site::with(Choices::Unknown)),
        }
    }
}

fn branches<'s>(schema: &'s JsonObject, keyword: &str) -> &'s [Value] {
    schema
        .get(keyword)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn permits_type(schema: &JsonObject, expected: &str) -> bool {
    match schema.get("type") {
        None => true,
        Some(Value::Array(types)) => types.iter().any(|name| name == expected),
        Some(name) => name == expected,
    }
}

/// The choices given by `type`, `const` and `enum` alone.
fn own_choices(schema: &JsonObject) -> Choices<'_> {
    let by_type = match schema.get("type") {
        None => Choices::Any,
        Some(name) if name == "null" => Choices::Only(Vec::new()),
        Some(name) if name == "string" => Choices::Any,
        Some(Value::Array(types))
            if types.iter().all(|name| name == "string" || name == "null") =>
        {
            Choices::Any
        }
        Some(_) => Choices::Unknown,
    };
    let by_const = schema
        .get("const")
        .map_or(Choices::Any, |value| listed(std::slice::from_ref(value)));
    let by_enum = schema
        .get("enum")
        .map_or(Choices::Any, |_| listed(branches(schema, "enum")));
    by_type.and(by_const).and(by_enum)
}

fn listed(values: &[Value]) -> Choices<'_> {
    if values.len() > MAX_CHOICES
        || !values
            .iter()
            .all(|value| value.is_string() || value.is_null())
    {
        return Choices::Unknown;
    }
    Choices::only(values.iter().filter_map(Value::as_str).collect())
}
