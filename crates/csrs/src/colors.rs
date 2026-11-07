//! Chat colours. Use the constants directly or `{tags}` in messages:
//! `player.print_chat("{green}+100{default} for {lime}you")`. Tags are
//! applied by all chat printing functions.
//!
//! Every plugin has a `chat_prefix` setting (in its config.toml and
//! `crs_<plugin>_chat_prefix`): text with colour tags put before every chat
//! line the plugin sends, `""` for none. The SDK keeps it applied; a plugin
//! only states its default, in `plugin! { .., chat_prefix: "{green}[Match]{default}" }`
//! (none when left out).

use serde::{Deserialize, Serialize};

use crate::Ctx;
use crate::config::{Config, FieldInfo};

pub use csrs_abi::colors::*;

/// The `chat_prefix` setting's current value.
static SETTING: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// A prefix set with [`set_prefix`]: it wins over the setting.
static SET_IN_CODE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The `chat_prefix` setting, read from the same config.toml as the plugin's own settings.
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ChatPrefix {
    chat_prefix: String,
}

impl Default for ChatPrefix {
    fn default() -> Self {
        ChatPrefix { chat_prefix: crate::private::PLUGIN_INFO.first().map_or("", |i| i.chat_prefix).to_string() }
    }
}

impl Config for ChatPrefix {
    fn fields() -> &'static [FieldInfo] {
        &[FieldInfo { key: "chat_prefix", doc: "Chat prefix before this plugin's messages, with colour tags (\"\" = none).", kind: Some(csrs_abi::CONVAR_STRING), secret: false }]
    }
}

/// Reads the `chat_prefix` setting (made in config.toml when missing) and applies it.
pub(crate) fn apply_setting(ctx: &Ctx) {
    *SETTING.lock().unwrap_or_else(|p| p.into_inner()) = ctx.config_or_default::<ChatPrefix>().chat_prefix;
}

#[crate::on_config_change]
fn chat_prefix_setting_changed(ctx: &mut Ctx) {
    apply_setting(ctx);
}

/// Fixes the chat prefix in code, over the `chat_prefix` setting (which then
/// no longer applies). Prefer stating the default in `plugin!`, which admins
/// can change.
pub fn set_prefix(prefix: &str) {
    *SET_IN_CODE.lock().unwrap_or_else(|p| p.into_inner()) = Some(prefix.to_string());
}

/// A fresh plugin load: no prefix yet.
#[cfg(feature = "testing")]
pub(crate) fn reset() {
    SETTING.lock().unwrap_or_else(|p| p.into_inner()).clear();
    *SET_IN_CODE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Applies the plugin's chat prefix and colour tags to a chat line.
pub fn chat_line(text: &str) -> String {
    let prefix = match SET_IN_CODE.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        Some(p) => p,
        None => SETTING.lock().unwrap_or_else(|p| p.into_inner()).clone(),
    };
    if prefix.is_empty() { apply(text) } else { apply(&format!("{prefix} {text}")) }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use crate::Player;
    use crate::testing::TestServer;

    fn chat_line(t: &TestServer, p: Player) -> String {
        t.run(|_| p.print_chat("{green}hello"));
        t.printed_to(p).pop().expect("the line was printed")
    }

    /// The SDK's tests declare no plugin, so no default prefix: the setting is there all the same.
    #[test]
    fn every_plugin_has_the_chat_prefix_setting() {
        let t = TestServer::start();
        let convar = csrs_abi::settings::setting_convar(&t.key(), "chat_prefix");
        let p = t.player("Ann");
        let text = std::fs::read_to_string(t.config_path()).unwrap();
        assert!(text.contains("(\"\" = none).\nchat_prefix = \"\""), "{text}");
        assert_eq!(t.convar(&convar).as_deref(), Some(""));
        assert_eq!(chat_line(&t, p), "hello");

        t.set_convar(&convar, "{red}[Ops]{default}");
        assert_eq!(chat_line(&t, p), "[Ops] hello");
        t.set_convar(&convar, "");
        assert_eq!(chat_line(&t, p), "hello");

        // An edit of config.toml applies too.
        let path = t.config_path();
        std::fs::write(&path, std::fs::read_to_string(&path).unwrap().replace("chat_prefix = \"\"", "chat_prefix = \"[Edited]\"")).unwrap();
        t.tick();
        assert_eq!(chat_line(&t, p), "[Edited] hello");
    }

    /// Plugins written before the setting call `set_prefix` in `#[on_load]`: theirs still shows.
    #[test]
    fn a_prefix_set_in_code_wins() {
        let t = TestServer::start();
        let p = t.player("Ann");
        super::set_prefix("[Code]");
        t.set_convar(&csrs_abi::settings::setting_convar(&t.key(), "chat_prefix"), "[Setting]");
        assert_eq!(chat_line(&t, p), "[Code] hello");
        drop(t);
        let t = TestServer::start();
        let p = t.player("Ann");
        assert_eq!(chat_line(&t, p), "hello", "a new load starts without it");
    }
}
