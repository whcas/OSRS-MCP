//! Combat achievement tiers, points and the resolution of completed task IDs.
//!
//! Pure logic with no I/O. A completed task is recorded by its *game task ID*,
//! which is not a position in a tier's list: the catalogue maps IDs to tiers
//! and a task's points follow from its tier. IDs the catalogue does not list,
//! for example tasks the game added after the catalogue was taken, are kept as
//! unresolved. They are never dropped or guessed, and points computed without
//! them are a lower bound.

// Nested so that the task lists are visible to the catalogue only.
mod catalogue;

pub use catalogue::{Catalogue, CombatAssessment, CombatTier, TierAssessment};
