//! The default daily NPC policy (s07 3.10, 8.2-8.6; ARCHITECTURE.md 9.5 items 3 and 4).

pub mod background;
pub mod choose;
pub mod menu;
pub mod planner;
pub mod queue;
pub mod schedule;

#[cfg(test)]
mod toy;
