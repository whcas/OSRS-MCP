# ADR-0011: Typed instance-based MCP endpoint contract

- Status: Accepted (design agreed in #205)
- Date: 2027-01-01
- Related issues or PRs: #200, #205, #208 (argument diagnostics), ADR-0001, ADR-0010

## Context

The existing application combines rmcp macro-generated routers for inherent
methods of a single server type. External endpoint crates cannot add inherent
methods to that type. They must not depend on the server or a global service
locator. Existing tools include no-argument and typed tools, configurable write
routes, and distinct ordinary text, JSON-in-text and protocol errors.

## Decision

Create the independent `mcp-tool-contract` workspace library. Its public
[contract](../../crates/mcp-tool-contract/README.md) is a trait with associated
request, response and failure types and a Send future. An endpoint supplies
configured metadata and owns its semantic validation. Common conversion and
schema generation use the existing rmcp SDK. A generic function consumes the
instance and returns a native SDK route, sharing the instance with Arc and
erasing its type only at the SDK boundary. The server owns route registration,
unique names and dispatch; composition decides availability and dependencies.

Use `ToolRoute::new_dyn` and the SDK's structured response conversion inside the
adapter. The SDK's raw deserialization and serialization error messages can
contain untrusted input or internal details, so the adapter returns its own
client-safe diagnostics while preserving their wire category: a fixed message for
serialization, and the guidance described below for arguments. Endpoint-authored failure messages retain their explicit wire
classification. The SDK router recognises its own decoding errors by a message
prefix and converts them to tool errors after the route returns, so the adapter
prepends text to an explicit invalid-params error that collides with it. The
alternatives were to lose the classification or to reimplement SDK dispatch.
The adapter does not implement a competing protocol or
negotiate versions itself. The public contract directly uses the SDK model
types where useful. SDK schema generation checks the input root type before
refinement; the adapter checks it again afterwards, together with the JSON shape
of the root keywords that describe an object's fields, using the SDK's schema
type. A configured refinement must otherwise maintain valid, truthful schema
semantics and be verified by endpoint tests. No general runtime JSON Schema
validator is added.

### Argument diagnostics (#208)

A caller needs to know which argument to correct, but the SDK's
`parse_json_object` formats Serde's error into one string that mixes public names
with supplied values. The adapter therefore decodes the argument object itself.
`serde_json` still drives decoding, exactly once; a private forwarding
deserializer substitutes an error type that keeps the structured facts Serde
passes to its error constructors: the missing field, the accepted variants, the
requested shape and the path. It discards values and messages.

Serde's facts alone are not safe to show, because they describe the compiled type
and not the configured instance. Names and choices are shown only if the
instance's refined input schema publishes them at that location. Looking them up
is not validation: it happens after a rejection, never sees values, and omits
whatever it does not interpret. The [README](../../crates/mcp-tool-contract/README.md#argument-diagnostics)
specifies the messages, fallbacks and limits.

Stage 3 leaves existing production endpoints and router untouched. The root
package is the default workspace member for existing commands; check scripts
explicitly cover the workspace, inheriting the current lint baseline. One
lockfile and existing dependency versions are retained.

## Alternatives considered

- SDK `AsyncTool<S>` directly: static invocation receives service state, whereas
  our endpoints should be unrelated constructed instances with their own
  dependencies. A thin instance adapter uses the SDK's actual router.
- A trait object with raw JSON or a second registry: loses typed contracts or
  duplicates routing and conversion. Associated types and generic registration
  avoid those costs.
- SDK-independent facade or procedural macro: the contract is MCP-specific and
  no second SDK or registration framework is needed.
- Separate synchronous and asynchronous traits: one future-returning method
  supports both without duplicated adapters or an additional async-trait
  dependency.
- For argument diagnostics:
  - Parsing the SDK or Serde message: not a stable interface, and supplied text
    can imitate its delimiters.
  - `serde_path_to_error`: adds a dependency for the path only. The reason would
    still be a formatted `serde_json` message.
  - A deserializer of our own over JSON values: less forwarding code, but it
    would restate `serde_json`'s acceptance rules and could drift from them.
  - Validating against the schema, or decoding again after a failure: a second
    authority that can disagree with Serde about what was wrong.
- Eager reusable testkit crate: no real cross-crate implementation yet. Local
  conformance helpers are the starting point; extract them when genuine reuse
  exists per ADR-0010.

## Consequences

Endpoint developers can focus on their local responsibility and contract.
Shared conversion preserves consistent success/failure classification, but
the concrete schema and semantic guarantees still need endpoint-owned tests.
The argument decoder forwards all of Serde's deserializer and visitor interface,
which is more code than calling the SDK, and must keep doing so when Serde adds to
it. Recheck forwarding when upgrading Serde. The parity test compares the
covered fixtures with `serde_json`. Custom deserializers that branch on error
text require separate review because the adapter substitutes fixed text. Guidance is less specific where
Serde buffers input (untagged, internally tagged and flattened types), so prefer
other representations where precise guidance matters.
Configuration-dependent visibility and validation remain distinct. Changing
this library requires checking all consumers after endpoint migration.
Future server-info/gap tools may need a narrow read-only registry query;
do not introduce that dependency until its contract is needed.

## Verification and revisit criteria

Use [public integration tests](../../crates/mcp-tool-contract/tests/contracts.rs)
over the real SDK router and in-process transport. Verify the shared rules
against different endpoint types, actual configured discovery, negative
conformance and SDK negotiation. The first endpoint migration must verify
existing schemas, annotations, results/errors, safety, metrics and availability
against the old wire behaviour. Revisit the interface only with evidence that
a required contract cannot be fulfilled; do not bypass it with a new parallel
server framework.
