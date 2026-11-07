//! The planted bomb: instant defuse, instant plant and the site badge, for
//! modes where the bomb is the whole round (retakes, executes).
//!
//! **Instant defuse.** When a CT starts defusing and no Terrorist is alive,
//! waiting out the defuse bar is just dead time. Instead:
//!
//! - nothing that could still kill the defuser is in play: no live HE or
//!   molotov in the air, no fire burning near the bomb ([`Rules::fire_radius`]);
//! - if the bomb has more time left than the defuse needs (5 s with a kit,
//!   10 s without, or what is left of a defuse already under way), it is
//!   defused at once;
//! - if not, the bomb goes off at once ([`Rules::explode_if_too_late`]),
//!   unless another living CT has a kit and could still make it
//!   ([`Rules::wait_for_kit`]): then the defuse simply runs on.
//!
//! The checks run when the defuse starts and again whenever the situation
//! changes during it: a player dies (the last T), a fire goes out, an HE
//! goes off.
//!
//! **Instant plant.** When a T starts planting, the plant completes on the
//! next frame (`CC4.m_fArmedTime` = now). The game finishes the plant itself:
//! `bomb_planted`, the HUD and the bomb timer all work as usual.
//!
//! **A bomb already down.** [`spawn_planted`] puts a ticking bomb on a site
//! for rounds that start with it planted (retakes).
//!
//! **Site badge.** What a round is about, in the middle of the screen at its
//! start ([`show_site`]). [`BadgeStyle::Vanilla`] sends the game's own
//! localized text ([`site_token`]: "Retake Site A!", "Defend Site A!", which
//! CS2 ships in every client language) as a centre print, so it looks and
//! reads like Valve's retakes; [`BadgeStyle::Html`] draws the bombsite
//! picture and the plugin's own text in the side's colour ([`site_html`]);
//! [`BadgeStyle::Overlay`] (the default) puts the site at the top of the
//! screen in the UI kit, the letter big in the side's look ([`site_overlay`]),
//! and falls back to the vanilla text for players without the kit.
//!
//! Modelled on cs2-instadefuse and cs2-instaplant (B3none, GPL-3.0),
//! CS2InstantDefuse (LordFetznschaedl, GPL-3.0), Instant-Defuse (eyal282,
//! GPL-3.0) and SwiftlyS2-Retakes (a2Labs): the rules follow them, the code is
//! our own.
//!
//! The SDK has no event handlers of its own, so a plugin wires the events to
//! these functions and names one `#[handler]` for the next-frame work:
//!
//! ```ignore
//! use csrs::bomb::{self, Rules};
//!
//! #[event] fn on_begin_defuse(ctx: &mut Ctx, _ev: events::EventBombBegindefuse) { let _ = bomb::later(ctx, "bomb_check"); }
//! #[event] fn on_begin_plant(ctx: &mut Ctx, ev: events::EventBombBeginplant) { if let Some(p) = ev.userid() { let _ = bomb::plant_later(ctx, "bomb_plant", p); } }
//! // and bomb::later(ctx, "bomb_check") on player_death, inferno_expire,
//! // inferno_extinguish and hegrenade_detonate while a bomb is planted.
//!
//! #[handler] fn bomb_check(ctx: &mut Ctx) {
//!     if let Some(out) = bomb::check_defuse(ctx, &rules) { /* tell people */ }
//! }
//! #[handler] fn bomb_plant(ctx: &mut Ctx, slot: i32) { bomb::instant_plant(ctx, Player::from_slot(slot)); }
//! ```

use serde::{Deserialize, Serialize};

use crate::entity::{Entity, Team, Vector};
use crate::grenades::GrenadeKind;
use crate::schema::{CC4, CCSPlayerController, CCSPlayerPawn, CPlantedC4, EntityClass};
use crate::{Ctx, Player};

/// A bomb site. Stored as "A" / "B".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Site {
    A,
    B,
}

impl Site {
    pub const ALL: [Site; 2] = [Site::A, Site::B];

    /// From what people type: "a", "B", "siteb"...
    pub fn parse(s: &str) -> Option<Site> {
        let s = s.trim().to_ascii_uppercase();
        match s.trim_start_matches("SITE").trim() {
            "A" => Some(Site::A),
            "B" => Some(Site::B),
            _ => None,
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Site::A => "A",
            Site::B => "B",
        }
    }

    /// The game's number for it (`CPlantedC4.m_nBombSite`, [`spawn_planted`]).
    pub fn index(self) -> i32 {
        match self {
            Site::A => 0,
            Site::B => 1,
        }
    }

    /// The site a `func_bomb_target` is.
    pub fn of_target(target: crate::schema::CBombTarget) -> Site {
        if target.is_bomb_site_b() { Site::B } else { Site::A }
    }
}

impl std::fmt::Display for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.letter())
    }
}

/// Seconds to defuse with a kit.
pub const DEFUSE_KIT: f32 = 5.0;
/// Seconds to defuse without one.
pub const DEFUSE_NO_KIT: f32 = 10.0;

/// Projectiles that can still hurt the defuser once they land (the
/// incendiary flies as a molotov projectile).
const THREATS: [&str; 2] = [GrenadeKind::He.projectile_class(), GrenadeKind::Molotov.projectile_class()];

/// How instant defuse decides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// Fire closer than this to the bomb (units) blocks an instant defuse (0: fire never blocks).
    pub fire_radius: f32,
    /// An HE or molotov in the air blocks an instant defuse.
    pub block_on_grenades: bool,
    /// Not enough time left: the bomb goes off at once (false: the defuse runs on and fails by itself).
    pub explode_if_too_late: bool,
    /// Not enough time without a kit, but another living CT has one: let the round play on.
    pub wait_for_kit: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { fire_radius: 250.0, block_on_grenades: true, explode_if_too_late: true, wait_for_kit: true }
    }
}

/// What the game looks like when someone defuses (see [`judge`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Situation {
    /// The bomb is ticking and can be defused.
    pub defusable: bool,
    pub ts_alive: usize,
    /// A grenade or fire that could still kill the defuser.
    pub threat: bool,
    /// Seconds until the bomb goes off.
    pub bomb_left: f32,
    /// Seconds the defuse still needs.
    pub defuse_left: f32,
    pub has_kit: bool,
    pub teammate_kit: bool,
}

/// What to do about a defuse.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Verdict {
    /// Not an instant-defuse situation (no bomb, nobody defusing, Ts alive).
    Play,
    /// Fire or a grenade near the bomb: the defuse runs as usual.
    Threat,
    /// Defused now, with this many seconds on the bomb.
    Defuse { left: f32 },
    /// Too late by `short` seconds: the bomb goes off now (or would anyway).
    TooLate { short: f32 },
    /// Too late without a kit, but a teammate with one could still make it.
    WaitForKit,
}

/// The rules, without the game: whether a defuse is instant.
pub fn judge(s: &Situation, rules: &Rules) -> Verdict {
    if !s.defusable || s.ts_alive > 0 {
        return Verdict::Play;
    }
    if s.threat {
        return Verdict::Threat;
    }
    if s.bomb_left > s.defuse_left {
        return Verdict::Defuse { left: s.bomb_left };
    }
    if rules.wait_for_kit && !s.has_kit && s.teammate_kit && s.bomb_left > DEFUSE_KIT {
        return Verdict::WaitForKit;
    }
    Verdict::TooLate { short: s.defuse_left - s.bomb_left }
}

/// Seconds a defuse still needs: from the game's countdown when it is set
/// (a defuse under way), else the full time for the kit.
pub fn defuse_left(countdown: f32, now: f32, has_kit: bool) -> f32 {
    let full = if has_kit { DEFUSE_KIT } else { DEFUSE_NO_KIT };
    let left = countdown - now;
    if countdown > 0.0 && left > 0.0 && left <= full + 0.5 { left } else { full }
}

/// What [`check_defuse`] did, for the plugin's messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub defuser: Player,
    pub verdict: Verdict,
}

// ---------------------------------------------------------------------------
// Game access
// ---------------------------------------------------------------------------

pub fn planted(ctx: &Ctx) -> Option<(Entity, CPlantedC4)> {
    let e = ctx.entities_by_class("planted_c4").into_iter().next()?;
    // SAFETY: "planted_c4" entities are CPlantedC4.
    Some((e, unsafe { CPlantedC4::from_entity(e) }))
}

pub fn has_kit(p: Player) -> bool {
    p.controller().is_some_and(|c| CCSPlayerController::from(c).pawn_has_defuser())
}

/// The player defusing the bomb, if someone is: the bomb's defuser, else a
/// living CT whose pawn says it is defusing.
pub fn defuser(ctx: &Ctx, c4: &CPlantedC4) -> Option<Player> {
    let by_bomb = c4.bomb_defuser().filter(|_| c4.being_defused()).map(|pawn| Entity::from(pawn).index());
    ctx.players().filter(|p| p.is_alive() && p.team() == Team::CounterTerrorist).find(|p| {
        let Some(pw) = p.pawn() else { return false };
        match by_bomb {
            Some(index) => pw.index() == index,
            None => CCSPlayerPawn::try_from(pw).is_ok_and(|cs| cs.is_defusing()),
        }
    })
}

/// A live grenade, or fire within `rules.fire_radius` of `pos`.
pub fn threat_near(ctx: &Ctx, pos: Vector, rules: &Rules) -> bool {
    if rules.block_on_grenades && THREATS.iter().any(|c| !ctx.entities_by_class(c).is_empty()) {
        return true;
    }
    rules.fire_radius > 0.0
        && ctx.entities_by_class(crate::weapons::FIRE).into_iter().filter_map(|e| e.origin()).any(|o| o.distance(pos) <= rules.fire_radius)
}

/// Queues `handler` for the next frame, where it calls [`check_defuse`]
/// (the game sets the defuse countdown after `bomb_begindefuse`).
pub fn later(ctx: &Ctx, handler: &str) -> crate::Result<()> {
    ctx.post(handler, &())
}

/// Instant defuse: judges the defuse under way, if any, and defuses the bomb
/// or blows it up. `None` when nobody is defusing.
pub fn check_defuse(ctx: &Ctx, rules: &Rules) -> Option<Outcome> {
    let (e, c4) = planted(ctx)?;
    let p = defuser(ctx, &c4)?;
    let now = ctx.curtime();
    let kit = has_kit(p);
    let s = Situation {
        defusable: c4.bomb_ticking() && !c4.cannot_be_defused() && !c4.has_exploded() && !c4.bomb_defused(),
        ts_alive: ctx.players().filter(|q| q.is_alive() && q.team() == Team::Terrorist).count(),
        threat: e.origin().is_some_and(|pos| threat_near(ctx, pos, rules)),
        bomb_left: c4.c4_blow() - now,
        defuse_left: defuse_left(c4.defuse_count_down(), now, kit),
        has_kit: kit,
        teammate_kit: ctx.players().filter(|q| *q != p && q.is_alive() && q.team() == Team::CounterTerrorist).any(has_kit),
    };
    let verdict = judge(&s, rules);
    match verdict {
        Verdict::Defuse { .. } => {
            c4.set_defuse_count_down(now);
        }
        Verdict::TooLate { .. } if rules.explode_if_too_late => {
            c4.set_c4_blow(now);
        }
        _ => {}
    }
    Some(Outcome { defuser: p, verdict })
}

/// Queues `handler(slot: i32)` for the next frame, where it calls
/// [`instant_plant`] (the C4 starts arming after `bomb_beginplant`).
pub fn plant_later(ctx: &Ctx, handler: &str, planter: Player) -> crate::Result<()> {
    ctx.post(handler, &planter.slot)
}

/// Instant plant: completes the plant the player has started. False if they
/// aren't planting.
pub fn instant_plant(ctx: &Ctx, p: Player) -> bool {
    let Some(w) = p.pawn().filter(|pw| pw.is_alive()).and_then(|pw| pw.active_weapon()) else { return false };
    if w.classname() != "weapon_c4" {
        return false;
    }
    // SAFETY: "weapon_c4" entities are CC4.
    let c4 = unsafe { CC4::from_entity(w) };
    if !c4.started_arming() {
        return false;
    }
    c4.set_armed_time(ctx.curtime())
}

/// The bomb timer when `mp_c4timer` can't be read (the game's default).
pub const DEFAULT_C4_TIMER: f32 = 40.0;

/// Spawns a ticking `planted_c4` at `pos` on bomb site `site` ([`Site::index`]),
/// as if it had just been planted (`mp_c4timer` seconds to go), and tells the
/// game rules a bomb is planted: a round that starts with the bomb down. The
/// game's events for it (`bomb_planted`) don't fire. Needs the `entities`
/// capability.
pub fn spawn_planted(ctx: &Ctx, pos: Vector, site: i32) -> bool {
    let Some(e) = ctx.create_entity("planted_c4") else { return false };
    // SAFETY: "planted_c4" entities are CPlantedC4.
    let c4 = unsafe { CPlantedC4::from_entity(e) };
    c4.set_bomb_site(site);
    c4.set_bomb_ticking(true);
    c4.set_cannot_be_defused(false);
    c4.set_has_exploded(false);
    c4.set_bomb_defused(false);
    // Placed before spawning (where it initialises) and again after (the spawn moves it).
    e.teleport(Some(pos), Some(Vector::default()), Some(Vector::default()));
    if !e.spawn() {
        e.remove();
        return false;
    }
    e.teleport(Some(pos), Some(Vector::default()), Some(Vector::default()));
    let timer = ctx.convar_as::<f32>("mp_c4timer").filter(|t| *t > 0.0).unwrap_or(DEFAULT_C4_TIMER);
    c4.set_timer_length(timer);
    c4.set_c4_blow(ctx.curtime() + timer);
    if let Some(r) = crate::gamerules::game_rules(ctx) {
        r.set_bomb_planted(true);
        r.set_bomb_defused(false);
    }
    true
}

/// Who a site badge is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteRole {
    /// Holds the site (retakes Terrorists, executes Counter-Terrorists).
    Defend,
    /// Takes the planted site back (retakes Counter-Terrorists).
    Retake,
    /// Goes onto the site (executes Terrorists).
    Attack,
    Watch,
}

/// The game's localization token for a site badge: `#GameUI_Retake_DefendA`
/// ("Defend Site A!"), `#GameUI_Retake_RetakeA` ("Retake Site A!"),
/// `#SFUI_Radio_Go_A` ("Bombsite A!") for attackers, `#SFUI_BombZoneA`
/// ("Bomb Site A") for spectators. The client shows it in its own language.
/// `None` for a site other than A or B.
pub fn site_token(site: &str, role: SiteRole) -> Option<&'static str> {
    let b = match site.trim().to_ascii_uppercase().as_str() {
        "A" => false,
        "B" => true,
        _ => return None,
    };
    Some(match (role, b) {
        (SiteRole::Defend, false) => "#GameUI_Retake_DefendA",
        (SiteRole::Defend, true) => "#GameUI_Retake_DefendB",
        (SiteRole::Retake, false) => "#GameUI_Retake_RetakeA",
        (SiteRole::Retake, true) => "#GameUI_Retake_RetakeB",
        (SiteRole::Attack, false) => "#SFUI_Radio_Go_A",
        (SiteRole::Attack, true) => "#SFUI_Radio_Go_B",
        (SiteRole::Watch, false) => "#SFUI_BombZoneA",
        (SiteRole::Watch, true) => "#SFUI_BombZoneB",
    })
}

/// How the site badge looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeStyle {
    /// [`site_overlay`]: the UI kit's overlay at the top of the screen (the
    /// vanilla text for players without the kit).
    #[default]
    Overlay,
    /// The game's own text ([`site_token`]) as a centre print, in each
    /// player's language; the plugin's text where there is no token.
    Vanilla,
    /// [`site_html`]: the site's picture, the plugin's title in the side's
    /// colour and a line under it.
    Html,
}

impl BadgeStyle {
    /// `"overlay"` (also `"kit"`, `"ui"`), `"vanilla"` (also `"valve"`,
    /// `"game"`) or `"html"` (also `"picture"`, `"custom"`).
    pub fn parse(raw: &str) -> Option<BadgeStyle> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "overlay" | "kit" | "ui" => Some(BadgeStyle::Overlay),
            "vanilla" | "valve" | "game" => Some(BadgeStyle::Vanilla),
            "html" | "picture" | "custom" => Some(BadgeStyle::Html),
            _ => None,
        }
    }
}

/// What [`show_site`] sends: a centre print (a `#token` the client
/// localizes, or plain text) or centre HTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Badge {
    Center(String),
    Html(String),
}

/// The badge for one player: the token of `role` in the vanilla style
/// (`title` where there is none), else [`site_html`] with `title`, `sub`
/// and `image`.
pub fn site_badge(style: BadgeStyle, site: &str, role: SiteRole, title: &str, sub: &str, image: &str) -> Badge {
    match (style, site_token(site, role)) {
        (BadgeStyle::Vanilla | BadgeStyle::Overlay, Some(token)) => Badge::Center(token.to_string()),
        (BadgeStyle::Vanilla | BadgeStyle::Overlay, None) => Badge::Center(title.to_string()),
        (BadgeStyle::Html, _) => Badge::Html(site_html(site, matches!(role, SiteRole::Defend | SiteRole::Attack), title, sub, image)),
    }
}

/// Shows [`site_badge`] to a player (HTML for `secs` seconds; a centre
/// print stays a few seconds, so send it again to keep it up).
#[allow(clippy::too_many_arguments)]
pub fn show_site(p: crate::Player, style: BadgeStyle, site: &str, role: SiteRole, title: &str, sub: &str, image: &str, secs: i32) {
    if style == BadgeStyle::Overlay && crate::ui::enabled(p) {
        site_overlay(site, p.side(), title, sub).secs(secs.max(1) as f32).show(p);
        return;
    }
    match site_badge(style, site, role, title, sub, image) {
        Badge::Center(text) => p.print_center(text),
        Badge::Html(html) => {
            p.print_center_html(html, secs);
        }
    }
}

/// The site at the top of the screen, in the UI kit: the letter big in the
/// side's colour beside `title` ("Retake B") and `sub` (the round type, the
/// players), on the side's look (`side`: the player's side, `None` watching).
pub fn site_overlay(site: &str, side: Option<crate::side::Side>, title: &str, sub: &str) -> crate::ui::Overlay {
    use crate::side::Side;
    use crate::ui::{Block, Overlay, Place, Width};
    let letter = site.trim().to_ascii_uppercase();
    let colour = match side {
        Some(Side::T) => "t-400",
        Some(Side::Ct) => "ct-400",
        None => "slate-300",
    };
    let mut o = Overlay::named("site").place(Place::Top).width(Width::Medium).panel();
    if let Some(s) = side {
        o = o.team(s);
    }
    o.blocks(
        "items-center gap-4",
        [
            Block::text(letter).class(&format!("w-20 text-6xl font-black font-condensed text-center text-{colour}")),
            Block::text(title).subtitle(sub).class("content-center text-3xl font-condensed uppercase tracking-wide text-white sub-base"),
        ],
    )
}

/// Center-screen HTML for "this round is about site A": the site's picture
/// (`image`, with `{site}` replaced by `a` / `b`; empty: none), `title` in
/// the side's colour (orange defending, blue retaking) and `sub` under it.
/// Show it with `Player::print_center_html`.
pub fn site_html(site: &str, defending: bool, title: &str, sub: &str, image: &str) -> String {
    let letter = site.trim().to_ascii_uppercase();
    let colour = if defending { "#ff9b26" } else { "#5fa8ff" };
    let mut html = String::new();
    if !image.trim().is_empty() {
        let src = image.trim().replace("{site}", &letter.to_ascii_lowercase()).replace("{SITE}", &letter);
        html.push_str(&format!("<img src='{src}' width='96' height='96'><br>"));
    }
    html.push_str(&format!("<font class='fontSize-xxl fontWeight-Bold' color='{colour}'>{}</font>", escape(title)));
    if !sub.is_empty() {
        html.push_str(&format!("<br><font class='fontSize-l' color='#d0d6dc'>{}</font>", escape(sub)));
    }
    html
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_read_and_store_as_letters() {
        assert_eq!(Site::parse(" b "), Some(Site::B));
        assert_eq!(Site::parse("siteA"), Some(Site::A));
        assert_eq!(Site::parse("c"), None);
        assert_eq!((Site::B.letter(), Site::B.index(), Site::A.index()), ("B", 1, 0));
        assert_eq!(serde_json::to_string(&Site::B).unwrap(), "\"B\"");
    }

    /// Every threat is a projectile the game makes (the incendiary's is the molotov's).
    #[test]
    fn threats_are_real_projectiles() {
        assert!(THREATS.iter().all(|c| crate::grenades::is_projectile(c)), "{THREATS:?}");
    }

    fn s(ts: usize, bomb: f32, defuse: f32, kit: bool, mate: bool) -> Situation {
        Situation { defusable: true, ts_alive: ts, threat: false, bomb_left: bomb, defuse_left: defuse, has_kit: kit, teammate_kit: mate }
    }

    #[test]
    fn defuses_only_when_every_t_is_dead() {
        let r = Rules::default();
        assert_eq!(judge(&s(1, 30.0, 5.0, true, false), &r), Verdict::Play);
        assert_eq!(judge(&s(0, 30.0, 5.0, true, false), &r), Verdict::Defuse { left: 30.0 });
        assert_eq!(judge(&Situation { defusable: false, ..s(0, 30.0, 5.0, true, false) }, &r), Verdict::Play);
    }

    #[test]
    fn threats_block() {
        let r = Rules::default();
        assert_eq!(judge(&Situation { threat: true, ..s(0, 30.0, 5.0, true, false) }, &r), Verdict::Threat);
    }

    #[test]
    fn time_and_kits() {
        let r = Rules::default();
        // 7 s left: a kit makes it, no kit doesn't.
        assert_eq!(judge(&s(0, 7.0, 5.0, true, false), &r), Verdict::Defuse { left: 7.0 });
        assert_eq!(judge(&s(0, 7.0, 10.0, false, false), &r), Verdict::TooLate { short: 3.0 });
        // A teammate with a kit could still make it.
        assert_eq!(judge(&s(0, 7.0, 10.0, false, true), &r), Verdict::WaitForKit);
        assert_eq!(judge(&s(0, 7.0, 10.0, false, true), &Rules { wait_for_kit: false, ..r.clone() }), Verdict::TooLate { short: 3.0 });
        // Under 5 s nobody makes it.
        assert_eq!(judge(&s(0, 4.0, 10.0, false, true), &r), Verdict::TooLate { short: 6.0 });
        // A defuse already under way: only what's left of it counts.
        assert_eq!(judge(&s(0, 4.0, 3.0, false, false), &r), Verdict::Defuse { left: 4.0 });
    }

    #[test]
    fn defuse_time_left() {
        assert_eq!(defuse_left(0.0, 100.0, true), 5.0);
        assert_eq!(defuse_left(0.0, 100.0, false), 10.0);
        assert_eq!(defuse_left(110.0, 100.0, false), 10.0);
        assert!((defuse_left(103.0, 100.0, false) - 3.0).abs() < 1e-4);
        // A stale countdown (in the past, or from a longer defuse) is ignored.
        assert_eq!(defuse_left(90.0, 100.0, true), 5.0);
        assert_eq!(defuse_left(120.0, 100.0, true), 5.0);
    }

    #[test]
    fn site_html_badge() {
        let h = site_html("b", false, "RETAKE B", "3 vs 4 · <full>", "file://{images}/icons/ui/map_bombzone_{site}.svg");
        assert!(h.starts_with("<img src='file://{images}/icons/ui/map_bombzone_b.svg'"), "{h}");
        assert!(h.contains("RETAKE B") && h.contains("&lt;full&gt;"), "{h}");
        assert!(!site_html("a", true, "DEFEND A", "", "").contains("<img"));
        assert_ne!(site_html("a", true, "A", "", ""), site_html("a", false, "A", "", ""), "defending and retaking in their own colours");
    }

    #[test]
    fn vanilla_badge_uses_the_game_text() {
        assert_eq!(site_token("a", SiteRole::Retake), Some("#GameUI_Retake_RetakeA"));
        assert_eq!(site_token(" B ", SiteRole::Defend), Some("#GameUI_Retake_DefendB"));
        assert_eq!(site_token("b", SiteRole::Watch), Some("#SFUI_BombZoneB"));
        assert_eq!(site_token("A", SiteRole::Attack), Some("#SFUI_Radio_Go_A"));
        assert_eq!(site_token("C", SiteRole::Retake), None);
        assert_eq!(site_badge(BadgeStyle::Vanilla, "B", SiteRole::Retake, "Retake B", "x", ""), Badge::Center("#GameUI_Retake_RetakeB".into()));
        assert_eq!(site_badge(BadgeStyle::Vanilla, "C", SiteRole::Retake, "Retake C", "x", ""), Badge::Center("Retake C".into()), "no token: our text");
        assert_eq!(site_badge(BadgeStyle::Html, "A", SiteRole::Defend, "Defend A", "", ""), Badge::Html(site_html("A", true, "Defend A", "", "")), "defending: the defenders' colour");
        assert_eq!(BadgeStyle::parse(" Vanilla "), Some(BadgeStyle::Vanilla));
        assert_eq!(BadgeStyle::parse("html"), Some(BadgeStyle::Html));
        assert_eq!(BadgeStyle::parse("x"), None);
        assert_eq!(BadgeStyle::parse("overlay"), Some(BadgeStyle::Overlay));
        assert_eq!(BadgeStyle::default(), BadgeStyle::Overlay);
        assert_eq!(site_badge(BadgeStyle::Overlay, "A", SiteRole::Defend, "Defend A", "", ""), Badge::Center("#GameUI_Retake_DefendA".into()), "without the kit: the vanilla text");
    }
}
