# MCP tool contract

The independent boundary for a concrete MCP endpoint. See
[ADR-0011](../../docs/adr/0011-typed-mcp-tool-contract.md) and
[the executable contract](tests/contracts.rs).

## Public contract

- Implement `McpTool` on a constructed, shareable instance. Its associated
  request, response and failure types define the typed boundary. A request
  must have an object-shaped deserialization schema; use `NoArgs` for an
  argumentless endpoint. Missing arguments become an empty object. Serde
  determines field names, defaults, required fields and unknown-field policy.
- `metadata` supplies a canonical name (1–128 ASCII letters/digits/underscore/
  dot/dash), description, title and all four MCP annotation hints. It is pure
  and reflects the configured instance; the server enforces unique names and
  decides availability. Hints and schemas do not enforce permissions.
- The common adapter generates input and output schemas using rmcp's respective
  Deserialize/Serialize schema settings. `refine_input_schema` may narrow only
  the generated input for configuration-dependent restrictions. Validate
  semantic restrictions with contract tests and in execute. Registration rejects
  an input schema whose root `type` is not `"object"`, or whose root
  `properties`, `$defs`, `required` or `additionalProperties` has the wrong JSON
  shape (for example `properties: 42`). It is not a JSON Schema validator: other
  keywords, the contents of nested schemas, references, truthfulness and the
  generated output schema remain the endpoint's responsibility to test.
- `into_route` validates metadata and input schema and returns one native
  `ToolRoute<S>` or a registration error without inserting anything. It owns the
  instance until the last route/call reference is dropped. Calls may overlap.
  The server owns the router and checked insertion, not the endpoint.
- Decode once before execution; structural rejection is a safe tool-error
  result and never invokes execute. Its text gives
  [client-safe guidance](#argument-diagnostics) where that can be established.
  Missing/invalid data is not silently repaired. The endpoint validates domain semantics before any effects.
- `Ok(response)` becomes a structured SDK result with the matching success
  schema and JSON text fallback. The pinned SDK negotiates representation
  differences for older peers; those on the legacy lifecycle get non-object
  output only as text, without an output schema.
- `ToolFailure::Text` is an ordinary MCP tool error, `Payload` is a typed
  failure serialized as JSON text (not structured success), and `Protocol`
  preserves the explicitly classified SDK error. Serialization failure becomes
  a fixed internal error. The endpoint must construct client-safe failures;
  don't copy raw inputs, private paths or internal diagnostics into them.
  The pinned SDK router converts any invalid-params error whose message starts
  with `failed to deserialize parameters:` into a tool error. To keep an explicit
  `Protocol` failure a protocol error, the adapter prefixes such a message with
  `invalid parameters: `; its code and data, and all other protocol errors, are
  unchanged. There is no automatic retry or side effect in registration.
- Output shape, units, bounds, source provenance, semantic failure precedence,
  and actual IO/write permissions belong to the tool and underlying domain.
  The contract has no OSRS, storage, configuration, transport or application
  dependency. It uses native SDK model types instead of mirroring them.

## Argument diagnostics

A structural rejection is one text block with `is_error = true` and no
structured content. The text is `failed to deserialize parameters`, followed by
`: ` and guidance when the adapter can establish some:

| Rejected call | Before #208 | Now, after `failed to deserialize parameters` |
| --- | --- | --- |
| `scale({})` | fixed text only | ``: missing required field `amount` somewhere within the request `` |
| `scale({"amount": "secret"})` | fixed text only | ``: `amount` must be a non-negative integer`` |
| `record({"kind": "secret", ...})`, both destinations | fixed text only | ``: `kind` must be one of: `note`, `report` `` |
| the same call with reports disabled | fixed text only | ``: `kind` must be one of: `note` `` |
| `scale({"amount": 1, "secret": 2})` | fixed text only | `: unrecognised field` |
| a custom deserializer's own error | fixed text only | nothing (unchanged) |

These are the synthetic tools of the contract tests; no production tool uses the
adapter yet. Nested locations look like ``in `lines[1]` ``. Only the first
rejection is reported, in Serde's order. The wording is for people and models,
not a stable machine interface; code should rely on `is_error`.

**Trust boundary.** A message contains only fixed text, numeric limits of the
requested integer type, array positions, and field names and choices copied from
the input schema that this configured instance publishes. Values, unknown or map
keys, Serde messages and Rust type names never appear, and nothing is logged. A
choice is listed only if the schema publishes it *and* the request type accepts
it. An endpoint must remove disabled choices in `refine_input_schema`.
Alternatives can publish different choices depending on sibling fields. The list
covers alternatives across the schema, without interpreting the caller's other
values. A listed choice may still conflict with a sibling field. Field
names and choices in a published schema are treated as public.

**Less specific guidance.** The adapter does not guess:

- The fixed text alone: custom deserializer messages (including `try_from`),
  untagged enums, duplicate fields given through an alias, and failures whose
  location has no published name.
- ``invalid value in `x` `` without a reason: limits beyond the integer type
  (such as zero for `NonZeroU64`), wrong lengths, enums that also accept objects,
  and values inside an internally tagged variant or flattened field, which Serde
  buffers and no longer locates.
- Missing fields use the nearest verified enclosing scope. Even an ordinary
  struct visitor can buffer tagged content, so the scope may be an ancestor
  of the actual parent. An unnamed map entry alone gives no usable location.
- Wrong integer types get type guidance. Numeric range errors can include the
  Rust integer bounds. The published schema may impose a tighter range.
- A location stops before the first map key or unpublished name: ``a value in
  `by_name` must be ...``.
- Choices are omitted when any applicable schema keyword that the adapter does
  not interpret (such as `not`, `if` or `pattern`) might narrow them, or a
  reference is not to the root or a `$defs` entry. Overlapping `oneOf` choice
  lists also suppress guidance about choices because a match must be unique.

**Limits.** At most 8 location steps and 256 bytes, 128 bytes per field name, and
20 choices within 512 bytes. A longer location is cut at a step; a longer choice
list is omitted, never truncated. A message is therefore under 1 KiB. One schema
lookup visits at most 1,024 schema objects, nested at most 64 deep, and at most
nine lookups follow a rejection.

The adapter preserves ordinary Serde decoding. A custom `Deserialize` that
formats a decoder error sees fixed text. Code that branches on error text could
therefore accept different inputs or produce different results. Check for this
before migrating an endpoint or upgrading Serde.

## Usage

A consumer implements the typed trait, constructs its endpoint with narrow
dependencies, and passes it to `into_route::<Server, _>(endpoint)`. The
resulting route shares the instance and can coexist with routes for unrelated
request/response types. The server checks the name against its SDK router
before insertion and uses that router for discovery/dispatch; no second
registry or `dyn McpTool` collection is required.

## Verification

```sh
cargo test --locked -p mcp-tool-contract --test contracts
scripts/check.sh
```

The synthetic service checks heterogeneous routes, configuration-dependent
discovery and validation, concurrent dispatch, malformed inputs, all failure
categories, registration failure and legacy/current negotiated results.
[Argument diagnostics](tests/contracts/argument_diagnostics.rs) are part of the
same target: `scalar_argument_errors_are_actionable_and_correctable` and
`invalid_choices_list_only_what_the_configured_instance_publishes` cover the
table above on both SDK lifecycles,
`refined_schemas_never_reveal_what_they_remove` covers disclosure, and
`decoding_accepts_and_produces_exactly_what_serde_json_does` covers compatibility.
Shared assertions operate on public SDK calls. Each endpoint supplies a
`ConformanceCase`; `check_registry` records a tool as covered only after its
metadata and schema checks and at least one successful call, and fails if
discovery lists a tool that was not covered. Stage 4 should supply cases for
migrated tools in every registered configuration in the same way. The
conformance helpers live in the local suite until actual cross-crate reuse
warrants a dev-only testkit.
See [ADR-0010](../../docs/adr/0010-public-contract-tests.md).
