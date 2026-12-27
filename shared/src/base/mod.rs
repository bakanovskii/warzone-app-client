pub mod balance;
pub mod bank;
pub mod capacity;
pub mod construction;
pub mod entity_guid;
pub mod entity_state;
pub mod expansions;
pub(crate) mod home;
pub mod inventory;
pub mod lifecycle;
pub mod obstacles;
pub mod pricing;
pub mod production;
pub mod research;
pub mod resource_speedup;
pub mod reward_effects;
pub mod shop;
pub mod truce;
pub mod unit_recovery;
pub mod upgrades;
pub mod workshop;
pub mod zombies;

#[cfg(test)]
mod validation_performance_tests;
