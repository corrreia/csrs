//! The window's blocks (`Window::blocks`): turns plugins' rows of blocks into
//! what the layout's block pool shows (addon/make_blocks.py): per cell its
//! kind, state and utility classes, its texts and its picture.
//!
//! Utilities come in Tailwind's spelling and are checked against the classes
//! the addon ships (addon/ui_classes.txt): `hover:bg-red-500` is
//! `hover-bg-red-500`, `bg-black/50` is `bg-black-50`, `p-0.5` is `p-0_5`.
//! Widths that are fractions (`w-1/2`, `w-4/12`, `w-full`) become flow weights
//! (`fw-30`): a row is shared by weight, so gaps never push it over. A row
//! whose fractions leave room gets a spacer for the rest, so `w-1/2` alone is
//! half the row; cells without a width share what is left equally.
//!
//! Pure: no game calls, so it is tested here and drawn by `ui.rs`.

use std::collections::HashSet;
use std::sync::OnceLock;

use csrs_abi::ui::{Action, Block, BlockRow, BAR_STEPS, BLOCK_COLS, BLOCK_FLOW_UNITS as UNITS, BLOCK_KINDS, BLOCK_ROWS, OVERLAY_COLS, OVERLAY_ROWS, STYLES, THEMES, TONES};

struct Known {
    cell: HashSet<&'static str>,
    row: HashSet<&'static str>,
}

fn known() -> &'static Known {
    static K: OnceLock<Known> = OnceLock::new();
    K.get_or_init(|| {
        let text = include_str!("../../../addon/ui_classes.txt");
        let (mut cell, mut row) = (HashSet::new(), HashSet::new());
        let mut in_row = false;
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            match l {
                "[cell]" => in_row = false,
                "[row]" => in_row = true,
                _ if in_row => {
                    row.insert(l);
                }
                _ => {
                    cell.insert(l);
                }
            }
        }
        Known { cell, row }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Util {
    /// A class the addon has.
    Class(String),
    /// A share of the row, in flow units.
    Weight(u32),
    /// Share what the fractions leave (`grow`, `flex-1`): the default.
    Share,
}

/// A fraction width (`w-1/2`, `basis-2/3`, `w-full`) in flow units.
fn fraction(t: &str) -> Option<u32> {
    let rest = t.strip_prefix("w-").or_else(|| t.strip_prefix("basis-"))?;
    if rest == "full" {
        return Some(UNITS);
    }
    let (n, d) = rest.split_once('/')?;
    let (n, d): (u32, u32) = (n.parse().ok()?, d.parse().ok()?);
    (d > 0 && n > 0 && n <= d && (UNITS * n).is_multiple_of(d)).then(|| UNITS * n / d)
}

/// Tailwind spelling -> the addon's class name (not checked).
fn panorama_name(t: &str) -> Option<String> {
    let (variant, body) = match t.rsplit_once(':') {
        Some((v, b)) => (
            match v {
                "hover" | "group-hover" => "hover-",
                "active" => "active-",
                "selected" | "aria-selected" | "sel" | "data-active" => "sel-",
                _ => return None,
            },
            b,
        ),
        None => ("", t),
    };
    if body.is_empty() || body.contains(['[', ']', '(', ')']) {
        return None;
    }
    let body = body.replace('/', "-").replace('.', "_");
    let ok = body.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    ok.then(|| format!("{variant}{body}"))
}

pub fn cell_util(token: &str) -> Option<Util> {
    let t = token.trim().to_ascii_lowercase();
    if let Some(w) = fraction(&t) {
        return Some(Util::Weight(w));
    }
    // A flow weight by its own name (what `w-1/2` becomes).
    if let Some(w) = t.strip_prefix("fw-").and_then(|w| w.parse().ok()).filter(|w| (1..=UNITS).contains(w)) {
        return Some(Util::Weight(w));
    }
    if matches!(t.as_str(), "grow" | "flex-1" | "flex-grow") {
        return Some(Util::Share);
    }
    let name = panorama_name(&t)?;
    known().cell.contains(name.as_str()).then_some(Util::Class(name))
}

pub fn row_util(token: &str) -> Option<String> {
    let name = panorama_name(&token.trim().to_ascii_lowercase())?;
    known().row.contains(name.as_str()).then_some(name)
}

/// How a cell sizes: a share in flow units, or its own width (`w-24`, `w-auto`).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Size {
    Frac(u32),
    Share,
    Own,
}

/// What the pool shows for one cell.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellPlan {
    pub classes: Vec<String>,
    /// Picture class (`ic-...`) for the cell's picture panel.
    pub image: Option<String>,
    pub title: String,
    pub sub: String,
    pub badge: String,
    pub action: Option<Action>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RowPlan {
    pub classes: Vec<String>,
    pub cells: Vec<CellPlan>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    pub rows: Vec<RowPlan>,
    /// Tokens the addon doesn't have (left out; worth a warning).
    pub unknown: Vec<String>,
}

/// The step of a fill (0..=100 %) on bars and dials: 0..=`BAR_STEPS`.
pub fn bar_step(percent: f32) -> u32 {
    let p = if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 0.0 };
    (p / 100.0 * BAR_STEPS as f32).round() as u32
}

/// The cells' widths: fraction cells keep theirs, shares split what is left,
/// own-width cells take none. Returns each cell's weight and the spacer to
/// add after them (fractions that leave room and nothing to fill it).
fn weights(sizes: &[Size], justified: bool, cols: usize) -> (Vec<Option<u32>>, Option<u32>) {
    let used: u32 = sizes.iter().map(|s| if let Size::Frac(k) = s { *k } else { 0 }).sum();
    let shares = sizes.iter().filter(|s| **s == Size::Share).count() as u32;
    let share = if shares == 0 {
        0
    } else if used < UNITS {
        ((UNITS - used) / shares).max(1)
    } else {
        (UNITS / sizes.len().max(1) as u32).max(1)
    };
    let out = sizes
        .iter()
        .map(|s| match s {
            Size::Frac(k) => Some(*k),
            Size::Share => Some(share),
            Size::Own => None,
        })
        .collect();
    let has_frac = sizes.iter().any(|s| matches!(s, Size::Frac(_)));
    let spacer = (!justified && shares == 0 && has_frac && used < UNITS && sizes.len() < cols).then_some(UNITS - used);
    (out, spacer)
}

/// A block's tone: a button style, a tone or a side.
fn tone(t: &str) -> Option<&'static str> {
    STYLES.into_iter().chain(TONES).chain(THEMES).find(|x| *x == t)
}

#[derive(Debug, Clone, Copy)]
pub struct Pool {
    pub rows: usize,
    pub cols: usize,
}

pub const WINDOW: Pool = Pool { rows: BLOCK_ROWS, cols: BLOCK_COLS };
pub const OVERLAY: Pool = Pool { rows: OVERLAY_ROWS, cols: OVERLAY_COLS };

/// Lays out blocks on a pool (extra rows and cells are left out).
pub fn plan(rows: &[BlockRow], pool: Pool, icon: impl Fn(&str) -> Option<String>) -> Plan {
    let mut out = Plan::default();
    for row in rows.iter().take(pool.rows) {
        let mut rp = RowPlan::default();
        for t in row.class.split_whitespace() {
            match row_util(t) {
                Some(c) if !rp.classes.contains(&c) => rp.classes.push(c),
                Some(_) => {}
                None => out.unknown.push(t.to_string()),
            }
        }
        let justified = rp.classes.iter().any(|c| c.starts_with("justify-") && c != "justify-start");
        let blocks: Vec<&Block> = row.blocks.iter().take(pool.cols).collect();
        let mut sizes = Vec::with_capacity(blocks.len());
        for b in &blocks {
            let kind = if BLOCK_KINDS.contains(&b.kind.as_str()) { b.kind.as_str() } else { "button" };
            let mut cp = CellPlan { title: b.title.clone(), sub: b.sub.clone(), badge: b.badge.clone(), ..Default::default() };
            cp.classes.push(format!("k-{kind}"));
            let mut size = Size::Share;
            for t in b.class.split_whitespace() {
                match cell_util(t) {
                    Some(Util::Class(c)) => {
                        if c.starts_with("w-") {
                            size = Size::Own;
                        }
                        if !cp.classes.contains(&c) {
                            cp.classes.push(c);
                        }
                    }
                    Some(Util::Weight(k)) => size = Size::Frac(k),
                    Some(Util::Share) => size = Size::Share,
                    None => out.unknown.push(t.to_string()),
                }
            }
            sizes.push(size);
            if let Some(t) = tone(&b.tone) {
                cp.classes.push(format!("tone-{t}"));
            }
            let inert = b.action.is_none() || matches!(kind, "spacer" | "divider");
            for (on, c) in [
                (b.active, "active"),
                (b.disabled, "disabled"),
                (inert && !b.disabled, "inert"),
                (!b.title.is_empty(), "has-title"),
                (!b.sub.is_empty(), "has-sub"),
                (!b.badge.is_empty(), "has-badge"),
            ] {
                if on {
                    cp.classes.push(c.to_string());
                }
            }
            cp.image = icon(&b.image);
            if cp.image.is_some() {
                cp.classes.push("has-img".into());
            }
            if matches!(kind, "bar" | "dial") {
                cp.classes.push(format!("bar-{}", bar_step(b.percent)));
            }
            cp.enabled = !b.disabled && !inert;
            cp.action = if cp.enabled { b.action.clone() } else { None };
            rp.cells.push(cp);
        }
        // A centred or right-aligned row is as wide as its cells, so a cell
        // can't take a share of it: cells without a width fit their content.
        if justified {
            for (cp, s) in rp.cells.iter_mut().zip(sizes.iter_mut()) {
                if *s != Size::Own {
                    *s = Size::Own;
                    cp.classes.push("w-auto".into());
                }
            }
        }
        let (ws, spacer) = weights(&sizes, justified, pool.cols);
        for (cp, w) in rp.cells.iter_mut().zip(ws) {
            if let Some(w) = w {
                cp.classes.push(format!("fw-{w}"));
            }
        }
        if let Some(w) = spacer {
            rp.cells.push(CellPlan { classes: vec!["k-spacer".into(), "inert".into(), format!("fw-{w}")], ..Default::default() });
        }
        out.rows.push(rp);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(s: &str) -> Option<String> {
        (!s.is_empty()).then(|| format!("ic-{s}"))
    }

    fn block(kind: &str, class: &str) -> Block {
        Block { kind: kind.into(), title: "x".into(), class: class.into(), action: Some(Action { handler: "h".into(), payload: vec![] }), ..Default::default() }
    }

    #[test]
    fn tailwind_spelling() {
        assert_eq!(cell_util("bg-red-500"), Some(Util::Class("bg-red-500".into())));
        assert_eq!(cell_util("hover:bg-ct-600"), Some(Util::Class("hover-bg-ct-600".into())));
        assert_eq!(cell_util("bg-black/50"), Some(Util::Class("bg-black-50".into())));
        assert_eq!(cell_util("bg-slate-900/70"), Some(Util::Class("bg-slate-900-70".into())));
        assert_eq!(cell_util("p-0.5"), Some(Util::Class("p-0_5".into())));
        assert_eq!(cell_util("selected:border-t-500"), Some(Util::Class("sel-border-t-500".into())));
        assert_eq!(cell_util("active:scale-95"), Some(Util::Class("active-scale-95".into())));
        assert_eq!(cell_util("Text-LG"), Some(Util::Class("text-lg".into())));
        assert_eq!(cell_util("w-1/2"), Some(Util::Weight(30)));
        assert_eq!(cell_util("w-4/12"), Some(Util::Weight(20)));
        assert_eq!(cell_util("w-1/5"), Some(Util::Weight(12)));
        assert_eq!(cell_util("w-full"), Some(Util::Weight(60)));
        assert_eq!(cell_util("w-1/7"), None, "not a share of 60");
        assert_eq!(cell_util("w-24"), Some(Util::Class("w-24".into())));
        assert_eq!(cell_util("grow"), Some(Util::Share));
        for bad in ["bg-[#123456]", "bg-red-550", "focus:bg-red-500", "w-[13px]", "font-comic", "", "a b"] {
            assert_eq!(cell_util(bad), None, "{bad}");
        }
        assert_eq!(row_util("gap-4"), Some("gap-4".into()));
        assert_eq!(row_util("justify-center"), Some("justify-center".into()));
        assert_eq!(row_util("bg-red-500"), None, "rows take row utilities only");
    }

    #[test]
    fn rows_are_shared_by_weight() {
        // Defaults share equally.
        let p = plan(&[BlockRow { class: String::new(), blocks: vec![block("", ""); 4] }], WINDOW, icon);
        assert!(p.rows[0].cells.iter().all(|c| c.classes.contains(&"fw-15".to_string())));
        assert_eq!(p.rows[0].cells.len(), 4, "no spacer");
        // A half alone is half: a spacer takes the rest.
        let p = plan(&[BlockRow { class: String::new(), blocks: vec![block("", "w-1/2")] }], WINDOW, icon);
        assert_eq!(p.rows[0].cells.len(), 2);
        assert!(p.rows[0].cells[0].classes.contains(&"fw-30".to_string()));
        assert_eq!(p.rows[0].cells[1].classes, vec!["k-spacer", "inert", "fw-30"]);
        // A fraction and a default: the default takes what's left.
        let p = plan(&[BlockRow { class: String::new(), blocks: vec![block("", "w-2/3"), block("", "")] }], WINDOW, icon);
        assert!(p.rows[0].cells[1].classes.contains(&"fw-20".to_string()));
        assert_eq!(p.rows[0].cells.len(), 2);
        // A centred row: no shares (they'd collapse in a row as wide as its
        // cells), cells fit their content, no spacer.
        let p = plan(&[BlockRow { class: "justify-center gap-4".into(), blocks: vec![block("", "w-40"), block("", "w-1/4"), block("", "")] }], WINDOW, icon);
        assert!(p.rows[0].cells.iter().all(|c| !c.classes.iter().any(|k| k.starts_with("fw-"))));
        assert!(!p.rows[0].cells[0].classes.contains(&"w-auto".to_string()), "keeps its own width");
        assert!(p.rows[0].cells[1].classes.contains(&"w-auto".to_string()) && p.rows[0].cells[2].classes.contains(&"w-auto".to_string()));
        assert_eq!(p.rows[0].cells.len(), 3);
        assert_eq!(p.rows[0].classes, vec!["justify-center", "gap-4"]);
        // The overlay's pool is smaller.
        let rows = vec![BlockRow { class: String::new(), blocks: vec![block("", ""); 9] }; 9];
        let p = plan(&rows, OVERLAY, icon);
        assert_eq!((p.rows.len(), p.rows[0].cells.len()), (OVERLAY_ROWS, OVERLAY_COLS));
    }

    #[test]
    fn cells_get_kind_state_and_parts() {
        let mut b = block("card", "bg-ct-800 nonsense hover:bg-ct-600");
        b.image = "w-m4a1".into();
        b.sub = "$2900".into();
        b.active = true;
        b.tone = "primary".into();
        let mut bar = block("bar", "");
        bar.percent = 52.0;
        bar.action = None;
        let p = plan(&[BlockRow { class: "gap-9000".into(), blocks: vec![b, bar, block("spacer", ""), block("rocket", "")] }], WINDOW, icon);
        let c = &p.rows[0].cells;
        assert_eq!(c[0].image.as_deref(), Some("ic-w-m4a1"));
        for want in ["k-card", "bg-ct-800", "hover-bg-ct-600", "tone-primary", "active", "has-title", "has-sub", "has-img"] {
            assert!(c[0].classes.contains(&want.to_string()), "{want} in {:?}", c[0].classes);
        }
        assert!(c[0].enabled && c[0].action.is_some());
        assert!(c[1].classes.contains(&"bar-10".to_string()) && c[1].classes.contains(&"inert".to_string()));
        assert!(!c[1].enabled && c[1].action.is_none());
        assert!(c[2].classes.contains(&"inert".to_string()) && c[2].action.is_none(), "a spacer never clicks");
        assert!(c[3].classes.contains(&"k-button".to_string()), "unknown kinds are buttons");
        assert_eq!(p.unknown, vec!["gap-9000", "nonsense"]);
    }

    #[test]
    fn pool_limits() {
        let rows = vec![BlockRow { class: String::new(), blocks: vec![block("", ""); BLOCK_COLS + 3] }; BLOCK_ROWS + 2];
        let p = plan(&rows, WINDOW, icon);
        assert_eq!(p.rows.len(), BLOCK_ROWS);
        assert!(p.rows.iter().all(|r| r.cells.len() == BLOCK_COLS));
    }

    /// Every class string written in the SDK, the plugins and the examples
    /// (`.class("...")`, `const ..._CARD: &str = "..."`) is one the addon has:
    /// a typo shows here, not as a warning on the server.
    #[test]
    fn classes_in_the_code_exist() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() && !p.ends_with("target") {
                    files(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut all = Vec::new();
        for d in ["crates/csrs/src", "plugins", "examples/plugins"] {
            files(&root.join(d), &mut all);
        }
        let mut checked = 0;
        for f in all {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            let mut strings: Vec<&str> = Vec::new();
            for (marker, from) in [(".class(\"", 0usize), ("_CARD: &str = \"", 0)] {
                let mut rest = &text[from..];
                while let Some(i) = rest.find(marker) {
                    rest = &rest[i + marker.len()..];
                    if let Some(end) = rest.find('"') {
                        strings.push(&rest[..end]);
                    }
                }
            }
            for s in strings {
                for t in s.split_whitespace().filter(|t| !t.contains('{')) {
                    assert!(cell_util(t).is_some(), "{}: no such block class: {t}", f.display());
                    checked += 1;
                }
            }
        }
        assert!(checked > 20, "found the classes ({checked})");
    }

    #[test]
    fn the_addon_has_what_the_core_sends() {
        let css = include_str!("../../../addon/panorama/styles/custom_game/csrs_ui_gen.css");
        let hand = include_str!("../../../addon/panorama/styles/custom_game/csrs_ui.css");
        let looks = include_str!("../../../addon/panorama/styles/custom_game/csrs_looks.css");
        for k in BLOCK_KINDS {
            assert!(hand.contains(&format!(".k-{k} ")), "no look for kind {k}");
        }
        for w in 1..=UNITS {
            assert!(known().cell.contains(format!("fw-{w}").as_str()), "fw-{w}");
        }
        for s in 0..=BAR_STEPS {
            assert!(css.contains(&format!(".bk.bar-{s} ")), "bar-{s}");
        }
        for t in STYLES.into_iter().chain(TONES).chain(THEMES) {
            assert!(css.contains(&format!(".bk.tone-{t} ")), "tone-{t}");
        }
        for c in ["has-img", "has-title", "has-sub", "has-badge", "inert", "active", "disabled"] {
            let any = |t: &str| t.contains(&format!(".bk.{c}")) || t.contains(&format!(".bk:not(.{c})"));
            assert!(any(hand) || any(css), "{c}");
        }
        // Every class the list names has a rule.
        for c in known().cell.iter() {
            assert!([css, looks].iter().any(|t| t.contains(&format!(".bk.{c}"))), "no rule for {c}");
        }
        for c in known().row.iter() {
            assert!([css, looks].iter().any(|t| t.contains(&format!(".bkr.{c}"))), "no rule for row {c}");
        }
    }
}
