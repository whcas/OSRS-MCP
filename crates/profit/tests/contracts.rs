//! Public contract tests for deterministic profit calculations, through the
//! crate API only.

use osrs_types::{Gp, Price, Quantity};
use profit::{
    BasisPoints, FeePolicy, FeeRate, FeeRateError, Line, ProfitError, Transaction, evaluate,
};

const fn gp(amount: i64) -> Gp {
    Gp::new(amount)
}

#[expect(clippy::unwrap_used, reason = "fixture count is known to be positive")]
fn qty(count: u64) -> Quantity {
    Quantity::new(count).unwrap()
}

#[expect(
    clippy::unwrap_used,
    reason = "fixture rate is known to be within 100%"
)]
fn rate(basis_points: u32) -> FeeRate {
    FeeRate::from_basis_points(basis_points).unwrap()
}

fn percent_of_sale(basis_points: u32, cap_per_unit: Option<u64>) -> FeePolicy {
    FeePolicy::PercentOfSale {
        rate: rate(basis_points),
        cap_per_unit: cap_per_unit.map(Price),
    }
}

/// An illustrative 2% policy used to exercise the arithmetic. It is a test
/// input only, not a claim about any world's fee rules.
fn two_percent() -> FeePolicy {
    percent_of_sale(200, None)
}

fn trade(buy: u64, sell: u64, count: u64, fees: FeePolicy) -> Transaction {
    Transaction::trade(Some(Price(buy)), Some(Price(sell)), qty(count), fees)
}

#[test]
fn worked_trade_with_percentage_fee() {
    // Buy 100 at 1,000 = 100,000. Sell 100 at 1,100 = 110,000.
    // Fee per unit = floor(1,100 * 2%) = 22, so 2,200 in total.
    // Net = 110,000 - 100,000 - 2,200 = 7,800, which is 7.8% = 780 bp.
    let outcome = evaluate(&trade(1_000, 1_100, 100, two_percent())).unwrap();
    assert_eq!(outcome.acquisition_cost, gp(100_000));
    assert_eq!(outcome.gross_revenue, gp(110_000));
    assert_eq!(outcome.gross_profit, gp(10_000));
    assert_eq!(outcome.fees, Some(gp(2_200)));
    assert_eq!(outcome.net_profit, Some(gp(7_800)));
    assert_eq!(outcome.roi.map(BasisPoints::get), Some(780));
}

#[test]
fn worked_hardcore_trade_with_an_explicit_zero_fee_policy() {
    // Maintainer-verified: no GE fee on Hardcore Main Worlds, asserted by the
    // caller with `NoFees`. Buy 100 at 1,000; sell 100 at 1,100.
    // Net = 110,000 - 100,000 = 10,000, which is 10% = 1,000 bp.
    let outcome = evaluate(&trade(1_000, 1_100, 100, FeePolicy::NoFees)).unwrap();
    assert_eq!(outcome.fees, Some(gp(0)));
    assert_eq!(outcome.net_profit, Some(gp(10_000)));
    assert_eq!(outcome.roi.map(BasisPoints::get), Some(1_000));
}

#[test]
fn worked_multi_input_recipe() {
    // Inputs: 2 x A at 300, 1 x B at 250, 1 x C valued at 0 by the
    // caller (for example, an item already owned whose opportunity cost the
    // caller chooses to ignore).
    // Cost = 600 + 250 + 0 = 850.
    // Outputs: 3 x D at 400 (1,200) and 1 x E at 99 (99) = 1,299.
    // Fees at 2% floored per unit: D 8 each = 24, E floor(1.98) = 1 -> 25.
    // Net = 1,299 - 850 - 25 = 424. ROI = 424 * 10,000 / 850 = 4,988 bp.
    let recipe = Transaction::recipe(
        vec![
            Line::priced(Price(300), qty(2)),
            Line::priced(Price(250), qty(1)),
            Line::priced(Price(0), qty(1)),
        ],
        vec![
            Line::priced(Price(400), qty(3)),
            Line::priced(Price(99), qty(1)),
        ],
        two_percent(),
    );
    let outcome = evaluate(&recipe).unwrap();
    assert_eq!(outcome.acquisition_cost, gp(850));
    assert_eq!(outcome.gross_revenue, gp(1_299));
    assert_eq!(outcome.fees, Some(gp(25)));
    assert_eq!(outcome.net_profit, Some(gp(424)));
    assert_eq!(outcome.roi.map(BasisPoints::get), Some(4_988));
}

#[test]
fn loss_is_negative() {
    // Buy 3 at 1,000; sell 3 at 900, no fees: net -300 on cost 3,000 = -10%.
    let outcome = evaluate(&trade(1_000, 900, 3, FeePolicy::NoFees)).unwrap();
    assert_eq!(outcome.gross_profit, gp(-300));
    assert_eq!(outcome.net_profit, Some(gp(-300)));
    assert_eq!(outcome.roi.map(BasisPoints::get), Some(-1_000));
}

#[test]
fn roi_truncates_toward_zero_for_non_exact_ratios() {
    // Net +1 on cost 3 is 3,333.33 bp; net -1 on cost 3 is -3,333.33 bp.
    let roi = |sell| evaluate(&trade(3, sell, 1, FeePolicy::NoFees)).unwrap().roi;
    assert_eq!(roi(4).map(BasisPoints::get), Some(3_333));
    assert_eq!(roi(2).map(BasisPoints::get), Some(-3_333));
}

#[test]
fn break_even_has_zero_profit_and_zero_roi() {
    let outcome = evaluate(&trade(500, 500, 10, FeePolicy::NoFees)).unwrap();
    assert_eq!(outcome.net_profit, Some(gp(0)));
    assert_eq!(outcome.roi.map(BasisPoints::get), Some(0));
}

#[test]
fn fee_rounds_down_to_zero_for_low_priced_items() {
    // 2% of 49 is 0.98, floored to 0 per unit.
    let outcome = evaluate(&trade(10, 49, 1_000, two_percent())).unwrap();
    assert_eq!(outcome.fees, Some(gp(0)));
}

/// The standard-world Grand Exchange rule as documented on the OSRS Wiki:
/// 2%, rounded down per item, capped at 5,000,000 GP per item. Expressed as
/// an explicit policy value in tests only; this module hardcodes no world.
fn standard_world_tax() -> FeePolicy {
    percent_of_sale(200, Some(5_000_000))
}

#[expect(clippy::unwrap_used, reason = "fixture policy always yields a fee")]
fn fees_for_one_unit_sold_at(price: u64, policy: FeePolicy) -> Gp {
    evaluate(&trade(0, price, 1, policy)).unwrap().fees.unwrap()
}

#[test]
fn rounding_boundary_between_49_and_50_gp() {
    // 2% of 49 is 0.98 and floors to 0; 2% of 50 is exactly 1.
    assert_eq!(fees_for_one_unit_sold_at(49, standard_world_tax()), gp(0));
    assert_eq!(fees_for_one_unit_sold_at(50, standard_world_tax()), gp(1));
    // The next boundary: 2% of 99 is 1.98 -> 1, and of 100 is exactly 2.
    assert_eq!(fees_for_one_unit_sold_at(99, standard_world_tax()), gp(1));
    assert_eq!(fees_for_one_unit_sold_at(100, standard_world_tax()), gp(2));
}

#[test]
fn fee_is_rounded_per_unit_before_multiplying_by_quantity() {
    // 49 GP each: every unit floors to 0, so selling 1,000 of them is
    // untaxed. Rounding the 49,000 total instead would give 980.
    let outcome = evaluate(&trade(0, 49, 1_000, standard_world_tax())).unwrap();
    assert_eq!(outcome.fees, Some(gp(0)));

    // 149 GP each: floor(2.98) = 2 per unit, so 3 units pay 6. Rounding
    // the 447 total instead would give floor(8.94) = 8.
    let outcome = evaluate(&trade(0, 149, 3, standard_world_tax())).unwrap();
    assert_eq!(outcome.fees, Some(gp(6)));
}

#[test]
fn five_million_cap_boundary_at_the_per_item_fee() {
    // 2% reaches exactly 5,000,000 at a 250,000,000 sale price.
    assert_eq!(
        fees_for_one_unit_sold_at(249_999_999, standard_world_tax()),
        gp(4_999_999)
    );
    assert_eq!(
        fees_for_one_unit_sold_at(250_000_000, standard_world_tax()),
        gp(5_000_000)
    );
    // Above that the cap binds.
    assert_eq!(
        fees_for_one_unit_sold_at(250_000_001, standard_world_tax()),
        gp(5_000_000)
    );
    assert_eq!(
        fees_for_one_unit_sold_at(2_000_000_000, standard_world_tax()),
        gp(5_000_000)
    );
}

#[test]
fn the_cap_applies_per_item_not_per_sale() {
    // Three items at 500,000,000: each is capped at 5,000,000, so 15,000,000.
    let outcome = evaluate(&trade(0, 500_000_000, 3, standard_world_tax())).unwrap();
    assert_eq!(outcome.fees, Some(gp(15_000_000)));
    assert_eq!(outcome.net_profit, Some(gp(1_485_000_000)));
}

#[test]
fn hardcore_zero_fee_policy_charges_nothing_where_standard_tax_would() {
    // Same high-value sale under both explicit policies: the standard-world
    // policy takes the capped 5,000,000 per item, the Hardcore assertion
    // takes nothing and leaves the whole sale as profit.
    let standard = evaluate(&trade(0, 500_000_000, 2, standard_world_tax())).unwrap();
    assert_eq!(standard.fees, Some(gp(10_000_000)));

    let hardcore = evaluate(&trade(0, 500_000_000, 2, FeePolicy::NoFees)).unwrap();
    assert_eq!(hardcore.fees, Some(gp(0)));
    assert_eq!(hardcore.net_profit, Some(gp(1_000_000_000)));

    // Low-priced items that the standard rule rounds to zero anyway.
    let hardcore = evaluate(&trade(0, 50, 7, FeePolicy::NoFees)).unwrap();
    assert_eq!(hardcore.fees, Some(gp(0)));
}

#[test]
fn fee_cap_limits_the_per_unit_fee() {
    let capped = percent_of_sale(200, Some(5));
    // 2% of 1,000 = 20, capped to 5 per unit, times 4 units.
    let outcome = evaluate(&trade(0, 1_000, 4, capped)).unwrap();
    assert_eq!(outcome.fees, Some(gp(20)));
}

#[test]
fn a_cap_above_the_computed_fee_does_not_bind() {
    let capped = percent_of_sale(200, Some(1_000));
    // 2% of 1,000 = 20 per unit, well under the cap of 1,000.
    let outcome = evaluate(&trade(0, 1_000, 4, capped)).unwrap();
    assert_eq!(outcome.fees, Some(gp(80)));
}

#[test]
fn a_zero_cap_removes_the_fee_without_making_it_unknown() {
    let zero_cap = percent_of_sale(200, Some(0));
    let outcome = evaluate(&trade(0, 1_000, 4, zero_cap)).unwrap();
    assert_eq!(outcome.fees, Some(gp(0)));
    assert_eq!(outcome.net_profit, Some(gp(4_000)));
}

#[test]
fn unknown_fee_policy_leaves_fees_net_and_roi_unknown() {
    let outcome = evaluate(&trade(1_000, 1_100, 10, FeePolicy::Unknown)).unwrap();
    assert_eq!(outcome.gross_profit, gp(1_000));
    assert_eq!(outcome.fees, None);
    assert_eq!(outcome.net_profit, None);
    assert_eq!(outcome.roi, None);
}

#[test]
fn no_fees_is_known_zero_not_unknown() {
    let outcome = evaluate(&trade(1_000, 1_100, 10, FeePolicy::NoFees)).unwrap();
    assert_eq!(outcome.fees, Some(gp(0)));
    assert_eq!(outcome.net_profit, Some(gp(1_000)));
}

#[test]
fn zero_cost_leaves_roi_undefined() {
    let outcome = evaluate(&trade(0, 100, 5, FeePolicy::NoFees)).unwrap();
    assert_eq!(outcome.acquisition_cost, gp(0));
    assert_eq!(outcome.net_profit, Some(gp(500)));
    assert_eq!(outcome.roi, None);
}

#[test]
fn missing_price_is_an_error_not_zero() {
    let missing_sell = Transaction::trade(Some(Price(10)), None, qty(1), FeePolicy::NoFees);
    assert_eq!(evaluate(&missing_sell), Err(ProfitError::MissingPrice));
    let missing_input = Transaction::recipe(
        vec![Line::unpriced(qty(1))],
        vec![Line::priced(Price(1), qty(1))],
        FeePolicy::NoFees,
    );
    assert_eq!(evaluate(&missing_input), Err(ProfitError::MissingPrice));
}

#[test]
fn a_price_above_i64_max_is_reported_as_overflow_not_wrapped() {
    let too_large = u64::try_from(i64::MAX).unwrap() + 1;
    assert_eq!(
        evaluate(&trade(too_large, 1, 1, FeePolicy::NoFees)),
        Err(ProfitError::Overflow)
    );
    assert_eq!(
        evaluate(&trade(1, too_large, 1, standard_world_tax())),
        Err(ProfitError::Overflow)
    );
    assert_eq!(
        evaluate(&trade(1, u64::MAX, 1, FeePolicy::Unknown)),
        Err(ProfitError::Overflow)
    );
}

#[test]
fn empty_input_or_output_sets_are_rejected() {
    let line = Line::priced(Price(1), qty(1));
    let no_inputs = Transaction::recipe(vec![], vec![line], FeePolicy::NoFees);
    assert_eq!(evaluate(&no_inputs), Err(ProfitError::NoInputs));
    let no_outputs = Transaction::recipe(vec![line], vec![], FeePolicy::NoFees);
    assert_eq!(evaluate(&no_outputs), Err(ProfitError::NoOutputs));
}

#[test]
fn fee_rate_accepts_zero_through_one_hundred_percent() {
    assert_eq!(
        FeeRate::from_basis_points(0).map(FeeRate::basis_points),
        Ok(0)
    );
    assert_eq!(
        FeeRate::from_basis_points(200).map(FeeRate::basis_points),
        Ok(200)
    );
    assert_eq!(
        FeeRate::from_basis_points(10_000).map(FeeRate::basis_points),
        Ok(10_000)
    );
}

#[test]
fn fee_rate_rejects_more_than_one_hundred_percent() {
    for basis_points in [10_001, u32::MAX] {
        assert_eq!(
            FeeRate::from_basis_points(basis_points),
            Err(FeeRateError::AboveFullRate)
        );
    }
}

#[test]
fn a_zero_rate_charges_nothing_but_is_still_a_known_fee() {
    let outcome = evaluate(&trade(0, 1_000, 4, percent_of_sale(0, None))).unwrap();
    assert_eq!(outcome.fees, Some(gp(0)));
    assert_eq!(outcome.net_profit, Some(gp(4_000)));
}

#[test]
fn a_cap_too_large_for_gp_never_binds() {
    let uncapped = evaluate(&trade(0, 1_000, 4, two_percent())).unwrap();
    let huge_cap = evaluate(&trade(0, 1_000, 4, percent_of_sale(200, Some(u64::MAX)))).unwrap();
    assert_eq!(huge_cap.fees, uncapped.fees);
}

#[test]
fn a_full_rate_fee_takes_the_whole_sale_price() {
    let all = percent_of_sale(10_000, None);
    let max = u64::try_from(i64::MAX).unwrap();
    let outcome = evaluate(&trade(0, max, 1, all)).unwrap();
    assert_eq!(outcome.fees, Some(gp(i64::MAX)));
    assert_eq!(outcome.net_profit, Some(gp(0)));
}

#[test]
fn overflow_is_reported_not_wrapped() {
    assert_eq!(
        evaluate(&trade(i64::MAX.unsigned_abs(), 1, 2, FeePolicy::NoFees)),
        Err(ProfitError::Overflow)
    );
    let huge_quantity = Quantity::new(u64::MAX).unwrap();
    let outcome = Transaction::trade(
        Some(Price(1)),
        Some(Price(1)),
        huge_quantity,
        FeePolicy::NoFees,
    );
    assert_eq!(evaluate(&outcome), Err(ProfitError::Overflow));
}

#[test]
fn a_huge_quantity_is_fine_when_the_product_fits() {
    // A quantity above i64::MAX is valid when the product fits, so a zero
    // price must not report overflow.
    let huge_quantity = Quantity::new(u64::MAX).unwrap();
    let free = Transaction::trade(
        Some(Price(0)),
        Some(Price(0)),
        huge_quantity,
        FeePolicy::NoFees,
    );
    let outcome = evaluate(&free).unwrap();
    assert_eq!(outcome.acquisition_cost, gp(0));
    assert_eq!(outcome.net_profit, Some(gp(0)));
}

#[test]
fn summing_lines_can_overflow() {
    let recipe = Transaction::recipe(
        vec![
            Line::priced(Price(i64::MAX.unsigned_abs()), qty(1)),
            Line::priced(Price(1), qty(1)),
        ],
        vec![Line::priced(Price(1), qty(1))],
        FeePolicy::NoFees,
    );
    assert_eq!(evaluate(&recipe), Err(ProfitError::Overflow));
}

#[test]
fn roi_is_exact_for_extreme_values() {
    let outcome = evaluate(&trade(1, i64::MAX.unsigned_abs(), 1, FeePolicy::NoFees)).unwrap();
    let expected = (i128::from(i64::MAX) - 1) * 10_000;
    assert_eq!(outcome.roi.map(BasisPoints::get), Some(expected));
}

#[test]
fn errors_have_readable_messages() {
    let messages = [
        (ProfitError::MissingPrice, "unit price is missing"),
        (ProfitError::NoInputs, "transaction has no inputs"),
        (ProfitError::NoOutputs, "transaction has no outputs"),
        (
            ProfitError::Overflow,
            "amount overflows a signed 64-bit GP value",
        ),
    ];
    for (error, message) in messages {
        assert_eq!(error.to_string(), message);
    }
    assert_eq!(
        FeeRateError::AboveFullRate.to_string(),
        "fee rate must be at most 10000 basis points"
    );
}
