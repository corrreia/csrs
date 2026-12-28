// The SDK calls that need a capability of the plugin calling them (see
// `csrs_abi::manifest`), as `csrs check` looks for them in a plugin's code.
// One row: the code pattern, the capability (with, in parentheses, the gated
// `HostApi` functions the item calls itself: every gated function needs a row
// that names it), what to call it in messages, and (for functions) a use of
// the SDK item, type-checked when the SDK builds so a row can't outlive the
// function it names. An SDK function that reaches a gated one through another
// SDK call has its own row too: plugins call it, not the inner one.
//
// Included by the SDK (`private.rs`) and by crates/csrs-cli/src/scan.rs, each
// with its own `gated!` macro: plain items and `//` comments only.

gated! {
    ".server_command(" => CAP_SERVER_COMMANDS(server_command), "ctx.server_command", |c: &Ctx| c.server_command("");
    "cfgfile::exec(" => CAP_SERVER_COMMANDS, "csrs::cfgfile::exec", crate::cfgfile::exec;
    "cfgfile::leave(" => CAP_SERVER_COMMANDS, "csrs::cfgfile::leave", crate::cfgfile::leave;
    "cfgfile::leave(" => CAP_CONVARS, "csrs::cfgfile::leave (it sets back the server's values)", crate::cfgfile::leave;
    "maps::change_to(" => CAP_SERVER_COMMANDS, "csrs::maps::change_to", crate::maps::change_to;
    ".run_command(" => CAP_SERVER_COMMANDS(run_command), "Player::run_command", |p: Player| p.run_command("");
    "weapons::give(" => CAP_CLIENT_COMMANDS, "csrs::weapons::give (selects a weapon slot)", crate::weapons::give;
    "weapons::select(" => CAP_CLIENT_COMMANDS, "csrs::weapons::select", crate::weapons::select;
    "bombmode::equip(" => CAP_CLIENT_COMMANDS, "csrs::bombmode::equip (gives weapons)", crate::bombmode::equip;
    ".client_command(" => CAP_CLIENT_COMMANDS(client_command), "Player::client_command", |p: Player| p.client_command("");
    ".play_sound(" => CAP_CLIENT_COMMANDS, "Player::play_sound", |p: Player| p.play_sound("");
    ".kick(" => CAP_KICK(kick), "Player::kick", |p: Player| p.kick("");
    ".set_convar(" => CAP_CONVARS(convar_set), "ctx.set_convar (not needed for the plugin's own convars)", |c: &Ctx| c.set_convar("", 0);
    ".replicate_convar(" => CAP_CONVARS(convar_replicate), "Player::replicate_convar", |p: Player| p.replicate_convar("", "");
    "show_markers(" => CAP_ENTITIES, "csrs::spawns::show_markers", |c: &Ctx| crate::spawns::show_markers::<crate::spawns::Spot>(c, &[], |_| crate::spawns::MarkerStyle::rgb(0, 0, 0));
    "Markers::new(" => CAP_ENTITIES, "csrs::spawns::Markers", crate::spawns::Markers::new;
    "grenades::spawn(" => CAP_ENTITIES, "csrs::grenades::spawn (the flashbang fallback)", crate::grenades::spawn;
    "hide_markers(" => CAP_ENTITIES, "csrs::spawns::hide_markers", crate::spawns::hide_markers;
    "flash_entity(" => CAP_ENTITIES, "csrs::grenades::flash_entity", crate::grenades::flash_entity;
    "bomb::spawn_planted(" => CAP_ENTITIES, "csrs::bomb::spawn_planted", crate::bomb::spawn_planted;
    ".create_entity(" => CAP_ENTITIES(entity_create), "ctx.create_entity", |c: &Ctx| c.create_entity("");
    "Entity::create(" => CAP_ENTITIES(entity_create), "Entity::create", crate::Entity::create;
    ".accept_input(" => CAP_ENTITIES(entity_accept_input), "Entity::accept_input", crate::Entity::accept_input;
    ".spawn()" => CAP_ENTITIES(entity_spawn), "Entity::spawn", crate::Entity::spawn;
    ".spawn_with(" => CAP_ENTITIES(entity_spawn_kv), "Entity::spawn_with", crate::Entity::spawn_with;
    ".remove()" => CAP_ENTITIES(entity_remove), "Entity::remove", crate::Entity::remove;
    ".set_name(" => CAP_ENTITIES(entity_set_name), "Entity::set_name", crate::Entity::set_name;
    ".send_usermessage(" => CAP_USERMESSAGES(send_usermessage), "send_usermessage", |c: &Ctx| c.send_usermessage("", &[]);
    "fx::fade(" => CAP_USERMESSAGES, "csrs::fx::fade", crate::fx::fade;
    "fx::shake(" => CAP_USERMESSAGES, "csrs::fx::shake", crate::fx::shake;
    "fx::text_at(" => CAP_ENTITIES, "csrs::fx::text_at", crate::fx::text_at;
    ".set_listen(" => CAP_VOICE(voice_set_listen), "Player::set_listen", crate::Player::set_listen;
    ".set_voice_muted(" => CAP_VOICE(voice_set_muted), "Player::set_voice_muted", crate::Player::set_voice_muted;
    ".set_user_group(" => CAP_PERMISSIONS(perms_set_group), "ctx.set_user_group", crate::Ctx::set_user_group;
    // Hud::get makes the layout entity; a layout found with Hud::find needs
    // `hud` to change (reading it needs nothing).
    "Hud::get(" => CAP_HUD, "Hud::get", crate::hud::Hud::get;
    "Hud::get(" => CAP_ENTITIES, "Hud::get (it creates the layout entity)", crate::hud::Hud::get;
    "Hud::remove_all(" => CAP_ENTITIES, "Hud::remove_all", crate::hud::Hud::remove_all;
    ".set_class(" => CAP_HUD(hud_set_class), "Hud::set_class", crate::hud::Hud::set_class;
    ".clear_class(" => CAP_HUD(hud_set_class), "Hud::clear_class", crate::hud::Hud::clear_class;
    ".set_text(" => CAP_HUD(hud_set_text), "Hud::set_text", crate::hud::Hud::set_text;
    ".clear_text(" => CAP_HUD(hud_set_text), "Hud::clear_text", crate::hud::Hud::clear_text;
    ".capture(" => CAP_HUD(hud_capture), "Hud::capture", crate::hud::Hud::capture;
    ".is_capturing(" => CAP_HUD(hud_capture), "Hud::is_capturing", crate::hud::Hud::is_capturing;
    ".reset(None)" => CAP_HUD(hud_reset), "Hud::reset", crate::hud::Hud::reset;
    ".reset(Some(" => CAP_HUD(hud_reset), "Hud::reset", crate::hud::Hud::reset;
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
