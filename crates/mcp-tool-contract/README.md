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
  Deserialize/Serialize schema settings. A `NoArgs` request instead publishes
  rmcp's own empty input schema, which has no `$schema` key. `refine_input_schema`
  may narrow only the generated input for configuration-dependent restrictions.
  Validate semantic restrictions with contract tests and in execute. Registration rejects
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
  result and never invokes execute. Missing/invalid data is not silently
  repaired. The endpoint validates domain semantics before any effects.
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
Shared assertions operate on public SDK calls. Each endpoint supplies a
`ConformanceCase`; `check_registry` records a tool as covered only after its
metadata and schema checks and at least one successful call, and fails if
discovery lists a tool that was not covered. These helpers stay local, because
the contract must not depend on its own testkit. Endpoint crates and the
application use [`mcp-tool-contract-testkit`](../mcp-tool-contract-testkit/README.md),
which also checks that every tool the application lists was called.
See [ADR-0010](../../docs/adr/0010-public-contract-tests.md).
