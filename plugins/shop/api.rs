//! What shop shares with other plugins: the requests of its exports and its
//! signals. A plugin that depends on shop uses them as the crate `shop_api`:
//!
//! ```ignore
//! use shop_api::{Pay, TagChanged};
//!
//! let balance: i64 = ctx.call("shop", "pay", &Pay { steamid, amount: 50 })?;
//! let tag: String = ctx.call("shop", "tag", &steamid)?; // "" = none
//! ```
//!
//! Every field has a default: add fields, don't rename or remove them.

use serde::{Deserialize, Serialize};

/// `pay`: gives credits, or takes them (a negative amount). It answers the new
/// balance, and fails without changing anything when they don't have enough.
/// `balance` (a SteamID64) only asks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pay {
    pub steamid: u64,
    pub amount: i64,
}

/// The signal [`Bought`] comes with.
pub const BOUGHT: &str = "bought";

/// Someone bought an item (signal `bought`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bought {
    pub steamid: u64,
    pub item: String,
    pub price: i64,
}

/// The signal [`TagChanged`] comes with.
pub const TAG_CHANGED: &str = "tag_changed";

/// The chat tag a player wears changed (signal `tag_changed`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TagChanged {
    pub steamid: u64,
    /// With colour tags (`"{gold}[VIP]"`); "" = none.
    pub tag: String,
}
