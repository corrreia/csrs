//! Sample screens drawn by the renderer itself: every run checks they use
//! only classes the addon has; they are written as preview states
//! (tools/panorama/preview.py) only when asked:
//! `CSRS_PREVIEW_DIR=build/preview/blocks cargo test -p csrs-core preview_states`.
//! Windows and overlays other tests wrote there as specs (`<name>.window.json`,
//! `<name>.overlay.json`; e.g. the SDK's guns menu) are drawn too, so run those first.

use std::collections::BTreeMap;

use super::tests::{pen, Record};
use super::*;

fn b(kind: &str, title: &str, class: &str) -> Block {
    Block { kind: kind.into(), title: title.into(), class: class.into(), action: Some(Action { handler: "h".into(), payload: vec![] }), ..Default::default() }
}
fn with(mut x: Block, f: impl FnOnce(&mut Block)) -> Block {
    f(&mut x);
    x
}
fn row(class: &str, blocks: Vec<Block>) -> BlockRow {
    BlockRow { class: class.into(), blocks }
}

/// What a player's screen holds after a draw, as preview.py reads it.
fn state(r: &Record) -> serde_json::Value {
    let classes: Vec<String> = r.on.borrow().iter().map(|(p, c)| format!("#{p}.{c}")).collect();
    let vars: BTreeMap<String, String> = r.vars.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    serde_json::json!({ "classes": classes, "vars": vars })
}

fn window_state(w: Window) -> serde_json::Value {
    let unknown = blocks::plan(&w.blocks, blocks::WINDOW, |_| None).unknown;
    assert!(unknown.is_empty(), "{}: {unknown:?}", w.title);
    let r = Record::default();
    let p = pen(&r);
    draw_window(&p, Some(&own("preview", w)));
    p.class(ROOT, "winopen", true);
    state(&r)
}

fn overlay_state(o: Overlay) -> serde_json::Value {
    let unknown = blocks::plan(&o.rows, blocks::OVERLAY, |_| None).unknown;
    assert!(unknown.is_empty(), "{unknown:?}");
    let r = Record::default();
    draw_overlay(&pen(&r), &OVERLAY_BLOCKS[0], Some(&own("preview", o)));
    state(&r)
}


#[test]
fn preview_states() {
    let mut states: Vec<(String, serde_json::Value)> = Vec::new();
    let card = |t: &str, w: &str, price: &str| with(b("card", t, ""), |x| {
        x.image = format!("w-{w}");
        x.sub = price.into();
    });
    let rifles = vec![
        row("", vec![b("heading", "Full buy · rifle", "")]),
        row("gap-3", vec![
            with(card("M4A1-S", "m4a1_silencer", "$2900"), |x| x.active = true),
            card("M4A4", "m4a1", "$3100"),
            card("FAMAS", "famas", "$1950"),
            with(card("AUG", "aug", "$3300"), |x| x.badge = "new".into()),
        ]),
        row("mt-2", vec![b("heading", "Pistol", "")]),
        row("gap-3", vec![
            with(card("USP-S", "usp_silencer", "$200"), |x| x.active = true),
            card("P250", "p250", "$300"),
            card("Five-SeveN", "fiveseven", "$500"),
            card("Desert Eagle", "deagle", "$700"),
        ]),
        row("mt-4 items-center", vec![
            with(b("text", "Snipers only for the players who asked: switch it on to get an AWP on full buys.", "text-sm w-2/3"), |x| x.action = None),
            with(b("button", "Done", ""), |x| x.tone = "primary".into()),
        ]),
    ];
    let stats = vec![
        row("gap-3", vec![
            with(b("stat", "24", ""), |x| x.sub = "Kills".into()),
            with(b("stat", "1.32", "text-emerald-400"), |x| x.sub = "K/D".into()),
            with(b("stat", "87", ""), |x| x.sub = "ADR".into()),
            with(b("stat", "#3", "bg-amber-500/20 border-amber-400 text-amber-300"), |x| x.sub = "Rank".into()),
        ]),
        row("mt-4 gap-3", vec![
            with(b("bar", "Headshots", ""), |x| {
                x.badge = "48%".into();
                x.percent = 48.0;
            }),
            with(b("bar", "Clutches won", "sel-border-ct-400"), |x| {
                x.badge = "7 / 12".into();
                x.percent = 58.0;
                x.tone = "ct".into();
            }),
        ]),
        row("mt-4", vec![b("heading", "Next map", "")]),
        row("gap-3", vec![
            with(b("tile", "Mirage", ""), |x| { x.image = "m-de_mirage".into(); x.sub = "4 votes".into(); x.active = true; }),
            with(b("tile", "Inferno", ""), |x| { x.image = "m-de_inferno".into(); x.sub = "2 votes".into(); }),
            with(b("tile", "Nuke", "grayscale opacity-60"), |x| { x.image = "m-de_nuke".into(); x.sub = "banned".into(); }),
        ]),
    ];
    let free = vec![
        row("gap-2", vec![
            b("chip", "All", "sel-bg-rose-500"),
            with(b("chip", "Rifles", "sel-bg-rose-500"), |x| x.active = true),
            b("chip", "SMGs", "sel-bg-rose-500"),
            b("chip", "Heavy", "sel-bg-rose-500"),
            b("spacer", "", "w-1/3"),
        ]),
        row("mt-4 gap-4", vec![
            with(b("button", "Daily drop", "w-2/3 h-32 bg-gradient-none bg-rose-600 hover:bg-rose-500 rounded-xl text-3xl font-black tracking-widest shadow-lg"), |x| x.sub = "Open it before the next map".into()),
            with(b("card", "Butterfly", "bg-slate-900 border-fuchsia-400 rounded-xl hover:scale-105 hover-glow"), |x| {
                x.image = "w-knife_butterfly".into();
                x.badge = "rare".into();
                x.sub = "Fade".into();
            }),
        ]),
        row("mt-4 gap-2", vec![
            with(b("button", "Accept", "bg-emerald-600 hover:bg-emerald-500 border-0 rounded-full"), |x| x.image = "i-check".into()),
            with(b("button", "Decline", "bg-transparent border-2 border-slate-500 hover:border-white rounded-full"), |x| x.image = "i-cancel".into()),
            b("divider", "", "w-1/12 bg-transparent"),
            b("button", "Later", "bg-transparent text-slate-400 hover:text-white normal-case font-normal"),
        ]),
    ];
    // bg-gradient-none is not a class: the sample must show that warnings work.
    let free_check = blocks::plan(&free, blocks::WINDOW, |_| None);
    assert_eq!(free_check.unknown, vec!["bg-gradient-none".to_string()]);
    let free: Vec<BlockRow> = free.into_iter().map(|mut r| {
        for b in &mut r.blocks {
            b.class = b.class.replace("bg-gradient-none ", "");
        }
        r
    }).collect();
    // The site overlay of retakes (csrs::bomb::site_overlay), over the game.
    for (name, theme, colour, title, sub) in [("site-ct", THEME_CT, "ct-400", "Retake B", "Full buy · 3 vs 4"), ("site-t", THEME_T, "t-400", "Defend A", "Pistol round · 5 vs 4")] {
        let rows = vec![row("items-center gap-4", vec![
            with(b("text", if title.ends_with('B') { "B" } else { "A" }, &format!("w-20 text-6xl font-black font-condensed text-center text-{colour}")), |x| x.action = None),
            with(b("text", title, "content-center text-3xl font-condensed uppercase tracking-wide text-white sub-base"), |x| {
                x.sub = sub.into();
                x.action = None;
            }),
        ])];
        states.push((name.into(), overlay_state(Overlay { place: "t".into(), width: "m".into(), panel: true, theme: theme.into(), rows, ..Default::default() })));
    }
    let window = |title: &str, subtitle: &str, theme: &str, accent: &str, blocks: Vec<BlockRow>| Window {
        title: title.into(),
        subtitle: subtitle.into(),
        theme: theme.into(),
        accent: accent.into(),
        width: "l".into(),
        blocks,
        ..Default::default()
    };
    for (name, w) in [
        ("1-rifles-ct", window("Your loadout", "Counter-Terrorist", THEME_CT, "blue", rifles.clone())),
        ("2-rifles-t", window("Your loadout", "Terrorist", THEME_T, "orange", rifles)),
        ("3-stats", window("Match stats", "Mirage · round 14", "", "teal", stats)),
        ("4-free", window("Store", "Built from utility classes only", "", "purple", free)),
    ] {
        states.push((name.into(), window_state(w)));
    }
    for (name, state) in &states {
        assert!(state["classes"].as_array().is_some_and(|c| !c.is_empty()), "{name} drew nothing");
    }
    let Some(dir) = std::env::var_os("CSRS_PREVIEW_DIR").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let path = e.path();
        let Some(file) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let read = || std::fs::read_to_string(&path).unwrap();
        if let Some(name) = file.strip_suffix(".window.json") {
            states.push((name.into(), window_state(serde_json::from_str(&read()).unwrap())));
        } else if let Some(name) = file.strip_suffix(".overlay.json") {
            states.push((name.into(), overlay_state(serde_json::from_str(&read()).unwrap())));
        }
    }
    for (name, state) in states {
        std::fs::write(dir.join(format!("{name}.json")), serde_json::to_string_pretty(&state).unwrap()).unwrap();
    }
}
