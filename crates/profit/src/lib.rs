//! Deterministic profit primitives for trades and processing recipes.
//!
//! Everything here is a pure function of explicit inputs: no network, storage,
//! clock or MCP types. Callers supply prices, quantities and a [`FeePolicy`];
//! this crate only does checked integer arithmetic on them.
//!
//! # Units and arithmetic
//!
//! - Amounts are [`Gp`], a signed whole number of coins (`i64`), so that losses
//!   are representable. Unit prices and fee caps are [`Price`], which cannot be
//!   negative; a price above `i64::MAX` is reported as [`ProfitError::Overflow`]
//!   because it cannot be summed as an amount.
//! - Fee rates are [`FeeRate`], a percentage between 0% and 100% in basis
//!   points, validated when it is created. It is a different type from the
//!   signed return on investment, [`BasisPoints`], which can be negative and
//!   exceed 100%.
//! - Quantities are [`Quantity`], a strictly positive count of items.
//! - All arithmetic is checked. A GP amount that does not fit in `i64`, including
//!   an intermediate one, yields [`ProfitError::Overflow`]; nothing wraps or
//!   saturates.
//!
//! # Rounding
//!
//! - Percentage fees are computed **per unit sold**, rounded **down** (floor)
//!   to whole GP, optionally capped per unit, then multiplied by the quantity.
//!   Whether a given game mechanic rounds this way is an input assumption of
//!   the chosen [`FeePolicy`], not something this crate decides.
//! - Return on investment is reported in basis points (1 bp = 0.01%) and
//!   truncated toward zero.
//!
//! # Hardcore worlds
//!
//! Callers pricing Hardcore Main World trades pass [`FeePolicy::NoFees`], an
//! explicit assertion rather than a default. Provenance of that rule:
//!
//! - **Maintainer-verified in game:** the Grand Exchange's Convenience Fees
//!   interface on Hardcore Worlds states that no fee is charged (issue #14,
//!   maintainer observation of 2026-11-26). Not independently verified from
//!   public documentation.
//! - **Standard worlds, for contrast:** the OSRS Wiki's Grand Exchange page,
//!   <https://oldschool.runescape.wiki/w/Grand_Exchange>, documents a 2% tax,
//!   rounded down per item, capped at 5,000,000 GP per item, with some item
//!   exemptions. That is [`FeePolicy::PercentOfSale`] with a rate of 200 basis
//!   points and `cap_per_unit: Some(Price(5_000_000))`, but the item exemptions
//!   are not modelled (see "Scope of a fee policy").
//!
//! This crate deliberately contains no world-specific rules, so it stays
//! correct if either rule changes. Standard-world tax is never applied
//! implicitly to Hardcore trades, and vice versa.
//!
//! # Scope of a fee policy
//!
//! One [`FeePolicy`] applies to every output line of a [`Transaction`]. Outputs
//! with different fee treatment (some exempt, some taxed) are not expressible
//! in a single transaction: split them into separate transactions and combine
//! the results in the caller.
//!
//! # Missing data versus zero
//!
//! - A missing unit price is [`ProfitError::MissingPrice`], never treated as
//!   zero. Valuing an input at zero is a decision the caller makes with an
//!   explicit `Price(0)`. This crate does not infer it: an item the
//!   player already owns still has an opportunity cost (what it could be sold
//!   for), which differs from cash spent, and which one to use is the caller's
//!   choice.
//! - An unknown fee policy ([`FeePolicy::Unknown`]) leaves fees, net profit and
//!   ROI as `None` in the [`Outcome`], while gross figures remain available.
//!   [`FeePolicy::NoFees`] is a deliberate assertion that no fee applies.
//! - ROI is `None` when the acquisition cost is zero, since it is undefined
//!   rather than zero.

use osrs_types::{Gp, Price, Quantity};

/// Basis points in one whole: 10,000 bp is 100%.
const BASIS_POINTS_PER_UNIT: u32 = 10_000;

/// One line of a transaction: a quantity of items at a unit price.
///
/// The price is optional so that a missing observation stays distinguishable
/// from a price of zero; evaluation fails on a missing price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    unit_price: Option<Price>,
    quantity: Quantity,
}

impl Line {
    /// A line with a known unit price.
    #[must_use]
    pub const fn priced(unit_price: Price, quantity: Quantity) -> Self {
        Self {
            unit_price: Some(unit_price),
            quantity,
        }
    }

    /// A line whose unit price is not known.
    #[must_use]
    pub const fn unpriced(quantity: Quantity) -> Self {
        Self {
            unit_price: None,
            quantity,
        }
    }
}

/// How fees on sold items are determined. There is no default: the caller
/// must say, because Hardcore-world fee rules are not assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeePolicy {
    /// The fee rules are not known. Fees, net profit and ROI are left unknown.
    Unknown,
    /// Asserted: selling incurs no fee.
    NoFees,
    /// A percentage of each unit's sale price.
    PercentOfSale {
        /// The share of the sale price taken as a fee.
        rate: FeeRate,
        /// Optional ceiling on the fee for a single unit, applied after
        /// rounding down. A cap too large to represent as [`Gp`] cannot bind.
        cap_per_unit: Option<Price>,
    },
}

/// A fee rate of 0% to 100% inclusive, held in basis points (1 bp = 0.01%).
///
/// The bound is checked at construction, so a rate above 100% cannot reach the
/// fee arithmetic. This is not [`BasisPoints`]: that type is a signed return on
/// investment and may be negative or exceed 100%.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeeRate(u32);

impl FeeRate {
    /// Creates a rate from basis points, for example `200` for 2%.
    ///
    /// # Errors
    ///
    /// Returns [`FeeRateError::AboveFullRate`] above 10,000 basis points.
    pub const fn from_basis_points(basis_points: u32) -> Result<Self, FeeRateError> {
        if basis_points > BASIS_POINTS_PER_UNIT {
            Err(FeeRateError::AboveFullRate)
        } else {
            Ok(Self(basis_points))
        }
    }

    /// Returns the rate in basis points, between 0 and 10,000 inclusive.
    #[must_use]
    pub const fn basis_points(self) -> u32 {
        self.0
    }
}

/// Why a [`FeeRate`] could not be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FeeRateError {
    /// The rate exceeded 100%.
    #[error("fee rate must be at most 10000 basis points")]
    AboveFullRate,
}

/// A set of items consumed and a set produced and sold, such as a trade
/// (one input, one output) or a processing recipe (several of each).
///
/// Fees apply to outputs only. Inputs are priced as acquired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    inputs: Vec<Line>,
    outputs: Vec<Line>,
    fees: FeePolicy,
}

impl Transaction {
    /// A flip: buy `quantity` at `buy_price`, sell the same quantity at
    /// `sell_price`.
    #[must_use]
    pub fn trade(
        buy_price: Option<Price>,
        sell_price: Option<Price>,
        quantity: Quantity,
        fees: FeePolicy,
    ) -> Self {
        let line = |price| Line {
            unit_price: price,
            quantity,
        };
        Self {
            inputs: vec![line(buy_price)],
            outputs: vec![line(sell_price)],
            fees,
        }
    }

    /// A processing recipe with explicit input and output lines.
    #[must_use]
    pub const fn recipe(inputs: Vec<Line>, outputs: Vec<Line>, fees: FeePolicy) -> Self {
        Self {
            inputs,
            outputs,
            fees,
        }
    }
}

/// Return on investment in basis points (100 bp = 1%), truncated toward zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BasisPoints(i128);

impl BasisPoints {
    /// Returns the value in basis points.
    #[must_use]
    pub const fn get(self) -> i128 {
        self.0
    }
}

/// The evaluated result of a [`Transaction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    /// Total paid for all inputs.
    pub acquisition_cost: Gp,
    /// Total value of all outputs before fees.
    pub gross_revenue: Gp,
    /// `gross_revenue - acquisition_cost`; may be negative.
    pub gross_profit: Gp,
    /// Total fees, or `None` if the fee policy is unknown.
    pub fees: Option<Gp>,
    /// `gross_profit - fees`, or `None` if the fee policy is unknown.
    pub net_profit: Option<Gp>,
    /// `net_profit / acquisition_cost`, or `None` if net profit is unknown or
    /// the cost is zero.
    pub roi: Option<BasisPoints>,
}

/// Why a transaction could not be evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProfitError {
    /// A unit price was missing (as opposed to zero).
    #[error("unit price is missing")]
    MissingPrice,
    /// The transaction has no input lines.
    #[error("transaction has no inputs")]
    NoInputs,
    /// The transaction has no output lines.
    #[error("transaction has no outputs")]
    NoOutputs,
    /// An intermediate value did not fit in a signed 64-bit amount.
    #[error("amount overflows a signed 64-bit GP value")]
    Overflow,
}

/// Evaluates a transaction.
///
/// # Errors
///
/// Returns a [`ProfitError`] for missing prices, empty input or output sets, or
/// arithmetic overflow (including a price above `i64::MAX`).
pub fn evaluate(transaction: &Transaction) -> Result<Outcome, ProfitError> {
    if transaction.inputs.is_empty() {
        return Err(ProfitError::NoInputs);
    }
    if transaction.outputs.is_empty() {
        return Err(ProfitError::NoOutputs);
    }

    let acquisition_cost = total_value(&transaction.inputs)?;
    let gross_revenue = total_value(&transaction.outputs)?;
    let gross_profit = subtract(gross_revenue, acquisition_cost)?;

    let fees = total_fees(&transaction.outputs, transaction.fees)?;
    let net_profit = fees.map(|fees| subtract(gross_profit, fees)).transpose()?;
    let roi = net_profit.and_then(|net| return_on_investment(net, acquisition_cost));

    Ok(Outcome {
        acquisition_cost,
        gross_revenue,
        gross_profit,
        fees,
        net_profit,
        roi,
    })
}

/// A line's unit price as a signed amount, rejecting a missing price.
fn unit_price(line: &Line) -> Result<Gp, ProfitError> {
    let price = line.unit_price.ok_or(ProfitError::MissingPrice)?;
    Gp::try_from(price).map_err(|_| ProfitError::Overflow)
}

fn add(a: Gp, b: Gp) -> Result<Gp, ProfitError> {
    a.checked_add(b).ok_or(ProfitError::Overflow)
}

fn subtract(a: Gp, b: Gp) -> Result<Gp, ProfitError> {
    a.checked_sub(b).ok_or(ProfitError::Overflow)
}

fn times_quantity(amount: Gp, quantity: Quantity) -> Result<Gp, ProfitError> {
    amount
        .checked_mul_quantity(quantity)
        .ok_or(ProfitError::Overflow)
}

fn total_value(lines: &[Line]) -> Result<Gp, ProfitError> {
    lines.iter().try_fold(Gp::new(0), |total, line| {
        add(total, times_quantity(unit_price(line)?, line.quantity)?)
    })
}

/// Total fees on the sold lines; `None` when the policy is unknown.
fn total_fees(sold: &[Line], policy: FeePolicy) -> Result<Option<Gp>, ProfitError> {
    match policy {
        FeePolicy::Unknown => Ok(None),
        FeePolicy::NoFees => Ok(Some(Gp::new(0))),
        FeePolicy::PercentOfSale { rate, cap_per_unit } => sold
            .iter()
            .try_fold(Gp::new(0), |total, line| {
                let per_unit = fee_per_unit(unit_price(line)?, rate, cap_per_unit);
                add(total, times_quantity(per_unit, line.quantity)?)
            })
            .map(Some),
    }
}

/// Floor of `price * rate`, then capped.
///
/// `price` is never negative because it comes from a [`Price`]. Splitting it as
/// `whole * 10_000 + remainder` makes the floor exact without any intermediate
/// that can overflow: `whole * rate` is at most `price`, and the remainder term
/// is below `10_000 * 10_000`. The rate is at most 100%, so the fee never
/// exceeds the price.
fn fee_per_unit(price: Gp, rate: FeeRate, cap: Option<Price>) -> Gp {
    let per_whole = i64::from(BASIS_POINTS_PER_UNIT);
    let rate = i64::from(rate.basis_points());
    let (whole, remainder) = (price.get() / per_whole, price.get() % per_whole);
    let fee = whole * rate + remainder * rate / per_whole;
    // A cap that does not fit in `Gp` is larger than any possible fee.
    let cap = cap.and_then(|cap| Gp::try_from(cap).ok());
    Gp::new(cap.map_or(fee, |cap| fee.min(cap.get())))
}

fn return_on_investment(net_profit: Gp, cost: Gp) -> Option<BasisPoints> {
    if cost.get() == 0 {
        return None;
    }
    let scaled = i128::from(net_profit.get()) * i128::from(BASIS_POINTS_PER_UNIT);
    Some(BasisPoints(scaled / i128::from(cost.get())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn gp(amount: i64) -> Gp {
        Gp::new(amount)
    }

    fn rate(basis_points: u32) -> FeeRate {
        FeeRate::from_basis_points(basis_points).unwrap()
    }

    #[test]
    fn the_overflow_free_fee_arithmetic_matches_exact_wide_arithmetic() {
        let max = i64::MAX;
        let prices = [0, 1, 49, 50, 9_999, 10_000, 10_001, max / 2, max - 1, max];
        for price in prices {
            for basis_points in [0, 1, 199, 200, 201, 9_999, 10_000] {
                let exact = i128::from(price) * i128::from(basis_points) / 10_000;
                let fee = fee_per_unit(gp(price), rate(basis_points), None);
                assert_eq!(i128::from(fee.get()), exact, "{price} at {basis_points} bp");
            }
        }
    }
}
