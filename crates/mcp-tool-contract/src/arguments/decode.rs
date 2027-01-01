//! Decodes arguments once, keeping why and where Serde rejected them.
//!
//! `serde_json` still drives decoding. This module forwards every call between
//! its deserializer and the request type, substituting an error type that keeps
//! the facts Serde reports instead of formatting them into a message. Supplied
//! values are never kept. Object keys on the path to a failure are, but only so
//! that they can be looked up in the published schema.

use std::fmt;

use rmcp::model::JsonObject;
use serde::{
    Deserializer,
    de::{
        self, DeserializeOwned, DeserializeSeed, EnumAccess, Expected, MapAccess, SeqAccess,
        Unexpected, VariantAccess, Visitor,
    },
};
use serde_json::Value;

use super::MAX_NAME_BYTES;

/// Uses the JSON value decoder with a fixed error display for custom visitors.
pub(super) fn decode<T: DeserializeOwned>(arguments: JsonObject) -> Result<T, Rejection> {
    T::deserialize(Tracked {
        inner: Value::Object(arguments),
        key: None,
    })
}

/// Why and where decoding stopped.
///
/// Its formatting is fixed, because request types can see it as a Serde error.
pub(super) struct Rejection {
    pub(super) reason: Reason,
    /// From the innermost step outwards: steps are added while unwinding.
    path: Vec<Step>,
}

/// The facts that survive a rejection.
#[derive(Clone, Copy)]
pub(super) enum Reason {
    /// The request type gave its own message, or reported an ambiguous field.
    Opaque,
    /// The value was not accepted, for a reason that is not established.
    Unsuitable,
    /// The decoder asked for this shape and the value does not have it.
    Shape(Shape),
    /// None of these variants was supplied.
    Variant(&'static [&'static str]),
    MissingField(&'static str),
    OutOfRange(Shape),
    UnknownField,
}

/// A JSON shape requested by the request type.
#[derive(Clone, Copy)]
pub(super) enum Shape {
    Boolean,
    Signed { min: i64, max: i64 },
    Unsigned { max: u64 },
    Number,
    Text,
    Array,
    Object,
}

impl Shape {
    fn outside_integer_range(self, value: f64) -> bool {
        if value.fract() != 0.0 {
            return false;
        }
        match self {
            Self::Unsigned { max } => {
                value < 0.0 || value >= 2_f64.powi(max.count_ones().cast_signed())
            }
            Self::Signed { max, .. } => {
                let limit = 2_f64.powi(max.count_ones().cast_signed());
                !(-limit..limit).contains(&value)
            }
            _ => false,
        }
    }
}

/// One step from a value to a value inside it.
pub(super) enum Step {
    /// An object key as supplied, or `None` if it is too long to be named.
    Key(Option<String>),
    Index(usize),
}

impl Rejection {
    const fn new(reason: Reason) -> Self {
        Self {
            reason,
            path: Vec::new(),
        }
    }

    /// The path to the rejected value, outermost step first.
    pub(super) fn steps(&self) -> Vec<&Step> {
        self.path.iter().rev().collect()
    }

    fn inside(mut self, step: Step) -> Self {
        self.path.push(step);
        self
    }

    /// Drops a reason that describes an object's key and not its value.
    const fn raised_by_key(mut self) -> Self {
        if matches!(
            self.reason,
            Reason::Variant(_) | Reason::Shape(_) | Reason::OutOfRange(_)
        ) {
            self.reason = Reason::Unsuitable;
        }
        self
    }
}

impl fmt::Debug for Rejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("arguments rejected")
    }
}

impl std::error::Error for Rejection {}

impl de::Error for Rejection {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self::new(Reason::Opaque)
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
        Self::new(Reason::Variant(expected))
    }

    fn unknown_field(_: &str, _: &'static [&'static str]) -> Self {
        Self::new(Reason::UnknownField)
    }

    fn missing_field(field: &'static str) -> Self {
        Self::new(Reason::MissingField(field))
    }

    fn duplicate_field(_: &'static str) -> Self {
        Self::new(Reason::Opaque)
    }
}

/// What happened to the visitor during one call to the driving deserializer.
enum Outcome {
    /// The driver refused the value itself: it lacks the requested shape.
    NotVisited,
    Accepted,
    Rejected(Rejection),
}

/// Runs one driver call and recovers the facts its own error type cannot carry.
///
/// `locate` applies to rejections by the visitor, not by the driver.
fn drive<'de, V: Visitor<'de>, E>(
    visitor: V,
    refusal: Reason,
    key: Option<&mut Option<String>>,
    locate: impl FnOnce(Rejection) -> Rejection,
    call: impl FnOnce(TrackedVisitor<'_, V>) -> Result<V::Value, E>,
) -> Result<V::Value, Rejection> {
    let mut outcome = Outcome::NotVisited;
    call(TrackedVisitor {
        inner: visitor,
        refusal,
        outcome: &mut outcome,
        key,
    })
    .map_err(|_| match outcome {
        Outcome::Rejected(rejection) => locate(rejection),
        Outcome::NotVisited => Rejection::new(refusal),
        // The driver refused what the visitor left over, such as extra elements.
        Outcome::Accepted => Rejection::new(Reason::Unsuitable),
    })
}

/// Forwards to `inner`, reporting failures as [`Rejection`].
struct Tracked<'k, D> {
    inner: D,
    /// Receives the supplied text when this deserializes an object key.
    key: Option<&'k mut Option<String>>,
}

macro_rules! forward_deserialize {
    ($($method:ident($($argument:ident: $type:ty),*) => $refusal:expr;)*) => {$(
        fn $method<V: Visitor<'de>>(
            self,
            $($argument: $type,)*
            visitor: V,
        ) -> Result<V::Value, Rejection> {
            drive(visitor, $refusal, self.key, |rejection| rejection, |visitor| {
                self.inner.$method($($argument,)* visitor)
            })
        }
    )*};
}

const fn signed(min: i64, max: i64) -> Reason {
    Reason::Shape(Shape::Signed { min, max })
}

const fn unsigned(max: u64) -> Reason {
    Reason::Shape(Shape::Unsigned { max })
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Tracked<'_, D> {
    type Error = Rejection;

    forward_deserialize! {
        deserialize_any() => Reason::Unsuitable;
        deserialize_ignored_any() => Reason::Unsuitable;
        deserialize_bool() => Reason::Shape(Shape::Boolean);
        deserialize_i8() => signed(i8::MIN.into(), i8::MAX.into());
        deserialize_i16() => signed(i16::MIN.into(), i16::MAX.into());
        deserialize_i32() => signed(i32::MIN.into(), i32::MAX.into());
        deserialize_i64() => signed(i64::MIN, i64::MAX);
        deserialize_i128() => Reason::Unsuitable;
        deserialize_u8() => unsigned(u8::MAX.into());
        deserialize_u16() => unsigned(u16::MAX.into());
        deserialize_u32() => unsigned(u32::MAX.into());
        deserialize_u64() => unsigned(u64::MAX);
        deserialize_u128() => Reason::Unsuitable;
        deserialize_f32() => Reason::Shape(Shape::Number);
        deserialize_f64() => Reason::Shape(Shape::Number);
        deserialize_char() => Reason::Shape(Shape::Text);
        deserialize_str() => Reason::Shape(Shape::Text);
        deserialize_string() => Reason::Shape(Shape::Text);
        deserialize_identifier() => Reason::Shape(Shape::Text);
        deserialize_bytes() => Reason::Unsuitable;
        deserialize_byte_buf() => Reason::Unsuitable;
        deserialize_option() => Reason::Unsuitable;
        deserialize_unit() => Reason::Unsuitable;
        deserialize_unit_struct(name: &'static str) => Reason::Unsuitable;
        deserialize_newtype_struct(name: &'static str) => Reason::Unsuitable;
        deserialize_seq() => Reason::Shape(Shape::Array);
        deserialize_tuple(len: usize) => Reason::Shape(Shape::Array);
        deserialize_tuple_struct(name: &'static str, len: usize) => Reason::Shape(Shape::Array);
        deserialize_map() => Reason::Shape(Shape::Object);
        deserialize_struct(name: &'static str, fields: &'static [&'static str])
            => Reason::Shape(Shape::Object);
        deserialize_enum(name: &'static str, variants: &'static [&'static str])
            => Reason::Variant(variants);
    }

    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
}

/// Forwards to `inner`, leaving any rejection in `outcome`.
struct TrackedVisitor<'k, V> {
    inner: V,
    /// What to report if a supplied number is outside the requested shape.
    refusal: Reason,
    outcome: &'k mut Outcome,
    key: Option<&'k mut Option<String>>,
}

impl<V> TrackedVisitor<'_, V> {
    fn visit<T, E: de::Error>(self, visit: impl FnOnce(V) -> Result<T, Rejection>) -> Result<T, E> {
        let (outcome, result) = match visit(self.inner) {
            Ok(value) => (Outcome::Accepted, Ok(value)),
            Err(rejection) => (Outcome::Rejected(rejection), Err(discarded())),
        };
        *self.outcome = outcome;
        result
    }

    /// Explains a rejected number only if it is outside the requested range.
    /// Otherwise the request type has a further rule that is not known here.
    fn visit_number<T, E: de::Error>(
        self,
        fits: impl FnOnce(Shape) -> bool,
        visit: impl FnOnce(V) -> Result<T, Rejection>,
    ) -> Result<T, E> {
        let refusal = self.refusal;
        self.visit(|inner| {
            visit(inner).map_err(|mut rejection| {
                if let (Reason::Unsuitable, Reason::Shape(shape)) = (rejection.reason, refusal)
                    && !fits(shape)
                {
                    rejection.reason = Reason::OutOfRange(shape);
                }
                rejection
            })
        })
    }

    fn capture_key(&mut self, supplied: &str) {
        if let Some(key) = self.key.as_deref_mut() {
            *key = (supplied.len() <= MAX_NAME_BYTES).then(|| supplied.to_owned());
        }
    }
}

/// The driver's own error, which [`drive`] replaces with the kept facts.
fn discarded<E: de::Error>() -> E {
    E::custom("arguments rejected")
}

macro_rules! forward_visit {
    ($($method:ident($type:ty);)*) => {$(
        fn $method<E: de::Error>(self, value: $type) -> Result<V::Value, E> {
            self.visit(|inner| inner.$method(value))
        }
    )*};
}

macro_rules! forward_visit_text {
    ($($method:ident($type:ty);)*) => {$(
        fn $method<E: de::Error>(mut self, value: $type) -> Result<V::Value, E> {
            self.capture_key(&value);
            self.visit(|inner| inner.$method(value))
        }
    )*};
}

impl<'de, V: Visitor<'de>> Visitor<'de> for TrackedVisitor<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(formatter)
    }

    forward_visit! {
        visit_bool(bool);
        visit_i8(i8);
        visit_i16(i16);
        visit_i32(i32);
        visit_i128(i128);
        visit_u8(u8);
        visit_u16(u16);
        visit_u32(u32);
        visit_u128(u128);
        visit_f32(f32);
        visit_char(char);
        visit_bytes(&[u8]);
        visit_borrowed_bytes(&'de [u8]);
        visit_byte_buf(Vec<u8>);
    }

    forward_visit_text! {
        visit_str(&str);
        visit_borrowed_str(&'de str);
        visit_string(String);
    }

    // `serde_json` presents every JSON number as one of the next three.
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<V::Value, E> {
        self.visit_number(
            |shape| match shape {
                Shape::Unsigned { max } => value <= max,
                Shape::Signed { max, .. } => i64::try_from(value).is_ok_and(|value| value <= max),
                _ => true,
            },
            |inner| inner.visit_u64(value),
        )
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<V::Value, E> {
        self.visit_number(
            |shape| match shape {
                Shape::Unsigned { max } => u64::try_from(value).is_ok_and(|value| value <= max),
                Shape::Signed { min, max } => (min..=max).contains(&value),
                _ => true,
            },
            |inner| inner.visit_i64(value),
        )
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<V::Value, E> {
        let refusal = self.refusal;
        self.visit(|inner| {
            inner.visit_f64(value).map_err(|mut rejection: Rejection| {
                if matches!(rejection.reason, Reason::Unsuitable)
                    && matches!(
                        refusal,
                        Reason::Shape(Shape::Unsigned { .. } | Shape::Signed { .. })
                    )
                {
                    // JSON integers beyond i64/u64 arrive as floats. All supported
                    // integer widths have an exact power-of-two upper cutoff.
                    rejection.reason = match refusal {
                        Reason::Shape(shape) if shape.outside_integer_range(value) => {
                            Reason::OutOfRange(shape)
                        }
                        _ => refusal,
                    };
                }
                rejection
            })
        })
    }

    fn visit_none<E: de::Error>(self) -> Result<V::Value, E> {
        self.visit(Visitor::visit_none)
    }

    fn visit_unit<E: de::Error>(self) -> Result<V::Value, E> {
        self.visit(Visitor::visit_unit)
    }

    fn visit_some<D: Deserializer<'de>>(self, inner: D) -> Result<V::Value, D::Error> {
        self.visit(|visitor| visitor.visit_some(Tracked { inner, key: None }))
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(
        mut self,
        inner: D,
    ) -> Result<V::Value, D::Error> {
        let key = self.key.take();
        self.visit(|visitor| visitor.visit_newtype_struct(Tracked { inner, key }))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, inner: A) -> Result<V::Value, A::Error> {
        self.visit(|visitor| visitor.visit_seq(TrackedSeq { inner, index: 0 }))
    }

    fn visit_map<A: MapAccess<'de>>(self, inner: A) -> Result<V::Value, A::Error> {
        self.visit(|visitor| visitor.visit_map(TrackedMap { inner, key: None }))
    }

    fn visit_enum<A: EnumAccess<'de>>(self, inner: A) -> Result<V::Value, A::Error> {
        self.visit(|visitor| visitor.visit_enum(TrackedEnum { inner }))
    }
}

/// Forwards to `inner`, leaving any rejection in `rejection`.
struct TrackedSeed<'k, S> {
    inner: S,
    rejection: &'k mut Option<Rejection>,
    key: Option<&'k mut Option<String>>,
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for TrackedSeed<'_, S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, inner: D) -> Result<S::Value, D::Error> {
        let Self {
            inner: seed,
            rejection,
            key,
        } = self;
        seed.deserialize(Tracked { inner, key }).map_err(|error| {
            *rejection = Some(error);
            discarded()
        })
    }
}

/// Runs one driver call that deserializes a nested value.
///
/// `locate` applies to rejections of that value, not to those by the driver.
fn drive_seed<S, T, E>(
    seed: S,
    key: Option<&mut Option<String>>,
    locate: impl FnOnce(Rejection) -> Rejection,
    call: impl FnOnce(TrackedSeed<'_, S>) -> Result<T, E>,
) -> Result<T, Rejection> {
    let mut rejection = None;
    call(TrackedSeed {
        inner: seed,
        rejection: &mut rejection,
        key,
    })
    .map_err(|_| rejection.map_or_else(|| Rejection::new(Reason::Unsuitable), locate))
}

struct TrackedSeq<A> {
    inner: A,
    index: usize,
}

impl<'de, A: SeqAccess<'de>> SeqAccess<'de> for TrackedSeq<A> {
    type Error = Rejection;

    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Rejection> {
        let step = Step::Index(self.index);
        self.index = self.index.saturating_add(1);
        drive_seed(
            seed,
            None,
            |rejection| rejection.inside(step),
            |seed| self.inner.next_element_seed(seed),
        )
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

struct TrackedMap<A> {
    inner: A,
    /// The key whose value is read next.
    key: Option<String>,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for TrackedMap<A> {
    type Error = Rejection;

    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Rejection> {
        self.key = None;
        drive_seed(
            seed,
            Some(&mut self.key),
            Rejection::raised_by_key,
            |seed| self.inner.next_key_seed(seed),
        )
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Rejection> {
        let step = Step::Key(self.key.take());
        drive_seed(
            seed,
            None,
            |rejection| rejection.inside(step),
            |seed| self.inner.next_value_seed(seed),
        )
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

struct TrackedEnum<A> {
    inner: A,
}

impl<'de, A: EnumAccess<'de>> EnumAccess<'de> for TrackedEnum<A> {
    type Error = Rejection;
    type Variant = TrackedVariant<A::Variant>;

    fn variant_seed<S: DeserializeSeed<'de>>(
        self,
        seed: S,
    ) -> Result<(S::Value, Self::Variant), Rejection> {
        let mut key = None;
        let (value, inner) = drive_seed(
            seed,
            Some(&mut key),
            |rejection| rejection,
            |seed| self.inner.variant_seed(seed),
        )?;
        Ok((value, TrackedVariant { inner, key }))
    }
}

/// The content of a variant, which JSON holds under the variant's name.
struct TrackedVariant<A> {
    inner: A,
    key: Option<String>,
}

impl<'de, A: VariantAccess<'de>> VariantAccess<'de> for TrackedVariant<A> {
    type Error = Rejection;

    fn unit_variant(self) -> Result<(), Rejection> {
        self.inner
            .unit_variant()
            .map_err(|_| Rejection::new(Reason::Unsuitable))
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Rejection> {
        let step = Step::Key(self.key);
        drive_seed(
            seed,
            None,
            |rejection| rejection.inside(step),
            |seed| self.inner.newtype_variant_seed(seed),
        )
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Rejection> {
        let step = Step::Key(self.key);
        drive(
            visitor,
            Reason::Unsuitable,
            None,
            |rejection| rejection.inside(step),
            |visitor| self.inner.tuple_variant(len, visitor),
        )
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        let step = Step::Key(self.key);
        drive(
            visitor,
            Reason::Unsuitable,
            None,
            |rejection| rejection.inside(step),
            |visitor| self.inner.struct_variant(fields, visitor),
        )
    }
}
