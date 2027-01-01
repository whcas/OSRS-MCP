//! Public contract tests for the shared value types, through the crate API only.

use osrs_types::{AveragePrice, DomainError, Gp, ItemId, Price, Quantity, UnixSeconds};

#[expect(clippy::unwrap_used, reason = "fixture count is known to be positive")]
fn qty(count: u64) -> Quantity {
    Quantity::new(count).unwrap()
}

#[test]
fn quantity_rejects_zero_and_accepts_positive_counts() {
    assert_eq!(Quantity::new(0), Err(DomainError::ZeroQuantity));
    assert_eq!(Quantity::new(1).map(Quantity::get), Ok(1));
    assert_eq!(Quantity::new(u64::MAX).map(Quantity::get), Ok(u64::MAX));
}

#[test]
fn quantity_is_backed_by_a_non_zero_integer() {
    // The niche means an absent quantity needs no extra space.
    assert_eq!(size_of::<Option<Quantity>>(), size_of::<u64>());
}

#[test]
fn gp_is_signed() {
    assert_eq!(Gp::new(-5).get(), -5);
    assert!(Gp::new(-1) < Gp::new(0));
}

#[test]
fn gp_checked_arithmetic_reports_overflow_instead_of_wrapping() {
    let max = Gp::new(i64::MAX);
    let min = Gp::new(i64::MIN);
    assert_eq!(Gp::new(2).checked_add(Gp::new(3)), Some(Gp::new(5)));
    assert_eq!(max.checked_add(Gp::new(1)), None);
    assert_eq!(Gp::new(2).checked_sub(Gp::new(5)), Some(Gp::new(-3)));
    assert_eq!(min.checked_sub(Gp::new(1)), None);
    assert_eq!(max.checked_sub(Gp::new(-1)), None);
}

#[test]
fn gp_checked_multiplication_by_quantity() {
    assert_eq!(Gp::new(7).checked_mul_quantity(qty(3)), Some(Gp::new(21)));
    assert_eq!(Gp::new(-7).checked_mul_quantity(qty(3)), Some(Gp::new(-21)));
}

#[test]
fn gp_multiplication_succeeds_whenever_the_product_fits() {
    let beyond_i64 = i64::MAX as u64 + 1;
    // A quantity above i64::MAX is still valid if the product fits.
    assert_eq!(
        Gp::new(0).checked_mul_quantity(qty(u64::MAX)),
        Some(Gp::new(0))
    );
    assert_eq!(
        Gp::new(-1).checked_mul_quantity(qty(beyond_i64)),
        Some(Gp::new(i64::MIN))
    );
    assert_eq!(
        Gp::new(1).checked_mul_quantity(qty(i64::MAX as u64)),
        Some(Gp::new(i64::MAX))
    );
    assert_eq!(
        Gp::new(i64::MIN).checked_mul_quantity(qty(1)),
        Some(Gp::new(i64::MIN))
    );
}

#[test]
fn gp_multiplication_reports_genuine_overflow() {
    assert_eq!(Gp::new(2).checked_mul_quantity(qty(i64::MAX as u64)), None);
    assert_eq!(
        Gp::new(1).checked_mul_quantity(qty(i64::MAX as u64 + 1)),
        None
    );
    assert_eq!(
        Gp::new(-2).checked_mul_quantity(qty(i64::MAX as u64 + 1)),
        None
    );
    assert_eq!(Gp::new(i64::MAX).checked_mul_quantity(qty(u64::MAX)), None);
    assert_eq!(Gp::new(i64::MIN).checked_mul_quantity(qty(2)), None);
}

#[test]
fn price_converts_to_gp_unless_it_exceeds_i64() {
    assert_eq!(Gp::try_from(Price(0)), Ok(Gp::new(0)));
    assert_eq!(Gp::try_from(Price(i64::MAX as u64)), Ok(Gp::new(i64::MAX)));
    assert_eq!(
        Gp::try_from(Price(i64::MAX as u64 + 1)),
        Err(DomainError::OutOfRange)
    );
}

#[test]
fn gp_converts_to_price_unless_negative() {
    assert_eq!(Price::try_from(Gp::new(0)), Ok(Price(0)));
    assert_eq!(
        Price::try_from(Gp::new(i64::MAX)),
        Ok(Price(i64::MAX as u64))
    );
    assert_eq!(
        Price::try_from(Gp::new(-1)),
        Err(DomainError::NegativeValue)
    );
    assert_eq!(
        Price::try_from(Gp::new(i64::MIN)),
        Err(DomainError::NegativeValue)
    );
}

#[test]
fn unix_seconds_rejects_negative_values() {
    assert_eq!(UnixSeconds::try_from(0_i64), Ok(UnixSeconds(0)));
    assert_eq!(
        UnixSeconds::try_from(1_794_623_592_i64),
        Ok(UnixSeconds(1_794_623_592))
    );
    assert_eq!(
        UnixSeconds::try_from(-1_i64),
        Err(DomainError::NegativeValue)
    );
}

#[test]
fn average_price_keeps_the_exact_reported_decimal() {
    // 227.22 GP is stored as 22,722 hundredths, with no floating point.
    let average = AveragePrice { hundredths: 22_722 };
    assert_eq!(average.hundredths, 22_722);
    assert!(average < AveragePrice { hundredths: 22_723 });
}

#[test]
fn identifiers_and_times_order_by_value() {
    use std::collections::BTreeSet;
    let items: BTreeSet<_> = [ItemId(4151), ItemId(2), ItemId(4151)].into();
    assert_eq!(
        items.into_iter().collect::<Vec<_>>(),
        [ItemId(2), ItemId(4151)]
    );
    assert!(UnixSeconds(1) < UnixSeconds(2));
}

#[test]
fn identifiers_and_times_hash_by_value() {
    use std::collections::HashSet;
    let items: HashSet<_> = [ItemId(4151), ItemId(2), ItemId(4151)].into();
    assert_eq!(items.len(), 2);
    let times: HashSet<_> = [UnixSeconds(5), UnixSeconds(5)].into();
    assert_eq!(times.len(), 1);
}

#[test]
fn errors_have_readable_messages() {
    assert_eq!(
        DomainError::ZeroQuantity.to_string(),
        "quantity must be at least one"
    );
    assert_eq!(
        DomainError::NegativeValue.to_string(),
        "value must not be negative"
    );
    assert_eq!(
        DomainError::OutOfRange.to_string(),
        "value is too large for the target type"
    );
}
