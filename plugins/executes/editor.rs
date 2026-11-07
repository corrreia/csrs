//! The scenario editor: admin actions that make and change the map's
//! scenarios (`data/scenarios/<map>.toml`). Works whether executes is on or
//! not, so scenarios can be built in practice mode (infinite grenades).
//!
//! `!exnew A "A split"` makes one and selects it; `!exspawn t|ct` adds a
//! spawn where you stand; `!exnade [delay]` records your next throw exactly
//! (where the projectile starts, its angles, velocity and spin);
//! `!exnadehere <kind>` works one out from your eyes instead; `!exundo`,
//! `!exset`, `!exshow`, `!exgoto`, `!extest`, `!exlist`, `!exdelete`.
//! On a map the plugin ships scenarios for, the first edit saves the map's
//! own copy in the data folder; `!exreset` deletes it to go back.

use std::collections::BTreeMap;

use csrs::action::{Link, Rest, Row, View};
use csrs::grenades::{self, Flight, GrenadeKind};
use csrs::prelude::*;
use csrs::spawns::{self, Spot};

use crate::scenario::{Grenade, MapScenarios, Scenario, Site};
use csrs::mapfile::{Loaded, Source};

use crate::{SCENARIOS, fail, scenarios, store};

const K_EDITING: &str = "editing";
const K_EDITING_CONSOLE: &str = "editing_console";
const K_ARMED: &str = "armed";
/// Seconds a `!exnade` waits for the throw.
const ARMED_FOR: f32 = 120.0;
const NAME_MAX: usize = 48;

/// The scenario the caller is editing.
fn selected(ctx: &Ctx) -> Option<String> {
    match ctx.caller().player() {
        Some(p) => p.data().get(K_EDITING),
        None => ctx.kv().get(K_EDITING_CONSOLE),
    }
}

fn select(ctx: &Ctx, name: &str) {
    let name = name.to_string();
    let kept = match ctx.caller().player() {
        Some(p) => p.data().set(K_EDITING, &name),
        None => ctx.kv().set(K_EDITING_CONSOLE, &name),
    };
    if let Err(e) = kept {
        warn!("the scenario being edited ({name}) was not kept: {}", e.message());
    }
}

/// The map's scenarios and the index of the caller's one.
fn editing(ctx: &Ctx) -> Result<(MapScenarios, usize)> {
    let l = scenarios(ctx);
    if let Some(e) = &l.error {
        return fail(ctx, "file_broken", &[("why", e)]);
    }
    let Some(name) = selected(ctx) else { return fail(ctx, "select_first", &[]) };
    match l.data.find(&name) {
        Some(i) => Ok((l.data, i)),
        None => fail(ctx, "select_first", &[]),
    }
}

/// Saves, or the reason it can't, in the caller's language.
fn save(ctx: &Ctx, data: MapScenarios) -> Result<()> {
    store(ctx, data).map_err(|e| ctx.tr("file_broken", &[("why", &e)]).into())
}

fn summary(ctx: &Ctx, s: &Scenario) -> String {
    ctx.tr(
        "scenario_summary",
        &[
            ("site", s.site.letter()),
            ("t", &s.t_spawns.len().to_string()),
            ("ct", &s.ct_spawns.len().to_string()),
            ("nades", &s.grenades.len().to_string()),
            ("weight", &s.weight.to_string()),
        ],
    )
}

fn player(ctx: &Ctx) -> Result<Player> {
    match ctx.caller().player() {
        Some(p) => Ok(p),
        None => fail(ctx, "only_players", &[]),
    }
}

fn parse_name(ctx: &Ctx, raw: &str) -> Result<String> {
    let name = raw.trim().trim_matches('"').trim().to_string();
    if name.is_empty() || name.chars().count() > NAME_MAX || name.chars().any(|c| c.is_control()) {
        return fail(ctx, "bad_name", &[("max", &NAME_MAX.to_string())]);
    }
    Ok(name)
}

/// Make a new scenario on this map and start editing it.
#[action(group = "admin", permission = "executes.edit", image = "i-plus", order = 10, title = "New scenario")]
fn exnew(ctx: &mut Ctx, #[param(title = "Site", choices = "A,B")] site: String, #[param(title = "Name")] name: Rest) -> Result<String> {
    let Some(site) = Site::parse(&site) else { return fail(ctx, "bad_site", &[]) };
    let name = parse_name(ctx, &name)?;
    let l = scenarios(ctx);
    if let Some(e) = &l.error {
        return fail(ctx, "file_broken", &[("why", e)]);
    }
    if l.data.find(&name).is_some() {
        return fail(ctx, "name_taken", &[("name", &name)]);
    }
    let mut data = l.data;
    data.scenarios.push(Scenario::new(&name, site));
    save(ctx, data)?;
    select(ctx, &name);
    Ok(ctx.tr("created", &[("name", &name), ("site", site.letter())]))
}

/// Pick the scenario you edit.
#[action(group = "admin", permission = "executes.edit", image = "i-edit", order = 11, title = "Edit scenario")]
fn exedit(ctx: &mut Ctx, #[param(title = "Scenario", presets_from = "crate::scenario_choices")] name: Rest) -> Result<String> {
    let l = scenarios(ctx);
    let Some(i) = l.data.find(&name) else { return fail(ctx, "no_such_scenario", &[("name", name.trim())]) };
    let s = &l.data.scenarios[i];
    select(ctx, &s.name);
    Ok(ctx.tr("selected", &[("name", &s.name), ("summary", &summary(ctx, s))]))
}

/// Add a spawn where you stand (and look) to the scenario you edit.
#[action(group = "admin", permission = "executes.edit", image = "i-map_t_onmap", order = 12, player_only, title = "Add spawn")]
fn exspawn(ctx: &mut Ctx, #[param(title = "Team", choices = "t,ct")] team: String) -> Result<String> {
    let p = player(ctx)?;
    let (mut data, i) = editing(ctx)?;
    let Some(spot) = spawns::capture(p) else { return fail(ctx, "must_be_alive", &[]) };
    let s = &mut data.scenarios[i];
    let (list, side) = match team.trim().to_ascii_lowercase().as_str() {
        "t" => (&mut s.t_spawns, "T"),
        "ct" => (&mut s.ct_spawns, "CT"),
        _ => return fail(ctx, "bad_team", &[]),
    };
    list.push(spot);
    let n = list.len().to_string();
    let name = s.name.clone();
    save(ctx, data)?;
    Ok(ctx.tr("spawn_added", &[("team", side), ("n", &n), ("name", &name)]))
}

/// A throw being waited for.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Armed {
    scenario: String,
    delay: f32,
    name: String,
    at: f32,
}

/// Record your next grenade throw (exactly as thrown) for the scenario you edit.
#[action(group = "admin", permission = "executes.edit", image = "i-map_smoke", order = 13, player_only, title = "Record a grenade")]
fn exnade(
    ctx: &mut Ctx,
    #[param(title = "Delay (seconds after the round goes live)", presets = "0,1,2,3,5", min = 0, max = 60)] delay: Option<f32>,
    #[param(title = "Note")] note: Option<Rest>,
) -> Result<String> {
    let p = player(ctx)?;
    let (data, i) = editing(ctx)?;
    let armed = Armed { scenario: data.scenarios[i].name.clone(), delay: delay.unwrap_or(0.0), name: note.map(|n| n.trim().to_string()).unwrap_or_default(), at: ctx.curtime() };
    ctx.kv().update(K_ARMED, |m: &mut BTreeMap<i32, Armed>| {
        m.insert(p.slot, armed.clone());
    })?;
    Ok(ctx.tr("nade_armed", &[("name", &armed.scenario), ("secs", &(ARMED_FOR as u32).to_string())]))
}

#[on_entity_spawned]
fn projectile_spawned(ctx: &mut Ctx, e: Entity) -> Result<()> {
    if !grenades::is_projectile(&e.classname()) {
        return Ok(());
    }
    if ctx.kv().get::<BTreeMap<i32, Armed>>(K_ARMED).is_none_or(|m| m.is_empty()) {
        return Ok(());
    }
    // Velocity and thrower are set after spawning: read it next frame.
    ctx.post("record_throw", &e.handle())
}

#[handler]
fn record_throw(ctx: &mut Ctx, handle: u32) -> Result<()> {
    let Some(rec) = Entity::from_handle(handle).and_then(grenades::record) else { return Ok(()) };
    let Some(p) = rec.thrower else { return Ok(()) };
    let mut armed: BTreeMap<i32, Armed> = ctx.kv().get(K_ARMED).unwrap_or_default();
    let Some(a) = armed.remove(&p.slot) else { return Ok(()) };
    ctx.kv().set(K_ARMED, &armed)?;
    if ctx.curtime() - a.at > ARMED_FOR || ctx.curtime() < a.at {
        ctx.tell(p, "nade_expired", &[]);
        return Ok(());
    }
    let kind = rec.kind;
    let g = Grenade::from_flight(kind, &rec.flight, a.delay, a.name);
    let l = scenarios(ctx);
    let Some(i) = l.data.find(&a.scenario) else {
        ctx.tell(p, "no_such_scenario", &[("name", &a.scenario)]);
        return Ok(());
    };
    let mut data = l.data;
    data.scenarios[i].grenades.push(g);
    let n = data.scenarios[i].grenades.len().to_string();
    let kind_txt = ctx.t(Some(p), &kind_key(kind), &[]);
    match store(ctx, data) {
        Ok(()) => ctx.tell(p, "nade_recorded", &[("kind", &kind_txt), ("n", &n), ("name", &a.scenario)]),
        Err(why) => ctx.tell(p, "file_broken", &[("why", &why)]),
    }
    Ok(())
}

/// Translation key of a grenade kind's name (`kind_smoke`).
pub fn kind_key(kind: GrenadeKind) -> String {
    format!("kind_{}", kind.name())
}

/// Add a grenade thrown from your eyes the way you look (worked out, not recorded).
#[action(group = "admin", permission = "executes.edit", image = "i-chatwheel_grenade", order = 14, player_only, title = "Add a grenade from here")]
fn exnadehere(
    ctx: &mut Ctx,
    #[param(title = "Grenade", choices = "smoke,flash,he,molotov,decoy")] kind: String,
    #[param(title = "Delay (seconds after the round goes live)", presets = "0,1,2,3,5", min = 0, max = 60)] delay: Option<f32>,
    #[param(title = "Throw (1 = left click, 0.5 = both, 0 = right click)", presets = "1,0.5,0", min = 0, max = 1)] strength: Option<f32>,
) -> Result<String> {
    let p = player(ctx)?;
    let Some(kind) = GrenadeKind::parse(&kind) else { return fail(ctx, "bad_kind", &[]) };
    let (mut data, i) = editing(ctx)?;
    let (Some(eye), Some(ang)) = (p.eye_position().filter(|_| p.is_alive()), p.eye_angles()) else { return fail(ctx, "must_be_alive", &[]) };
    let (origin, angles, velocity) = grenades::estimate_throw(eye, ang, strength.unwrap_or(1.0));
    let flight = Flight { origin, angles, velocity, ang_velocity: Vector::new(600.0, 0.0, 0.0), item_def: 0 };
    let s = &mut data.scenarios[i];
    s.grenades.push(Grenade::from_flight(kind, &flight, delay.unwrap_or(0.0), String::new()));
    let n = s.grenades.len().to_string();
    let name = s.name.clone();
    save(ctx, data)?;
    let kind_txt = ctx.tr(&kind_key(kind), &[]);
    Ok(ctx.tr("nade_added", &[("kind", &kind_txt), ("n", &n), ("name", &name)]))
}

/// Remove the last T spawn, CT spawn or grenade of the scenario you edit.
#[action(group = "admin", permission = "executes.edit", image = "i-undo", order = 15, title = "Undo")]
fn exundo(ctx: &mut Ctx, #[param(title = "What", choices = "t,ct,nade")] what: String) -> Result<String> {
    let (mut data, i) = editing(ctx)?;
    let s = &mut data.scenarios[i];
    let removed = match what.trim().to_ascii_lowercase().as_str() {
        "t" => s.t_spawns.pop().is_some(),
        "ct" => s.ct_spawns.pop().is_some(),
        "nade" | "grenade" => s.grenades.pop().is_some(),
        _ => return fail(ctx, "bad_what", &[]),
    };
    if !removed {
        return fail(ctx, "nothing_to_undo", &[]);
    }
    let sum = summary(ctx, s);
    save(ctx, data)?;
    Ok(ctx.tr("undone", &[("summary", &sum)]))
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "sim" => Some(true),
        "0" | "false" | "no" | "off" | "nao" | "não" => Some(false),
        _ => None,
    }
}

/// Change a setting of the scenario you edit.
#[action(group = "admin", permission = "executes.edit", image = "i-settings", order = 16, title = "Scenario setting")]
fn exset(
    ctx: &mut Ctx,
    #[param(title = "Setting", choices = "weight,enabled,min_players,max_players,round_time,site,other_site,name")] setting: String,
    #[param(title = "Value")] value: Rest,
) -> Result<String> {
    let (mut data, i) = editing(ctx)?;
    let v = value.trim().to_string();
    let number = |ctx: &Ctx| v.parse::<u32>().map_err(|_| csrs::Error::from(ctx.tr("bad_value", &[("value", &v)])));
    let setting = setting.trim().to_ascii_lowercase();
    match setting.as_str() {
        "weight" => data.scenarios[i].weight = number(ctx)?.min(1000),
        "min_players" => data.scenarios[i].min_players = number(ctx)?.min(64),
        "max_players" => data.scenarios[i].max_players = number(ctx)?.min(64),
        "round_time" => data.scenarios[i].round_time = number(ctx)?.min(3600),
        "enabled" => data.scenarios[i].enabled = parse_bool(&v).ok_or_else(|| ctx.tr("bad_value", &[("value", &v)]))?,
        "site" => data.scenarios[i].site = Site::parse(&v).ok_or_else(|| ctx.tr("bad_site", &[]))?,
        "other_site" => {
            data.scenarios[i].disable_other_site = match v.to_ascii_lowercase().as_str() {
                "default" | "" => None,
                other => Some(!parse_bool(other).ok_or_else(|| ctx.tr("bad_value", &[("value", &v)]))?),
            }
        }
        "name" => {
            let name = parse_name(ctx, &v)?;
            if data.find(&name).is_some_and(|j| j != i) {
                return fail(ctx, "name_taken", &[("name", &name)]);
            }
            data.scenarios[i].name = name.clone();
            select(ctx, &name);
        }
        _ => return fail(ctx, "bad_setting", &[]),
    }
    let name = data.scenarios[i].name.clone();
    save(ctx, data)?;
    Ok(ctx.tr("setting_changed", &[("setting", &setting), ("value", &v), ("name", &name)]))
}

/// Delete a scenario of this map.
#[action(group = "admin", permission = "executes.edit", image = "i-trash", order = 17, danger, title = "Delete scenario",
         confirm = "Delete scenario {name}?")]
fn exdelete(ctx: &mut Ctx, #[param(title = "Scenario", presets_from = "crate::scenario_choices")] name: Rest) -> Result<String> {
    let l = scenarios(ctx);
    if let Some(e) = &l.error {
        return fail(ctx, "file_broken", &[("why", e)]);
    }
    let Some(i) = l.data.find(&name) else { return fail(ctx, "no_such_scenario", &[("name", name.trim())]) };
    let mut data = l.data;
    let gone = data.scenarios.remove(i);
    save(ctx, data)?;
    Ok(ctx.tr("deleted", &[("name", &gone.name)]))
}

/// The scenarios of this map.
#[view(group = "admin", permission = "executes.edit", image = "i-menu", order = 18, title = "Scenarios")]
fn exlist(ctx: &mut Ctx) -> View {
    let l = scenarios(ctx);
    let current = selected(ctx);
    let mut v = View::new(ctx.tr("view_list_title", &[("map", &l.map)])).empty(ctx.tr("view_list_empty", &[]));
    if let Some(src) = source_text(ctx, &l) {
        v = v.text(src);
    }
    if let Some(e) = &l.error {
        v = v.text(ctx.tr("file_broken", &[("why", e)]));
    }
    // Edited scenarios of a map the plugin ships scenarios for: the way back.
    if let (Source::Edited, true) = (l.source, l.has_bundled) {
        v = v.row(Row::new(ctx.tr("view_list_reset", &[])).subtitle(ctx.tr("view_list_reset_sub", &[])).image("i-undo").link(Link::new(ctx.tr("view_list_reset", &[]), "exreset", &[]).danger()));
    }
    v.rows(l.data.scenarios.iter().map(|s| {
        let mut row = Row::new(s.name.clone()).subtitle(summary(ctx, s)).image(format!("i-map_bombzone_{}", s.site.letter().to_ascii_lowercase()));
        if !s.enabled {
            row = row.meta(ctx.tr("view_list_off", &[]));
        } else if current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&s.name)) {
            row = row.meta(ctx.tr("view_list_editing", &[]));
        }
        row.link(Link::new(ctx.tr("view_list_edit", &[]), "exedit", &[&s.name]).primary()).link(Link::new(ctx.tr("view_list_delete", &[]), "exdelete", &[&s.name]).danger())
    }))
}

/// The scenario you edit: its spawns and grenades.
#[view(group = "admin", permission = "executes.edit", image = "i-info", order = 19, title = "Scenario details")]
fn exshow(ctx: &mut Ctx) -> View {
    let (data, i) = match editing(ctx) {
        Ok(x) => x,
        Err(e) => return View::new(ctx.tr("view_show_title", &[("name", "-")])).text(e.message().to_string()),
    };
    let s = &data.scenarios[i];
    let mut v = View::new(ctx.tr("view_show_title", &[("name", &s.name)])).text(summary(ctx, s));
    let spot_row = |team: &str, n: usize, sp: &Spot| {
        Row::new(format!("{team} {n}")).subtitle(format!("{:.0} {:.0} {:.0}", sp.pos.x, sp.pos.y, sp.pos.z)).link(Link::new(ctx.tr("view_show_goto", &[]), "exgoto", &[&team.to_ascii_lowercase(), &n.to_string()]))
    };
    for (n, sp) in s.t_spawns.iter().enumerate() {
        v = v.row(spot_row("T", n + 1, sp).image("i-map_t_onmap"));
    }
    for (n, sp) in s.ct_spawns.iter().enumerate() {
        v = v.row(spot_row("CT", n + 1, sp).image("i-map_ct_onmap"));
    }
    for (n, g) in s.grenades.iter().enumerate() {
        let kind = ctx.tr(&kind_key(g.kind), &[]);
        let title = if g.name.is_empty() { format!("{kind} {}", n + 1) } else { format!("{kind} {}: {}", n + 1, g.name) };
        v = v.row(
            Row::new(title)
                .subtitle(ctx.tr("view_show_nade", &[("delay", &format!("{:.1}", g.delay))]))
                .image(csrs::weapons::picture(g.kind.item_name_of(g.item_def, Team::Terrorist)))
                .link(Link::new(ctx.tr("view_show_goto", &[]), "exgoto", &["nade", &(n + 1).to_string()])),
        );
    }
    v
}

/// Go to a spawn or grenade of the scenario you edit.
#[action(group = "admin", permission = "executes.edit", image = "i-map_direction_indicator", order = 20, player_only, close, title = "Go to")]
fn exgoto(ctx: &mut Ctx, #[param(title = "What", choices = "t,ct,nade")] what: String, #[param(title = "Number", min = 1)] number: u32) -> Result<String> {
    let p = player(ctx)?;
    let (data, i) = editing(ctx)?;
    let s = &data.scenarios[i];
    let n = number as usize;
    let spot = match what.trim().to_ascii_lowercase().as_str() {
        "t" => s.t_spawns.get(n.wrapping_sub(1)).cloned(),
        "ct" => s.ct_spawns.get(n.wrapping_sub(1)).cloned(),
        // Stand where the grenade leaves the hand (eyes about 64 units up).
        "nade" => s.grenades.get(n.wrapping_sub(1)).map(|g| {
            let o = g.origin();
            Spot::new(Vector::new(o.x, o.y, o.z - spawns::EYE_HEIGHT), g.angles())
        }),
        _ => return fail(ctx, "bad_what", &[]),
    };
    let Some(spot) = spot else { return fail(ctx, "no_such_number", &[("n", &n.to_string())]) };
    if !spawns::teleport(p, &spot) {
        return fail(ctx, "must_be_alive", &[]);
    }
    Ok(ctx.tr("teleported", &[("what", &format!("{} {n}", what.to_ascii_uppercase()))]))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Preview {
    scenario: String,
    index: usize,
}

/// Throw the utility of the scenario you edit now, with its delays.
#[action(group = "admin", permission = "executes.edit", image = "i-play", order = 21, title = "Test the utility")]
fn extest(ctx: &mut Ctx) -> Result<String> {
    let (data, i) = editing(ctx)?;
    let s = &data.scenarios[i];
    if s.grenades.is_empty() {
        return fail(ctx, "no_grenades", &[]);
    }
    for (index, g) in s.grenades.iter().enumerate() {
        ctx.schedule_in_map(Duration::from_secs_f32(g.delay.clamp(0.0, 60.0)), "preview_nade", &Preview { scenario: s.name.clone(), index })?;
    }
    Ok(ctx.tr("testing", &[("n", &s.grenades.len().to_string()), ("name", &s.name)]))
}

#[handler]
fn preview_nade(ctx: &mut Ctx, job: Preview) {
    let l = scenarios(ctx);
    let Some(g) = l.data.find(&job.scenario).and_then(|i| l.data.scenarios[i].grenades.get(job.index).cloned()) else { return };
    if let Err(e) = grenades::spawn(ctx, &g.throw(Team::Terrorist)) {
        warn!("test throw of '{}' grenade {} failed: {e}", job.scenario, job.index + 1);
        for p in ctx.players().filter(|p| p.has_permission("executes.edit")) {
            ctx.tell(p, "throw_failed", &[("n", &(job.index + 1).to_string())]);
        }
    }
}

/// Where the map's scenarios come from, for the list and `!exreload`.
fn source_text(ctx: &Ctx, l: &Loaded<MapScenarios>) -> Option<String> {
    let key = match (l.source, l.has_bundled) {
        (Source::Bundled, _) => "source_bundled",
        (Source::Edited, true) => "source_edited_bundled",
        (Source::Edited, false) => "source_edited",
        (Source::None, _) => return None,
    };
    Some(ctx.tr(key, &[("map", &l.map)]))
}

/// Go back to the scenarios that come with the plugin for this map (this map's edited ones are deleted).
#[action(group = "admin", permission = "executes.edit", image = "i-undo", order = 23, danger, title = "Reset to bundled scenarios",
         confirm = "Delete this map's edited scenarios and use the ones bundled with the plugin?")]
fn exreset(ctx: &mut Ctx) -> Result<String> {
    let map = ctx.map_name();
    if !SCENARIOS.edited(ctx, &map) {
        let has = scenarios(ctx).has_bundled;
        return fail(ctx, if has { "reset_already" } else { "reset_none" }, &[("map", &map)]);
    }
    let l = match SCENARIOS.reset::<MapScenarios>(ctx) {
        Ok(Some(l)) => l,
        Ok(None) => return fail(ctx, "reset_none", &[("map", &map)]),
        Err(e) => return fail(ctx, "file_broken", &[("why", &e)]),
    };
    Ok(ctx.tr("reset_done", &[("map", &map), ("n", &l.data.scenarios.len().to_string())]))
}

/// Read this map's scenario file again (after editing it by hand).
#[action(group = "admin", permission = "executes.edit", image = "i-refresh", order = 22, title = "Reload scenarios")]
fn exreload(ctx: &mut Ctx) -> Result<String> {
    let l = SCENARIOS.reload::<MapScenarios>(ctx);
    if let Some(e) = l.error {
        return fail(ctx, "file_broken", &[("why", &e)]);
    }
    let msg = ctx.tr("reloaded", &[("n", &l.data.scenarios.len().to_string()), ("map", &l.map)]);
    Ok(match source_text(ctx, &l) {
        Some(src) => format!("{msg} {src}"),
        None => msg,
    })
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    #[test]
    fn make_change_and_delete_scenarios() {
        let t = TestServer::start();
        // A map the plugin ships no scenarios for.
        t.change_map("cs_office");
        let admin = t.player("Admin");
        assert!(!t.action(admin, "exnew", &["A", "A split"]).ok, "needs executes.edit");
        t.op(admin);
        let out = t.action(admin, "exnew", &["A", "A split"]);
        assert!(out.ok, "{}", out.message);
        assert!(!t.action(admin, "exnew", &["A", "a SPLIT"]).ok, "name taken");
        assert!(!t.action(admin, "exnew", &["C", "x"]).ok, "bad site");
        // No pawn in the fake server: spawns need someone alive.
        let out = t.action(admin, "exspawn", &["t"]);
        assert!(!out.ok && out.message.contains("alive"), "{}", out.message);
        assert!(!t.action(admin, "exundo", &["t"]).ok, "nothing to undo");
        assert!(t.action(admin, "exset", &["weight", "3"]).ok);
        assert!(!t.action(admin, "exset", &["weight", "lots"]).ok);
        assert!(t.action(admin, "exset", &["site", "B"]).ok);
        assert!(t.action(admin, "exset", &["other_site", "on"]).ok);
        assert!(t.action(admin, "exset", &["name", "B rush"]).ok);
        assert!(t.action(admin, "exnade", &["2"]).ok, "armed");
        assert!(!t.action(admin, "extest", &[]).ok, "no grenades yet");
        let v = t.action(admin, "exlist", &[]).view.expect("a view");
        assert_eq!(v.rows.len(), 1);
        assert_eq!(v.rows[0].title, "B rush");
        let s = t.run(|ctx| crate::scenarios(ctx).data.scenarios[0].clone());
        assert_eq!((s.weight, s.site, s.disable_other_site), (3, crate::scenario::Site::B, Some(false)));
        // The file is written in the background.
        let path = t.temp_dir().join("data");
        let file = std::iter::repeat_with(|| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            t.run(|ctx| ctx.files().read_string("scenarios/cs_office.toml").ok().flatten())
        })
        .take(100)
        .flatten()
        .next()
        .unwrap_or_else(|| panic!("no file under {}", path.display()));
        assert!(file.contains("B rush"), "{file}");
        // Reading it back gives the same scenarios.
        assert!(t.action(admin, "exreload", &[]).ok);
        assert_eq!(t.run(|ctx| crate::scenarios(ctx).data.scenarios[0].weight), 3);
        let out = t.action(admin, "exdelete", &["b rush"]);
        assert!(out.ok, "{}", out.message);
        assert!(t.run(|ctx| crate::scenarios(ctx).data.scenarios.is_empty()));
        assert!(!t.action(admin, "exspawn", &["t"]).ok, "nothing selected any more");
    }

    #[test]
    fn console_edits_need_a_selection() {
        let t = TestServer::start();
        assert!(!t.console_action("exset", &["weight", "2"]).ok);
        assert!(t.console_action("exnew", &["B", "Banana"]).ok);
        assert!(t.console_action("exset", &["enabled", "off"]).ok);
        assert!(!t.console_action("exspawn", &["ct"]).ok, "the console has no position");
        let v = t.console_action("exshow", &[]).view.expect("a view");
        assert!(v.title.contains("Banana"), "{}", v.title);
        assert!(t.console_action("exedit", &["banana"]).ok);
        assert!(!t.console_action("exedit", &["nope"]).ok);
    }
}
