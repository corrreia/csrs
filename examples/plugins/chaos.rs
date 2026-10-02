//! Breaks the server on purpose, to test the supervisor's watchdog. Never
//! install it on a server people play on.
//!
//!     cr_chaos segv         a segfault inside this plugin's handler
//!     cr_chaos abort        abort() (a panic that can't unwind looks like this)
//!     cr_chaos hang <secs>  block the game thread (the supervisor sees no frames)
//!     cr_chaos panic        a Rust panic (caught by the SDK: nothing happens)
//!     cr_chaos restart [now|empty|free]   ask the supervisor for a restart
//!     cr_chaos hold | release             delay planned restarts
//!
//! ```cargo
//! [package]
//! version = "1.0.0"
//! authors = ["csrs"]
//! description = "Breaks the server on purpose (watchdog tests)"
//!
//! [package.metadata.csrs]
//! capabilities = ["server", "events"]
//! ```
use csrs::prelude::*;

plugin! { name: "Chaos", author: "csrs", description: "Breaks the server on purpose (watchdog tests)" }

permissions! {
    "chaos.use" => { default: false, description: "Crash or hang the server" },
}

#[command("chaos", permission = "chaos.use", usage = "segv | abort | hang <secs> | panic | restart [when] | hold | release", min_args = 1, who = "console")]
fn chaos(ctx: &mut Ctx, args: Args) -> CmdResult {
    match args.req(0, "what")? {
        "segv" => {
            ctx.reply("chaos: segfault now");
            unsafe { std::ptr::write_volatile(std::ptr::null_mut::<u64>(), 1) };
        }
        "abort" => {
            ctx.reply("chaos: abort now");
            std::process::abort();
        }
        "hang" => {
            let secs: u64 = args.parse(1, "seconds").unwrap_or(60);
            ctx.reply(format!("chaos: blocking the game thread for {secs}s"));
            std::thread::sleep(std::time::Duration::from_secs(secs));
        }
        "panic" => panic!("chaos: a panic on purpose"),
        "restart" => {
            let when = match args.get(1).unwrap_or("now") {
                "empty" => When::Empty,
                "free" => When::Free,
                _ => When::Now,
            };
            let sent = ctx.server().restart(when, "chaos asked for it")?;
            ctx.reply(format!("chaos: restart asked ({sent:?})"));
        }
        "hold" => {
            ctx.server().hold("chaos", "testing holds")?;
            ctx.reply("chaos: holding restarts");
        }
        "release" => {
            ctx.server().release("chaos")?;
            ctx.reply("chaos: released");
        }
        other => ctx.reply(format!("chaos: unknown '{other}'")),
    }
    Ok(())
}

#[on_load]
fn load(ctx: &mut Ctx) -> CmdResult {
    let start = ctx.server().start();
    info!("chaos loaded; this server started: {:?} (previous map '{}')", start.reason, start.previous_map);
    ctx.events().publish("loaded", &std::collections::HashMap::from([("reason", format!("{:?}", start.reason))]))?;
    Ok(())
}

#[on_restart_notice]
fn notice(_ctx: &mut Ctx, n: &RestartNotice) {
    info!("chaos: restart notice: {} in {}s ({})", n.kind, n.seconds, n.reason);
}

#[on_server_stopping]
fn stopping(_ctx: &mut Ctx) {
    info!("chaos: the server is stopping");
}
