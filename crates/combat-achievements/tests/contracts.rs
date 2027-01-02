//! The public contract of `combat-achievements`.

use combat_achievements::{Catalogue, CombatTier, TierAssessment};

#[test]
fn a_caller_can_resolve_ids_against_its_own_catalogue() {
    let catalogue = Catalogue::from_tiers(&[
        (CombatTier::Easy, &[3, 7]),
        (CombatTier::Elite, &[640]),
        // A repeated ID keeps the last tier given.
        (CombatTier::Master, &[7]),
    ]);

    let assessment = catalogue.assess(&[9999, 640, 7, 8]);

    assert_eq!(catalogue.task_count(), 3);
    assert_eq!(catalogue.tier_of(7), Some(CombatTier::Master));
    assert_eq!(assessment.unresolved_ids, [8, 9999]);
    assert_eq!(assessment.resolved_count(), 2);
    assert_eq!(assessment.points(), 5 + 4);
    assert!(!assessment.points_are_exact());
}

#[test]
fn every_tier_is_reported_easiest_first_even_when_empty() {
    let assessment = Catalogue::from_tiers(&[(CombatTier::Hard, &[1, 2])]).assess(&[2]);

    let tiers: Vec<CombatTier> = assessment.tiers.iter().map(|row| row.tier).collect();
    assert_eq!(tiers, CombatTier::ALL);
    assert_eq!(
        assessment.tiers[2],
        TierAssessment {
            tier: CombatTier::Hard,
            completed: 1,
            catalogue_tasks: 2,
        }
    );
    assert_eq!(assessment.tiers[2].remaining(), 1);
    assert_eq!(assessment.tiers[0].remaining(), 0);
}

#[test]
fn the_embedded_catalogue_lists_655_tasks_worth_2697_points() {
    let catalogue = Catalogue::embedded();
    let every_id: Vec<u16> = (0..=654).collect();

    let assessment = catalogue.assess(&every_id);

    assert_eq!(catalogue.task_count(), 655);
    assert_eq!(catalogue.highest_id(), Some(654));
    assert!(assessment.points_are_exact());
    assert_eq!(assessment.points(), 2697);
    assert!(assessment.tiers.iter().all(|tier| tier.remaining() == 0));
}
