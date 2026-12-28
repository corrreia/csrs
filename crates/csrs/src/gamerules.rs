//! The game rules of the running map (`CCSGameRules`: warmup, freeze time,
//! phases, rounds played, the planted bomb...) and the numbers the game uses
//! for round ends and game phases.
//!
//! ```ignore
//! use csrs::gamerules::{self, round_end};
//!
//! #[event]
//! fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
//!     if ev.reason() == round_end::GAME_COMMENCING || gamerules::in_warmup(ctx) {
//!         return;
//!     }
//!     let played = gamerules::game_rules(ctx).map_or(0, |r| r.total_rounds_played());
//! }
//! ```

use crate::Ctx;
use crate::schema::{CCSGameRules, CCSGameRulesProxy, EntityClass};

/// The game rules' proxy entity class.
pub const PROXY_CLASS: &str = "cs_gamerules";

/// The game rules object, while a map is running.
pub fn game_rules(ctx: &Ctx) -> Option<CCSGameRules> {
    let proxy = ctx.entities_by_class(PROXY_CLASS).into_iter().next()?;
    // SAFETY: "cs_gamerules" entities are CCSGameRulesProxy.
    unsafe { CCSGameRulesProxy::from_entity(proxy) }.game_rules()
}

/// Whether the round never ends by itself: a mode with respawns turned the win
/// conditions off and gave it the longest round time (60 minutes). What waits
/// for the end of the round would wait forever.
pub fn endless_round(ctx: &Ctx) -> bool {
    let value = |name: &str| ctx.convar_as::<f32>(name).unwrap_or(0.0);
    value("mp_ignore_round_win_conditions") != 0.0 && value("mp_roundtime") >= 60.0
}

/// The warmup is running.
pub fn in_warmup(ctx: &Ctx) -> bool {
    game_rules(ctx).is_some_and(|r| r.warmup_period())
}

/// The freeze time at the start of a round is running.
pub fn in_freeze_time(ctx: &Ctx) -> bool {
    game_rules(ctx).is_some_and(|r| r.freeze_period())
}

/// `round_end`'s `reason` (`events::EventRoundEnd::reason`), as the game numbers them.
pub mod round_end {
    pub const TARGET_BOMBED: i32 = 1;
    pub const BOMB_DEFUSED: i32 = 7;
    pub const CTS_WIN: i32 = 8;
    pub const TERRORISTS_WIN: i32 = 9;
    pub const DRAW: i32 = 10;
    pub const HOSTAGES_RESCUED: i32 = 11;
    pub const TARGET_SAVED: i32 = 12;
    pub const HOSTAGES_NOT_RESCUED: i32 = 13;
    /// The round restarted because the game is starting (`mp_restartgame`, the
    /// first players joining, the end of the warmup): no one won.
    pub const GAME_COMMENCING: i32 = 16;
    pub const TERRORISTS_SURRENDER: i32 = 17;
    pub const CTS_SURRENDER: i32 = 18;

    /// The reason a side's plain win is reported with.
    pub fn win_of(side: crate::Side) -> i32 {
        match side {
            crate::Side::T => TERRORISTS_WIN,
            crate::Side::Ct => CTS_WIN,
        }
    }
}

/// `CCSGameRules::game_phase` values.
pub mod phase {
    pub const WARMUP_ROUND: i32 = 0;
    pub const PLAYING_STANDARD: i32 = 1;
    pub const PLAYING_FIRST_HALF: i32 = 2;
    pub const PLAYING_SECOND_HALF: i32 = 3;
    pub const HALFTIME: i32 = 4;
    pub const MATCH_ENDED: i32 = 5;
}
