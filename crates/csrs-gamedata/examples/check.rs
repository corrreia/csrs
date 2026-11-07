//! Checks gamedata signatures against a CS2 install, without running it.
//!
//!     cargo run -p csrs-gamedata --features feed --example check -- --game <.../serverfiles/game> gamedata.json plugins/*/gamedata.json
//!     ... --feed <url> --cache <file>     also fix from the feed and write the prepared file
//!
//! Exit code: 0 all usable, 1 something missing or ambiguous, 2 bad input.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut game, mut feed, mut cache, mut files) = (None, None, None, Vec::new());
    while let Some(a) = args.next() {
        match a.as_str() {
            "--game" => game = args.next().map(PathBuf::from),
            "--feed" => feed = args.next(),
            "--cache" => cache = args.next().map(PathBuf::from),
            // Labelled by the folder holding the file (a plugin's key).
            _ => {
                let path = PathBuf::from(a);
                let label = path.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| csrs_gamedata::CORE_LABEL.into());
                files.push((label, path));
            }
        }
    }
    let Some(game) = game.filter(|g| g.join("csgo").is_dir()) else {
        eprintln!("usage: check --game <the server's game/ folder, holding bin/ and csgo/> [--feed <url> --cache <file>] <gamedata.json>...");
        return ExitCode::from(2);
    };
    let start = std::time::Instant::now();
    let ok = match (feed, cache) {
        (Some(feed), Some(cache)) => {
            let p = csrs_gamedata::prepare(&game, &files, &feed, &cache, &csrs_gamedata::build_id(&game));
            println!("{}", p.text());
            p.missing == 0
        }
        _ => {
            let r = csrs_gamedata::check(&game, &files);
            println!("{}", r.text());
            r.ok()
        }
    };
    eprintln!("({:.1} s)", start.elapsed().as_secs_f32());
    if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
}
