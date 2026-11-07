//! ranks: player stats and ranks for csrs. Points for kills, headshots,
//! assists, MVPs, bomb plants and defuses, hostage rescues and round wins (or
//! an ELO rating for kills), penalties for teamkills and suicides; rank names
//! from point thresholds, rank-up announcements, an optional scoreboard clan
//! tag; `!rank`, `!top`, `!stats <player>`, a Ranks tile in the Me section of
//! `!menu`, and admin actions to reset (a player, a scope, everyone), export
//! and import.
//!
//! It is also the shared player-stats layer: other plugins (modes with their
//! own ratings or scores) call its exports (`exports.rs`) instead of keeping
//! their own store. The storage and scoring live in `stats.rs` alone.
//!
//! Developed with inspiration from RankMe by lok1 (Kento edition by Kento /
//! rogeraabbccdd, SourceMod), K4-System by K4ryuu (KitsuneLab, GPL-3.0) and
//! cs2-ranks by partiusfabaa; no code was copied from them. See README.md.

use csrs::prelude::*;

mod actions;
mod config;
mod exports;
mod game;
mod stats;
mod text;

#[cfg(test)]
mod tests;

plugin! {
    name: "Ranks",
    author: "csrs",
    description: "Player stats and ranks: points (or ELO), rank names, !rank, !top, !stats",
}

permissions! {
    "ranks.use" => { default: true, description: "See your rank, the top list and players' stats (!rank, !top, !stats)" },
    "ranks.admin" => { default: op, description: "Reset, export and import stats (!ranks_reset, !ranks_resetscope, !ranks_resetall, !ranks_export, !ranks_import)" },
}

/// kv key: the save timer (timers survive reloads, so the old one is replaced).
const K_TIMER: &str = "save_timer";

fn start_timer(ctx: &Ctx) {
    if let Some(old) = ctx.kv().get::<TimerId>(K_TIMER) {
        ctx.cancel(old);
        ctx.kv().remove(K_TIMER);
    }
    let secs = config::cfg().save_every_secs;
    if secs == 0 {
        return;
    }
    match ctx.schedule_every(Duration::from_secs(secs as u64), "ranks_flush", &()) {
        Ok(id) => {
            if let Err(e) = ctx.kv().set(K_TIMER, &id) {
                warn!("ranks: save timer: {}", e.message());
            }
        }
        Err(e) => warn!("ranks: save timer: {}", e.message()),
    }
}

#[on_load]
fn load(ctx: &mut Ctx) {
    colors::set_prefix("{gold}[Ranks]{default}");
    stats::clear_memory();
    game::clear_memory();
    config::reload(ctx);
    start_timer(ctx);
    // Players already here (loaded or reloaded mid-game).
    let scope = stats::current_scope(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        stats::touch(ctx, &scope, p.steamid(), &p.name());
        game::apply_tag(ctx, p);
    }
}

#[on_unload]
fn unload(ctx: &mut Ctx) {
    // Plugin memory goes with the reload: save what changed (the store is ours,
    // so this is fine on shutdown too).
    game::save(ctx);
}

#[on_server_stopping]
fn stopping(ctx: &mut Ctx) {
    game::save(ctx);
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, _changed: Vec<String>) {
    // A new scope or new rules: write what was counted under the old ones first.
    game::save(ctx);
    let before = config::cfg();
    config::reload(ctx);
    let after = config::cfg();
    game::invalidate();
    if after.save_every_secs != before.save_every_secs {
        start_timer(ctx);
    }
    let new_scope = after.scope != before.scope || after.scope_name != before.scope_name;
    if new_scope {
        let scope = stats::current_scope(ctx);
        for p in ctx.players().filter(|p| !p.is_bot()) {
            stats::touch(ctx, &scope, p.steamid(), &p.name());
        }
    }
    if new_scope || after.clan_tag != before.clan_tag || after.ranks != before.ranks || after.min_kills != before.min_kills {
        for p in ctx.players().filter(|p| !p.is_bot()) {
            game::apply_tag(ctx, p);
        }
    }
}
