//! A tiny economy plugin: balances other plugins use through exports, and
//! actions (one declaration each) for people: `!balance` / `cr_balance`, the
//! "Balance" tile of `!menu`, and `GET /api/econ/balance`; admins also get `give`.
//!
//! ```cargo
//! [package]
//! version = "1.0.0"
//! authors = ["csrs"]
//! [package.metadata.csrs]
//! capabilities = []
//! ```
use csrs::action::{Link, Outcome, Row, SteamId, View};
use csrs::prelude::*;

plugin! { name: "Econ", author: "csrs", description: "Player balances, exposed to other plugins" }

permissions! {
    "econ.give" => { default: op, description: "Give or take coins" },
}

// ---------------------------------------------------------------------------
// Exports: what other plugins call (`ctx.call("econ", "balance", &steamid)`)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
pub struct Add {
    pub steamid: u64,
    pub amount: i64,
}

/// econ::balance(steamid) -> i64
#[export]
fn balance(ctx: &mut Ctx, steamid: u64) -> Result<i64> {
    Ok(coins(ctx, steamid))
}

/// econ::add({steamid, amount}) -> new balance
#[export]
fn add(ctx: &mut Ctx, req: Add) -> Result<i64> {
    let key = req.steamid.to_string();
    ctx.store().update(&key, |b: &mut i64| *b += req.amount)
}

// ---------------------------------------------------------------------------
// Actions: console, chat, !menu and the HTTP API from one declaration each
// ---------------------------------------------------------------------------

/// Machine-readable result for API clients (`data` in the response).
#[derive(Serialize)]
struct Balance {
    steamid: String,
    balance: i64,
}

fn coins(ctx: &Ctx, steamid: u64) -> i64 {
    ctx.store().get::<i64>(&steamid.to_string()).unwrap_or(0)
}

/// A balance as a view row. Admins get a "Give" button that starts `give` with
/// the player filled in (`#slot` when online, so the confirmation shows the
/// name); the UI then asks for the amount.
fn balance_row(ctx: &Ctx, name: String, steamid: u64, online: Option<Player>, admin: bool) -> Row {
    let row = Row::new(name).subtitle(format!("{} coins", coins(ctx, steamid))).image("i-coin_stack").field("steamid", steamid).field("balance", coins(ctx, steamid));
    let target = online.map(|p| format!("#{}", p.slot)).unwrap_or_else(|| steamid.to_string());
    if admin && steamid != 0 { row.link(Link::new("Give", "give", &[&target]).primary()) } else { row }
}

/// `!menu` is curated: nothing is on it unless a plugin puts it there. One tile
/// in the player's own section; `give` stays a command (and a button on the rows).
#[menu_entries]
fn hub_entries(_ctx: &mut Ctx, _p: Player) -> Vec<csrs::ui::MenuEntry> {
    vec![csrs::ui::MenuEntry::action("Balance", "balance").subtitle("Your coins").section("me").icon("coin_stack")]
}

/// Your balance, or another player's; admins see everyone online.
#[view(name = "balance", image = "i-coin_stack", order = 0)]
fn show_balance(ctx: &mut Ctx, #[param(title = "Player")] player: Option<SteamId>) -> Outcome {
    let me = ctx.caller().player();
    let admin = me.is_none_or(|p| p.has_permission("econ.give"));
    if let Some(SteamId(id)) = player {
        let online = ctx.players().find(|p| p.steamid() == id);
        let name = online.map(|p| p.name()).unwrap_or_else(|| id.to_string());
        return Outcome::from(View::new("Balance").row(balance_row(ctx, name, id, online, admin))).data(&Balance { steamid: id.to_string(), balance: coins(ctx, id) });
    }
    let mut view = View::new("Balances").empty("Nobody with a balance is online");
    if let Some(p) = me {
        view = view.row(balance_row(ctx, format!("{} (you)", p.name()), p.steamid(), Some(p), admin));
    }
    if admin {
        let others: Vec<Player> = ctx.players().filter(|p| !p.is_bot() && Some(*p) != me).collect();
        view = view.rows(others.into_iter().map(|p| balance_row(ctx, p.name(), p.steamid(), Some(p), true)));
    }
    Outcome::from(view)
}

/// Give a player coins (a negative amount takes them).
#[action(permission = "econ.give", image = "i-gift", confirm = "Give {amount} coins to {player}?", order = 1)]
fn give(ctx: &mut Ctx, #[param(title = "Player")] player: SteamId, #[param(title = "Amount", presets = "10,50,100,500,1000,-100", min = "-1000000", max = 1000000)] amount: i64) -> Outcome {
    // `min` / `max` are checked on every surface before this runs.
    if amount == 0 {
        return Outcome::err("<amount> must not be 0");
    }
    let key = player.0.to_string();
    let now = match ctx.store().update(&key, |b: &mut i64| *b += amount) {
        Ok(v) => v,
        Err(e) => return Outcome::err(e.message()),
    };
    let online = ctx.players().find(|p| p.steamid() == player.0 && !p.is_bot());
    if let Some(p) = online {
        p.print_chat(format!("{{green}}{amount:+}{{default}} coins (balance: {now})"));
    }
    let name = online.map(|p| p.name()).unwrap_or(key);
    Outcome::ok(format!("{name} now has {now} coins")).data(&Balance { steamid: player.0.to_string(), balance: now })
}

// `csrs test examples/plugins/econ` runs these against a fake server.
#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    #[test]
    fn admins_give_coins() {
        let t = TestServer::start();
        let (alice, bob) = (t.player("Alice"), t.player("Bob"));
        let bob_ref = format!("#{}", bob.slot);
        assert!(!t.action(alice, "give", &[&bob_ref, "50"]).ok, "giving needs econ.give");
        t.op(alice);
        let out = t.action(alice, "give", &[&bob_ref, "50"]);
        assert_eq!((out.ok, out.message.as_str()), (true, "Bob now has 50 coins"));
        assert!(t.printed_to(bob).iter().any(|l| l.starts_with("+50 coins")), "Bob is told: {:?}", t.printed_to(bob));
        assert!(!t.action(alice, "give", &[&bob_ref, "0"]).ok, "0 is refused");
        assert!(!t.action(alice, "give", &[&bob_ref, "2000000"]).ok, "past max: csrs refuses it before the action runs");
    }

    #[test]
    fn balances() {
        let t = TestServer::start();
        let bob = t.player("Bob");
        t.console_action("give", &[&format!("#{}", bob.slot), "120"]);
        let view = t.action(bob, "balance", &[]).view.expect("a view");
        assert_eq!(view.rows[0].title, "Bob (you)");
        assert_eq!(view.rows[0].sub, "120 coins");
        // The command prints the same rows.
        assert!(t.chat(bob, "!balance").contains(&"Bob (you) — 120 coins".to_string()));
    }
}
