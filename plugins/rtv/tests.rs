//! Tests against the fake server: thresholds, nominations, recent maps, vote
//! counting and ties, the end-of-map vote, match mode, the export; and that
//! the translations are complete.

use std::sync::{Arc, Mutex};

use csrs::prelude::*;
use csrs::testing::TestServer;

use csrs::maps;

use crate::{flow, vote};

/// A server with `n` players and no rtv delay.
fn server(n: usize) -> (TestServer, Vec<Player>) {
    let t = TestServer::start();
    assert!(t.convar("crs_rtv_delay_secs").is_some(), "settings are console variables");
    t.set_convar("crs_rtv_delay_secs", "0");
    t.set_convar("crs_rtv_vote_min_secs", "3");
    t.set_convar("crs_rtv_runoff_pause_secs", "3");
    t.set_convar("crs_rtv_result_hold_secs", "3");
    t.set_convar("crs_rtv_change_delay_secs", "5");
    let ps = (0..n).map(|i| t.player(&format!("P{i}"))).collect();
    (t, ps)
}

fn said(lines: &[String], needle: &str) -> bool {
    lines.iter().any(|l| l.contains(needle))
}

fn active(t: &TestServer) -> Option<vote::Vote> {
    t.run(|ctx| vote::active(ctx))
}

fn st(t: &TestServer) -> flow::MapState {
    t.run(|ctx| flow::state(ctx))
}

fn option_ids(v: &vote::Vote) -> Vec<String> {
    v.req.options.iter().map(|o| o.id.clone()).collect()
}

#[test]
fn rtv_needs_enough_players() {
    let (t, p) = server(5);
    // 60% of 5 = 3.
    assert!(said(&t.chat(p[0], "!rtv"), "1/3"));
    assert!(said(&t.chat(p[0], "!rtv"), "already"));
    assert!(said(&t.printed_to(p[1]), "P0 wants a new map (1/3)"));
    t.chat(p[1], "!rtv");
    assert!(active(&t).is_none());
    t.chat(p[2], "!rockthevote");
    let v = active(&t).expect("the third rtv starts the vote");
    assert_eq!(v.req.tag, flow::TAG_RTV);
    let ids = option_ids(&v);
    assert_eq!(ids.len(), 5, "4 maps + don't change");
    assert_eq!(ids.last().map(String::as_str), Some(vote::KEEP));
    assert!(!ids.iter().any(|m| m == "de_dust2"), "never the current map");
    // No !rtv while it runs.
    assert!(said(&t.chat(p[3], "!rtv"), "vote is running"));
}

#[test]
fn rtv_waits_for_the_delay_and_enough_players() {
    let t = TestServer::start();
    let (a, b) = (t.player("A"), t.player("B"));
    t.set_convar("crs_rtv_delay_secs", "3");
    assert!(said(&t.chat(a, "!rtv"), "Too early"));
    t.advance(3.5);
    t.set_convar("crs_rtv_min_players", "3");
    assert!(said(&t.chat(a, "!rtv"), "at least 3 players"));
    t.set_convar("crs_rtv_min_players", "1");
    assert!(said(&t.chat(a, "!rtv"), "1/2"));
    t.set_convar("crs_rtv_rock_the_vote", "0");
    assert!(said(&t.chat(b, "!rtv"), "turned off"));
}

#[test]
fn a_player_leaving_can_complete_the_rtv() {
    let (t, p) = server(4);
    // 60% of 4 = 3; of 3 = 2.
    t.chat(p[0], "!rtv");
    t.chat(p[1], "!rtv");
    assert!(active(&t).is_none());
    t.disconnect(p[3]);
    assert!(active(&t).is_some());
}

#[test]
fn the_winner_loads_after_the_round() {
    let (t, p) = server(1);
    t.chat(p[0], "!rtv");
    let v = active(&t).unwrap();
    let first = option_ids(&v)[0].clone();
    // Everyone voted, but the card stays up for the minimum reading time.
    assert!(said(&t.chat(p[0], "!votemap 1"), "You voted for"));
    assert!(active(&t).is_some());
    t.advance(6.5); // minimum vote time, then the result hold
    assert!(active(&t).is_none());
    let s = st(&t);
    assert_eq!(s.pending.as_deref(), Some(first.as_str()));
    assert!(s.rtv_done);
    assert!(said(&t.chat(p[0], "!rtv"), "already changing"));
    assert!(t.server_commands().is_empty(), "waits for the round to end");
    t.event("round_end", &[]);
    t.advance(7.5);
    assert_eq!(t.server_commands(), [format!("changelevel {first}")]);
}

#[test]
fn change_now_setting() {
    let (t, p) = server(1);
    t.set_convar("crs_rtv_change_on", "now");
    t.set_convar("crs_rtv_change_delay_secs", "5");
    t.chat(p[0], "!rtv");
    let first = option_ids(&active(&t).unwrap())[0].clone();
    t.chat(p[0], "!votemap 1");
    t.advance(12.0); // minimum vote + result hold + map-change countdown
    assert_eq!(t.server_commands(), [format!("changelevel {first}")]);
}

#[test]
fn keep_wins_and_rtv_waits() {
    let (t, p) = server(1);
    t.chat(p[0], "!rtv");
    let n = active(&t).unwrap().req.options.len();
    t.chat(p[0], &format!("!votemap {n}"));
    t.advance(6.5);
    assert!(said(&t.printed_to(p[0]), "The map stays"));
    let s = st(&t);
    assert!(s.rtv.is_empty() && s.next.is_none() && s.rtv_failed_at.is_some());
    assert!(said(&t.chat(p[0], "!rtv"), "kept the map"));
    t.set_convar("crs_rtv_retry_secs", "0");
    t.chat(p[0], "!rtv");
    assert!(active(&t).is_some(), "after the retry time");
}

#[test]
fn nobody_votes() {
    let (t, p) = server(1);
    t.chat(p[0], "!rtv");
    t.advance(24.0);
    assert!(active(&t).is_none());
    assert!(said(&t.printed_to(p[0]), "Nobody voted"));
    assert!(st(&t).rtv_failed_at.is_some(), "no votes keep the map");
}

#[test]
fn ties_go_to_a_runoff_then_random() {
    let (t, p) = server(2);
    t.set_convar("crs_rtv_ratio", "0.5");
    t.chat(p[0], "!rtv");
    let ids = option_ids(&active(&t).unwrap());
    t.chat(p[0], "!votemap 1");
    t.chat(p[1], "!votemap 2");
    t.advance(3.5); // the first round ends, but the runoff does not replace it yet
    assert!(active(&t).is_none());
    assert!(t.run(|ctx| vote::running(ctx)), "the intermission still owns the shared vote");
    assert!(said(&t.chat(p[0], "!nominate nuke"), "vote is running"));
    t.advance(3.0);
    let v = active(&t).expect("a runoff");
    assert!(v.runoff);
    assert_eq!(option_ids(&v), ids[..2]);
    assert!(said(&t.printed_to(p[0]), "It's a tie"));
    t.chat(p[0], "!votemap 1");
    t.chat(p[1], "!votemap 2");
    t.advance(6.5);
    assert!(active(&t).is_none(), "a second tie is drawn");
    let next = st(&t).next.unwrap().id;
    assert!(ids[..2].contains(&next));
}

#[test]
fn tie_first_setting() {
    let (t, p) = server(2);
    t.set_convar("crs_rtv_ratio", "0.5");
    t.set_convar("crs_rtv_tie", "first");
    t.chat(p[0], "!rtv");
    let ids = option_ids(&active(&t).unwrap());
    t.chat(p[0], "!votemap 2");
    t.chat(p[1], "!votemap 3");
    t.advance(6.5);
    assert!(active(&t).is_none());
    assert_eq!(st(&t).next.unwrap().id, ids[1]);
}

#[test]
fn votes_of_players_who_left_dont_count() {
    let (t, p) = server(3);
    t.set_convar("crs_rtv_ratio", "0.3");
    t.chat(p[0], "!rtv");
    let ids = option_ids(&active(&t).unwrap());
    t.chat(p[1], "!votemap 2");
    t.chat(p[2], "!votemap 3");
    t.disconnect(p[2]);
    t.advance(24.0);
    assert_eq!(st(&t).next.unwrap().id, ids[1]);
}

#[test]
fn nominations() {
    let (t, p) = server(3);
    assert!(said(&t.chat(p[0], "!nominate mirage"), "You nominated Mirage"));
    assert!(said(&t.printed_to(p[1]), "P0 nominated Mirage"));
    assert!(said(&t.chat(p[1], "!nominate de_mirage"), "already nominated by P0"));
    assert!(said(&t.chat(p[0], "!nominate mirage"), "You already nominated"));
    // One per player: a new one replaces the old one.
    t.chat(p[0], "!nominate nuke");
    assert!(said(&t.printed_to(p[1]), "P0 now nominates Nuke"));
    t.chat(p[1], "!nominate inferno");
    let noms: Vec<(i32, String)> = st(&t).noms.iter().map(|n| (n.slot, n.id.clone())).collect();
    assert_eq!(noms, [(p[0].slot, "de_nuke".to_string()), (p[1].slot, "de_inferno".to_string())]);
    assert!(said(&t.chat(p[2], "!nominate dust2"), "played recently"), "the current map");
    assert!(said(&t.chat(p[2], "!nominate nosuchmap"), "No map called nosuchmap"));
    // The nominated maps come first in the vote.
    t.set_convar("crs_rtv_ratio", "0.3");
    t.chat(p[2], "!rtv");
    let ids = option_ids(&active(&t).unwrap());
    assert_eq!(ids[..2], ["de_nuke", "de_inferno"]);
    assert!(said(&t.chat(p[2], "!nominate train"), "vote is running"));
    // A player who leaves takes their nomination along.
    vote_cancel(&t);
    t.disconnect(p[0]);
    assert_eq!(st(&t).noms.len(), 1);
}

fn vote_cancel(t: &TestServer) {
    assert!(t.console_action("cancelrtv", &[]).ok);
}

#[test]
fn nominations_fill_up() {
    let (t, p) = server(2);
    t.set_convar("crs_rtv_vote_maps", "1");
    t.chat(p[0], "!nominate mirage");
    assert!(said(&t.chat(p[1], "!nominate nuke"), "The vote is full"));
    // Changing your own still works when full.
    assert!(said(&t.chat(p[0], "!nominate nuke"), "You nominated Nuke"));
}

#[test]
fn pool_only_nominations() {
    let (t, p) = server(1);
    t.set_convar("crs_rtv_nominate_from", "pool");
    assert!(said(&t.chat(p[0], "!nominate mirage"), "You nominated"));
    t.set_convar("crs_rtv_nominate", "0");
    assert!(said(&t.chat(p[0], "!nominate nuke"), "turned off"));
}

#[test]
fn recent_maps_are_left_out() {
    let (t, p) = server(1);
    t.change_map("de_mirage");
    t.change_map("de_nuke");
    let recent: Vec<String> = t.run(|ctx| maps::recent(ctx)).into_iter().map(|r| r.name).collect();
    assert_eq!(recent, ["de_dust2", "de_mirage", "de_nuke"]);
    t.set_convar("crs_rtv_delay_secs", "0");
    assert!(said(&t.chat(p[0], "!nominate dust2"), "played recently"));
    assert!(said(&t.chat(p[0], "!nominate mirage"), "played recently"));
    t.chat(p[0], "!rtv");
    let ids = option_ids(&active(&t).unwrap());
    for m in ["de_dust2", "de_mirage", "de_nuke"] {
        assert!(!ids.contains(&m.to_string()), "{m} was played recently: {ids:?}");
    }
    vote_cancel(&t);
    // Only the current map with recent_maps = 0.
    t.set_convar("crs_rtv_recent_maps", "0");
    assert!(said(&t.chat(p[0], "!nominate dust2"), "You nominated"));
    assert!(said(&t.chat(p[0], "!nominate nuke"), "played recently"));
    // Kept in the store, with recent_maps + 1 maps.
    t.change_map("de_train");
    let recent: Vec<String> = t.run(|ctx| maps::recent(ctx)).into_iter().map(|r| r.name).collect();
    assert_eq!(recent, ["de_train"]);
}

#[test]
fn end_of_map_vote_by_time_and_extend() {
    let (t, p) = server(1);
    t.set_convar("mp_timelimit", "4");
    t.advance(50.0);
    assert!(active(&t).is_none(), "190 s left");
    t.advance(15.0);
    let v = active(&t).expect("180 s left: the vote starts");
    assert_eq!(v.req.tag, flow::TAG_END);
    let ids = option_ids(&v);
    assert_eq!(ids.last().map(String::as_str), Some(vote::EXTEND));
    t.chat(p[0], &format!("!votemap {}", ids.len()));
    t.advance(6.5);
    assert_eq!(t.convar("mp_timelimit").as_deref(), Some("14"));
    assert!(said(&t.printed_to(p[0]), "extended by 10 minutes"));
    let s = st(&t);
    assert_eq!((s.extends, s.end_vote_done), (1, false));
    // Again at 180 s left of the 14 minutes, now without extend (max_extends = 1).
    t.advance(600.0);
    let v = active(&t).expect("the second end-of-map vote");
    assert!(!option_ids(&v).contains(&vote::EXTEND.to_string()));
}

#[test]
fn end_of_map_vote_by_rounds_then_map_end() {
    let (t, p) = server(1);
    t.set_convar("mp_maxrounds", "4");
    t.set_convar("mp_match_can_clinch", "0");
    t.set_convar("crs_rtv_end_change_secs", "5");
    t.event("round_end", &[]);
    t.event("round_start", &[]);
    assert!(active(&t).is_none(), "3 rounds left");
    t.event("round_end", &[]);
    t.event("round_start", &[]);
    let v = active(&t).expect("2 rounds left");
    let first = option_ids(&v)[0].clone();
    t.chat(p[0], "!votemap 1");
    t.advance(6.5);
    assert_eq!(st(&t).next.map(|n| n.id), Some(first.clone()));
    assert!(said(&t.printed_to(p[0]), "The next map is"));
    assert!(said(&t.chat(p[0], "!nextmap"), "Next map:"));
    assert!(said(&t.chat(p[0], "!nominate train"), "already chosen"));
    // Not before the match ends.
    t.event("round_end", &[]);
    t.advance(3.0);
    assert!(t.server_commands().is_empty());
    t.event("cs_win_panel_match", &[]);
    t.advance(5.5);
    assert_eq!(t.server_commands(), [format!("changelevel {first}")]);
}

#[test]
fn a_vote_that_ends_on_the_scoreboard_still_loads() {
    let (t, p) = server(1);
    t.set_convar("mp_maxrounds", "2");
    t.event("round_start", &[]);
    let first = option_ids(&active(&t).unwrap())[0].clone();
    t.event("cs_win_panel_match", &[]);
    t.chat(p[0], "!votemap 1");
    t.advance(12.0);
    assert_eq!(t.server_commands(), [format!("changelevel {first}")]);
}

#[test]
fn rtv_after_the_end_vote_goes_to_the_chosen_map() {
    let (t, p) = server(1);
    t.set_convar("mp_maxrounds", "2");
    t.event("round_start", &[]);
    let first = option_ids(&active(&t).unwrap())[0].clone();
    t.chat(p[0], "!votemap 1");
    t.advance(6.5);
    t.set_convar("crs_rtv_change_on", "now");
    t.chat(p[0], "!rtv");
    t.advance(7.5);
    assert_eq!(t.server_commands(), [format!("changelevel {first}")]);
}

#[test]
fn idle_during_a_match() {
    let (t, p) = server(1);
    let phase = Arc::new(Mutex::new("live".to_string()));
    let ph = phase.clone();
    t.mock_export("match", "state", move |_: ()| ph.lock().unwrap().clone());
    assert!(said(&t.chat(p[0], "!rtv"), "match is being played"));
    assert!(said(&t.chat(p[0], "!nominate mirage"), "match is being played"));
    t.set_convar("mp_maxrounds", "2");
    t.event("round_start", &[]);
    assert!(active(&t).is_none(), "no end-of-map vote either");
    // Match mode off (or the match is over): back to normal.
    *phase.lock().unwrap() = "idle".into();
    t.chat(p[0], "!rtv");
    assert!(active(&t).is_some());
    // The setting turns this off.
    vote_cancel(&t);
    *phase.lock().unwrap() = "live".into();
    assert!(said(&t.chat(p[0], "!rtv"), "match is being played"));
    t.set_convar("crs_rtv_pause_during_match", "0");
    t.chat(p[0], "!rtv");
    assert!(active(&t).is_some());
}

#[test]
fn other_plugins_start_map_votes() {
    let (t, p) = server(2);
    let got: Arc<Mutex<Option<vote::VoteResult>>> = Arc::default();
    let g = got.clone();
    t.mock_export("gungame", "map_voted", move |r: vote::VoteResult| {
        *g.lock().unwrap() = Some(r);
        true
    });
    let req = flow::MapVoteRequest {
        maps: vec!["de_nuke".into(), "de_inferno".into()],
        then: "now".into(),
        notify_plugin: "gungame".into(),
        notify_export: "map_voted".into(),
        ..Default::default()
    };
    assert!(t.run(|ctx| flow::start_map_vote(ctx, req.clone())).is_ok());
    assert!(t.run(|ctx| flow::start_map_vote(ctx, req)).is_err(), "one vote at a time");
    assert_eq!(t.run(|ctx| vote::state(ctx, None)).unwrap().options.len(), 2);
    t.chat(p[0], "!votemap 2");
    t.chat(p[1], "!votemap 2");
    t.advance(6.5);
    let r = got.lock().unwrap().clone().expect("the caller hears the result");
    assert_eq!((r.tag.as_str(), r.outcome.as_str(), r.winner.as_deref(), r.votes, r.total), ("ext", "won", Some("de_inferno"), 2, 2));
    assert_eq!(r.counts, [("de_nuke".to_string(), 0), ("de_inferno".to_string(), 2)]);
    t.advance(5.5);
    assert_eq!(t.server_commands(), ["changelevel de_inferno"]);
}

#[test]
fn generic_votes_and_cancelling() {
    let (t, p) = server(1);
    let got: Arc<Mutex<Option<vote::VoteResult>>> = Arc::default();
    let g = got.clone();
    t.mock_export("other", "done", move |r: vote::VoteResult| {
        *g.lock().unwrap() = Some(r);
        true
    });
    let req = vote::Request {
        tag: "mine".into(),
        title: "Pick".into(),
        options: vec![vote::VoteOption::new("a", "A", ""), vote::VoteOption::new("a", "dup", "")],
        notify: vote::Notify { plugin: "other".into(), export: "done".into(), ..Default::default() },
        ..Default::default()
    };
    assert!(t.run(|ctx| vote::start(ctx, req.clone())).is_err(), "duplicates leave one option");
    let mut req = req;
    req.options.push(vote::VoteOption::new("b", "B", ""));
    req.full_time = true;
    t.run(|ctx| vote::start(ctx, req)).unwrap();
    t.chat(p[0], "!votemap 2");
    assert!(active(&t).is_some(), "full_time: waits for the timer");
    assert!(!t.run(|ctx| vote::cancel(ctx, Some("other tag"))));
    assert!(t.run(|ctx| vote::cancel(ctx, Some("mine"))));
    assert_eq!(got.lock().unwrap().as_ref().map(|r| r.outcome.clone()).as_deref(), Some("cancelled"));
    assert!(said(&t.chat(p[0], "!votemap 1"), "No map vote is running"));
}

#[test]
fn views() {
    let (t, p) = server(1);
    assert!(said(&t.chat(p[0], "!timeleft"), "No time or round limit"));
    t.set_convar("mp_timelimit", "20");
    assert!(said(&t.chat(p[0], "!timeleft"), "20:00 left"));
    t.set_convar("mp_maxrounds", "24");
    t.set_convar("mp_match_can_clinch", "0");
    assert!(said(&t.chat(p[0], "!timeleft"), "24 rounds left"));
    assert!(said(&t.chat(p[0], "!nextmap"), "chosen by a vote"));
    t.chat(p[0], "!nominate mirage");
    assert!(said(&t.chat(p[0], "!nextmap"), "Mirage — nominated by P0"));
}

#[test]
fn portuguese() {
    let (t, p) = server(5);
    t.set_language(p[0], "portuguese");
    assert!(said(&t.chat(p[0], "!rtv"), "Queres um mapa novo (1/3)"));
}

// ---------------------------------------------------------------------------
// Translations
// ---------------------------------------------------------------------------

mod lang {
    use std::collections::BTreeSet;

    /// `key = "value"` pairs of a flat translation file (keys may be quoted).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                (k.trim().trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 17] =
            ["default", "white", "red", "green", "blue", "yellow", "orange", "purple", "grey", "gray", "lightred", "lightgreen", "lightblue", "darkblue", "darkred", "gold", "olive"];
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).filter(|p| !COLOURS.contains(&p.as_str())).collect()
    }

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 5] = [include_str!("plugin.rs"), include_str!("flow.rs"), include_str!("vote.rs"), include_str!("window.rs"), include_str!("logic.rs")];

    #[test]
    fn translations_match() {
        let (en, pt) = (entries(EN), entries(PT));
        let keys = |v: &[(String, String)]| v.iter().map(|e| e.0.clone()).collect::<BTreeSet<_>>();
        assert_eq!(keys(&en), keys(&pt));
        assert_eq!(keys(&en).len(), en.len(), "duplicate keys");
        assert_eq!(keys(&pt).len(), pt.len(), "duplicate keys (pt)");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
        // Values are TOML strings: only valid escapes, no bare quotes.
        for text in [EN, PT] {
            for (_, v) in entries(text) {
                let mut chars = v[1..v.len() - 1].chars();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        assert!(matches!(chars.next(), Some('n' | '"' | '\\' | 't')), "bad escape: {v}");
                    } else {
                        assert!(c != '"', "unescaped quote: {v}");
                    }
                }
            }
        }
    }

    /// Every key the code looks up exists in English.
    #[test]
    fn keys_used_exist() {
        let en: BTreeSet<String> = entries(EN).into_iter().map(|e| e.0).collect();
        let prefixes = ["err_", "ok_", "rtv_", "vote_", "ui_", "hub_", "next_", "time_", "map_", "chat_", "chang", "extended_", "nominat", "view_"];
        // Literals that look like keys but aren't (an action name, a setting value).
        let not_keys = ["nominate", "map_end", "changing_to"];
        let mut missing = Vec::new();
        for src in SOURCES {
            // Only the code, not the tests at the bottom of a file.
            let code = src.split("#[cfg(test)]").next().unwrap_or(src);
            for (i, _) in code.match_indices('"') {
                let rest = &code[i + 1..];
                let Some(end) = rest.find('"') else { continue };
                let lit = &rest[..end];
                let is_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if is_key && !en.contains(lit) && !not_keys.contains(&lit) {
                    missing.push(lit.to_string());
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    }

    /// Every action and view has a translated title and summary (and confirmation,
    /// parameters), and no translation is for an action that doesn't exist.
    #[test]
    fn actions_translated() {
        let en: BTreeSet<String> = entries(EN).into_iter().map(|e| e.0).collect();
        let src = include_str!("plugin.rs");
        let mut names = Vec::new();
        for (i, _) in src.match_indices("#[action(").chain(src.match_indices("#[view(")) {
            let rest = &src[i..];
            let attr = &rest[..rest.find(")]").unwrap()];
            let f = rest.find("\nfn ").unwrap() + 4;
            let open = f + rest[f..].find('(').unwrap();
            let name = rest[f..open].trim().to_string();
            let close = open + rest[open..].find(") ->").unwrap();
            // The parameter list without its `#[param(...)]` attributes.
            let (mut list, mut depth) = (String::new(), 0);
            let mut chars = rest[open + 1..close].chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '#' if chars.peek() == Some(&'[') => depth += 1,
                    '[' if depth > 0 => {}
                    ']' if depth > 0 => depth -= 1,
                    _ if depth > 0 => {}
                    c => list.push(c),
                }
            }
            let params: Vec<String> = list.split(',').map(str::trim).filter(|p| !p.is_empty() && !p.starts_with("ctx")).map(|p| p.split(':').next().unwrap().trim().to_string()).collect();
            let mut want = vec![format!("action.{name}"), format!("action.{name}.summary")];
            if attr.contains("confirm =") {
                want.push(format!("action.{name}.confirm"));
            }
            want.extend(params.iter().map(|p| format!("action.{name}.{p}")));
            for k in want {
                assert!(en.contains(&k), "missing translation {k}");
            }
            names.push(name);
        }
        assert_eq!(names.len(), 7, "actions + views found: {names:?}");
        for k in en.iter().filter(|k| k.starts_with("action.")) {
            let name = k.split('.').nth(1).unwrap();
            assert!(names.iter().any(|n| n == name), "translation for unknown action: {k}");
        }
    }
}
