//! A plugin that only states its default chat prefix in `plugin!`: the SDK
//! makes the `chat_prefix` setting, applies it and follows its changes.
//! (Its own test binary: `plugin!` is one per plugin.)
#![cfg(feature = "testing")]

use csrs::testing::TestServer;

csrs::plugin! { name: "Prefixed", author: "csrs", chat_prefix: "{green}[Prefixed]{default}" }

#[test]
fn the_declared_default_applies_and_the_setting_changes_it() {
    let t = TestServer::start();
    let convar = csrs::__private::abi::settings::setting_convar(&t.key(), "chat_prefix");
    let p = t.player("Ann");
    let line = |t: &TestServer| {
        t.run(|_| p.print_chat("hello"));
        t.printed_to(p).pop().expect("the line was printed")
    };
    let text = std::fs::read_to_string(t.config_path()).unwrap();
    assert!(text.contains("chat_prefix = \"{green}[Prefixed]{default}\""), "{text}");
    assert_eq!(t.convar(&convar).as_deref(), Some("{green}[Prefixed]{default}"));
    assert_eq!(line(&t), "[Prefixed] hello");

    t.set_convar(&convar, "[Other]");
    assert_eq!(line(&t), "[Other] hello");
    t.set_convar(&convar, "");
    assert_eq!(line(&t), "hello", "\"\" turns it off");
}
