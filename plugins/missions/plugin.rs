//! Missions: a few goals a day, the same for everyone, paid in credits.
//!
//! The day picks `per_day` missions from the list in config.toml (the date is
//! the seed, so a restart picks the same). A player's progress is one record
//! per day (`d:<day>:<steamid>`), deleted after `keep_days`.
//!
//! The rewards are credits of the shop plugin (its `pay` export). Without it
//! missions still count, and what is owed is paid once it is there: a reward
//! is written down as owed first, and taken off only after the shop took it.

use csrs::action::Outcome;
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::ui::{self, Accent, Block, MenuEntry, Toast, Tone, Window};
use csrs::{time, weapons};
use shop_api::Pay;

mod api;
#[cfg(test)]
mod tests;

use api::{MISSION_DONE, MissionDone};

plugin! { name: "Missions", author: "csrs", description: "Daily missions paid in credits", chat_prefix: "{lime}[Missions]{default}" }

/// Missions settings.
#[derive(Serialize, Deserialize, Config)]
#[serde(default)]
struct Settings {
    /// How many missions a day has.
    per_day: u32,
    /// The hour a new day starts at (server time, 0 to 23).
    reset_hour: u32,
    /// Kills of bots count.
    bots_count: bool,
    /// Days a player's progress is kept.
    keep_days: u32,
    /// The missions days are made of. `goal` is one of: kill (with `weapon`,
    /// only that weapon's), headshot, assist, round_win, mvp, bomb_plant,
    /// bomb_defuse. `title` is shown instead of the built-in text when given.
    missions: Vec<Mission>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Goal {
    #[default]
    Kill,
    Headshot,
    Assist,
    RoundWin,
    Mvp,
    BombPlant,
    BombDefuse,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Mission {
    id: String,
    title: String,
    goal: Goal,
    weapon: String,
    count: u32,
    reward: i64,
}

impl Default for Settings {
    fn default() -> Self {
        let m = |id: &str, goal, weapon: &str, count, reward| Mission { id: id.into(), title: String::new(), goal, weapon: weapon.into(), count, reward };
        Settings {
            per_day: 3,
            reset_hour: 6,
            bots_count: false,
            keep_days: 7,
            missions: vec![
                m("kills", Goal::Kill, "", 25, 60),
                m("headshots", Goal::Headshot, "", 10, 60),
                m("assists", Goal::Assist, "", 8, 40),
                m("rounds", Goal::RoundWin, "", 10, 50),
                m("mvps", Goal::Mvp, "", 3, 60),
                m("plants", Goal::BombPlant, "", 3, 50),
                m("defuses", Goal::BombDefuse, "", 2, 70),
                m("knife", Goal::Kill, "knife", 1, 80),
                m("deagle", Goal::Kill, "deagle", 5, 70),
                m("awp", Goal::Kill, "awp", 8, 60),
            ],
        }
    }
}

/// A player's day: how far each mission is, by id.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Progress {
    counts: std::collections::BTreeMap<String, u32>,
}

impl Progress {
    fn of(&self, m: &Mission) -> u32 {
        self.counts.get(&m.id).copied().unwrap_or(0).min(m.count)
    }
}

const DAYS: &str = "d:";
const DAY_SECS: i64 = 86_400;
const HOUR_SECS: i64 = 3_600;

/// The day `days_ago` days before the current one, as `2026-01-31`.
fn day(settings: &Settings, days_ago: u32) -> String {
    time::at(time::unix_now() as i64 - i64::from(settings.reset_hour.min(23)) * HOUR_SECS - i64::from(days_ago) * DAY_SECS).date()
}

fn progress_key(day: &str, steamid: u64) -> String {
    format!("{DAYS}{day}:{steamid}")
}

/// A day's missions, in the order of the settings.
fn missions_of(settings: &Settings, day: &str) -> Vec<Mission> {
    let mut all: Vec<usize> = (0..settings.missions.len()).filter(|i| settings.missions[*i].count > 0).collect();
    let seed = day.bytes().fold(0u64, |n, b| n.wrapping_mul(131).wrapping_add(u64::from(b)));
    Rng::new(seed).shuffle(&mut all);
    all.truncate(settings.per_day as usize);
    all.sort_unstable();
    all.into_iter().map(|i| settings.missions[i].clone()).collect()
}

fn title(ctx: &Ctx, p: Player, m: &Mission) -> String {
    if !m.title.is_empty() {
        return m.title.clone();
    }
    let count = m.count.to_string();
    let weapon = weapons::find(&m.weapon).map_or(m.weapon.as_str(), |w| w.title);
    let key = match m.goal {
        Goal::Kill if m.weapon.is_empty() => "goal_kill",
        Goal::Kill => "goal_kill_with",
        Goal::Headshot => "goal_headshot",
        Goal::Assist => "goal_assist",
        Goal::RoundWin => "goal_round_win",
        Goal::Mvp => "goal_mvp",
        Goal::BombPlant => "goal_bomb_plant",
        Goal::BombDefuse => "goal_bomb_defuse",
    };
    ctx.t(Some(p), key, &[("count", &count), ("weapon", weapon)])
}

// --- progress -----------------------------------------------------------------

/// Something a player did: moves the missions of today it counts for.
fn did(ctx: &Ctx, p: Player, counts: impl Fn(&Mission) -> bool) {
    if p.is_bot() || p.steamid() == 0 {
        return;
    }
    let settings = ctx.config_or_default::<Settings>();
    let today = day(&settings, 0);
    let missions = missions_of(&settings, &today);
    if !missions.iter().any(&counts) {
        return;
    }
    let mut done = Vec::new();
    let saved = ctx.store().update(&progress_key(&today, p.steamid()), |progress: &mut Progress| {
        done.clear();
        for m in missions.iter().filter(|m| counts(m)) {
            if progress.of(m) == m.count {
                continue;
            }
            let n = progress.counts.entry(m.id.clone()).or_default();
            *n += 1;
            if *n >= m.count {
                done.push(m);
            }
        }
    });
    let progress = match saved {
        Ok(progress) => progress,
        Err(e) => return warn!("progress of {}: {}", p.steamid(), e.message()),
    };
    let all_done = missions.iter().all(|m| progress.of(m) == m.count);
    for (i, m) in done.iter().enumerate() {
        finished(ctx, p, m, all_done && i + 1 == done.len());
    }
    Missions::redraw(ctx, p);
}

fn finished(ctx: &Ctx, p: Player, m: &Mission, all_done: bool) {
    let title = title(ctx, p, m);
    if m.reward > 0 && let Err(e) = ctx.store().update(&owed_key(p.steamid()), |owed: &mut i64| *owed += m.reward) {
        warn!("reward of {}: {}", p.steamid(), e.message());
    }
    let paid = pay(ctx, p);
    let reward = m.reward.to_string();
    let key = if paid { "done" } else { "done_unpaid" };
    ctx.tell(p, key, &[("mission", &title), ("reward", &reward)]);
    if ui::enabled(p) {
        Toast::new(ctx.t(Some(p), "ui_done", &[])).text(&title).tone(Tone::Good).show(p);
    }
    if all_done {
        ctx.announce("all_done", &[("name", &p.name())]);
    }
    let signal = MissionDone { steamid: p.steamid(), mission: m.id.clone(), reward: m.reward, all_done };
    if let Err(e) = ctx.emit(MISSION_DONE, &signal) {
        warn!("signal {MISSION_DONE}: {}", e.message());
    }
}

fn owed_key(steamid: u64) -> String {
    format!("owed:{steamid}")
}

/// Pays what a player is owed; false if the shop isn't there to take it.
fn pay(ctx: &Ctx, p: Player) -> bool {
    let key = owed_key(p.steamid());
    let Some(owed) = ctx.store().get::<i64>(&key).filter(|n| *n > 0) else { return true };
    let paid = ctx.call::<_, i64>("shop", "pay", &Pay { steamid: p.steamid(), amount: owed }).is_ok();
    if paid {
        ctx.store().remove(&key);
    }
    paid
}

#[event]
fn died(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    let Some(victim) = ev.userid() else { return };
    if victim.is_bot() && !ctx.config_or_default::<Settings>().bots_count {
        return;
    }
    let enemy = |p: &Player| *p != victim && (p.side().is_none() || p.side() != victim.side());
    if let Some(killer) = ev.attacker().filter(enemy) {
        let (weapon, headshot) = (ev.weapon(), ev.headshot());
        did(ctx, killer, |m| match m.goal {
            Goal::Kill => m.weapon.is_empty() || with_weapon(&m.weapon, &weapon),
            Goal::Headshot => headshot,
            _ => false,
        });
    }
    if let Some(helper) = ev.assister().filter(enemy) {
        did(ctx, helper, |m| m.goal == Goal::Assist);
    }
}

/// Is the weapon an event names the one a mission asks for? Any knife is a knife.
fn with_weapon(wanted: &str, used: &str) -> bool {
    if weapons::is_knife(wanted) { weapons::is_knife(used) } else { weapons::same(wanted, used) }
}

#[event]
fn round_over(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    let winner = Team::from_num(ev.winner() as u8);
    for p in ctx.players().filter(|p| p.side().is_some() && p.team() == winner) {
        did(ctx, p, |m| m.goal == Goal::RoundWin);
    }
}

#[event]
fn best_player(ctx: &mut Ctx, ev: events::EventRoundMvp) {
    if let Some(p) = ev.userid() {
        did(ctx, p, |m| m.goal == Goal::Mvp);
    }
}

#[event]
fn planted(ctx: &mut Ctx, ev: events::EventBombPlanted) {
    if let Some(p) = ev.userid() {
        did(ctx, p, |m| m.goal == Goal::BombPlant);
    }
}

#[event]
fn defused(ctx: &mut Ctx, ev: events::EventBombDefused) {
    if let Some(p) = ev.userid() {
        did(ctx, p, |m| m.goal == Goal::BombDefuse);
    }
}

#[on_player_authorized]
fn joined(ctx: &mut Ctx, p: Player) {
    pay(ctx, p);
}

/// Forgets days older than `keep_days`.
#[on_map_start]
fn tidy(ctx: &mut Ctx) {
    let settings = ctx.config_or_default::<Settings>();
    // Dates written this way sort as text.
    let oldest = format!("{DAYS}{}", day(&settings, settings.keep_days.max(1)));
    for key in ctx.store().keys(DAYS).into_iter().filter(|k| *k < oldest) {
        ctx.store().remove(&key);
    }
}

// --- what players see -----------------------------------------------------------

#[derive(Default, Serialize, Deserialize)]
struct Missions;

#[screen]
impl Screen for Missions {
    fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
        let settings = ctx.config_or_default::<Settings>();
        let today = day(&settings, 0);
        let progress: Progress = ctx.store().get(&progress_key(&today, p.steamid())).unwrap_or_default();
        let mut window = Window::new(ctx.t(Some(p), "ui_title", &[])).subtitle(ctx.t(Some(p), "ui_subtitle", &[("hour", &settings.reset_hour.min(23).to_string())])).accent(Accent::Green);
        for m in missions_of(&settings, &today) {
            let n = progress.of(&m);
            let bar = Block::bar(title(ctx, p, &m), format!("{n} / {}", m.count), n as f32 * 100.0 / m.count as f32);
            let reward = Block::text(ctx.t(Some(p), if n == m.count { "ui_paid" } else { "ui_reward" }, &[("reward", &m.reward.to_string())]));
            window = window.blocks("gap-3 mb-3", [bar, reward]);
        }
        window
    }

    fn in_chat(&mut self, ctx: &Ctx, p: Player) {
        let settings = ctx.config_or_default::<Settings>();
        let today = day(&settings, 0);
        let progress: Progress = ctx.store().get(&progress_key(&today, p.steamid())).unwrap_or_default();
        for m in missions_of(&settings, &today) {
            let (n, count, reward) = (progress.of(&m).to_string(), m.count.to_string(), m.reward.to_string());
            ctx.tell(p, "line", &[("mission", &title(ctx, p, &m)), ("n", &n), ("count", &count), ("reward", &reward)]);
        }
    }
}

/// Today's missions and how far you are.
#[action(player_only, image = "i-mission_star", aliases = "quests")]
fn missions(ctx: &mut Ctx) -> Outcome {
    let p = ctx.caller().player_only();
    pay(ctx, p);
    if !Missions::toggle(ctx, p) {
        Missions.in_chat(ctx, p);
    }
    Outcome::ok("")
}

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    vec![MenuEntry::new(ctx.t(Some(p), "ui_title", &[]), Missions::opener()).id("missions").subtitle(ctx.t(Some(p), "ui_hub", &[])).section("me").icon("mission_star")]
}
