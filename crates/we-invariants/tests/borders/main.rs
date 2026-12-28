//! Invariants at the borders between the layers, one file for each border, on worlds so small that all of them
//! together take seconds. A test that fails here names the layer that broke the rule: that layer is mended.
//! What enters or leaves the world without a holder stands in `we_invariants::known`.
#![allow(clippy::unwrap_used)]

mod body_food;
mod common;
mod contracts_effects;
mod environ_fire_water;
mod laws_world;
mod mind_money;
mod planet_sky;
mod sim_people_things;
mod society_history;
mod world_places;
mod world_skips;
mod world_state;
mod world_time;
