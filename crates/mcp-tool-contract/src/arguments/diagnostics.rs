//! Renders a rejection as client-safe guidance.
//!
//! Messages contain fixed text, array positions and names or choices copied
//! from the tool's published input schema, and nothing the caller supplied.

use std::fmt::Write as _;

use rmcp::model::JsonObject;

use super::{
    MAX_NAME_BYTES,
    decode::{Reason, Rejection, Shape, Step},
    published,
};

/// Used alone whenever nothing more can be established.
const REJECTED: &str = "failed to deserialize parameters";
const MAX_STEPS: usize = 8;
const MAX_PATH_BYTES: usize = 256;
const MAX_CHOICES_BYTES: usize = 512;

/// Describes a rejection using only what `schema` publishes.
pub(super) fn describe(rejection: &Rejection, schema: &JsonObject) -> String {
    let steps = rejection.steps();
    explain(rejection.reason, &steps, schema).map_or_else(
        || REJECTED.to_owned(),
        |detail| format!("{REJECTED}: {detail}"),
    )
}

fn explain(reason: Reason, steps: &[&Step], schema: &JsonObject) -> Option<String> {
    let location = Location::find(steps, schema);
    if !steps.is_empty() && location.path.is_empty() {
        return None;
    }
    let specific = match reason {
        Reason::Opaque => return None,
        Reason::Unsuitable => None,
        Reason::UnknownField => Some(format!("unrecognised field{}", location.suffix())),
        // Even deserialize_struct can buffer tagged content. The observed
        // path identifies an enclosing scope, not necessarily the parent.
        Reason::MissingField(field) => published_field(field, steps, schema).map(|field| {
            let scope = if location.path.is_empty() {
                "the request".to_owned()
            } else {
                format!("`{}`", location.path)
            };
            format!("missing required field `{field}` somewhere within {scope}")
        }),
        Reason::Shape(Shape::Unsigned { .. }) => location
            .subject()
            .map(|subject| format!("{subject} must be a non-negative integer")),
        Reason::Shape(Shape::Signed { .. }) => location
            .subject()
            .map(|subject| format!("{subject} must be an integer")),
        Reason::Shape(shape) | Reason::OutOfRange(shape) => location
            .subject()
            .map(|subject| format!("{subject} must be {}", describe_shape(shape))),
        Reason::Variant(accepted) => location
            .subject()
            .zip(published_choices(accepted, steps, schema))
            .map(|(subject, choices)| format!("{subject} must be one of: {choices}")),
    };
    specific.or_else(|| {
        (!location.path.is_empty()).then(|| format!("invalid value{}", location.suffix()))
    })
}

/// The longest leading part of a path that the schema publishes by name and
/// that fits the limits.
struct Location {
    path: String,
    complete: bool,
}

impl Location {
    fn find(steps: &[&Step], schema: &JsonObject) -> Self {
        let mut path = String::new();
        for (index, step) in steps.iter().enumerate().take(MAX_STEPS) {
            let end = path.len();
            let written = match step {
                Step::Index(position) => write!(path, "[{position}]").is_ok(),
                Step::Key(_) => published::name(schema, &steps[..=index]).is_some_and(|name| {
                    let separator = if path.is_empty() { "" } else { "." };
                    write!(path, "{separator}{name}").is_ok()
                }),
            };
            if !written || path.len() > MAX_PATH_BYTES {
                path.truncate(end);
                return Self {
                    path,
                    complete: false,
                };
            }
        }
        Self {
            path,
            complete: steps.len() <= MAX_STEPS,
        }
    }

    /// The rejected value, if any part of its location can be named.
    fn subject(&self) -> Option<String> {
        if self.path.is_empty() {
            None
        } else if self.complete {
            Some(format!("`{}`", self.path))
        } else {
            Some(format!("a value in `{}`", self.path))
        }
    }

    fn suffix(&self) -> String {
        if self.path.is_empty() {
            String::new()
        } else {
            format!(" in `{}`", self.path)
        }
    }
}

/// The published spelling of a field that Serde reported as missing. Serde's
/// name alone is not enough: the configured schema may not disclose it.
fn published_field<'s>(field: &str, steps: &[&Step], schema: &'s JsonObject) -> Option<&'s str> {
    if steps.len() > MAX_STEPS || field.len() > MAX_NAME_BYTES {
        return None;
    }
    let field = Step::Key(Some(field.to_owned()));
    let mut steps = steps.to_vec();
    steps.push(&field);
    published::name(schema, &steps)
}

/// The choices that are both published and accepted, or `None` if the list
/// would be empty, incomplete or too long.
fn published_choices(accepted: &[&str], steps: &[&Step], schema: &JsonObject) -> Option<String> {
    if steps.len() > MAX_STEPS {
        return None;
    }
    let choices: Vec<_> = published::choices(schema, steps)?
        .into_iter()
        .filter(|choice| accepted.contains(choice))
        .map(|choice| format!("`{choice}`"))
        .collect();
    let choices = choices.join(", ");
    (1..=MAX_CHOICES_BYTES)
        .contains(&choices.len())
        .then_some(choices)
}

fn describe_shape(shape: Shape) -> String {
    match shape {
        Shape::Boolean => "true or false".into(),
        Shape::Signed { min, max } => format!("an integer from {min} to {max}"),
        Shape::Unsigned { max } => format!("a non-negative integer no greater than {max}"),
        Shape::Number => "a number".into(),
        Shape::Text => "a string".into(),
        Shape::Array => "an array".into(),
        Shape::Object => "an object".into(),
    }
}
