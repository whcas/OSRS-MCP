//! Decoding, and the explaining pass that follows a rejection: a deserializer over
//! the rejected value whose own error type is [`Rejection`].
//!
//! It follows `serde_json`'s deserializer for an owned [`Value`], so that both
//! passes stop at the same place. A difference cannot change what is accepted, but
//! it could blame the wrong value. The contract tests compare the two.

use serde::{
    Deserialize, Deserializer,
    de::{
        DeserializeOwned, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess,
        VariantAccess, Visitor, value::StringDeserializer,
    },
    forward_to_deserialize_any,
};
use serde_json::{Map, Number, Value};

use crate::{IntegerRange, Reason, Rejection, Segment, Shape};

type Names = &'static [&'static str];

const UNSUITABLE: Rejection = Rejection::new(Reason::Unsuitable);

/// Decodes `input` exactly as [`serde_json::from_value`] does.
///
/// A rejected input is deserialized a second time, so a hand-written
/// `Deserialize` implementation should have no side effects.
///
/// # Errors
/// Returns the first rejection, in Serde's order. Its reason is
/// [`Reason::Unexplained`] if the second pass does not reproduce the failure.
pub fn decode<T: DeserializeOwned>(input: &Value) -> Result<T, Rejection> {
    serde_json::from_value(input.clone()).map_err(|_| explain::<T>(input))
}

fn explain<T: DeserializeOwned>(input: &Value) -> Rejection {
    match T::deserialize(Explain(input)) {
        Ok(_) => Rejection::new(Reason::Unexplained),
        Err(rejection) => {
            let mut rejection = rejection.without_stray_choices();
            rejection.path.reverse();
            rejection
        }
    }
}

impl Rejection {
    const fn expected(shape: Shape) -> Self {
        Self::new(Reason::Expected(shape))
    }

    /// Records that the value which names no variant is the one at the path.
    const fn located(mut self) -> Self {
        self.choices_located = true;
        self
    }

    /// Drops choices that belong to an object key, or to a value inside content
    /// that Serde buffered, and not to the value that is about to be located.
    const fn without_stray_choices(mut self) -> Self {
        if !self.choices_located && matches!(self.reason, Reason::UnknownVariant(_)) {
            self.reason = Reason::Unsuitable;
        }
        self
    }

    fn inside(self, segment: Segment) -> Self {
        let mut rejection = self.without_stray_choices();
        rejection.path.push(segment);
        rejection
    }
}

/// Deserializes one value.
struct Explain<'de>(&'de Value);

impl<'de> Explain<'de> {
    fn integer<V: Visitor<'de>>(
        self,
        range: IntegerRange,
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        let Value::Number(number) = self.0 else {
            return Err(Rejection::expected(Shape::Integer(range)));
        };
        visit_number(number, visitor).map_err(|mut rejection| {
            if rejection.reason == Reason::Unsuitable {
                rejection.reason = integer_reason(number, range);
            }
            rejection
        })
    }

    /// Any number. Also used for 128-bit integers, which get no range guidance.
    fn number<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::Number(number) => visit_number(number, visitor),
            _ => Err(Rejection::expected(Shape::Number)),
        }
    }

    fn string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::String(text) => visitor
                .visit_string(text.clone())
                .map_err(Rejection::located),
            _ => Err(Rejection::expected(Shape::String)),
        }
    }

    fn object<V: Visitor<'de>>(self, fields: Names, visitor: V) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::Object(map) => visit_object(map, fields, visitor),
            _ => Err(Rejection::expected(Shape::Object)),
        }
    }
}

/// Explains a number that an integer type refused. An integer within the range
/// broke a further rule of the type, such as zero for a `NonZero`.
fn integer_reason(number: &Number, range: IntegerRange) -> Reason {
    match integral(number) {
        Some(value) if !(range.min..=range.max).contains(&value) => Reason::OutOfRange(range),
        _ if number.is_f64() => Reason::Expected(Shape::Integer(range)),
        _ => Reason::Unsuitable,
    }
}

/// The number without its fraction, if that is zero. `serde_json` stores integers
/// beyond 64 bits as floats.
fn integral(number: &Number) -> Option<i128> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the cast saturates, which keeps the value outside every 64-bit range"
    )]
    let from_float = |value: f64| (value.fract() == 0.0).then_some(value as i128);
    number
        .as_i128()
        .or_else(|| number.as_f64().and_then(from_float))
}

fn visit_number<'de, V: Visitor<'de>>(number: &Number, visitor: V) -> Result<V::Value, Rejection> {
    if let Some(value) = number.as_u64() {
        visitor.visit_u64(value)
    } else if let Some(value) = number.as_i64() {
        visitor.visit_i64(value)
    } else if let Some(value) = number.as_f64() {
        visitor.visit_f64(value)
    } else {
        Err(Rejection::new(Reason::Unexplained))
    }
}

fn visit_array<'de, V: Visitor<'de>>(
    values: &'de [Value],
    visitor: V,
) -> Result<V::Value, Rejection> {
    let mut elements = Elements(values.iter().enumerate());
    let value = visitor.visit_seq(&mut elements)?;
    if elements.0.len() == 0 {
        Ok(value)
    } else {
        Err(UNSUITABLE)
    }
}

fn visit_object<'de, V: Visitor<'de>>(
    map: &'de Map<String, Value>,
    fields: Names,
    visitor: V,
) -> Result<V::Value, Rejection> {
    let mut entries = Entries {
        remaining: map.iter(),
        fields,
        current: None,
    };
    let value = visitor.visit_map(&mut entries)?;
    if entries.remaining.len() == 0 {
        Ok(value)
    } else {
        Err(UNSUITABLE)
    }
}

/// Replaces a supplied key by the equal name that the type declares, if any.
fn segment(key: &str, declared: Names) -> Segment {
    declared
        .iter()
        .find(|name| **name == key)
        .map_or(Segment::Entry, |name| Segment::Field(name))
}

macro_rules! deserialize_integers {
    ($($method:ident: $type:ty;)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
            let range = IntegerRange {
                min: <$type>::MIN.into(),
                max: <$type>::MAX.into(),
            };
            self.integer(range, visitor)
        }
    )*};
}

/// Forwards methods whose extra arguments do not matter for JSON.
macro_rules! deserialize_as {
    ($target:ident: $($method:ident($($argument:ty),*))*) => {$(
        fn $method<V: Visitor<'de>>(
            self,
            $(_: $argument,)*
            visitor: V,
        ) -> Result<V::Value, Rejection> {
            self.$target(visitor)
        }
    )*};
}

impl<'de> Deserializer<'de> for Explain<'de> {
    type Error = Rejection;

    deserialize_integers! {
        deserialize_i8: i8;
        deserialize_i16: i16;
        deserialize_i32: i32;
        deserialize_i64: i64;
        deserialize_u8: u8;
        deserialize_u16: u16;
        deserialize_u32: u32;
        deserialize_u64: u64;
    }

    deserialize_as! { number: deserialize_f32() deserialize_f64() }
    deserialize_as! { number: deserialize_i128() deserialize_u128() }
    deserialize_as! { string: deserialize_char() deserialize_str() }
    deserialize_as! { string: deserialize_string() deserialize_identifier() }
    deserialize_as! { deserialize_seq: deserialize_tuple(usize) }
    deserialize_as! { deserialize_seq: deserialize_tuple_struct(&'static str, usize) }
    // Visitors of these refuse the other JSON types themselves.
    deserialize_as! { deserialize_any: deserialize_bytes() deserialize_byte_buf() }
    deserialize_as! { deserialize_any: deserialize_unit() deserialize_unit_struct(&'static str) }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(value) => visitor.visit_bool(*value),
            Value::Number(number) => visit_number(number, visitor),
            Value::String(text) => visitor.visit_string(text.clone()),
            Value::Array(values) => visit_array(values, visitor),
            Value::Object(map) => visit_object(map, &[], visitor),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        visitor.visit_unit()
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::Bool(value) => visitor.visit_bool(*value),
            _ => Err(Rejection::expected(Shape::Boolean)),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        // `serde_json::value::RawValue` is read through a private protocol under
        // such a name. Stop here rather than blame a value that was accepted.
        if name.starts_with("$serde_json::private::") {
            return Err(Rejection::new(Reason::Unexplained));
        }
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::Array(values) => visit_array(values, visitor),
            _ => Err(Rejection::expected(Shape::Array)),
        }
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        self.object(&[], visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: Names,
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        match self.0 {
            Value::Array(values) => visit_array(values, visitor),
            _ => self.object(fields, visitor),
        }
    }

    /// A variant is a string, or an object whose only key names the variant.
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: Names,
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        let (name, content) = match self.0 {
            Value::String(name) => Some((name, None)),
            Value::Object(map) if map.len() == 1 => map
                .iter()
                .next()
                .map(|(name, content)| (name, Some(content))),
            _ => None,
        }
        .ok_or_else(|| Rejection::new(Reason::UnknownVariant(variants)).located())?;
        visitor.visit_enum(Variant {
            name,
            segment: segment(name, variants),
            content,
        })
    }
}

/// Deserializes an object key. `serde_json` also accepts numbers and booleans
/// written as strings there.
struct Key<'de>(&'de str);

macro_rules! deserialize_json_keys {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
            // Unlike a key, a JSON text may have whitespace around it.
            if self.0.contains(char::is_whitespace) {
                return Err(UNSUITABLE);
            }
            let mut json = serde_json::Deserializer::from_str(self.0);
            let value = json.$method(visitor).map_err(|_| UNSUITABLE)?;
            json.end().map_err(|_| UNSUITABLE)?;
            Ok(value)
        }
    )*};
}

impl<'de> Deserializer<'de> for Key<'de> {
    type Error = Rejection;

    deserialize_json_keys! {
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
        deserialize_f32 deserialize_f64 deserialize_bool
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        visitor.visit_string(self.0.to_owned())
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Rejection> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: Names,
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        visitor.visit_enum(StringDeserializer::new(self.0.to_owned()))
    }

    forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct seq tuple tuple_struct
        map struct identifier ignored_any
    }
}

struct Elements<'de>(std::iter::Enumerate<std::slice::Iter<'de, Value>>);

impl<'de> SeqAccess<'de> for Elements<'de> {
    type Error = Rejection;

    fn next_element_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Rejection> {
        self.0
            .next()
            .map(|(index, value)| {
                seed.deserialize(Explain(value))
                    .map_err(|rejection| rejection.inside(Segment::Index(index)))
            })
            .transpose()
    }
}

struct Entries<'de> {
    remaining: serde_json::map::Iter<'de>,
    fields: Names,
    /// The entry whose key was read last, until its value is read.
    current: Option<(&'de str, &'de Value)>,
}

impl<'de> MapAccess<'de> for Entries<'de> {
    type Error = Rejection;

    fn next_key_seed<S: DeserializeSeed<'de>>(
        &mut self,
        seed: S,
    ) -> Result<Option<S::Value>, Rejection> {
        self.current = self
            .remaining
            .next()
            .map(|(key, value)| (key.as_str(), value));
        self.current
            .map(|(key, _)| seed.deserialize(Key(key)))
            .transpose()
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, Rejection> {
        let (key, value) = self
            .current
            .take()
            .ok_or_else(|| Rejection::new(Reason::Unexplained))?;
        seed.deserialize(Explain(value))
            .map_err(|rejection| rejection.inside(segment(key, self.fields)))
    }
}

/// An enum variant, with its content if it was given as an object.
struct Variant<'de> {
    name: &'de str,
    segment: Segment,
    content: Option<&'de Value>,
}

impl<'de> Variant<'de> {
    fn explain_content<T>(
        self,
        explain: impl FnOnce(&'de Value) -> Result<T, Rejection>,
    ) -> Result<T, Rejection> {
        explain(self.content.ok_or(UNSUITABLE)?).map_err(|rejection| rejection.inside(self.segment))
    }
}

impl<'de> EnumAccess<'de> for Variant<'de> {
    type Error = Rejection;
    type Variant = Self;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Self), Rejection> {
        let name: StringDeserializer<Rejection> = self.name.to_owned().into_deserializer();
        let variant = seed.deserialize(name).map_err(Rejection::located)?;
        Ok((variant, self))
    }
}

impl<'de> VariantAccess<'de> for Variant<'de> {
    type Error = Rejection;

    fn unit_variant(self) -> Result<(), Rejection> {
        if self.content.is_none() {
            return Ok(());
        }
        self.explain_content(|content| <()>::deserialize(Explain(content)))
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Rejection> {
        self.explain_content(|content| seed.deserialize(Explain(content)))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Rejection> {
        self.explain_content(|content| match content {
            Value::Array(values) if values.is_empty() => visitor.visit_unit(),
            _ => Explain(content).deserialize_seq(visitor),
        })
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: Names,
        visitor: V,
    ) -> Result<V::Value, Rejection> {
        self.explain_content(|content| Explain(content).object(fields, visitor))
    }
}
