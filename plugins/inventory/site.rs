//! Saving on the website what happens in game: the skins picked with `!skins`
//! and the StatTrak kills. Needs the server's own key (`api_key`): without it,
//! picks stay on this server (`picks.rs`) and so do the kills, until the
//! website next says what the player has.
//!
//! Nothing is lost while the website is down: picks wait in the plugin's store
//! and kills in [`KILLS`], and both are tried again on a timer.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use csrs::prelude::*;
use serde_json::{Value, json};

use crate::model::{Equipped, Item};
use crate::picks::{self, Pick, Place};

/// How long after the last pick it is saved: trying skins on is one save.
const SETTLE: Duration = Duration::from_secs(3);
/// Between tries to save the kills, and what a try before could not save.
const RETRY: Duration = Duration::from_secs(20);
/// The most kills one request may have.
const KILLS_MAX: u32 = 1000;
const KV_TIMER: &str = "site_timer";
const STORE_KILLS: &str = "kills";

/// Kills the website doesn't have yet, by SteamID and the item's id there.
static KILLS: Mutex<Option<HashMap<(u64, i32), u32>>> = Mutex::new(None);
/// Players with a save on its way.
static SAVING: Mutex<Option<HashSet<u64>>> = Mutex::new(None);
static SAVING_KILLS: AtomicBool = AtomicBool::new(false);
/// The website refused the key: no more tries until the settings change.
static KEY_REFUSED: AtomicBool = AtomicBool::new(false);
/// How many saves were answered: what was asked before the last one is old.
static ANSWERS: AtomicU64 = AtomicU64::new(0);

/// A failed request: the website's status, if it answered.
type Failure = (Option<u16>, String);

/// The website said no to this very request: the same again is no use.
fn refused(status: Option<u16>) -> bool {
    matches!(status, Some(400 | 404 | 405 | 413 | 422))
}

fn with_kills<R>(f: impl FnOnce(&mut HashMap<(u64, i32), u32>) -> R) -> R {
    f(KILLS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new))
}

fn with_saving<R>(f: impl FnOnce(&mut HashSet<u64>) -> R) -> R {
    f(SAVING.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashSet::new))
}

/// This server may write on the website.
pub fn linked(ctx: &Ctx) -> bool {
    !crate::config(ctx).api_key.trim().is_empty()
}

pub fn answers() -> u64 {
    ANSWERS.load(Ordering::Acquire)
}

pub fn load(ctx: &Ctx) -> Result<()> {
    let saved: Vec<(u64, i32, u32)> = ctx.store().get(STORE_KILLS).unwrap_or_default();
    with_kills(|k| *k = saved.into_iter().map(|(steamid, uid, n)| ((steamid, uid), n)).collect());
    with_saving(HashSet::clear);
    settings_changed(ctx)
}

pub fn unload(ctx: &Ctx) -> Result<()> {
    let left: Vec<(u64, i32, u32)> = with_kills(|k| k.iter().map(|(&(steamid, uid), &n)| (steamid, uid, n)).collect());
    ctx.store().set(STORE_KILLS, &left)
}

pub fn settings_changed(ctx: &Ctx) -> Result<()> {
    KEY_REFUSED.store(false, Ordering::Relaxed);
    ctx.cancel_kept_timer(KV_TIMER);
    if linked(ctx) {
        ctx.keep_timer(KV_TIMER, ctx.schedule_every(RETRY, "save_again", &()))?;
    } else {
        info!("no api_key: what players pick with !skins stays on this server");
    }
    Ok(())
}

/// Posts JSON to the website (blocks: background threads only).
fn post(service: &str, key: &str, path: &str, body: &Value) -> std::result::Result<String, Failure> {
    let url = format!("{}{path}", service.trim_end_matches('/'));
    let answer = crate::agent().post(&url).header("Authorization", &format!("Bearer {}", key.trim())).content_type("application/json").send(body.to_string());
    match answer {
        Ok(mut r) => r.body_mut().read_to_string().map_err(|e| (None, e.to_string())),
        Err(ureq::Error::StatusCode(code)) => Err((Some(code), format!("status {code}"))),
        Err(e) => Err((None, e.to_string())),
    }
}

fn key_refused() {
    if !KEY_REFUSED.swap(true, Ordering::Relaxed) {
        warn!("the website refused this server's api_key: nothing is saved there until it is changed");
    }
}

/// A pick as the website takes it.
fn change(p: &Pick) -> Value {
    let (place, def) = match p.place {
        Place::Knife => ("knife", None),
        Place::Gloves => ("gloves", None),
        Place::Gun(def) => ("weapon", Some(def)),
    };
    let skin = p.item.as_ref().map(|i| {
        let mut skin = json!({ "paint": i.paint.unwrap_or(0), "seed": i.seed.unwrap_or(1) });
        if let Some(wear) = i.wear {
            // As text first: 0.1 and not 0.10000000149.
            skin["wear"] = json!(wear.to_string().parse::<f64>().unwrap_or(f64::from(wear)));
        }
        if let Some(n) = i.stattrak.filter(|n| *n >= 0) {
            skin["stattrak"] = json!(n);
        }
        skin
    });
    json!({ "team": p.team, "place": place, "def": p.def.or(def).or(p.item.as_ref().and_then(|i| i.def)), "skin": skin })
}

/// Saves the player's picks in a moment, once they stop changing them.
pub fn save_soon(ctx: &Ctx, player: Player) -> Result<()> {
    if linked(ctx) {
        let last = picks::of(ctx, player.steamid()).iter().map(|p| p.at).max().unwrap_or(0);
        ctx.schedule_in(SETTLE, "save_picks", &(player.steamid(), player.name(), last))?;
    }
    Ok(())
}

#[handler]
fn save_picks(ctx: &mut Ctx, data: (u64, String, u64)) {
    let (steamid, name, last) = data;
    // Something newer: its own save is on the way.
    if picks::of(ctx, steamid).iter().all(|p| p.at <= last) {
        save(ctx, steamid, name);
    }
}

/// Sends the picks the website doesn't have (nothing to do: does nothing).
pub fn save(ctx: &Ctx, steamid: u64, name: String) {
    let cfg = crate::config(ctx);
    if cfg.api_key.trim().is_empty() || KEY_REFUSED.load(Ordering::Relaxed) {
        return;
    }
    let sent: Vec<Pick> = picks::of(ctx, steamid).into_iter().filter(|p| !p.refused).collect();
    if sent.is_empty() || !with_saving(|s| s.insert(steamid)) {
        return;
    }
    let body = json!({ "userId": steamid.to_string(), "name": name, "changes": sent.iter().map(change).collect::<Vec<_>>() });
    let poster = ctx.poster();
    ctx.spawn(move || {
        let answer = post(&cfg.url, &cfg.api_key, "/api/game-skins", &body);
        let _ = poster.post("picks_saved", &(steamid, name, sent, answer));
    });
}

#[handler]
pub fn picks_saved(ctx: &mut Ctx, data: (u64, String, Vec<Pick>, std::result::Result<String, Failure>)) -> Result<()> {
    let (steamid, name, sent, answer) = data;
    with_saving(|s| s.remove(&steamid));
    let player = ctx.players().find(|p| p.steamid() == steamid);
    let answer = answer.and_then(|body| serde_json::from_str::<Equipped>(&body).map(|e| (body, e)).map_err(|e| (None, e.to_string())));
    let (body, site) = match answer {
        Ok(ok) => ok,
        Err((Some(401), _)) => {
            key_refused();
            return Ok(());
        }
        Err((status, e)) => {
            warn!("could not save the skins of {steamid} on the website: {e}");
            if refused(status) {
                picks::refuse(ctx, steamid, &sent)?;
                if let Some(p) = player {
                    ctx.tell(p, "save_refused", &[]);
                }
            }
            return Ok(());
        }
    };
    ANSWERS.fetch_add(1, Ordering::AcqRel);
    let left = picks::saved(ctx, steamid, &sent, &site)?;
    if let Some(p) = player {
        // They have it on already: no need to hand it out again.
        let (now, old) = picks::website_says(ctx, steamid, site)?;
        crate::save_inventories(ctx)?;
        p.data().set("inv_hash", &crate::body_hash(&body))?;
        crate::changed(ctx, p, &now, old.as_ref(), false)?;
    }
    if left {
        save(ctx, steamid, name);
    }
    Ok(())
}

/// Kills with an item of the website's.
pub fn add_kills(steamid: u64, uid: i32, n: u32) {
    with_kills(|k| *k.entry((steamid, uid)).or_default() += n);
}

/// Adds the kills the website doesn't have yet to what it said.
pub fn count_waiting(steamid: u64, site: &mut Equipped) {
    with_kills(|k| {
        for item in site.items_mut() {
            let waiting = item.uid.and_then(|uid| k.get(&(steamid, uid))).copied().unwrap_or(0);
            item.stattrak = item.stattrak.map(|n| if n >= 0 { n + waiting as i32 } else { n });
        }
    });
}

/// The timer: kills, and picks that could not be saved before.
#[handler]
fn save_again(ctx: &mut Ctx) {
    let players: Vec<(u64, String)> = ctx.players().filter(|p| !p.is_bot() && p.steamid() != 0).map(|p| (p.steamid(), p.name())).collect();
    for (steamid, name) in players {
        // Only what was picked since the website last answered counts (see `picks::settle`).
        if picks::settled(steamid) {
            save(ctx, steamid, name);
        }
    }
    save_kills(ctx);
}

pub fn save_kills(ctx: &Ctx) {
    let waiting: Vec<(u64, i32, u32)> = with_kills(|k| k.iter().map(|(&(steamid, uid), &n)| (steamid, uid, n.min(KILLS_MAX))).collect());
    let cfg = crate::config(ctx);
    if waiting.is_empty() || cfg.api_key.trim().is_empty() || KEY_REFUSED.load(Ordering::Relaxed) || SAVING_KILLS.swap(true, Ordering::AcqRel) {
        return;
    }
    let poster = ctx.poster();
    ctx.spawn(move || {
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                SAVING_KILLS.store(false, Ordering::Release);
            }
        }
        let _done = Done;
        for (steamid, uid, n) in waiting {
            if csrs::shutting_down() {
                return;
            }
            let answer = post(&cfg.url, &cfg.api_key, "/api/increment-item-stattrak", &json!({ "userId": steamid.to_string(), "targetUid": uid, "amount": n }));
            let status = answer.err().map(|(status, _)| status);
            let _ = poster.post("kills_saved", &(steamid, uid, n, status));
            // Down, or the key is wrong: the others wait for the next try too.
            if status.is_some_and(|s| !refused(s) && s != Some(409)) {
                return;
            }
        }
    });
}

/// `status`: `None` when saved, else the website's answer (if it gave one).
#[handler]
pub fn kills_saved(_ctx: &mut Ctx, data: (u64, i32, u32, Option<Option<u16>>)) {
    let (steamid, uid, n, failed) = data;
    match failed {
        Some(Some(401)) => return key_refused(),
        // An item they no longer have on is not worth asking about again.
        Some(status) if !refused(status) => return,
        _ => {}
    }
    with_kills(|k| {
        if let Some(left) = k.get_mut(&(steamid, uid)) {
            *left = left.saturating_sub(n);
            if *left == 0 {
                k.remove(&(steamid, uid));
            }
        }
    });
}

/// The kills counted on an item since it was sent.
pub fn kills_since(sent: &Item, now: &Item) -> u32 {
    (now.stattrak.unwrap_or(0) - sent.stattrak.unwrap_or(0)).max(0) as u32
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use csrs::Player;
    use csrs::testing::TestServer;
    use serde_json::{Value, json};

    use crate::model::TEAM_T;
    use crate::natives::INVENTORIES;
    use crate::picks::{self, Place};

    /// The website: answers `status` and `body` to everything, and keeps what it was sent.
    struct Website {
        url: String,
        answer: Arc<Mutex<(u16, String)>>,
        got: Arc<Mutex<Vec<(String, Value)>>>,
    }

    impl Website {
        fn start() -> Website {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let (answer, got) = (Arc::new(Mutex::new((200, "{}".to_string()))), Arc::new(Mutex::new(Vec::new())));
            let (a, g) = (answer.clone(), got.clone());
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let (mut first, mut length, mut key) = (String::new(), 0, String::new());
                    reader.read_line(&mut first).unwrap();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        let (name, value) = line.trim().split_once(": ").unwrap();
                        match name.to_lowercase().as_str() {
                            "content-length" => length = value.parse().unwrap(),
                            "authorization" => key = value.to_string(),
                            _ => {}
                        }
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    if first.starts_with("POST") {
                        assert_eq!(key, "Bearer the-key");
                        g.lock().unwrap().push((first.split(' ').nth(1).unwrap().to_string(), serde_json::from_slice(&body).unwrap()));
                    }
                    let (status, body) = a.lock().unwrap().clone();
                    let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                }
            });
            Website { url, answer, got }
        }

        fn answers(&self, status: u16, body: Value) {
            *self.answer.lock().unwrap() = (status, body.to_string());
        }

        fn sent(&self) -> Vec<(String, Value)> {
            std::mem::take(&mut self.got.lock().unwrap())
        }
    }

    fn start(site: &Website) -> (TestServer, Player) {
        let t = TestServer::start();
        std::fs::write(t.config_path(), format!("url = \"{}\"\napi_key = \"the-key\"\nrefresh_interval = 0\n", site.url)).unwrap();
        t.run(|ctx| super::settings_changed(ctx)).unwrap();
        let p = t.player_with_ui("Ana");
        t.wait_for_jobs();
        (t, p)
    }

    fn redline(uid: i32, kills: i32) -> Value {
        json!({ "tWeapons": { "7": { "def": 7, "paint": 282, "seed": 1, "wear": 0.6, "stattrak": kills, "uid": uid, "hash": format!("h{kills}"), "stickers": [], "keychains": [], "nametag": "" } } })
    }

    fn pick_redline(t: &TestServer, p: Player) {
        t.chat(p, "!skins ak-47 redline");
        t.window(p).click("AK-47 | Redline");
    }

    fn picks_of(t: &TestServer, p: Player) -> usize {
        t.run(|ctx| picks::of(ctx, p.steamid()).len())
    }

    fn kills(p: Player) -> Option<i32> {
        INVENTORIES.lock().unwrap().as_ref().and_then(|m| m.get(&p.steamid())?.at(TEAM_T, Place::Gun(7))?.stattrak)
    }

    /// What `player_death` does to the counts.
    fn kill(t: &TestServer, p: Player) {
        let n = kills(p).unwrap() + 1;
        INVENTORIES.lock().unwrap().as_mut().unwrap().get_mut(&p.steamid()).unwrap().weapon_mut(TEAM_T, 7, false).unwrap().stattrak = Some(n);
        t.run(|ctx| picks::count_kill(ctx, p.steamid(), TEAM_T, Place::Gun(7), n)).unwrap();
    }

    #[test]
    fn a_pick_is_saved_once_the_player_stops_choosing() {
        let site = Website::start();
        let (t, p) = start(&site);
        site.answers(200, redline(4, 0));
        t.chat(p, "!skins");
        t.window(p).click("AK-47");
        while !t.window(p).has("Redline") {
            t.window(p).next_page();
        }
        t.window(p).click("Redline");
        t.window(p).click("StatTrak™");
        t.window(p).click("Battle-Scarred");
        assert!(site.sent().is_empty(), "still choosing");
        t.advance(4.0);
        t.wait_for_jobs();
        let sent = site.sent();
        assert_eq!(sent[0].0, "/api/game-skins");
        assert_eq!(
            sent[0].1,
            json!({ "userId": p.steamid().to_string(), "name": "Ana", "changes": [{ "team": 2, "place": "weapon", "def": 7, "skin": { "paint": 282, "seed": 1, "wear": 0.6, "stattrak": 0 } }] })
        );
        assert_eq!(picks_of(&t, p), 0, "the website's now");
        assert!(t.window(p).active("Redline"));

        site.answers(200, json!({}));
        t.window(p).click("Default skin");
        assert_eq!(kills(p), None, "off at once");
        t.advance(4.0);
        t.wait_for_jobs();
        assert_eq!(site.sent()[0].1["changes"], json!([{ "team": 2, "place": "weapon", "def": 7, "skin": null }]));
        assert_eq!(picks_of(&t, p), 0);
    }

    #[test]
    fn a_website_that_is_down_gets_the_pick_later() {
        let site = Website::start();
        let (t, p) = start(&site);
        site.answers(503, json!({}));
        pick_redline(&t, p);
        t.advance(4.0);
        t.wait_for_jobs();
        assert_eq!((site.sent().len(), picks_of(&t, p)), (1, 1), "kept");
        site.answers(200, redline(4, -1));
        t.advance(21.0);
        t.wait_for_jobs();
        assert_eq!((site.sent().len(), picks_of(&t, p)), (1, 0));
    }

    #[test]
    fn a_refused_pick_or_key_is_not_sent_again() {
        let site = Website::start();
        let (t, p) = start(&site);
        site.answers(400, json!({}));
        pick_redline(&t, p);
        t.advance(4.0);
        t.wait_for_jobs();
        assert!(t.printed_to(p).join("\n").contains("could not save"));
        t.advance(21.0);
        t.wait_for_jobs();
        assert_eq!((site.sent().len(), picks_of(&t, p)), (1, 1), "it stays on this server");

        site.answers(401, json!({}));
        t.window(p).click("AK-47 | Redline");
        t.advance(60.0);
        t.wait_for_jobs();
        assert_eq!((site.sent().len(), picks_of(&t, p)), (1, 1));
    }

    #[test]
    fn kills_are_saved_together_and_not_lost_while_the_website_is_down() {
        let site = Website::start();
        let (t, p) = start(&site);
        let body = redline(4, 10).to_string();
        let says = |body: &str| t.run(|ctx| crate::inventory_polled(ctx, (p.slot, p.steamid(), body.to_string(), super::answers()))).unwrap();
        says(&body);
        site.answers(503, json!({}));
        kill(&t, p);
        kill(&t, p);
        t.advance(21.0);
        t.wait_for_jobs();
        let sent = json!({ "userId": p.steamid().to_string(), "targetUid": 4, "amount": 2 });
        assert_eq!(site.sent(), [("/api/increment-item-stattrak".to_string(), sent.clone())]);
        says(&redline(4, 11).to_string());
        assert_eq!(kills(p), Some(13), "what the website says, and the two it doesn't have");

        site.answers(204, Value::Null);
        t.advance(21.0);
        t.wait_for_jobs();
        assert_eq!(site.sent()[0].1, sent);
        t.take_printed();
        says(&redline(4, 13).to_string());
        assert_eq!(kills(p), Some(13));
        assert!(t.printed_to(p).is_empty(), "kills are not a new loadout");
        t.advance(21.0);
        t.wait_for_jobs();
        assert!(site.sent().is_empty());
    }

    #[test]
    fn an_answer_from_before_a_save_is_old() {
        let site = Website::start();
        let (t, p) = start(&site);
        let before = super::answers();
        site.answers(200, redline(4, 0));
        pick_redline(&t, p);
        t.advance(4.0);
        t.wait_for_jobs();
        t.run(|ctx| crate::inventory_polled(ctx, (p.slot, p.steamid(), "{}".to_string(), before))).unwrap();
        assert_eq!(kills(p), Some(0), "the skin stays on");
    }

    #[test]
    fn without_a_key_nothing_is_sent() {
        let site = Website::start();
        let (t, p) = start(&site);
        std::fs::write(t.config_path(), format!("url = \"{}\"\n", site.url)).unwrap();
        pick_redline(&t, p);
        t.advance(25.0);
        t.wait_for_jobs();
        assert!(site.sent().is_empty());
        assert_eq!(picks_of(&t, p), 1);
        assert!(!t.window(p).has("Default skin"));
    }
}
