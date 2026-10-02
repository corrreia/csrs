//! Building blocks other game modes need too, kept free of anything
//! retakes-specific so they can move into a shared library plugin: nothing in
//! here uses the rest of this plugin (no settings, state or translations).
//!
//! - [`rng`]: a seedable random generator.
//! - [`teams`]: waiting queue, T:CT ratio, balance, scramble, retakes rotation.
//! - [`spawns`]: spawn sets per map (TOML files), distribution, editor markers.
//! - [`loadout`]: round types, weapon allocation table, preferences, giving items.
//! - [`stats`]: session points (kills, assists, objectives, round wins), ranking.
//! - [`cfgfile`]: running a mode's enter/exit `.cfg` files.

// A library API: not every function is used by retakes itself.
#![allow(dead_code)]

pub mod cfgfile;
pub mod loadout;
pub mod rng;
pub mod spawns;
pub mod stats;
pub mod teams;
