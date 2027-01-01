# Profit

Deterministic profit arithmetic for a proposed trade or processing recipe. The
source is [`src/lib.rs`](src/lib.rs); the executable contract is
[`tests/contracts.rs`](tests/contracts.rs).

## Public contract

The crate provides `evaluate`, and the types `Line`, `FeePolicy`, `FeeRate`,
`Transaction`, `BasisPoints`, `Outcome`, `ProfitError` and `FeeRateError`.
Amounts, prices and quantities are the `osrs-types` types `Gp`, `Price` and
`Quantity`.

- **Pure.** It does no I/O and reads no clock. The same input always gives the
  same output. The caller supplies every price, quantity and fee rule.
- **Checked.** A GP amount that does not fit in `i64`, including an intermediate
  one, is `ProfitError::Overflow`. Nothing wraps or saturates.
- **Fees.** Percentage fees are floored per unit sold, then capped per unit, then
  multiplied by the quantity. A cap too large to be a `Gp` never applies. Fees
  apply to outputs only, and one policy covers every output: split a sale with
  mixed fees into separate transactions.
- **Return on investment** is in basis points, truncated toward zero, and can
  exceed `i64`. It is `None` when the acquisition cost is zero.
- **Missing is not zero.** A missing unit price is `ProfitError::MissingPrice`.
  An unknown `FeePolicy::Unknown` leaves fees, net profit and ROI as `None`.
- **No default fee rule.** The caller must choose `FeePolicy::NoFees` or a
  percentage policy. The crate contains no world-specific rule. The provenance
  of the Hardcore no-fee assertion is in the crate documentation.

## Errors

- `ProfitError`: `MissingPrice`, `NoInputs`, `NoOutputs`, `Overflow`.
- `FeeRateError`: `AboveFullRate`, for a rate above 10,000 basis points.

## Not in this crate

Market data, item lookup, world-specific fee rules, JSON number limits, MCP and
any other transport or storage.

## Dependencies

- [`osrs-types`](../osrs-types/README.md) for `Gp`, `Price` and `Quantity`.
- `thiserror` for the error enums.

## Verification

```sh
cargo test --locked -p profit
```
