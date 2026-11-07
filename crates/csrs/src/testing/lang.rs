//! Translation checks for a plugin's tests, the same for every plugin:
//!
//! - its `lang/*.toml` files read as flat tables of texts (a dotted key must
//!   be quoted: `"action.kick" = "..."`), and every language has English's
//!   keys, no others, and the same `{placeholders}` in each text (a misspelt
//!   colour tag shows up here: only the tags of `colors::TAGS` are colours);
//! - every action and view the plugin registers has its texts in every
//!   language: `action.<name>`, `action.<name>.summary`, `group.<group>`,
//!   `action.<name>.confirm` (using only the action's parameters) and
//!   `action.<name>.<param>`;
//! - every key the sources use exists (string literals that start with one
//!   of the plugin's key prefixes), in the plugin's files or the SDK's own.
//!
//! ```ignore
//! #[test]
//! fn translations() {
//!     let t = TestServer::start();
//!     csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &["msg_", "err_"]);
//! }
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::TestServer;

/// A plugin's translation files: English first, then the others by name.
pub struct Lang {
    pub languages: Vec<(String, BTreeMap<String, String>)>,
}

impl Lang {
    /// Reads the `lang/` folder of the plugin's folder.
    ///
    /// # Panics
    /// Without an English file, or with a file that isn't a flat table of texts.
    pub fn of(t: &TestServer) -> Lang {
        Lang::read(&crate::i18n::lang_dir(&t.run(|ctx| ctx.plugin_dir())))
    }

    /// Reads the `*.toml` and `*.json` files of a folder, as `csrs::i18n`
    /// loads them (see [`Lang::of`]).
    pub fn read(dir: &Path) -> Lang {
        let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        let names: BTreeSet<String> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| crate::i18n::FILE_EXTENSIONS.contains(&x)))
            .map(|p| p.file_stem().unwrap_or_default().to_string_lossy().into_owned())
            .collect();
        let mut languages = Vec::new();
        for name in names {
            let path = crate::i18n::lang_file(dir, &name).unwrap_or_else(|| panic!("{}: {name} went away", dir.display()));
            let table: BTreeMap<String, String> = crate::i18n::parse_file(&path).unwrap_or_else(|e| panic!("{}: not a flat table of texts (quote dotted keys): {e}", path.display()));
            languages.push((name, table));
        }
        languages.sort_by_key(|(name, _)| (name != "en", name.clone()));
        assert!(languages.first().is_some_and(|(n, _)| n == "en"), "{}: no en.toml or en.json", dir.display());
        Lang { languages }
    }

    fn english(&self) -> &BTreeMap<String, String> {
        &self.languages[0].1
    }

    /// Every language has English's keys, no others, and the same placeholders.
    pub fn parity_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let en = self.english();
        for (name, table) in &self.languages[1..] {
            for k in en.keys().filter(|k| !table.contains_key(*k)) {
                out.push(format!("{name}: missing {k}"));
            }
            for k in table.keys().filter(|k| !en.contains_key(*k)) {
                out.push(format!("{name}: {k} is not in en"));
            }
            for (k, v) in table {
                if let Some(e) = en.get(k)
                    && placeholders(e) != placeholders(v)
                {
                    out.push(format!("{name}: placeholders of {k} differ from en: {:?} vs {:?}", placeholders(v), placeholders(e)));
                }
            }
        }
        out
    }

    /// The keys every action and view needs, missing in some language, and
    /// confirmations (`action.<name>.confirm`) with placeholders that aren't
    /// the action's parameters.
    pub fn action_problems(&self, t: &TestServer) -> Vec<String> {
        let specs = t.run(|ctx| crate::private::ACTIONS.iter().map(|r| (r.spec)(ctx, false)).collect::<Vec<_>>());
        let mut out = Vec::new();
        let mut want = BTreeSet::new();
        for mut s in specs {
            let confirm = crate::action::confirm_key(&s.name);
            for (name, table) in &self.languages {
                let Some(text) = table.get(&confirm) else { continue };
                for ph in placeholders(text).into_iter().filter(|ph| !s.params.iter().any(|p| &p.name == ph)) {
                    out.push(format!("{name}: {confirm} uses {{{ph}}}, which is not a parameter"));
                }
            }
            crate::action::texts(&mut s, |key, _, required| {
                if required {
                    want.insert(key);
                }
            });
        }
        out.extend(self.missing(want.iter().map(String::as_str)));
        out
    }

    /// `keys` missing in some language.
    pub fn missing<'k>(&self, keys: impl IntoIterator<Item = &'k str>) -> Vec<String> {
        let mut out = Vec::new();
        for k in keys {
            for (name, table) in &self.languages {
                if !table.contains_key(k) {
                    out.push(format!("{name}: missing {k}"));
                }
            }
        }
        out
    }

    /// Keys the sources use (string literals starting with one of
    /// `prefixes`) that neither English nor the SDK's own texts have. The
    /// names of the plugin's settings are not texts.
    pub fn unknown_keys_in(&self, sources: &[&str], prefixes: &[&str]) -> Vec<String> {
        let mut known: BTreeSet<String> = crate::i18n::builtin_keys().map(str::to_string).collect();
        known.extend(crate::config::all_specs().into_iter().map(|s| s.key));
        let mut out = BTreeSet::new();
        for src in sources {
            for lit in src.split('"').skip(1).step_by(2) {
                let looks_like_key = lit.len() > 3
                    && !lit.ends_with('_')
                    && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    && prefixes.iter().any(|p| lit.starts_with(p));
                if looks_like_key && !self.english().contains_key(lit) && !known.contains(lit) {
                    out.insert(format!("en: missing {lit} (used in the sources)"));
                }
            }
        }
        out.into_iter().collect()
    }
}

/// The `{names}` in a text that aren't colour tags.
pub fn placeholders(text: &str) -> BTreeSet<String> {
    csrs_abi::lang::placeholders(text).into_iter().map(str::to_string).collect()
}

/// The text of every `.rs` file in a folder plugin's folder and below (not
/// `target/`), for [`check`]: a file added later is checked too.
pub fn sources(t: &TestServer) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if path.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    walk(&path, out);
                }
            } else if name.ends_with(".rs") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&t.run(|ctx| ctx.plugin_dir()), &mut files);
    files.sort();
    files.iter().map(|f| std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{}: {e}", f.display()))).collect()
}

/// Every check above at once: panics listing every problem.
pub fn check<S: AsRef<str>>(t: &TestServer, sources: &[S], key_prefixes: &[&str]) {
    let lang = Lang::of(t);
    let mut problems = lang.parity_problems();
    problems.extend(lang.action_problems(t));
    let sources: Vec<&str> = sources.iter().map(AsRef::as_ref).collect();
    problems.extend(lang.unknown_keys_in(&sources, key_prefixes));
    assert!(problems.is_empty(), "translations:\n  {}", problems.join("\n  "));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang_dir(files: &[(&str, &str)]) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("csrs-lang-check-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    #[test]
    fn languages_must_agree() {
        let dir = lang_dir(&[
            ("en.toml", "hi = \"{green}Hi{default} {name}\"\nbye = \"Bye\"\n\"action.kick\" = \"Kick\"\n"),
            ("pt.toml", "hi = \"{gren}Olá{default} {nome}\"\nextra = \"x\"\n\"action.kick\" = \"Expulsar\"\n"),
        ]);
        let lang = Lang::read(&dir);
        assert_eq!(lang.languages[0].0, "en");
        let p = lang.parity_problems();
        assert!(p.iter().any(|x| x == "pt: missing bye"), "{p:?}");
        assert!(p.iter().any(|x| x == "pt: extra is not in en"), "{p:?}");
        assert!(p.iter().any(|x| x.starts_with("pt: placeholders of hi")), "a misspelt colour and a renamed placeholder: {p:?}");
        assert_eq!(placeholders("{green}{n} of {total}{default}"), ["n".to_string(), "total".to_string()].into());
        assert_eq!(lang.missing(["action.kick", "action.ban"]), ["en: missing action.ban", "pt: missing action.ban"]);
    }

    #[test]
    fn keys_in_the_sources() {
        let dir = lang_dir(&[("en.toml", "msg_hi = \"Hi\"\n")]);
        let lang = Lang::read(&dir);
        let src = r#"ctx.tell(p, "msg_hi", &[]); ctx.tell(p, "msg_gone", &[]); let k = "msg_"; ctx.tr("round_full", &[]); "Msg_Not_A_Key""#;
        assert_eq!(lang.unknown_keys_in(&[src], &["msg_", "round_"]), ["en: missing msg_gone (used in the sources)"], "the SDK's own texts count");
        // The test settings in testing.rs have a `delay`.
        assert!(lang.unknown_keys_in(&[r#"t.set_convar(&setting_convar(&t.key(), "delay"), "1")"#], &["del"]).is_empty(), "a setting's name is no text");
    }

    /// The keys the check wants for an action are the ones its texts are looked up by.
    #[test]
    fn wanted_keys_are_the_translated_ones() {
        let t = TestServer::start();
        let p = Lang::read(&lang_dir(&[("en.toml", "x = \"x\"\n")])).action_problems(&t);
        for key in ["action.test_count_to", "action.test_count_to.summary", "action.test_count_to.n"] {
            assert!(p.contains(&format!("en: missing {key}")), "{key}: {p:?}");
        }
        assert!(!p.iter().any(|x| x.contains("test_count_to.confirm")), "no confirmation asked: {p:?}");
    }

    #[test]
    fn confirmations_use_parameters() {
        let t = TestServer::start();
        let lang = Lang::read(&lang_dir(&[("en.toml", "\"action.test_count_to.confirm\" = \"Count to {n} by {step}?\"\n")]));
        let p = lang.action_problems(&t);
        assert!(p.contains(&"en: action.test_count_to.confirm uses {step}, which is not a parameter".to_string()), "{p:?}");
        assert!(!p.iter().any(|x| x.contains("{n}")), "{p:?}");
    }

    #[test]
    fn json_files_count_too() {
        let lang = Lang::read(&lang_dir(&[("en.json", r#"{"hi": "Hi {name}"}"#), ("pt.toml", "hi = \"Olá {name}\"\n")]));
        assert_eq!(lang.languages.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["en", "pt"]);
        assert!(lang.parity_problems().is_empty());
    }

    /// With both files for a language, the check reads the one the plugin reads.
    #[test]
    fn a_language_with_both_files_is_read_once() {
        let dir = lang_dir(&[("en.toml", "hi = \"from toml\"\n"), ("en.json", r#"{"hi": "from json"}"#)]);
        let lang = Lang::read(&dir);
        assert_eq!(lang.languages.len(), 1);
        assert_eq!(lang.languages[0].1["hi"], crate::i18n::Lookup::new(&dir, "english").get("hi").unwrap());
    }

    #[test]
    #[should_panic(expected = "quote dotted keys")]
    fn dotted_keys_are_quoted() {
        Lang::read(&lang_dir(&[("en.toml", "action.kick = \"Kick\"\n")]));
    }
}
