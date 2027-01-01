//! Typed, instance-based OSRS MCP tool contract and SDK route adapter.
//!
//! The contract owns representation conversion only. The server owns the router
//! and the composition root decides which configured instances to register.

mod arguments;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;

use rmcp::{
    Json,
    handler::server::tool::{
        IntoCallToolResult, ToolCallContext, ToolRoute, schema_for_input, schema_for_output,
    },
    model::{
        CallToolResponse, CallToolResult, ContentBlock, ErrorCode, ErrorData, JsonObject, Tool,
        ToolAnnotations,
    },
    schemars::{JsonSchema, Schema, SchemaGenerator},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

/// The typed interface implemented by a single MCP endpoint.
///
/// Implementations own their semantic validation and receive all domain
/// dependencies at construction. Metadata and schema refinement must be pure,
/// deterministic for the configured instance, and safe to disclose. The
/// implementation may be invoked concurrently; errors must be safe to expose.
pub trait McpTool: Send + Sync + 'static {
    /// Object-shaped arguments, with the endpoint's Serde and schema policy.
    ///
    /// Field names and string choices in its schema are public: the adapter may
    /// quote them to a caller whose arguments do not decode. Messages from a custom
    /// `Deserialize` implementation are never shown. Such an implementation must
    /// have no side effects, as rejected arguments are deserialized twice.
    type Request: DeserializeOwned + JsonSchema + Send + 'static;
    /// Successful structured result; its schema describes serialization.
    type Response: Serialize + JsonSchema + Send + 'static;
    /// Optional typed tool-error payload; use `()` if not needed.
    type Failure: Serialize + Send + 'static;

    /// Describes the configured endpoint. Names must be stable across calls.
    fn metadata(&self) -> ToolMetadata;

    /// Optionally narrows the generated input schema for configured capabilities.
    ///
    /// The endpoint must enforce the same restrictions during execution. Disable a
    /// choice by removing it, so that argument guidance can list the others. This
    /// hook must only refine the schema, not introduce a separate wire shape.
    /// The adapter checks only the JSON shape of the root object keywords listed
    /// on [`into_route`]; the endpoint's contract tests must verify that its
    /// refinement is otherwise valid and truthful.
    ///
    /// # Errors
    /// Return an error if the generated schema cannot be safely refined.
    fn refine_input_schema(&self, _schema: &mut JsonObject) -> Result<(), RegistrationError> {
        Ok(())
    }

    /// Executes one typed request. No generic retry is performed.
    ///
    /// Structural deserialization has already succeeded. Semantic validation
    /// and permission checks must precede any effects.
    fn execute(
        &self,
        request: Self::Request,
    ) -> impl Future<Output = Result<Self::Response, ToolFailure<Self::Failure>>> + Send;
}

/// Arguments for tools that need none. Omitted arguments and an empty object
/// are equivalent; unknown fields are ignored, as for an argumentless SDK tool.
#[derive(Debug, Default, Deserialize)]
pub struct NoArgs {}

impl JsonSchema for NoArgs {
    fn schema_name() -> Cow<'static, str> {
        "NoArgs".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        rmcp::schemars::json_schema!({"type": "object", "properties": {}})
    }
}

/// Endpoint-owned MCP discovery data, excluding generated schemas.
#[derive(Debug, Clone)]
pub struct ToolMetadata {
    name: &'static str,
    description: Cow<'static, str>,
    annotations: ToolAnnotations,
}

impl ToolMetadata {
    /// Supplies the canonical name, description, and explicit SDK annotations.
    ///
    /// Include a human-readable annotation title and set all four behavioural
    /// hints. Hints describe behaviour; they are not permission checks.
    #[must_use]
    pub fn new(
        name: &'static str,
        description: impl Into<Cow<'static, str>>,
        annotations: ToolAnnotations,
    ) -> Self {
        Self {
            name,
            description: description.into(),
            annotations,
        }
    }

    fn validate(&self) -> Result<(), RegistrationError> {
        if !(1..=128).contains(&self.name.len())
            || !self
                .name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return Err(RegistrationError::InvalidName);
        }
        if self.description.trim().is_empty()
            || self
                .annotations
                .title
                .as_deref()
                .is_none_or(|title| title.trim().is_empty())
            || self.annotations.read_only_hint.is_none()
            || self.annotations.destructive_hint.is_none()
            || self.annotations.idempotent_hint.is_none()
            || self.annotations.open_world_hint.is_none()
        {
            return Err(RegistrationError::IncompleteMetadata);
        }
        Ok(())
    }
}

/// Failure returned by a typed endpoint, classified for the MCP wire format.
///
/// Implementations must deliberately construct client-safe messages/payloads,
/// including protocol error data; never forward arbitrary internal error chains.
#[derive(Debug)]
pub enum ToolFailure<E> {
    /// An ordinary tool error rendered as plain text.
    Text(String),
    /// A typed tool error serialized to one JSON text content block.
    /// It is not structured success content and does not use the success schema.
    Payload(E),
    /// An explicitly classified MCP/JSON-RPC error, not a tool result.
    ///
    /// Passed through unchanged, except that an invalid-params message starting
    /// with the SDK-reserved `failed to deserialize parameters:` is prefixed with
    /// `invalid parameters: `. The SDK would otherwise make it a tool error.
    Protocol(ErrorData),
}

/// Failure to construct one route; it has not been inserted in any registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RegistrationError {
    /// Names must contain 1–128 ASCII letters, digits, underscores, dots or dashes.
    #[error("invalid MCP tool name")]
    InvalidName,
    /// Description, title or a behavioural hint was omitted or blank.
    #[error("incomplete MCP tool metadata")]
    IncompleteMetadata,
    /// The generated/refined input schema is not object-shaped, or a checked root
    /// keyword is malformed.
    #[error("invalid MCP input schema")]
    InvalidInputSchema,
}

/// Converts one configured tool instance to a native SDK route.
///
/// The SDK performs discovery and dispatch. This adapter captures the concrete
/// instance by shared ownership and does common decoding/encoding without
/// exposing the server or raw request context to the implementation. It neither
/// inserts the route nor performs I/O. The server is responsible for rejecting
/// duplicate names before insertion and selecting configured routes.
///
/// Arguments that do not decode become a tool error without calling the tool. Its
/// text starts with `failed to deserialize parameters` and, where they can be
/// established, adds the reason and location. It is under 1 KiB and contains only
/// fixed text, integer limits, array positions, and names and choices from the
/// refined input schema, never supplied values or keys or Serde messages.
///
/// The refined input schema must have root `type: "object"` and, where present,
/// well-formed root `properties`, `$defs`, `required` and `additionalProperties`.
/// This is not JSON Schema validation: other keywords, the contents of nested
/// schemas, references and the generated output schema are not checked.
///
/// # Errors
/// Returns a registration error for invalid metadata or input schema.
pub fn into_route<S, T>(tool: T) -> Result<ToolRoute<S>, RegistrationError>
where
    S: Send + Sync + 'static,
    T: McpTool,
{
    let metadata = tool.metadata();
    metadata.validate()?;
    let generated =
        schema_for_input::<T::Request>().map_err(|_| RegistrationError::InvalidInputSchema)?;
    let mut input = Arc::clone(&generated);
    tool.refine_input_schema(Arc::make_mut(&mut input))?;
    if !is_object_schema(&input) {
        return Err(RegistrationError::InvalidInputSchema);
    }

    let published_input = Arc::new(PublishedInput::new(&generated, &input));
    let definition = Tool::new(metadata.name, metadata.description, input)
        .with_annotations(metadata.annotations)
        .with_raw_output_schema(schema_for_output::<T::Response>());
    let tool = Arc::new(tool);
    Ok(ToolRoute::new_dyn(
        definition,
        move |context: ToolCallContext<'_, S>| {
            let tool = Arc::clone(&tool);
            let published_input = Arc::clone(&published_input);
            let arguments = context.arguments.unwrap_or_default();
            Box::pin(async move {
                match published_input.decode::<T::Request>(arguments) {
                    Ok(request) => encode(tool.execute(request).await),
                    // The SDK also classifies decoding failures as tool errors, but
                    // its raw Serde diagnostic may contain caller-provided values.
                    Err(guidance) => Ok(text_error(guidance).into()),
                }
            })
        },
    ))
}

/// One published list of string choices.
type ChoiceList = BTreeSet<String>;

/// The names and choices that one configured instance publishes in discovery.
struct PublishedInput {
    fields: BTreeSet<String>,
    choices: BTreeSet<ChoiceList>,
    /// The lists before refinement, if refinement changed the schema. One that is
    /// still published may be narrowed by other keywords, which are not read.
    unnarrowed: BTreeSet<ChoiceList>,
}

/// Checks the shape of the root keywords that describe an object's fields.
fn is_object_schema(schema: &JsonObject) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("object")
        && keyword_has_shape::<BTreeMap<String, Schema>>(schema, "properties")
        && keyword_has_shape::<BTreeMap<String, Schema>>(schema, "$defs")
        && keyword_has_shape::<Vec<String>>(schema, "required")
        && keyword_has_shape::<Schema>(schema, "additionalProperties")
}

fn keyword_has_shape<T: DeserializeOwned>(schema: &JsonObject, keyword: &str) -> bool {
    schema
        .get(keyword)
        .is_none_or(|value| T::deserialize(value).is_ok())
}

fn text_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn serialization_error() -> ErrorData {
    ErrorData::internal_error("the result could not be serialised", None)
}

/// Prefix by which the pinned SDK router recognises its own argument-decoding
/// errors, which it converts to tool errors. The SDK does not export it.
const SDK_DECODING_ERROR_PREFIX: &str = "failed to deserialize parameters:";

/// Keeps an explicit protocol error from matching the SDK's conversion rule.
///
/// The router applies that rule to everything a route returns, so the adapter
/// can only avoid it by changing how the message starts.
fn preserve_protocol_error(mut error: ErrorData) -> ErrorData {
    if error.code == ErrorCode::INVALID_PARAMS
        && error.message.starts_with(SDK_DECODING_ERROR_PREFIX)
    {
        error.message = format!("invalid parameters: {}", error.message).into();
    }
    error
}

fn encode<R, E>(outcome: Result<R, ToolFailure<E>>) -> Result<CallToolResponse, ErrorData>
where
    R: Serialize + JsonSchema + 'static,
    E: Serialize,
{
    match outcome {
        Ok(response) => Json(response)
            .into_call_tool_result()
            .map_err(|_| serialization_error()),
        Err(ToolFailure::Text(message)) => Ok(text_error(message).into()),
        Err(ToolFailure::Payload(payload)) => serde_json::to_string(&payload)
            .map(|text| text_error(text).into())
            .map_err(|_| serialization_error()),
        Err(ToolFailure::Protocol(error)) => Err(preserve_protocol_error(error)),
    }
}
