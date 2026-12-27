//! Tags: chat lines with a tag and colours.
//!
//! A player's tag is the first of: the one they wear from the shop, the first
//! of the `tags` in config.toml that is theirs (by permission or SteamID),
//! their rank. `!tag` hides it.
//!
//! The game has no way to colour a chat line, so the plugin stops `say` and
//! sends the line itself, to the people the game would have sent it to. Lines
//! that are commands, and those of players without a tag, are left to the game.
//! Every plugin that listens to `say` is asked even when another one blocked
//! it, so a gag has to be asked for (admin's `gagged`).

use csrs::action::Outcome;
use csrs::colors;
use csrs::prelude::*;
use ranks_api::{RankInfo, StatsReq};

plugin! { name: "Tags", author: "csrs", description: "Chat tags by permission, rank or from the shop" }

permissions! {
    "tags.vip" => { default: op, description: "The VIP tag of the default settings" },
}

/// Tags settings.
#[derive(Serialize, Deserialize, Config)]
#[serde(default)]
struct Settings {
    /// Players without another tag get their rank (the ranks plugin).
    rank_tag: bool,
    /// The colours of a rank's tag.
    rank_color: String,
    /// What dead players write is shown to the living too.
    dead_to_all: bool,
    /// Lines starting with one of these characters are left to the game (other
    /// plugins' commands, such as match's `.ready`).
    leave_alone: String,
    /// Write the lines to the server's log (the game doesn't log the ones it didn't send).
    log: bool,
    /// Who gets which tag; the first that fits. `permission` or `steamid`
    /// (SteamID64) says whose it is. Colours are tags such as {gold} or {team}.
    tags: Vec<Tag>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Tag {
    permission: String,
    steamid: String,
    tag: String,
    name_color: String,
    text_color: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            rank_tag: true,
            rank_color: "{silver}".into(),
            dead_to_all: true,
            leave_alone: ".".into(),
            log: true,
            tags: vec![Tag { permission: "tags.vip".into(), tag: "{gold}[VIP]".into(), name_color: "{team}".into(), ..Tag::default() }],
        }
    }
}

const TEAM_COLOR: &str = "{team}";
/// The game's own limit on a chat line.
const LONGEST_LINE: usize = 127;

fn hidden_key(steamid: u64) -> String {
    format!("hidden:{steamid}")
}

/// The tag a player's lines carry.
fn tag_of(ctx: &Ctx, settings: &Settings, p: Player) -> Option<Tag> {
    let sid = p.steamid();
    let mine = settings.tags.iter().find(|t| (!t.permission.is_empty() && p.has_permission(&t.permission)) || t.steamid.parse() == Ok(sid)).cloned();
    // A bought tag keeps the colours of the player's own.
    if let Some(tag) = ctx.call::<_, String>("shop", "tag", &sid).ok().filter(|t| !t.is_empty()) {
        return Some(Tag { tag, ..mine.unwrap_or_default() });
    }
    mine.or_else(|| {
        let info: RankInfo = ctx.call::<_, Option<RankInfo>>("ranks", "stats", &StatsReq { steamid: sid, ..Default::default() }).ok().filter(|_| settings.rank_tag)??;
        (!info.rank_id.is_empty()).then(|| Tag { tag: format!("{}[{}]", settings.rank_color, info.rank), ..Tag::default() })
    })
}

/// What someone typed, without colours or control characters: only the plugin
/// decides how a line looks.
fn plain(text: &str) -> String {
    let mut text: String = text.chars().filter(|c| !c.is_control()).take(LONGEST_LINE).collect();
    loop {
        // Again until nothing changes: taking a tag out can make another one.
        let stripped = colors::strip(&text);
        if stripped == text {
            return stripped.trim().to_string();
        }
        text = stripped;
    }
}

/// Sends the line with the player's tag; `Continue` leaves it to the game.
fn chat(ctx: &Ctx, args: &Args, team_only: bool) -> HookResult {
    let Some(p) = ctx.caller().player().filter(|p| !p.is_bot()) else { return HookResult::Continue };
    let raw = args.raw().trim();
    let text = plain(raw.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(raw));
    let settings = ctx.config_or_default::<Settings>();
    let (public, silent) = ctx.chat_triggers();
    let command = [public.as_str(), silent.as_str()].iter().any(|t| !t.is_empty() && text.starts_with(t)) || text.starts_with(|c| settings.leave_alone.contains(c));
    if text.is_empty() || command || ctx.store().get::<bool>(&hidden_key(p.steamid())).is_some() {
        return HookResult::Continue;
    }
    let Some(tag) = tag_of(ctx, &settings, p) else { return HookResult::Continue };
    if ctx.call::<_, bool>("admin", "gagged", &p.steamid()).unwrap_or(false) {
        // admin blocks the line and tells them why.
        return HookResult::Continue;
    }
    let dead = p.side().is_some() && !p.is_alive();
    let name_color = if tag.name_color.is_empty() { TEAM_COLOR } else { &tag.name_color };
    let line = format!("{}{{default}} {name_color}{}{{default}}: {}{text}", tag.tag, plain(&p.name()), tag.text_color);
    let hears = |q: &Player| *q == p || ((!team_only || q.team() == p.team()) && (!dead || settings.dead_to_all || !q.is_alive()));
    for q in ctx.players().filter(|q| !q.is_bot()).filter(hears) {
        let mut before = String::new();
        if dead {
            before += &format!("{} ", ctx.t(Some(q), "dead", &[]));
        }
        if team_only {
            before += &format!("{} ", ctx.t(Some(q), "team", &[]));
        }
        q.print_chat(format!("{before}{line}"));
    }
    if settings.log {
        info!("{}{} <{}>: {text}", if team_only { "(team) " } else { "" }, p.name(), p.steamid());
    }
    HookResult::Handled
}

#[command_listener("say")]
fn say(ctx: &mut Ctx, args: Args) -> HookResult {
    chat(ctx, &args, false)
}

#[command_listener("say_team")]
fn say_team(ctx: &mut Ctx, args: Args) -> HookResult {
    chat(ctx, &args, true)
}

/// Show or hide your chat tag.
#[action(player_only, image = "i-player")]
fn tag(ctx: &mut Ctx) -> Outcome {
    let key = hidden_key(ctx.caller().player_only().steamid());
    if ctx.store().remove(&key) {
        return Outcome::ok(ctx.tr("shown", &[]));
    }
    match ctx.store().set(&key, &true) {
        Ok(()) => Outcome::ok(ctx.tr("hidden", &[])),
        Err(e) => Outcome::err(e.message()),
    }
}

#[cfg(test)]
mod tests {
    use csrs::Side;
    use csrs::prelude::*;
    use csrs::testing::TestServer;
    use ranks_api::{RankInfo, StatsReq};

    /// Types a line; what `reader` sees of it (nothing: the game shows it).
    fn says(t: &TestServer, p: Player, reader: Player, command: &str) -> Vec<String> {
        t.take_printed();
        t.command(p, command);
        t.printed_to(reader)
    }

    #[test]
    fn a_tag_by_permission() {
        let t = TestServer::start();
        let (ana, bob) = (t.player("Ana"), t.player("Bob"));
        assert_eq!(says(&t, ana, bob, "say hello"), [""; 0]);
        t.grant(ana, "tags.vip");
        assert_eq!(says(&t, ana, bob, "say \"hello there\""), ["[VIP] Ana: hello there"]);
        assert_eq!(says(&t, ana, bob, "say \"{gr{red}een}hi\""), ["[VIP] Ana: hi"], "no colours of their own");
        assert_eq!(says(&t, ana, bob, "say !shop"), [""; 0]);
        assert_eq!(says(&t, ana, bob, "say .ready"), [""; 0]);
        t.chat(ana, "!tag");
        assert_eq!(says(&t, ana, bob, "say hello"), [""; 0]);
        t.chat(ana, "!tag");
        assert_eq!(says(&t, ana, bob, "say hello").len(), 1);
    }

    #[test]
    fn team_lines_and_the_dead() {
        let t = TestServer::start();
        let (ana, bob, rui) = (t.player("Ana"), t.player("Bob"), t.player("Rui"));
        t.grant(ana, "tags.vip");
        t.spawn(ana, Side::Ct);
        t.spawn(rui, Side::Ct);
        t.spawn(bob, Side::T);
        assert_eq!(says(&t, ana, rui, "say_team rush"), ["(TEAM) [VIP] Ana: rush"]);
        assert_eq!(says(&t, ana, bob, "say_team rush"), [""; 0]);
        ana.slay();
        assert_eq!(says(&t, ana, bob, "say gg"), ["*DEAD* [VIP] Ana: gg"]);
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "dead_to_all"), "false");
        t.tick();
        assert_eq!(says(&t, ana, bob, "say gg"), [""; 0]);
        assert_eq!(says(&t, ana, ana, "say gg").len(), 1);
    }

    #[test]
    fn the_shop_then_the_rank() {
        let t = TestServer::start();
        let (ana, bob) = (t.player("Ana"), t.player("Bob"));
        t.mock_export("ranks", "stats", |r: StatsReq| Some(RankInfo { steamid: r.steamid, rank_id: "gn1".into(), rank: "Gold Nova I".into(), ..Default::default() }));
        assert_eq!(says(&t, ana, bob, "say hi"), ["[Gold Nova I] Ana: hi"]);
        t.mock_export("shop", "tag", |_: u64| "{red}[ACE]".to_string());
        assert_eq!(says(&t, ana, bob, "say hi"), ["[ACE] Ana: hi"]);
    }

    #[test]
    fn a_gagged_player_stays_quiet() {
        let t = TestServer::start();
        let (ana, bob) = (t.player("Ana"), t.player("Bob"));
        t.grant(ana, "tags.vip");
        t.mock_export("admin", "gagged", |_: u64| true);
        assert_eq!(says(&t, ana, bob, "say hi"), [""; 0]);
    }

    #[test]
    fn translations() {
        let t = TestServer::start();
        csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &["shown", "hidden"]);
    }
}
