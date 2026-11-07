//! Checks for the per-map data a plugin ships (`csrs::mapfile::MapData`'s
//! bundled files), the same for every plugin:
//!
//! ```ignore
//! #[test]
//! fn bundled_spawns_are_sound() {
//!     let t = TestServer::start();
//!     for (map, set) in csrs::testing::bundled::files::<SpawnFile>(&t, &SPAWNS, &["de_dust2", "de_mirage"]) {
//!         for s in &set.spawns {
//!             assert!([s.pos.x, s.pos.y, s.pos.z].into_iter().all(csrs::testing::bundled::on_map), "{map} #{}", s.id);
//!         }
//!     }
//! }
//! ```

use crate::mapfile::{MapData, MapFile};

use super::TestServer;

/// Every bundled file of `data` in the plugin's folder (the folder `csrs test`
/// gives the server), read as the plugin reads them, by map.
///
/// # Panics
/// When a file doesn't read, one of the `expected` maps has none, or a map
/// isn't credited (`` `<map>` ``) in the folder's `SOURCES.md`.
pub fn files<T: MapFile>(t: &TestServer, data: &MapData, expected: &[&str]) -> Vec<(String, T)> {
    let dir = t.run(|ctx| ctx.plugin_dir());
    let maps = data.bundled_maps(&dir).unwrap_or_else(|e| panic!("{e}"));
    for m in expected {
        assert!(maps.iter().any(|have| have == m), "no bundled {} for {m}: {maps:?}", data.bundled);
    }
    let sources = dir.join(data.bundled).join("SOURCES.md");
    let credits = std::fs::read_to_string(&sources).unwrap_or_else(|e| panic!("{}: {e}", sources.display()));
    maps.into_iter()
        .map(|map| {
            assert!(credits.contains(&format!("`{map}`")), "{map} is not credited in {}/SOURCES.md", data.bundled);
            let file = data.bundled_from(&dir, &map).unwrap_or_else(|e| panic!("{e}")).expect("listed");
            (map, file)
        })
        .collect()
}

/// A coordinate a map can have: a number, inside the world (±16384 units).
pub fn on_map(v: f32) -> bool {
    v.is_finite() && v.abs() < 16384.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize, Default)]
    struct Points {
        x: Vec<f32>,
    }
    impl MapFile for Points {}

    const POINTS: MapData = MapData::new("points", "bundled_test_points");

    /// A plugin folder shipping `points/<map>.toml` for `maps`, crediting `credited`.
    fn shipping(maps: &[&str], credited: &[&str]) -> TestServer {
        let t = TestServer::start();
        let dir = t.temp_dir().join("plugin");
        std::fs::create_dir_all(dir.join("points")).unwrap();
        for m in maps {
            std::fs::write(dir.join(format!("points/{m}.toml")), "x = [1.0, 2.0]\n").unwrap();
        }
        let credits: String = credited.iter().map(|m| format!("- `{m}`: someone\n")).collect();
        std::fs::write(dir.join("points/SOURCES.md"), credits).unwrap();
        t.set_plugin_dir(dir);
        t
    }

    #[test]
    fn reads_every_credited_file() {
        let t = shipping(&["de_a", "de_b"], &["de_a", "de_b"]);
        let files = files::<Points>(&t, &POINTS, &["de_b"]);
        assert_eq!(files.iter().map(|(m, p)| (m.as_str(), p.x.len())).collect::<Vec<_>>(), [("de_a", 2), ("de_b", 2)]);
        assert!(on_map(-16000.0) && !on_map(16384.0) && !on_map(f32::NAN));
    }

    #[test]
    #[should_panic(expected = "de_b is not credited")]
    fn every_map_is_credited() {
        files::<Points>(&shipping(&["de_a", "de_b"], &["de_a"]), &POINTS, &[]);
    }

    #[test]
    #[should_panic(expected = "no bundled points for de_c")]
    fn expected_maps_have_files() {
        files::<Points>(&shipping(&["de_a"], &["de_a"]), &POINTS, &["de_c"]);
    }
}
