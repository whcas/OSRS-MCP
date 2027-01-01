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
- One authoritative decode before execution; structural rejection is a safe
  tool-error result and never invokes execute. Its text gives
  [client-safe guidance](#argument-diagnostics) where that can be established.
  Missing/invalid data is not silently repaired. The endpoint validates domain
  semantics before any effects.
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

A structural rejection is one text block with `is_error = true` and no structured
content. The text is `failed to deserialize parameters`, followed by `: ` and
guidance if there is any. Before #208 it was always the fixed text alone.

| Rejected call to a synthetic tool of the contract tests | Guidance |
| --- | --- |
| `scale({})` | ``missing required field `amount` somewhere within the request`` |
| `scale({"amount": "secret"})` | `` `amount` must be a non-negative integer`` |
| `record({"kind": "secret", ...})`, both destinations | `` `kind` must be one of: `note`, `report` `` |
| the same call with reports disabled | `` `kind` must be one of: `note` `` |
| `scale({"amount": 1, "secret": 2})` | `unrecognised field` |
| a custom deserializer's own error | none |

No production tool uses the adapter yet. Only the first rejection is reported. The
wording is for people and models, not a stable machine interface.

**What can appear.** Fixed text, integer limits, array positions, and field names
and choices that the request type declares *and* the refined input schema
publishes. Supplied values and keys, Serde messages and Rust type names never do,
and nothing is logged. Treat everything in a published schema as public.

**Disabling a choice.** Remove it from the schema in `refine_input_schema`, either
from its definition or by replacing the property. Other narrowing (`not`, `allOf`,
an `enum` beside a `$ref`) is not interpreted, and then the choices are withheld. In
a refined schema, choices are given only for an enum whose own list was shortened,
and only if no other published list shares them.

**Less specific guidance.** ``invalid value in `x` `` means that no reliable reason
is known. A missing field is reported for an enclosing scope, not necessarily its
parent. Locations stop before a map key, an internal enum tag or an unpublished
name: ``a value in `fees` must be one of: ...``. The fixed text alone is used if
nothing in the location can be named.
[`serde-diagnostics`](../serde-diagnostics/README.md#what-is-not-explained) lists
the causes.

**Limits.** 8 location steps in 256 bytes, 128 bytes per field name, and 20 choices
in 512 bytes, so a message is under 1 KiB. A longer location is cut at a step; a
longer list is omitted.

**Compatibility.** `serde_json` decides what is accepted, as before. A rejected
request is then deserialized once more to explain it, so a custom `Deserialize`
must have no side effects. [ADR-0012](../../docs/adr/0012-explain-rejected-arguments.md)
proposes this relaxation of #208.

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
[Argument diagnostics](tests/contracts/argument_diagnostics.rs) are part of the same
target: `scalar_argument_errors_are_actionable_and_correctable` and
`invalid_choices_list_only_what_the_configured_instance_publishes` cover the table
above, and `refined_schemas_never_reveal_what_they_remove` covers disclosure.
Shared assertions operate on public SDK calls. Each endpoint supplies a
`ConformanceCase`; `check_registry` records a tool as covered only after its
metadata and schema checks and at least one successful call, and fails if
discovery lists a tool that was not covered. Stage 4 should supply cases for
migrated tools in every registered configuration in the same way. The
conformance helpers live in the local suite until actual cross-crate reuse
warrants a dev-only testkit.
See [ADR-0010](../../docs/adr/0010-public-contract-tests.md).
