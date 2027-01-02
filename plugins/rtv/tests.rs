//! Tests against the fake server: thresholds, nominations, recent maps, vote
//! counting and ties, the end-of-map vote, match mode, the export; and that
//! the translations are complete.

use std::sync::{Arc, Mutex};

use csrs::prelude::*;
use csrs::Side;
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

/// Players rocked the vote, then a match started before the map changed: the
/// match keeps its map, whether the vote was still open or already decided.
#[test]
fn a_match_that_starts_keeps_its_map() {
    let (t, p) = server(1);
    let phase = Arc::new(Mutex::new("idle".to_string()));
    let ph = phase.clone();
    t.mock_export("match", "state", move |_: ()| ph.lock().unwrap().clone());
    // Decided: it would load after the round.
    t.chat(p[0], "!rtv");
    t.chat(p[0], "!votemap 1");
    t.advance(6.5);
    assert!(st(&t).pending.is_some());
    *phase.lock().unwrap() = "live".into();
    t.event("round_end", &[]);
    t.advance(10.0);
    assert!(t.server_commands().is_empty(), "{:?}", t.server_commands());
    let s = st(&t);
    assert!(s.pending.is_none() && s.next.is_none() && !s.rtv_done, "{s:?}");
    assert!(said(&t.printed_to(p[0]), "stays"));

    // Still open.
    *phase.lock().unwrap() = "idle".into();
    t.set_convar("crs_rtv_change_on", "now");
    t.chat(p[0], "!rtv");
    t.chat(p[0], "!votemap 1");
    *phase.lock().unwrap() = "warmup".into();
    t.advance(20.0);
    assert!(t.server_commands().is_empty(), "{:?}", t.server_commands());
    assert!(st(&t).next.is_none());
}

/// The map after a match is match's choice (a series), also when it hears of
/// the end before rtv does.
#[test]
fn a_series_goes_to_its_own_next_map() {
    let (t, p) = server(1);
    t.set_convar("mp_maxrounds", "2");
    t.event("round_start", &[]);
    assert!(active(&t).is_some());
    t.chat(p[0], "!votemap 1");
    t.advance(6.5);
    assert!(st(&t).next.is_some());
    t.mock_export("match", "state", |_: ()| "ended".to_string());
    t.event("cs_win_panel_match", &[]);
    t.advance(40.0);
    assert!(t.server_commands().is_empty(), "{:?}", t.server_commands());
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

/// A vote asked for during a match: the caller decides, also after the round.
#[test]
fn a_match_leaves_other_plugins_votes_alone() {
    let (t, p) = server(1);
    t.mock_export("match", "state", |_: ()| "live".to_string());
    let req = flow::MapVoteRequest { maps: vec!["de_nuke".into(), "de_inferno".into()], then: "round_end".into(), ..Default::default() };
    t.run(|ctx| flow::start_map_vote(ctx, req)).unwrap();
    t.chat(p[0], "!votemap 2");
    t.advance(6.5);
    assert!(t.server_commands().is_empty());
    t.event("round_end", &[]);
    t.advance(6.0);
    assert_eq!(t.server_commands(), ["changelevel de_inferno"]);
}

#[test]
fn a_plugin_cancels_only_its_own_map_vote() {
    let (t, p) = server(1);
    let p = p[0];
    let req = |tag: &str| flow::MapVoteRequest { maps: vec!["de_nuke".into(), "de_inferno".into()], tag: tag.into(), ..Default::default() };
    t.run(|ctx| flow::start_map_vote(ctx, req(""))).unwrap();
    assert_eq!(t.run(|ctx| vote::state(ctx, None)).unwrap().tag, flow::TAG_EXT);
    assert!(!t.run(|ctx| vote::cancel(ctx, Some("admin"))), "another plugin's vote stays");
    assert!(t.run(|ctx| vote::cancel(ctx, Some(flow::TAG_EXT))));
    t.run(|ctx| flow::start_map_vote(ctx, req("admin"))).unwrap();
    assert_eq!(t.run(|ctx| vote::state(ctx, None)).unwrap().tag, "admin");
    assert!(!t.run(|ctx| vote::cancel(ctx, Some(flow::TAG_EXT))));
    assert!(t.run(|ctx| vote::cancel(ctx, Some("admin"))));
    // Decided, its result still on screen.
    let mut now = req("admin");
    now.then = "now".into();
    t.run(|ctx| flow::start_map_vote(ctx, now)).unwrap();
    t.chat(p, "!votemap 1");
    t.advance(3.5);
    assert!(t.run(|ctx| vote::state(ctx, None)).is_none(), "the ballot is closed");
    assert!(!t.run(|ctx| vote::cancel(ctx, Some(flow::TAG_EXT))));
    assert!(t.run(|ctx| vote::cancel(ctx, Some("admin"))));
    t.advance(20.0);
    assert!(t.server_commands().is_empty(), "{:?}", t.server_commands());
    // rtv's own tags stay rtv's.
    assert_eq!(flow::ext_tag("rtv"), flow::TAG_EXT);
    assert_eq!(flow::ext_tag(" end "), flow::TAG_EXT);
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
    let w = t.view_window("rtv-1-next", &t.action(p[0], "nextmap", &[]));
    assert_eq!(w.blocks[1].blocks[0].image, "m-de_mirage");
    t.run(|ctx| {
        let mut st = flow::state(ctx);
        st.next = Some(flow::Next { id: "de_nuke".into(), title: "Nuke".into() });
        flow::save(ctx, &st);
    });
    let w = t.view_window("rtv-3-chosen", &t.action(p[0], "nextmap", &[]));
    assert_eq!((w.blocks[0].blocks[1].title.as_str(), w.blocks[0].blocks[1].image.as_str()), ("Nuke", "m-de_nuke"));
    let w = t.view_window("rtv-2-left", &t.action(p[0], "timeleft", &[]));
    assert_eq!(w.blocks[0].blocks.iter().map(|b| (b.title.as_str(), b.percent)).collect::<Vec<_>>(), [("20:00", 100.0), ("24", 100.0)]);
}

#[test]
fn portuguese() {
    let (t, p) = server(5);
    t.set_language(p[0], "portuguese");
    assert!(said(&t.chat(p[0], "!rtv"), "Queres um mapa novo (1/3)"));
}

#[test]
fn translations() {
    let t = TestServer::start();
    let sources = csrs::testing::lang::sources(&t);
    let prefixes = ["err_", "ok_", "rtv_", "vote_", "ui_", "hub_", "next_", "time_", "chat_", "change_", "extended_", "nominated", "nomination_", "view_"];
    csrs::testing::lang::check(&t, &sources, &prefixes);
}

/// A mode whose round never ends (deathmatch, surf): no round end comes, so the winner loads at once.
fn endless(t: &TestServer) {
    t.set_convar("mp_ignore_round_win_conditions", "1");
    t.set_convar("mp_roundtime", "60");
}

#[test]
fn an_endless_round_does_not_hold_the_winner() {
    let (t, p) = server(1);
    endless(&t);
    t.chat(p[0], "!rtv");
    let first = option_ids(&active(&t).unwrap())[0].clone();
    t.chat(p[0], "!votemap 1");
    t.advance(12.0);
    assert_eq!(t.server_commands(), [format!("changelevel {first}")]);
}

/// Chosen in a normal round, then deathmatch starts: it doesn't wait for a round end that won't come.
#[test]
fn a_mode_with_endless_rounds_releases_a_waiting_change() {
    let (t, p) = server(1);
    t.chat(p[0], "!rtv");
    let first = option_ids(&active(&t).unwrap())[0].clone();
    t.chat(p[0], "!votemap 1");
    t.advance(6.5);
    assert_eq!(st(&t).pending.as_deref(), Some(first.as_str()));
    endless(&t);
    t.advance(11.0);
    assert_eq!(t.server_commands(), [format!("changelevel {first}")]);
}

#[test]
fn an_endless_round_ends_with_the_time_limit() {
    let (t, _) = server(1);
    endless(&t);
    t.set_convar("mp_timelimit", "1");
    t.run(|ctx| {
        let mut s = flow::state(ctx);
        s.next = Some(flow::Next { id: "de_nuke".into(), title: "Nuke".into() });
        flow::save(ctx, &s);
    });
    t.advance(40.0);
    assert!(t.server_commands().is_empty(), "time left");
    t.advance(35.0);
    assert_eq!(t.server_commands(), ["changelevel de_nuke"]);
}

/// While a mode with maps of its own runs, the random options are its maps.
#[test]
fn votes_offer_the_running_modes_maps() {
    use csrs::modes::ModeMap;
    let (t, p) = server(1);
    t.mock_export("surf", "mode_active", |_: ()| true);
    t.mock_export("surf", "mode_busy", |_: ()| false);
    t.mock_export("surf", "mode_maps", |_: ()| {
        let map = |id: &str, name: &str| ModeMap { id: id.into(), name: name.into(), title: name.into(), command: String::new(), image: String::new() };
        vec![map("111", "surf_a"), map("222", "surf_b"), map("de_nuke", "de_nuke")]
    });
    t.chat(p[0], "!rtv");
    let ids: std::collections::BTreeSet<String> = option_ids(&active(&t).unwrap()).into_iter().collect();
    let want = ["111", "222", "de_nuke", vote::KEEP].map(String::from).into();
    assert_eq!(ids, want);
}

/// A vote between three maps and "don't change", for its whole time.
fn map_vote(t: &TestServer) {
    let options = [("de_mirage", "Mirage"), ("de_inferno", "Inferno"), ("de_nuke", "Nuke"), (vote::KEEP, "")].map(|(id, label)| vote::VoteOption::new(id, label, if id == vote::KEEP { "" } else { "m-de_mirage" }));
    let req = vote::Request { title_key: "vote_title".into(), options: options.to_vec(), secs: 30, full_time: true, ..Default::default() };
    t.run(|ctx| vote::start(ctx, req)).unwrap();
}

fn on_screen(t: &TestServer, p: Player) -> csrs::testing::OverlaySpec {
    t.overlay(p, csrs::vote::BOARD).expect("the vote is on screen")
}

/// The line of the small card that is lit, by its number.
fn lit(o: &csrs::testing::OverlaySpec) -> Option<String> {
    o.rows.iter().skip(1).find(|r| r.blocks[1].class.contains("lk-sign")).map(|r| r.blocks[0].title.clone())
}

fn tap(t: &TestServer, p: Player, b: Button) {
    t.press(p, b);
    t.advance(0.1);
    t.release(p, b);
    t.tick();
}

fn choice(t: &TestServer, p: Player) -> Option<usize> {
    active(t).unwrap().ballot.choice(p)
}

#[test]
fn who_is_playing_keeps_the_mouse() {
    let t = TestServer::start();
    let (a, b) = (t.player_with_ui("Alice"), t.player_with_ui("Bob"));
    t.spawn(a, Side::Ct);
    map_vote(&t);
    let (card, board) = (on_screen(&t, a), on_screen(&t, b));
    assert_eq!((card.capture, card.place.as_str(), card.rows.len()), (false, "l", 5), "alive: the small card");
    assert!(card.rows.iter().flat_map(|r| &r.blocks).all(|b| b.action.is_none()));
    assert!(board.capture, "watching: the board");
    assert!(!board.rows[0].blocks.iter().any(|b| b.title == "Back to game"));
    // The numbers vote, and change the vote.
    t.chat(a, "!2");
    assert_eq!(choice(&t, a), Some(1));
    assert!(!on_screen(&t, a).capture);
    t.chat(a, "!1");
    assert_eq!(choice(&t, a), Some(0));
    // The board when they ask, and the way back out of it.
    t.chat(a, "!votemap");
    assert!(on_screen(&t, a).capture);
    t.advance(2.0);
    assert!(on_screen(&t, a).capture);
    t.click_overlay(a, csrs::vote::BOARD, "Back to game");
    assert_eq!((on_screen(&t, a).capture, choice(&t, a)), (false, Some(0)));
    t.chat(a, "!3");
    assert_eq!(choice(&t, a), Some(2), "the numbers still work");
}

#[test]
fn dying_opens_the_board_and_spawning_closes_it() {
    let t = TestServer::start();
    let a = t.player_with_ui("Alice");
    t.spawn(a, Side::Ct);
    map_vote(&t);
    assert!(!on_screen(&t, a).capture);
    a.slay();
    t.event("player_death", &[("userid", a.into())]);
    assert!(on_screen(&t, a).capture);
    t.spawn(a, Side::Ct);
    t.event("player_spawn", &[("userid", a.into())]);
    assert!(!on_screen(&t, a).capture);
    // Also a board they asked for while dead.
    a.slay();
    t.event("player_death", &[("userid", a.into())]);
    t.chat(a, "!votemap");
    t.spawn(a, Side::Ct);
    t.event("player_spawn", &[("userid", a.into())]);
    assert!(!on_screen(&t, a).capture);
}

#[test]
fn without_the_kit_the_numbers_change_a_vote_and_the_keys_are_the_games() {
    let (t, p) = server(2);
    t.spawn(p[0], Side::Ct);
    t.tick();
    map_vote(&t);
    for _ in 0..2 {
        t.tick();
        tap(&t, p[0], Button::Back);
        tap(&t, p[0], Button::Use);
    }
    t.tick();
    assert_eq!(choice(&t, p[0]), None, "they never saw a lit line");
    t.chat(p[0], "!2");
    t.chat(p[0], "!1");
    assert_eq!(choice(&t, p[0]), Some(0));
}

#[test]
fn who_joins_during_a_vote_can_type_the_numbers() {
    let t = TestServer::start();
    t.player("Alice");
    map_vote(&t);
    let b = t.player_with_ui("Bob");
    assert!(on_screen(&t, b).capture);
    t.chat(b, "!3");
    assert_eq!(choice(&t, b), Some(2));
}

#[test]
fn w_s_and_e_vote() {
    let t = TestServer::start();
    let (a, b) = (t.player_with_ui("Alice"), t.player_with_ui("Bob"));
    t.spawn(a, Side::Ct);
    t.spawn(b, Side::T);
    t.tick();
    map_vote(&t);
    t.tick();
    let at = |p: Player| lit(&on_screen(&t, p));
    // A door, a weapon: E with no line lit is the game's.
    tap(&t, a, Button::Use);
    assert_eq!((at(a), choice(&t, a)), (None, None));
    tap(&t, a, Button::Back);
    assert_eq!(at(a).as_deref(), Some("!1"));
    tap(&t, a, Button::Back);
    assert_eq!(at(a).as_deref(), Some("!2"));
    tap(&t, a, Button::Forward);
    tap(&t, a, Button::Forward);
    assert_eq!(at(a).as_deref(), Some("!4"), "round again");
    // Walking and defusing hold them.
    for b in [Button::Forward, Button::Back, Button::Use] {
        t.press(a, b);
        t.advance(1.0);
        t.release(a, b);
        t.tick();
    }
    assert_eq!((at(a).as_deref(), choice(&t, a)), (Some("!4"), None));
    tap(&t, a, Button::Use);
    assert_eq!((choice(&t, a), at(b)), (Some(3), None));
    // Off: the card doesn't offer them.
    t.set_convar("crs_rtv_vote_keys", "off");
    tap(&t, b, Button::Back);
    tap(&t, b, Button::Use);
    assert_eq!((at(b), choice(&t, b)), (None, None));
}

#[test]
fn the_inspect_key_votes() {
    let t = TestServer::start();
    t.set_convar("crs_rtv_vote_keys", "inspect");
    let (a, b) = (t.player_with_ui("Alice"), t.player_with_ui("Bob"));
    t.spawn(a, Side::Ct);
    t.spawn(b, Side::T);
    t.tick();
    map_vote(&t);
    t.tick();
    let tap = |p: Player| tap(&t, p, Button::Inspect);
    let hold = |p: Player| {
        t.press(p, Button::Inspect);
        t.advance(1.0);
        t.release(p, Button::Inspect);
        t.tick();
    };
    // Looking at the gun before touching the list votes for nothing.
    hold(b);
    assert_eq!((choice(&t, b), lit(&on_screen(&t, b)).as_deref()), (None, Some("!1")));
    assert_eq!(lit(&on_screen(&t, a)), None);
    tap(a);
    assert_eq!(lit(&on_screen(&t, a)).as_deref(), Some("!1"));
    tap(a);
    assert_eq!((lit(&on_screen(&t, a)).as_deref(), choice(&t, a)), (Some("!2"), None));
    for _ in 0..3 {
        tap(a);
    }
    assert_eq!(lit(&on_screen(&t, a)).as_deref(), Some("!1"), "round again");
    tap(a);
    hold(a);
    assert_eq!(choice(&t, a), Some(1));
    // Once voted, the key is the game's again.
    let pass = on_screen(&t, a);
    tap(a);
    hold(a);
    assert_eq!((choice(&t, a), on_screen(&t, a).rows.len()), (Some(1), pass.rows.len()));
    // Off: the card doesn't offer it.
    t.set_convar("crs_rtv_vote_keys", "off");
    hold(b);
    assert_eq!(choice(&t, b), None);
}

#[test]
fn a_vote_without_a_board_keeps_the_mouse_too() {
    let t = TestServer::start();
    let (a, b) = (t.player_with_ui("Alice"), t.player_with_ui("Bob"));
    t.spawn(a, Side::Ct);
    t.set_convar("crs_rtv_vote_board", "0");
    map_vote(&t);
    let (playing, watching) = (t.prompt(a).unwrap(), t.prompt(b).unwrap());
    assert_eq!((playing.capture, playing.footer.as_str()), (false, "Type !1 to !4 to vote"));
    assert!(watching.capture);
    t.chat(a, "!2");
    assert_eq!(choice(&t, a), Some(1));
}

/// The vote as an airport: the board while a player picks, the boarding pass after.
#[test]
fn the_departures_board() {
    let (t, _) = server(2);
    let (a, b) = (t.player_with_ui("Alice"), t.player_with_ui("Bob"));
    t.set_language(a, "portuguese");
    let options = [("de_mirage", "Mirage"), ("de_inferno", "Inferno"), ("3070284539", "Aim map"), (vote::KEEP, "")].map(|(id, label)| vote::VoteOption::new(id, label, if id == vote::KEEP { "" } else { "m-de_mirage" }));
    let req = vote::Request { title_key: "vote_title".into(), options: options.to_vec(), secs: 20, full_time: true, ..Default::default() };
    t.run(|ctx| vote::start(ctx, req.clone())).unwrap();
    let line = |o: &csrs::testing::OverlaySpec, i: usize| o.rows[i].blocks.iter().map(|b| b.title.clone()).collect::<Vec<_>>();
    let board = t.overlay(a, csrs::vote::BOARD).expect("the board");
    assert_eq!((board.look.as_str(), board.capture, board.rows.len()), ("departures", true, 5));
    assert_eq!(line(&board, 3), ["3", "Aim map", "Destino surpresa", "0", "Lugares vagos"]);
    assert_eq!(line(&board, 4), ["4", "Não mudar", "Ficar em terra", "0", "Lugares vagos"]);
    // A click votes, and leaves the boarding pass without a cursor.
    t.run(|ctx| vote::cast(ctx, b, 0)).unwrap();
    let board = t.overlay(a, csrs::vote::BOARD).unwrap();
    assert_eq!(line(&board, 1), ["1", "Mirage", "Marrocos", "1", "Última chamada"]);
    t.click_overlay(a, csrs::vote::BOARD, "Inferno");
    let pass = t.overlay(a, csrs::vote::BOARD).unwrap();
    assert_eq!((pass.capture, line(&pass, 1), pass.rows[1].blocks[0].sub.as_str()), (false, vec!["Inferno".to_string()], "Itália"));
    // Asking again brings the board back until they pick.
    t.run(|ctx| vote::reopen(ctx, a)).unwrap();
    t.advance(2.0);
    let board = t.overlay(a, csrs::vote::BOARD).unwrap();
    assert_eq!((board.capture, line(&board, 2)[4].as_str()), (true, "O teu bilhete"));
    // Turned off while it is up: the list takes its place.
    t.set_convar("crs_rtv_vote_board", "0");
    t.advance(1.0);
    assert!(t.overlay(a, csrs::vote::BOARD).is_none() && t.prompt(a).is_some());
    t.set_convar("crs_rtv_vote_board", "1");
    t.advance(1.0);
    assert!(t.overlay(a, csrs::vote::BOARD).is_some() && t.prompt(a).is_none());
    t.run(|ctx| vote::cancel(ctx, None));
    assert!(t.overlay(a, csrs::vote::BOARD).is_none());
    // A vote that isn't about maps keeps the kit's prompt.
    let plain = vote::Request { options: vec![vote::VoteOption::new("yes", "Yes", ""), vote::VoteOption::new("no", "No", "")], ..req };
    t.run(|ctx| vote::start(ctx, plain)).unwrap();
    assert!(t.overlay(a, csrs::vote::BOARD).is_none());
}
