// The SDK calls that need a capability of the plugin calling them (see
// `csrs_abi::manifest`), as `csrs check` looks for them in a plugin's code.
// One row: the code pattern, the capability, what to call it in messages, and
// (for functions) a use of the SDK item, type-checked when the SDK builds so
// a row can't outlive the function it names.
//
// Included by the SDK (`private.rs`) and by crates/csrs-cli/src/scan.rs, each
// with its own `gated!` macro: plain items and `//` comments only.

gated! {
    ".server_command(" => CAP_SERVER_COMMANDS, "ctx.server_command", |c: &Ctx| c.server_command("");
    "cfgfile::exec(" => CAP_SERVER_COMMANDS, "csrs::cfgfile::exec", crate::cfgfile::exec;
    ".run_command(" => CAP_SERVER_COMMANDS, "Player::run_command", |p: Player| p.run_command("");
    "weapons::give(" => CAP_CLIENT_COMMANDS, "csrs::weapons::give (selects a weapon slot)", crate::weapons::give;
    "weapons::select(" => CAP_CLIENT_COMMANDS, "csrs::weapons::select", crate::weapons::select;
    ".client_command(" => CAP_CLIENT_COMMANDS, "Player::client_command", |p: Player| p.client_command("");
    ".play_sound(" => CAP_CLIENT_COMMANDS, "Player::play_sound", |p: Player| p.play_sound("");
    ".kick(" => CAP_KICK, "Player::kick", |p: Player| p.kick("");
    ".set_convar(" => CAP_CONVARS, "ctx.set_convar (not needed for the plugin's own convars)", |c: &Ctx| c.set_convar("", 0);
    ".replicate_convar(" => CAP_CONVARS, "Player::replicate_convar", |p: Player| p.replicate_convar("", "");
    "show_markers(" => CAP_ENTITIES, "csrs::spawns::show_markers", |c: &Ctx| crate::spawns::show_markers::<crate::spawns::Spot>(c, &[], |_| crate::spawns::MarkerStyle::rgb(0, 0, 0));
    "Markers::new(" => CAP_ENTITIES, "csrs::spawns::Markers", crate::spawns::Markers::new;
    "grenades::spawn(" => CAP_ENTITIES, "csrs::grenades::spawn (the flashbang fallback)", crate::grenades::spawn;
    "flash_entity(" => CAP_ENTITIES, "csrs::grenades::flash_entity", crate::grenades::flash_entity;
    "bomb::spawn_planted(" => CAP_ENTITIES, "csrs::bomb::spawn_planted", crate::bomb::spawn_planted;
    ".create_entity(" => CAP_ENTITIES, "ctx.create_entity", |c: &Ctx| c.create_entity("");
    "Entity::create(" => CAP_ENTITIES, "Entity::create", crate::Entity::create;
    ".accept_input(" => CAP_ENTITIES, "Entity::accept_input", crate::Entity::accept_input;
    ".spawn()" => CAP_ENTITIES, "Entity::spawn", crate::Entity::spawn;
    ".spawn_with(" => CAP_ENTITIES, "Entity::spawn_with", crate::Entity::spawn_with;
    ".send_usermessage(" => CAP_USERMESSAGES, "send_usermessage", |c: &Ctx| c.send_usermessage("", &[]);
    ".set_listen(" => CAP_VOICE, "Player::set_listen", crate::Player::set_listen;
    ".set_voice_muted(" => CAP_VOICE, "Player::set_voice_muted", crate::Player::set_voice_muted;
    ".set_user_group(" => CAP_PERMISSIONS, "ctx.set_user_group", crate::Ctx::set_user_group;
    // Hud::get makes the layout entity (reading with Hud::find needs nothing).
    "Hud::get(" => CAP_HUD, "Hud::get", crate::hud::Hud::get;
    "Hud::get(" => CAP_ENTITIES, "Hud::get (it creates the layout entity)", crate::hud::Hud::get;
    "#[event_pre" => CAP_HOOKS, "#[event_pre]";
    "#[command_listener" => CAP_HOOKS, "#[command_listener]";
    "#[on_take_damage" => CAP_HOOKS, "#[on_take_damage]";
    "#[entity_output" => CAP_HOOKS, "#[entity_output]";
    "#[on_check_transmit" => CAP_HOOKS, "#[on_check_transmit]";
    "#[on_client_usermessage" => CAP_HOOKS, "#[on_client_usermessage]";
    "#[on_hud_click" => CAP_HOOKS, "#[on_hud_click]";
    ".server().restart(" => CAP_SERVER, "ctx.server().restart", |s: &crate::server::Server| s.restart(crate::server::When::Now, "");
    ".server().hold(" => CAP_SERVER, "ctx.server().hold", |s: &crate::server::Server| s.hold("", "");
    ".server().release(" => CAP_SERVER, "ctx.server().release", |s: &crate::server::Server| s.release("");
    ".events().publish(" => CAP_EVENTS, "ctx.events().publish", |e: &crate::server::Events| e.publish("", &0);
    "publish_record(" => CAP_EVENTS, "csrs::timer::course::publish_record", crate::timer::course::publish_record;
}
