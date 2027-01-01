//! Value types shared by OSRS market, profit and account calculations.
//!
//! This crate holds only concepts that more than one consumer needs to agree
//! on. It has no I/O, no clock, no runtime and no source-specific dependencies,
//! and knows nothing about MCP, HTTP or any particular data source. Its only
//! dependency is the compile-time `thiserror` derive for [`DomainError`]. In
//! particular it carries no provenance, world type or freshness: those describe
//! an *observation* and belong to the layer that obtains the observation. Pure
//! calculations, such as the `profit` crate, take these plain values, and
//! analysis code that combines observations with calculations attaches
//! provenance around them.
//!
//! # Money: three deliberately different types
//!
//! | Type | Meaning | Range |
//! |---|---|---|
//! | [`Price`] | A quoted or traded price of one item | `0..=u64::MAX` GP |
//! | [`AveragePrice`] | An average of prices, which can be fractional | hundredths of a GP |
//! | [`Gp`] | A signed amount of coins: profit, loss, cost, fee | `i64` GP |
//!
//! They are not interchangeable, and there are no implicit conversions:
//!
//! - A `Price` becomes a `Gp` with [`TryFrom`], which fails only above
//!   `i64::MAX`. A `Gp` becomes a `Price` with [`TryFrom`], which fails if it
//!   is negative.
//! - An [`AveragePrice`] has no conversion to a whole-GP type. Whether to
//!   round, and in which direction, is a decision the analysis makes with a
//!   reason (for example, pessimistic for the buy side), so it is not hidden
//!   in this module.
//!
//! # Counts
//!
//! A [`Quantity`] is strictly positive: it is the number of items in a trade or
//! recipe line. Trade *volumes* observed in a market window can legitimately be
//! zero and are plain `u64` counts, not `Quantity`.
//!
//! # Identifiers and time
//!
//! [`ItemId`] is the game's item identifier. [`UnixSeconds`] is whole seconds
//! since the Unix epoch, UTC, and is never negative; importers holding signed
//! or higher-precision timestamps keep their own representation and convert
//! with [`TryFrom`].

use std::num::NonZeroU64;

/// A signed amount of coins (GP), such as a profit, loss, cost or fee.
///
/// Signed so that losses are representable. For the price of one item use
/// [`Price`], which cannot be negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Gp(i64);

impl Gp {
    /// Wraps a whole number of coins.
    #[must_use]
    pub const fn new(amount: i64) -> Self {
        Self(amount)
    }

    /// Returns the amount in coins.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    /// Adds two amounts, or `None` if the sum does not fit.
    #[must_use]
    pub const fn checked_add(self, other: Self) -> Option<Self> {
        match self.0.checked_add(other.0) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// Subtracts `other`, or `None` if the difference does not fit.
    #[must_use]
    pub const fn checked_sub(self, other: Self) -> Option<Self> {
        match self.0.checked_sub(other.0) {
            Some(difference) => Some(Self(difference)),
            None => None,
        }
    }

    /// Multiplies by a quantity, or `None` if the product does not fit in
    /// [`Gp`]. The product is evaluated exactly, so a large quantity succeeds
    /// whenever the result is representable (for example, `0 * u64::MAX`).
    #[must_use]
    pub fn checked_mul_quantity(self, quantity: Quantity) -> Option<Self> {
        // Every i64 x u64 product fits in i128, so this step cannot overflow.
        let product = i128::from(self.0) * i128::from(quantity.get());
        i64::try_from(product).ok().map(Self)
    }
}

/// A non-negative price in whole GP for a single item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Price(pub u64);

/// An average price in hundredths of a GP, so `227.22` is `22_722`.
///
/// Exact decimal values are kept as integers rather than floating point so
/// that the stored value is what the source reported. There is deliberately no
/// conversion to [`Price`] or [`Gp`]; see the module documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AveragePrice {
    /// The average in hundredths of a GP.
    pub hundredths: u64,
}

/// A strictly positive item count.
///
/// The invariant is carried by the underlying [`NonZeroU64`], so a zero
/// quantity cannot exist and `Option<Quantity>` costs no extra space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Quantity(NonZeroU64);

impl Quantity {
    /// Creates a quantity, rejecting zero.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::ZeroQuantity`] if `count` is zero.
    pub const fn new(count: u64) -> Result<Self, DomainError> {
        match NonZeroU64::new(count) {
            Some(count) => Ok(Self(count)),
            None => Err(DomainError::ZeroQuantity),
        }
    }

    /// Returns the count.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// An item identifier as used by the game and the prices API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(pub u32);

/// Whole seconds since the Unix epoch, UTC. Never negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnixSeconds(pub u64);

/// Why a domain value could not be created or converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    /// A [`Quantity`] must be at least one.
    #[error("quantity must be at least one")]
    ZeroQuantity,
    /// The value was negative where only a non-negative one is allowed.
    #[error("value must not be negative")]
    NegativeValue,
    /// The value is too large for the target type.
    #[error("value is too large for the target type")]
    OutOfRange,
}

impl TryFrom<Price> for Gp {
    type Error = DomainError;

    fn try_from(price: Price) -> Result<Self, Self::Error> {
        i64::try_from(price.0)
            .map(Self)
            .map_err(|_| DomainError::OutOfRange)
    }
}

impl TryFrom<Gp> for Price {
    type Error = DomainError;

    fn try_from(amount: Gp) -> Result<Self, Self::Error> {
        u64::try_from(amount.0)
            .map(Self)
            .map_err(|_| DomainError::NegativeValue)
    }
}

impl TryFrom<i64> for UnixSeconds {
    type Error = DomainError;

    fn try_from(seconds: i64) -> Result<Self, Self::Error> {
        u64::try_from(seconds)
            .map(Self)
            .map_err(|_| DomainError::NegativeValue)
    }
}
