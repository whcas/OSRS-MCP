# ADR-0012: Explain rejected arguments in a second pass over a separate crate

- Status: Proposed (an alternative to PR #209; not yet approved for merge)
- Date: 2027-01-01
- Related issues or PRs: #200, #208, PR #209, ADR-0010, ADR-0011

## Context

#208 asks for argument errors that a caller can act on and that never repeat its
input. `serde_json` reports a failure as one string that mixes public names with
supplied values, so the facts must be captured while Serde decodes.

PR #209 does this in one pass. It wraps every Serde deserializer and visitor
interface to smuggle facts past `serde_json`'s error type, keeps supplied keys, and
then looks each of them up in the JSON schema. That works, but about 1,100 lines of
it would live in the MCP contract crate, and later maintainers must understand all
of it to change any of it.

## Decision

Split the problem by what each part has to know.

- **`serde-diagnostics`**, a leaf crate, answers where and why a value does not fit
  a Serde type. It knows nothing of MCP or schemas.
- **A private module of `mcp-tool-contract`** decides which of those facts the
  configured tool instance already publishes, and words them within limits.

**Names come from the type.** A rejection holds only `&'static str` names that the
type's `Deserialize` implementation declares, plus numbers. Supplied text cannot
enter it, so disclosure safety follows from the types and not from a later lookup.

**Rejected input is explained in a second pass.** `serde_json::from_value` is the
only authority on acceptance and on the value. After it rejects, a small
deserializer over the same value, whose own error type is the rejection, finds the
reason. It has no effects and its success is never used.

This relaxes #208, which says to decode once and not to re-run deserialization for
diagnostics. There is still one authoritative decode, with at most one explanation
of a request that is already rejected. **The maintainer must approve this
relaxation before merge.** If it is refused, this alternative does not stand.

**Publication is compiled at registration.** The refined schema is reduced once to
its reachable field names and lists of string choices. A rejection is only compared
with those sets; no schema is interpreted during a call. If an endpoint refined the
schema, an enum's choices are given only if exactly one published list mentions any
of them and that list is not one from before the refinement. Otherwise another
enum, or a keyword that is not read, might have revealed a disabled choice.

## Alternatives considered

- **#209's forwarding layer with schema lookup per rejection.** One pass, and more
  specific in two cases: it names an internal tag, and it resolves restrictions that
  are laid over a full list (`$ref` with `enum`, `allOf`). It costs more code, keeps
  supplied keys until they are looked up, and changes the error text that a custom
  `Deserialize` sees while it decides what to accept.
- **A `Decoder<T>` compiled from the schema.** A second authority on what is valid,
  which can disagree with Serde.
- **A private module instead of a crate.** Less ceremony, but the explaining pass
  has a complete contract without MCP, and the boundary keeps schema and wording
  concerns out. It also lets its tests run as plain functions.
- **A procedural macro for request types.** It could name more, but adds build-time
  machinery and a rule for every endpoint author to follow.
- **Comparing two global sets (names and choices).** Simpler than lists, but a
  choice disabled for one enum would be suggested if another enum still has it.

## Consequences

- The explaining pass restates `serde_json`'s rules for walking a value. Drift
  cannot change what a tool accepts, but it can blame the wrong argument. A
  differential test guards this; recheck it when upgrading Serde or `serde_json`.
- Every call copies its arguments once, and a rejected one is read twice. A custom
  `Deserialize` must not have side effects.
- Guidance is less specific than #209's for internal tags, for any field of a struct
  that uses `#[serde(flatten)]`, and for choices in a schema refined other than by
  removing choices. Refining one enum also withholds the choices of the tool's
  untouched enums.
- A name is checked against everything the tool publishes, not against one location.
  A field removed in one place and published in another can still be named.

## Verification and revisit criteria

The crate's [contract tests](../../crates/serde-diagnostics/tests/contracts.rs) cover
facts, disclosure and agreement with `serde_json`. The
[tests over the SDK](../../crates/mcp-tool-contract/tests/contracts/argument_diagnostics.rs)
cover wording, publication, limits and the #208 examples on both lifecycles.
Revisit if a production tool needs choices from an overlaid restriction or the exact
name of an internal tag, or if agreement with `serde_json` becomes hard to keep.
