//! A complete single-file csrs plugin. Drop it into the server's
//! `instances/<name>/plugins/` and it is compiled and loaded; save it again
//! and it hot-reloads.
//!
//! ```cargo
//! [package]
//! version = "1.0.0"
//! authors = ["csrs"]
//!
//! # Manifest: what the plugin may do (nothing special here) and which other
//! # plugins it needs. See csrs_abi::manifest.
//! [package.metadata.csrs]
//! capabilities = []
//! ```
use csrs::prelude::*;

plugin! { name: "Hello", author: "csrs", description: "Greets players and counts !hello uses" }

permissions! {
    "hello.use" => { default: true, description: "Use !hello" },
}

#[command("hello", permission = "hello.use", description = "Say hello")]
fn hello(ctx: &mut Ctx) -> CmdResult {
    let n = ctx.kv().incr("hellos")?;
    ctx.reply(format!("Hello, {}! (#{n})", ctx.caller().name()));
    Ok(())
}

#[on_player_connect]
fn welcome(ctx: &mut Ctx, player: Player) -> Result<()> {
    if !player.is_bot() {
        ctx.schedule_in(Duration::from_secs(5), "greet", &player)?;
    }
    Ok(())
}

#[handler]
fn greet(_ctx: &mut Ctx, player: Player) {
    if player.is_connected() {
        player.print_chat(format!("Welcome, {}! Type !hello", player.name()));
    }
}
