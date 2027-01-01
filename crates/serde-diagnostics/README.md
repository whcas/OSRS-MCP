# Serde diagnostics

Decodes JSON into a Serde type and, if that fails, says where and why without
repeating the input. It knows nothing of MCP, schemas or wording. See
[ADR-0012](../../docs/adr/0012-explain-rejected-arguments.md) for why it exists and
[the executable contract](tests/contracts.rs).

```rust
match serde_diagnostics::decode::<Request>(&input) {
    Ok(request) => { /* exactly what serde_json::from_value returns */ }
    Err(rejection) => { /* rejection.path(), rejection.reason() */ }
}
```

## Public contract

- **Acceptance.** `serde_json::from_value` alone decides what is accepted and what
  it becomes. Only a rejected input is deserialized again, once, to explain it. A
  `Deserialize` implementation therefore runs at most twice and should have no side
  effects. If the second pass accepts the value, the reason is `Unexplained`.
- **Disclosure.** A `Rejection` holds only `&'static str` names supplied by the
  request type's `Deserialize` implementation, array positions and integer limits.
  Supplied values, unknown keys, map keys and error messages cannot be stored in
  it. One caveat: a hand-written implementation chooses its own static strings. A
  caller that discloses names should check them against what it publishes.
- **Order.** Only the first rejection is reported, in Serde's order.
- **Path.** `Field` is a name from the type's own list of fields or variants. An
  object key that is not in such a list is an `Entry`, whatever it says.
- **Cost.** One copy of the input, and at most two passes over it. The path is as
  long as the input is deep; callers set their own limits for display.

## What is not explained

- `Unexplained`: custom messages, untagged enums, a field supplied twice (perhaps
  through an alias) and everything from a `RawValue` onwards.
- `Unsuitable`, without a more specific reason: rules beyond a type's shape and
  range (such as zero for `NonZeroU64`), wrong lengths, wrong object keys, and
  values inside content that Serde buffers.
- Serde buffers the fields of an internally tagged enum and flattened fields, and
  the content of an adjacently tagged enum whose tag comes later. A reason found
  there is reported for an enclosing object, so `MissingField` names a scope and
  not necessarily the parent. An internal tag, and every field of a struct that
  uses `#[serde(flatten)]`, is an `Entry`, because Serde does not declare its name.

The explaining pass follows `serde_json`'s rules for its default number
representation. `both_passes_agree_with_serde_json_for_every_type_and_value` checks
that it blames a value exactly when `serde_json` rejects it. A disagreement could
misplace an explanation, but never change what is accepted. Recheck it when
upgrading Serde or `serde_json`.

## Verification

```sh
cargo test --locked -p serde-diagnostics --test contracts
```
