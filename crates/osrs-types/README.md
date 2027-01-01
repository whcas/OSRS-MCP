# OSRS types

Shared value types for OSRS market, profit and account calculations. The
source is [`src/lib.rs`](src/lib.rs); the executable contract is
[`tests/contracts.rs`](tests/contracts.rs).

## Public contract

The crate provides `Gp`, `Price`, `AveragePrice`, `Quantity`, `ItemId`,
`UnixSeconds` and `DomainError`.

- **Money is three types.** `Gp` is a signed amount (profit, loss, cost or
  fee). `Price` is a non-negative price for one item. `AveragePrice` is an
  average in hundredths of a GP. There are no implicit conversions between them.
  `AveragePrice` has no conversion to a whole-GP type: rounding is the caller's
  decision.
- **Checked arithmetic.** `Gp` addition, subtraction and multiplication by a
  `Quantity` return `None` on overflow. They never wrap.
- **Quantities are positive.** A `Quantity` is never zero, and `Option<Quantity>`
  takes no extra space.
- **Fallible conversions.** `Price` to `Gp` fails only above `i64::MAX`. `Gp` to
  `Price` fails if negative. `i64` to `UnixSeconds` fails if negative.
- **Errors.** `DomainError` has three variants, `ZeroQuantity`, `NegativeValue`
  and `OutOfRange`, each with a fixed message.

It deliberately does not do I/O, read clocks, serialise values, or record
provenance, freshness or world type. It knows nothing about MCP or any data
source. Its only dependency is `thiserror`.

## Verification

```sh
cargo test --locked -p osrs-types
```

The contract tests use the public API only. They cannot show that a conversion
is absent, so keep the missing ones missing by review.
