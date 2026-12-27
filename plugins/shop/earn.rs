//! What earns credits, and the kill effect players wear.

use csrs::prelude::*;

use crate::config::{Kind, Settings};
use crate::{change, owned, wearing};

/// How long a kill effect's text stays, and how far above the victim's feet.
const TEXT_SECS: f32 = 1.5;
const TEXT_HEIGHT: f32 = 75.0;
/// The flash on the killer's screen: barely a tint.
const FLASH_ALPHA: u8 = 50;
const FLASH_SECS: f32 = 0.35;
const TIMER: &str = "minute_timer";

/// People on a team (bots aren't people).
fn playing(ctx: &Ctx) -> Vec<Player> {
    ctx.players().filter(|p| !p.is_bot() && p.side().is_some()).collect()
}

/// Credits for playing, if enough people are.
fn earn(ctx: &Ctx, p: Player, amount: i64, settings: &Settings) {
    if amount <= 0 || p.is_bot() || !p.has_permission("shop.use") || playing(ctx).len() < settings.min_players as usize {
        return;
    }
    if let Err(e) = change(ctx, p.steamid(), amount) {
        warn!("{amount} credits for {}: {}", p.steamid(), e.message());
    }
}

#[event]
fn died(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    let (Some(killer), Some(victim)) = (ev.attacker(), ev.userid()) else { return };
    if killer == victim || killer.side() == victim.side() {
        return;
    }
    let settings = ctx.config_or_default::<Settings>();
    let mut amount = 0;
    if settings.bots_count || !victim.is_bot() {
        amount = settings.credits_kill + if ev.headshot() { settings.credits_headshot } else { 0 };
        earn(ctx, killer, amount, &settings);
    }
    if killer.is_bot() {
        return;
    }
    let Some(color) = wearing(&settings, &owned(ctx, killer.steamid()).effect, Kind::Effect).map(|i| i.color()) else { return };
    fx::fade(killer, color.alpha(FLASH_ALPHA), FLASH_SECS);
    if let Some(at) = victim.pawn().and_then(|p| p.origin()) {
        let text = if amount > 0 { format!("+{amount}") } else { "X".into() };
        if let Some(e) = fx::text_at(ctx, at + Vector::new(0.0, 0.0, TEXT_HEIGHT), &text, TEXT_SECS) {
            // SAFETY: `text_at` makes a point_worldtext.
            unsafe { schema::CPointWorldText::from_entity(e) }.set_color(color);
        }
    }
}

#[event]
fn round_over(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    let settings = ctx.config_or_default::<Settings>();
    let winner = Team::from_num(ev.winner() as u8);
    for p in playing(ctx).into_iter().filter(|p| p.team() == winner) {
        earn(ctx, p, settings.credits_round_win, &settings);
    }
}

#[on_load]
fn start(ctx: &mut Ctx) -> Result<()> {
    ctx.ensure_timer(TIMER, || ctx.schedule_every(Duration::from_secs(60), "minute", &()))?;
    Ok(())
}

#[handler]
fn minute(ctx: &mut Ctx) {
    let settings = ctx.config_or_default::<Settings>();
    for p in playing(ctx) {
        earn(ctx, p, settings.credits_minute, &settings);
    }
}
