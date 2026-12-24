//! Combat achievement tiers, points and the resolution of completed task IDs.
//!
//! Pure logic with no I/O. A completed task is recorded by its *game task ID*,
//! which is not a position in a tier's list: the catalogue maps IDs to tiers
//! and a task's points follow from its tier. IDs the catalogue does not list,
//! for example tasks the game added after the catalogue was taken, are kept as
//! unresolved. They are never dropped or guessed, and points computed without
//! them are a lower bound.

mod tasks;

use std::collections::BTreeMap;

/// A combat achievement tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CombatTier {
    /// Easy, 1 point per task.
    Easy,
    /// Medium, 2 points per task.
    Medium,
    /// Hard, 3 points per task.
    Hard,
    /// Elite, 4 points per task.
    Elite,
    /// Master, 5 points per task.
    Master,
    /// Grandmaster, 6 points per task.
    Grandmaster,
}

impl CombatTier {
    /// Every tier, easiest first.
    pub const ALL: [Self; 6] = [
        Self::Easy,
        Self::Medium,
        Self::Hard,
        Self::Elite,
        Self::Master,
        Self::Grandmaster,
    ];

    /// Points one completed task of this tier is worth.
    #[must_use]
    pub const fn points(self) -> u32 {
        match self {
            Self::Easy => 1,
            Self::Medium => 2,
            Self::Hard => 3,
            Self::Elite => 4,
            Self::Master => 5,
            Self::Grandmaster => 6,
        }
    }
}

/// Which game task IDs exist, and in which tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalogue {
    tiers: BTreeMap<u16, CombatTier>,
}

impl Catalogue {
    /// The catalogue compiled into this crate. See the provenance notes in
    /// the `tasks` module for where it comes from and how far it was checked.
    #[must_use]
    pub fn embedded() -> Self {
        Self::from_tiers(&[
            (CombatTier::Easy, tasks::EASY),
            (CombatTier::Medium, tasks::MEDIUM),
            (CombatTier::Hard, tasks::HARD),
            (CombatTier::Elite, tasks::ELITE),
            (CombatTier::Master, tasks::MASTER),
            (CombatTier::Grandmaster, tasks::GRANDMASTER),
        ])
    }

    /// A catalogue of the given task IDs per tier. An ID listed twice keeps
    /// the last tier given.
    #[must_use]
    pub fn from_tiers(tiers: &[(CombatTier, &[u16])]) -> Self {
        let tiers = tiers
            .iter()
            .flat_map(|(tier, ids)| ids.iter().map(|id| (*id, *tier)))
            .collect();
        Self { tiers }
    }

    /// The tier of task `id`, or `None` if the catalogue does not list it.
    #[must_use]
    pub fn tier_of(&self, id: u16) -> Option<CombatTier> {
        self.tiers.get(&id).copied()
    }

    /// Tasks the catalogue lists.
    #[must_use]
    pub fn task_count(&self) -> usize {
        self.tiers.len()
    }

    /// Tasks the catalogue lists in `tier`.
    #[must_use]
    pub fn tier_task_count(&self, tier: CombatTier) -> usize {
        self.tiers
            .values()
            .filter(|listed| **listed == tier)
            .count()
    }

    /// The highest task ID the catalogue lists. IDs above it are newer than
    /// the catalogue, or invalid.
    #[must_use]
    pub fn highest_id(&self) -> Option<u16> {
        self.tiers.keys().next_back().copied()
    }

    /// Resolves `completed` task IDs, which must be distinct, against the
    /// catalogue.
    #[must_use]
    pub fn assess(&self, completed: &[u16]) -> CombatAssessment {
        let mut resolved: BTreeMap<CombatTier, usize> = BTreeMap::new();
        let mut unresolved = Vec::new();
        for id in completed {
            match self.tier_of(*id) {
                Some(tier) => *resolved.entry(tier).or_default() += 1,
                None => unresolved.push(*id),
            }
        }
        unresolved.sort_unstable();
        let tiers = CombatTier::ALL.map(|tier| TierAssessment {
            tier,
            completed: resolved.get(&tier).copied().unwrap_or(0),
            catalogue_tasks: self.tier_task_count(tier),
        });
        CombatAssessment {
            tiers,
            unresolved_ids: unresolved,
        }
    }
}

/// Resolved progress in one tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierAssessment {
    /// The tier.
    pub tier: CombatTier,
    /// Completed tasks of this tier that the catalogue lists.
    pub completed: usize,
    /// Tasks of this tier the catalogue lists. The game may have more.
    pub catalogue_tasks: usize,
}

impl TierAssessment {
    /// Catalogued tasks of this tier not completed. Tasks missing from the
    /// catalogue are not counted.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.catalogue_tasks.saturating_sub(self.completed)
    }
}

/// The result of resolving completed task IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombatAssessment {
    /// Progress per tier, easiest first.
    pub tiers: [TierAssessment; 6],
    /// Completed IDs the catalogue does not list, ascending.
    pub unresolved_ids: Vec<u16>,
}

impl CombatAssessment {
    /// Completed tasks the catalogue lists.
    #[must_use]
    pub fn resolved_count(&self) -> usize {
        self.tiers.iter().map(|tier| tier.completed).sum()
    }

    /// Points from the resolved tasks. A lower bound while
    /// [`unresolved_ids`](Self::unresolved_ids) is not empty.
    #[must_use]
    pub fn points(&self) -> u32 {
        self.tiers
            .iter()
            .map(|tier| tier.tier.points() * u32::try_from(tier.completed).unwrap_or(u32::MAX))
            .sum()
    }

    /// Whether [`points`](Self::points) covers every completed task.
    #[must_use]
    pub const fn points_are_exact(&self) -> bool {
        self.unresolved_ids.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IDs deliberately unlike positions: task 7 is the second easy task and
    /// 640 is above the range the first 640 tasks cover.
    fn synthetic() -> Catalogue {
        Catalogue::from_tiers(&[
            (CombatTier::Easy, &[3, 7]),
            (CombatTier::Medium, &[5, 640]),
            (CombatTier::Grandmaster, &[654]),
        ])
    }

    fn tier(assessment: &CombatAssessment, wanted: CombatTier) -> TierAssessment {
        assessment.tiers[CombatTier::ALL.iter().position(|t| *t == wanted).unwrap()]
    }

    #[test]
    fn a_task_counts_for_the_tier_of_its_game_id_not_its_position() {
        let assessment = synthetic().assess(&[7]);

        assert_eq!(tier(&assessment, CombatTier::Easy).completed, 1);
        assert_eq!(tier(&assessment, CombatTier::Medium).completed, 0);
        assert_eq!(assessment.points(), 1);
        // Position 1 of the medium list is ID 640: only IDs resolve.
        let assessment = synthetic().assess(&[1]);
        assert_eq!(assessment.unresolved_ids, [1]);
    }

    #[test]
    fn ids_above_639_resolve_and_score_by_tier() {
        let assessment = synthetic().assess(&[640, 654]);

        assert_eq!(tier(&assessment, CombatTier::Medium).completed, 1);
        assert_eq!(tier(&assessment, CombatTier::Grandmaster).completed, 1);
        assert_eq!(assessment.points(), 2 + 6);
        assert!(assessment.points_are_exact());
    }

    #[test]
    fn unresolved_ids_are_kept_and_make_the_points_a_lower_bound() {
        let assessment = synthetic().assess(&[700, 3, 655]);

        assert_eq!(assessment.unresolved_ids, [655, 700]);
        assert_eq!(assessment.resolved_count(), 1);
        assert_eq!(assessment.points(), 1);
        assert!(!assessment.points_are_exact());
    }

    #[test]
    fn no_completed_ids_is_zero_points_with_every_task_remaining() {
        let assessment = synthetic().assess(&[]);

        assert_eq!(assessment.points(), 0);
        assert_eq!(tier(&assessment, CombatTier::Easy).remaining(), 2);
        assert_eq!(tier(&assessment, CombatTier::Hard).remaining(), 0);
        assert!(assessment.points_are_exact());
    }

    #[test]
    fn catalogue_facts_come_from_the_given_tiers() {
        let catalogue = synthetic();

        assert_eq!(catalogue.task_count(), 5);
        assert_eq!(catalogue.highest_id(), Some(654));
        assert_eq!(catalogue.tier_of(5), Some(CombatTier::Medium));
        assert_eq!(catalogue.tier_of(6), None);
        assert_eq!(Catalogue::from_tiers(&[]).highest_id(), None);
    }

    #[test]
    fn tier_points_run_from_one_to_six() {
        let points: Vec<u32> = CombatTier::ALL.iter().map(|tier| tier.points()).collect();

        assert_eq!(points, [1, 2, 3, 4, 5, 6]);
    }

    mod embedded {
        use super::*;

        const LISTS: [&[u16]; 6] = [
            tasks::EASY,
            tasks::MEDIUM,
            tasks::HARD,
            tasks::ELITE,
            tasks::MASTER,
            tasks::GRANDMASTER,
        ];

        #[test]
        fn every_id_appears_once_and_each_list_is_ascending() {
            for list in LISTS {
                assert!(list.windows(2).all(|pair| pair[0] < pair[1]));
            }
            let total: usize = LISTS.iter().map(|list| list.len()).sum();
            assert_eq!(Catalogue::embedded().task_count(), total);
        }

        #[test]
        fn the_catalogue_covers_ids_above_639() {
            let catalogue = Catalogue::embedded();

            assert_eq!(catalogue.highest_id(), Some(654));
            assert!(catalogue.tier_of(640).is_some());
            assert!(catalogue.tier_of(655).is_none());
        }

        #[test]
        fn tier_sizes_and_total_points_are_those_of_the_checked_datasets() {
            let catalogue = Catalogue::embedded();
            let sizes: Vec<usize> = CombatTier::ALL
                .iter()
                .map(|tier| catalogue.tier_task_count(*tier))
                .collect();
            assert_eq!(sizes, [41, 64, 89, 166, 173, 122]);

            let every_id: Vec<u16> = (0..=654)
                .filter(|id| catalogue.tier_of(*id).is_some())
                .collect();
            assert_eq!(every_id.len(), 655);
            assert_eq!(catalogue.assess(&every_id).points(), 2697);
        }

        #[test]
        fn known_tasks_have_the_tier_the_datasets_give_them() {
            let catalogue = Catalogue::embedded();

            // "Noxious Foe" (first task) and "Abyssal Veteran".
            assert_eq!(catalogue.tier_of(0), Some(CombatTier::Easy));
            assert_eq!(catalogue.tier_of(2), Some(CombatTier::Elite));
        }
    }
}
