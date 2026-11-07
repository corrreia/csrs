//! {{title}}: a csrs plugin.
//!
//! `csrs test` runs the tests at the bottom against a fake server, `csrs
//! check` checks the manifest and the code, `csrs build` makes a `.so` to
//! share. Or copy {{this}} into the server's `instances/<name>/plugins/`:
//! it is compiled there and hot-reloads when you save.
use csrs::action::Outcome;
use csrs::prelude::*;

plugin! { name: "{{title}}" }

permissions! {
    "{{name}}.use" => { default: true, description: "Say hello" },
    "{{name}}.reset" => { default: op, description: "Reset the hello counter" },
}

/// {{title}} settings.
// {{config}} holds the starting values (made from `Default` with these doc
// comments). `announce` is also a console variable (`crs_<plugin>_announce`,
// see `csrs::manifest::setting_convar`) for server.cfg and the console: a
// value set there lasts until restart
// (`cr_settings {{name}} save` writes it to that file).
#[derive(Serialize, Deserialize, Config)]
#[serde(default)]
struct Settings {
    /// Also tell everyone when someone says hello.
    announce: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { announce: false }
    }
}

/// Say hello. One declaration gives `!hello` in chat, `cr_hello` in the
/// console, a form in `!menu` (Commands) and `POST /api/{{name}}/hello`.
#[action(permission = "{{name}}.use", title = "Hello", image = "i-chatwheel_affirmative")]
fn hello(ctx: &mut Ctx, #[param(title = "Name")] name: Option<String>) -> Outcome {
    let me = ctx.caller().player();
    let who = name.or_else(|| me.map(|p| p.name())).unwrap_or_else(|| "console".into());
    // The persistent store: saved by the server, survives restarts (ctx.kv() is in memory).
    let count = match ctx.store().update("hellos", |n: &mut u64| *n += 1) {
        Ok(n) => n,
        Err(e) => return Outcome::err(e.message()),
    };
    if ctx.config::<Settings>().is_ok_and(|s| s.announce) {
        // Texts come from lang/<language>.toml, in each player's game language.
        ctx.announce("announced", &[("name", &who)]);
    }
    Outcome::ok(ctx.t(me, "hello", &[("name", &who), ("count", &count.to_string())]))
}

/// Start counting again.
#[action(permission = "{{name}}.reset", title = "Reset counter", image = "i-refresh", confirm = "Reset the hello counter?", danger)]
fn reset(ctx: &mut Ctx) -> Outcome {
    ctx.store().remove("hellos");
    Outcome::ok(ctx.t(ctx.caller().player(), "reset", &[]))
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    #[test]
    fn says_hello_and_counts() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert_eq!(t.chat(alice, "!hello"), ["Hello, Alice! (1 so far)"]);
        assert_eq!(t.command(alice, "hello Bob"), ["Hello, Bob! (2 so far)"]);
    }

    #[test]
    fn only_admins_reset() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert!(!t.action(alice, "reset", &[]).ok, "players can't reset");
        t.op(alice);
        assert!(t.action(alice, "reset", &[]).ok);
        assert_eq!(t.console_action("hello", &["Bob"]).message, "Hello, Bob! (1 so far)");
    }

    #[test]
    fn announce_setting() {
        let t = TestServer::start();
        let (alice, bob) = (t.player("Alice"), t.player("Bob"));
        t.chat(alice, "!hello");
        assert!(!t.printed_to(bob).contains(&"Alice says hello".to_string()), "off by default");
        // What setting the convar to 1 in server.cfg or the console does:
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "announce"), "1");
        t.chat(alice, "!hello");
        assert!(t.printed_to(bob).contains(&"Alice says hello".to_string()));
        let file = std::fs::read_to_string(t.config_path()).unwrap();
        assert!(file.contains("announce = false"), "lasts until restart, config.toml unchanged");
        t.save_settings(); // cr_settings {{name}} save
        assert!(std::fs::read_to_string(t.config_path()).unwrap().contains("announce = true"));
    }
}
