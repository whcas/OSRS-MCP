//! Decodes JSON into a Serde type and, on failure, says why without repeating
//! anything from the input.
//!
//! [`serde_json::from_value`] alone decides whether a value is accepted and what
//! it becomes. Only after it rejects a value does this crate deserialize the same
//! value once more, to find out where and why. See the README for the limits of
//! these explanations.

mod decode;

use serde::de::{self, Expected, Unexpected};

pub use decode::decode;

/// Why and where a value was rejected.
///
/// It cannot hold input text: names are `&'static str`, supplied by the request
/// type's `Deserialize` implementation, and the rest are numbers. A hand-written
/// implementation chooses its own static strings, so callers that disclose names
/// should still check them against what they publish.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the value does not fit the requested type")]
pub struct Rejection {
    /// Innermost first while it is being built, outermost first once returned.
    path: Vec<Segment>,
    reason: Reason,
    /// Whether choices in `reason` are known to be those of the value at `path`.
    choices_located: bool,
}

/// One step from a value to a value inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// A field or enum variant that the type declares by this name.
    Field(&'static str),
    /// A position in an array.
    Index(usize),
    /// An object entry whose key the type does not declare, such as a map's. The
    /// key is not kept.
    Entry,
}

/// Why a value was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Nothing reliable is known, for example because a custom `Deserialize`
    /// gave its own message or no alternative of an untagged enum matched.
    Unexplained,
    /// The value at the path, or something inside it, does not fit.
    Unsuitable,
    /// The value at the path does not have this shape.
    Expected(Shape),
    /// The value at the path is an integer outside this range.
    OutOfRange(IntegerRange),
    /// This field is missing from the object at the path or, where Serde buffers
    /// content, from an object inside it.
    MissingField(&'static str),
    /// The object at the path, or one inside it, has a field that is not allowed.
    UnknownField,
    /// The value at the path names none of these enum variants.
    UnknownVariant(&'static [&'static str]),
}

/// The JSON shape that a type asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `true` or `false`.
    Boolean,
    /// An integer in this range.
    Integer(IntegerRange),
    /// Any number.
    Number,
    /// A string.
    String,
    /// An array.
    Array,
    /// An object.
    Object,
}

/// The inclusive limits of an integer type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegerRange {
    /// The smallest value of the type.
    pub min: i128,
    /// The largest value of the type.
    pub max: i128,
}

impl Rejection {
    const fn new(reason: Reason) -> Self {
        Self {
            path: Vec::new(),
            reason,
            choices_located: false,
        }
    }

    /// The steps to the rejected value, or to the innermost enclosing value that
    /// is known. Empty for the whole input.
    #[must_use]
    pub fn path(&self) -> &[Segment] {
        &self.path
    }

    /// Why the value at [`path`](Self::path) was rejected.
    #[must_use]
    pub const fn reason(&self) -> Reason {
        self.reason
    }
}

/// How Serde and `Deserialize` implementations report a failure. Everything that
/// could describe the input is discarded here.
impl de::Error for Rejection {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self::new(Reason::Unexplained)
    }

    fn invalid_type(_: Unexpected<'_>, _: &dyn Expected) -> Self {
        Self::new(Reason::Unsuitable)
    }

    fn invalid_value(_: Unexpected<'_>, _: &dyn Expected) -> Self {
        Self::new(Reason::Unsuitable)
    }

    fn invalid_length(_: usize, _: &dyn Expected) -> Self {
        Self::new(Reason::Unsuitable)
    }

    fn unknown_variant(_: &str, expected: &'static [&'static str]) -> Self {
        Self::new(Reason::UnknownVariant(expected))
    }

    fn unknown_field(_: &str, _: &'static [&'static str]) -> Self {
        Self::new(Reason::UnknownField)
    }

    fn missing_field(field: &'static str) -> Self {
        Self::new(Reason::MissingField(field))
    }

    // The caller may have used an alias, so the declared name would mislead.
    fn duplicate_field(_: &'static str) -> Self {
        Self::new(Reason::Unexplained)
    }
}
