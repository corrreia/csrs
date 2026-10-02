//! Admins draw zones on maps whose triggers are missing or wrong: stand on
//! one corner (`!zonecorner`), then the other, then `!zoneadd <kind> [n]`.
//! Zones and start positions are saved in `data/zones/<map>.toml`. Also:
//! the list of zones, deleting them, start positions, map triggers on/off,
//! and deleting times.

use csrs::action::{Link, Row, SteamId, View};
use csrs::prelude::*;

use crate::config;
use crate::timer::game;
use crate::timer::zones::{self, Aabb, BoxZone, Track, ZoneKind};
use crate::util::{self, track_name, tr};
use crate::world;

const K_CORNERS: &str = "zone_corners";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Corners {
    a: Option<[f32; 3]>,
    b: Option<[f32; 3]>,
}

fn fmt_pos(p: [f32; 3]) -> String {
    format!("{:.0} {:.0} {:.0}", p[0], p[1], p[2])
}

/// Saves the map's zone file and re-reads what depends on it.
fn save(ctx: &Ctx) -> std::result::Result<(), String> {
    let cfg = config::get(ctx);
    let header = tr(ctx, "zone_file_header", &[("map", &ctx.map_name())]);
    world::with(ctx, |w| {
        w.zones.refresh(cfg.use_map_triggers);
        w.tracker.clear();
        w.zones.save(&ctx.files(), &header).map_err(|e| e.message().to_string())
    })
}

/// Mark a corner of a new zone where you stand (first, then second).
#[action(image = "i-buyzone", group = "zones", permission = "surf.zones", player_only, order = 1, title = "Zone corner")]
fn zonecorner(ctx: &mut Ctx, #[param(choices = "1,2")] corner: Option<u32>) -> std::result::Result<String, String> {
    let p = util::player(ctx)?;
    let pos = game::position(p).ok_or_else(|| tr(ctx, "err_dead", &[]))?;
    let mut c: Corners = p.data().get(K_CORNERS).unwrap_or_default();
    let which = corner.unwrap_or(if c.a.is_some() && c.b.is_none() { 2 } else { 1 });
    if which == 1 {
        c = Corners { a: Some(pos), b: None };
    } else {
        c.b = Some(pos);
    }
    p.data().set(K_CORNERS, &c).map_err(|e| e.message().to_string())?;
    Ok(match (c.a, c.b) {
        (Some(_), Some(_)) => tr(ctx, "zone_corner_both", &[("pos", &fmt_pos(pos))]),
        _ => tr(ctx, "zone_corner_first", &[("pos", &fmt_pos(pos))]),
    })
}

/// Save the two corners as a zone: start, end, stage, checkpoint, bonus_start, bonus_end.
#[action(image = "i-buyzone", group = "zones", permission = "surf.zones", player_only, order = 2, title = "Add zone")]
fn zoneadd(
    ctx: &mut Ctx,
    #[param(choices = "start,end,stage,checkpoint,bonus_start,bonus_end")] kind: String,
    #[param(default = "0", min = 0, max = 99)] number: u32,
) -> std::result::Result<String, String> {
    let p = util::player(ctx)?;
    let k = ZoneKind::from_parts(&kind, number).ok_or_else(|| tr(ctx, "zone_bad_kind", &[("kind", &kind), ("kinds", &zones::KINDS.join(", "))]))?;
    let c: Corners = p.data().get(K_CORNERS).unwrap_or_default();
    let (Some(a), Some(b)) = (c.a, c.b) else { return Err(tr(ctx, "zone_need_corners", &[])) };
    let height = config::get(ctx).zone_height;
    let bx = Aabb::from_corners(a, b, height);
    let replaced = world::with(ctx, |w| {
        let n = w.zones.file.zones.len();
        w.zones.file.zones.retain(|z| z.kind() != Some(k));
        w.zones.file.zones.push(BoxZone::new(k, bx));
        n >= w.zones.file.zones.len()
    });
    save(ctx)?;
    let _ = p.data().set(K_CORNERS, &Corners::default());
    let size = bx.size();
    let (kn, num) = k.parts();
    Ok(tr(
        ctx,
        if replaced { "zone_replaced" } else { "zone_added" },
        &[("kind", &zone_label(ctx, kn, num)), ("size", &format!("{}x{}x{}", size[0], size[1], size[2]))],
    ))
}

/// "stage 3", "start" in the caller's language.
fn zone_label(ctx: &Ctx, kind: &str, number: u32) -> String {
    let name = tr(ctx, &format!("zone_kind_{kind}"), &[]);
    if number > 0 { format!("{name} {number}") } else { name }
}

/// The zones of this map: drawn ones and the map's own triggers.
#[view(image = "i-buyzone", group = "zones", permission = "surf.zones", order = 3, title = "Zones")]
fn zones(ctx: &mut Ctx) -> View {
    let (drawn, triggers, on, starts, err) = world::with(ctx, |w| {
        w.ensure_scanned(ctx);
        let drawn: Vec<(usize, String, u32, Aabb)> = w.zones.file.zones.iter().enumerate().map(|(i, z)| (i, z.kind.clone(), z.number, z.aabb())).collect();
        let triggers: Vec<(String, ZoneKind)> = w.zones.triggers.iter().map(|t| (t.name.clone(), t.kind)).collect();
        let starts: Vec<(String, [f32; 3])> = w.zones.file.starts.iter().map(|s| (s.track.clone(), s.pos)).collect();
        (drawn, triggers, w.zones.triggers_on, starts, w.zones.error.clone())
    });
    let who = ctx.caller().player();
    let mut v = View::new(ctx.t(who, "zone_list_title", &[("map", &ctx.map_name())]))
        .text(ctx.t(who, if on { "zone_list_triggers_on" } else { "zone_list_triggers_off" }, &[("n", &triggers.len().to_string())]))
        .empty(ctx.t(who, "zone_list_empty", &[]));
    if let Some(e) = err {
        v = v.row(Row::new(ctx.t(who, "zone_file_broken", &[])).subtitle(e).tone(csrs::ui::Tone::Bad));
    }
    for (i, kind, number, bx) in drawn {
        let s = bx.size();
        v = v.row(
            Row::new(format!("#{} {}", i + 1, zone_label(ctx, &kind, number)))
                .subtitle(format!("{}x{}x{} @ {}", s[0], s[1], s[2], fmt_pos(bx.center())))
                .link(Link::new(ctx.t(who, "zone_delete", &[]), "zonedel", &[&(i + 1).to_string()]).danger()),
        );
    }
    for (track, pos) in starts {
        let t = Track::parse(&track).unwrap_or_default();
        v = v.row(Row::new(ctx.t(who, "zone_start_pos", &[("track", &track_name(ctx, who, t))])).subtitle(fmt_pos(pos)));
    }
    if on {
        for (name, kind) in triggers {
            let (kn, num) = kind.parts();
            v = v.row(Row::new(name).subtitle(zone_label(ctx, kn, num)).meta(ctx.t(who, "zone_trigger", &[])));
        }
    }
    v
}

/// Delete a drawn zone (its number in !zones).
#[action(image = "i-buyzone", group = "zones", permission = "surf.zones", order = 4, danger, confirm = "Delete zone #{number}?", title = "Delete zone")]
fn zonedel(ctx: &mut Ctx, #[param(min = 1)] number: u32) -> std::result::Result<String, String> {
    let removed = world::with(ctx, |w| {
        let i = number as usize - 1;
        (i < w.zones.file.zones.len()).then(|| w.zones.file.zones.remove(i))
    });
    let Some(z) = removed else { return Err(tr(ctx, "zone_no_such", &[("number", &number.to_string())])) };
    save(ctx)?;
    Ok(tr(ctx, "zone_deleted", &[("kind", &zone_label(ctx, &z.kind, z.number))]))
}

/// Delete every drawn zone and start position of this map.
#[action(image = "i-buyzone", group = "zones", permission = "surf.zones", order = 5, danger, confirm = "Delete every drawn zone of this map?", title = "Clear zones")]
fn zoneclear(ctx: &mut Ctx) -> std::result::Result<String, String> {
    world::with(ctx, |w| {
        w.zones.file.zones.clear();
        w.zones.file.starts.clear();
    });
    save(ctx)?;
    Ok(tr(ctx, "zone_cleared", &[]))
}

/// Make where you stand (and look) the start position of a track.
#[action(image = "i-map_onmap", group = "zones", permission = "surf.zones", player_only, order = 6, title = "Set start")]
fn setstart(ctx: &mut Ctx, #[param(presets = "main,b1,b2")] track: Option<String>) -> std::result::Result<String, String> {
    let p = util::player(ctx)?;
    let t = match track.as_deref() {
        None => Track::Main,
        Some(s) => Track::parse(s).ok_or_else(|| tr(ctx, "err_bad_track", &[("track", s)]))?,
    };
    let pos = game::position(p).ok_or_else(|| tr(ctx, "err_dead", &[]))?;
    let ang = game::angles(p).unwrap_or_default();
    world::with(ctx, |w| w.zones.file.set_start(t, pos, ang));
    save(ctx)?;
    Ok(tr(ctx, "zone_start_set", &[("track", &track_name(ctx, Some(p), t)), ("pos", &fmt_pos(pos))]))
}

/// Use this map's own zone triggers: on, off, or auto (on unless a start is drawn).
#[action(image = "i-buyzone", group = "zones", permission = "surf.zones", order = 7, title = "Map triggers")]
fn zonetriggers(ctx: &mut Ctx, #[param(choices = "on,off,auto")] mode: String) -> std::result::Result<String, String> {
    let v = match mode.as_str() {
        "on" => Some(true),
        "off" => Some(false),
        "auto" => None,
        _ => return Err(tr(ctx, "zone_bad_mode", &[])),
    };
    world::with(ctx, |w| w.zones.file.use_map_triggers = v);
    save(ctx)?;
    let on = world::with(ctx, |w| w.zones.triggers_on);
    Ok(tr(ctx, if on { "zone_triggers_now_on" } else { "zone_triggers_now_off" }, &[]))
}

/// Delete a player's time on this map.
#[action(image = "i-trophy", group = "zones", permission = "surf.records", order = 8, danger, confirm = "Delete the time of {player}?", title = "Delete time")]
fn deltime(ctx: &mut Ctx, player: SteamId, #[param(presets = "main,b1,b2")] track: Option<String>) -> std::result::Result<String, String> {
    let t = match track.as_deref() {
        None => Track::Main,
        Some(s) => Track::parse(s).ok_or_else(|| tr(ctx, "err_bad_track", &[("track", s)]))?,
    };
    let removed = world::with(ctx, |w| {
        let r = w.times(ctx, t).remove(player.0);
        if r {
            w.save_times(ctx, t);
        }
        r
    });
    let name = track_name(ctx, ctx.caller().player(), t);
    if removed { Ok(tr(ctx, "rec_deleted", &[("player", &player.0.to_string()), ("track", &name)])) } else { Err(tr(ctx, "rec_none", &[("track", &name)])) }
}

/// Delete every time of a track on this map.
#[action(image = "i-trophy", group = "zones", permission = "surf.records", order = 9, danger, confirm = "Delete every time of this track on this map?", title = "Wipe times")]
fn wipetimes(ctx: &mut Ctx, #[param(presets = "main,b1,b2")] track: Option<String>) -> std::result::Result<String, String> {
    let t = match track.as_deref() {
        None => Track::Main,
        Some(s) => Track::parse(s).ok_or_else(|| tr(ctx, "err_bad_track", &[("track", s)]))?,
    };
    let n = world::with(ctx, |w| {
        let tt = w.times(ctx, t);
        let n = tt.times.len();
        *tt = Default::default();
        w.save_times(ctx, t);
        n
    });
    Ok(tr(ctx, "rec_wiped", &[("n", &n.to_string()), ("track", &track_name(ctx, ctx.caller().player(), t))]))
}
