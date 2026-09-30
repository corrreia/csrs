//! Parameter types of the admin actions (parsed the same on every surface, with
//! translated errors) and the dynamic lists offered by the UI: reasons, lengths,
//! the map pool with pictures, the running vote's options, records, groups and
//! plugins. List labels are translated for whoever reads the spec.

use csrs::action::{Choice, Param, ParamSpec, kind};
use csrs::prelude::*;

use crate::actions::{self, Subject, s, tr};
use crate::store::{self, Kind};
use crate::{config, groups, maps, server, util};

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Connected players: `@all`, `@ct`, `#slot`, a name, or the SteamID of a connected
/// player. Immune players are left out for player callers.
#[derive(Debug, Clone)]
pub struct Targets(pub Vec<Player>);

impl Param for Targets {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::PLAYERS.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        actions::targets(ctx, raw).map(Targets)
    }
}

/// Who a punishment is for: a SteamID (connected or not) or connected players.
#[derive(Debug, Clone)]
pub struct Subjects(pub Vec<Subject>);

impl Param for Subjects {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::STEAMID.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        if let Some(sid) = util::parse_steamid(raw) {
            return Ok(Subjects(vec![Subject::Offline(sid)]));
        }
        Ok(Subjects(actions::targets(ctx, raw)?.into_iter().map(Subject::Online).collect()))
    }
}

/// Exactly one player or SteamID.
#[derive(Debug, Clone, Copy)]
pub struct One(pub Subject);

impl One {
    /// Its SteamID (0 for bots).
    pub fn steamid(self) -> u64 {
        match self.0 {
            Subject::Online(p) => p.steamid(),
            Subject::Offline(sid) => sid,
        }
    }
}

impl Param for One {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::STEAMID.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        if let Some(sid) = util::parse_steamid(raw) {
            return Ok(One(Subject::Offline(sid)));
        }
        actions::one_target(ctx, raw).map(|p| One(Subject::Online(p)))
    }
}

// ---------------------------------------------------------------------------
// Lists (`choices_from` / `presets_from`)
// ---------------------------------------------------------------------------

fn choice(value: impl Into<String>, label: impl Into<String>) -> Choice {
    Choice { value: value.into(), label: label.into(), image: String::new() }
}

fn reader(ctx: &Ctx) -> Option<Player> {
    ctx.caller().player()
}

/// Preset reasons from the config (ids translated).
pub fn reasons(ctx: &Ctx) -> Vec<Choice> {
    config::get(ctx).reasons.into_iter().map(|r| choice(&r, actions::reason_text(ctx, reader(ctx), &r))).collect()
}

fn lengths(ctx: &Ctx, list: Vec<String>) -> Vec<Choice> {
    // Only lengths the action's `Span` parameter accepts.
    list.into_iter()
        .filter(|d| csrs::action::Span::parse_text(d).is_some())
        .filter_map(|d| util::parse_duration(&d).map(|secs| choice(&d, actions::duration_text(ctx, reader(ctx), secs))))
        .collect()
}

/// Ban lengths from the config.
pub fn ban_lengths(ctx: &Ctx) -> Vec<Choice> {
    lengths(ctx, config::get(ctx).ban_durations)
}

/// Mute/gag lengths from the config.
pub fn comm_lengths(ctx: &Ctx) -> Vec<Choice> {
    lengths(ctx, config::get(ctx).comm_durations)
}

/// The map pool, with pictures.
pub fn map_pool(ctx: &Ctx) -> Vec<Choice> {
    maps::pool(ctx)
        .into_iter()
        .map(|m| Choice { label: maps::title(ctx, reader(ctx), &m.id), image: csrs::ui::Image::map(maps::picture(&m.id).unwrap_or("random")), value: m.id })
        .collect()
}

/// The options of the running map vote (1, 2, ...), with pictures.
pub fn vote_options(ctx: &Ctx) -> Vec<Choice> {
    let Some(v) = maps::active(ctx) else { return Vec::new() };
    v.options
        .iter()
        .enumerate()
        .map(|(i, o)| Choice {
            value: (i + 1).to_string(),
            label: maps::option_label(ctx, reader(ctx), &v, i),
            image: csrs::ui::Image::map(if o.is_empty() { "random" } else { maps::picture(o).unwrap_or("random") }),
        })
        .collect()
}

/// Preset announcements from the config (ids translated).
pub fn announcements(ctx: &Ctx) -> Vec<Choice> {
    config::get(ctx).announcements.into_iter().map(|a| choice(&a, server::announcement_text(ctx, reader(ctx), &a))).collect()
}

/// CT / T / spectators.
pub fn teams(ctx: &Ctx) -> Vec<Choice> {
    [(Team::CounterTerrorist, "ct"), (Team::Terrorist, "t"), (Team::Spectator, "spec")].map(|(t, v)| choice(v, ctx.t(reader(ctx), actions::team_key(t), &[]))).to_vec()
}

/// CT / T (bots).
pub fn bot_teams(ctx: &Ctx) -> Vec<Choice> {
    teams(ctx).into_iter().take(2).collect()
}

/// on / off.
pub fn on_off(ctx: &Ctx) -> Vec<Choice> {
    vec![choice("on", ctx.t(reader(ctx), "choice_on", &[])), choice("off", ctx.t(reader(ctx), "choice_off", &[]))]
}

/// on / off for a group ("add to" / "remove from"; typing add / remove works too).
pub fn add_remove(ctx: &Ctx) -> Vec<Choice> {
    vec![choice("on", ctx.t(reader(ctx), "choice_add", &[])), choice("off", ctx.t(reader(ctx), "choice_remove", &[]))]
}

/// Permission groups (without `default`).
pub fn group_names(ctx: &Ctx) -> Vec<Choice> {
    groups::groups(ctx).into_iter().map(|(g, w)| choice(&g, format!("{g} ({w})"))).collect()
}

fn records(ctx: &Ctx, kinds: &[Kind]) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    for k in kinds {
        for (sid, r) in store::load(ctx, *k) {
            if !out.iter().any(|c| c.value == sid.to_string()) {
                out.push(choice(sid.to_string(), actions::label(&r.name, sid)));
            }
        }
    }
    out
}

/// Banned SteamIDs.
pub fn banned(ctx: &Ctx) -> Vec<Choice> {
    records(ctx, &[Kind::Ban])
}

/// Muted SteamIDs.
pub fn muted(ctx: &Ctx) -> Vec<Choice> {
    records(ctx, &[Kind::Mute])
}

/// Gagged SteamIDs.
pub fn gagged(ctx: &Ctx) -> Vec<Choice> {
    records(ctx, &[Kind::Gag])
}

/// Muted or gagged SteamIDs.
pub fn silenced(ctx: &Ctx) -> Vec<Choice> {
    records(ctx, &[Kind::Mute, Kind::Gag])
}

/// Loaded plugins (for reload).
pub fn loaded_plugins(ctx: &Ctx) -> Vec<Choice> {
    server::list(ctx).into_iter().filter(server::is_loaded).map(|p| choice(&p.key, &p.key)).collect()
}

/// Loaded plugins except this one and those others require (for unload).
pub fn unloadable_plugins(ctx: &Ctx) -> Vec<Choice> {
    let own = server::own_key(ctx);
    server::list(ctx)
        .into_iter()
        .filter(|p| server::is_loaded(p) && p.key != own && p.required_by.is_empty())
        .map(|p| choice(&p.key, &p.key))
        .collect()
}

/// Every plugin csrs knows.
pub fn all_plugins(ctx: &Ctx) -> Vec<Choice> {
    server::list(ctx).into_iter().map(|p| choice(&p.key, &p.key)).collect()
}

/// Installed plugins that are not loaded.
pub fn installed_plugins(ctx: &Ctx) -> Vec<Choice> {
    server::list(ctx).into_iter().filter(|p| !server::is_loaded(p)).map(|p| choice(&p.key, &p.key)).collect()
}

/// SteamIDs for a lift (unban, unmute...): a SteamID, connected players, or the
/// unique record whose saved name contains the text.
pub fn record_sids(ctx: &Ctx, kind: Kind, arg: &str) -> Result<Vec<u64>, String> {
    let arg = arg.trim();
    if let Some(sid) = util::parse_steamid(arg) {
        return Ok(vec![sid]);
    }
    if let Ok(v) = actions::targets(ctx, arg) {
        let ids: Vec<u64> = v.into_iter().map(|p| p.steamid()).filter(|id| *id != 0).collect();
        if !ids.is_empty() {
            return Ok(ids);
        }
    }
    let needle = arg.to_ascii_lowercase();
    let found: Vec<u64> = store::load(ctx, kind).into_iter().filter(|(_, r)| r.name.to_ascii_lowercase().contains(&needle)).map(|(id, _)| id).collect();
    match found.len() {
        1 => Ok(found),
        0 => Err(tr(ctx, "bad_steamid", &[("value", s(arg))])),
        n => Err(tr(ctx, "many_targets", &[("target", s(arg)), ("n", s(n.to_string()))])),
    }
}
