//! Per-map spot sets: positions plus view angles taken from where a player
//! stands, kept per map in TOML files in the plugin's data folder
//! (`<folder>/<map>.toml`). Useful to every mode with its own spawns
//! (executes, retakes, deathmatch, arena, surf/kz checkpoints).
//!
//! Self-contained (serde, toml, csrs): [`Spot`], [`capture`] / [`teleport`],
//! [`load`] / [`save`] of any serde type per map (saving serialises on the
//! game thread and writes in the background), and [`assign`] (players to
//! spots without doubling up while there are enough).

use csrs::prelude::*;

/// A position and the view angles (pitch, yaw, roll) to face there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub pos: [f32; 3],
    #[serde(default)]
    pub ang: [f32; 3],
}

impl Spot {
    pub fn new(pos: Vector, ang: Vector) -> Spot {
        Spot { pos: [pos.x, pos.y, pos.z], ang: [ang.x, ang.y, ang.z] }
    }

    pub fn pos(&self) -> Vector {
        Vector::new(self.pos[0], self.pos[1], self.pos[2])
    }

    pub fn ang(&self) -> Vector {
        Vector::new(self.ang[0], self.ang[1], self.ang[2])
    }

    /// Distance to a point, in game units.
    pub fn distance(&self, v: Vector) -> f32 {
        let (dx, dy, dz) = (self.pos[0] - v.x, self.pos[1] - v.y, self.pos[2] - v.z);
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}

/// Where a live player stands (feet) and looks.
pub fn capture(p: Player) -> Option<Spot> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    let pos = pawn.origin()?;
    Some(Spot::new(pos, p.eye_angles().unwrap_or_default()))
}

/// Puts a live player on a spot, facing its angles, standing still.
pub fn teleport(p: Player, s: &Spot) -> bool {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return false };
    pawn.teleport(Some(s.pos()), Some(s.ang()), Some(Vector::default()))
}

/// A map name usable as a file name (workshop paths and odd characters become `_`).
pub fn map_file(folder: &str, map: &str) -> String {
    let clean: String = map.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' { c } else { '_' }).collect();
    let clean = clean.trim_matches('.');
    let clean = if clean.is_empty() { "unknown" } else { clean };
    format!("{folder}/{clean}.toml")
}

/// The map's data (`T::default()` when there is no file yet). The error says
/// what is wrong with a broken file, which is then left alone.
pub fn load<T: serde::de::DeserializeOwned + Default>(files: &Files, folder: &str, map: &str) -> std::result::Result<T, String> {
    let name = map_file(folder, map);
    match files.read_string(&name) {
        Ok(None) => Ok(T::default()),
        Ok(Some(text)) => toml::from_str(&text).map_err(|e| format!("{name}: {e}")),
        Err(e) => Err(format!("{name}: {}", e.message())),
    }
}

/// Text form of the map's data (what [`save`] writes).
pub fn to_text<T: Serialize>(value: &T) -> std::result::Result<String, String> {
    toml::to_string_pretty(value).map_err(|e| e.to_string())
}

/// Saves the map's data: serialised now, written in the background (atomic
/// replace). A failure is posted to the `report` handler as a `String`.
pub fn save<T: Serialize>(ctx: &Ctx, folder: &str, map: &str, value: &T, report: &str) -> std::result::Result<(), String> {
    let text = to_text(value)?;
    let name = map_file(folder, map);
    let files = ctx.files();
    let poster = ctx.poster();
    let report = report.to_string();
    ctx.spawn(move || {
        if let Err(e) = files.write(&name, text.as_bytes()) {
            let _ = poster.post(&report, &format!("{name}: {}", e.message()));
        }
    });
    Ok(())
}

/// A spot for each of `players`, from `spots` of them: all different while
/// there are enough, then reused in the same random order.
pub fn assign(players: usize, spots: usize, seed: u64) -> Vec<usize> {
    if spots == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..spots).collect();
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for i in (1..spots).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        order.swap(i, (x % (i as u64 + 1)) as usize);
    }
    (0..players).map(|i| order[i % spots]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(map_file("scenarios", "de_mirage"), "scenarios/de_mirage.toml");
        assert_eq!(map_file("scenarios", "workshop/3070212801/de_cache"), "scenarios/workshop_3070212801_de_cache.toml");
        assert_eq!(map_file("s", ".."), "s/unknown.toml");
        assert_eq!(map_file("s", ""), "s/unknown.toml");
    }

    #[test]
    fn spots_spread_then_repeat() {
        let a = assign(3, 5, 1);
        assert_eq!(a.len(), 3);
        let mut d = a.clone();
        d.sort();
        d.dedup();
        assert_eq!(d.len(), 3, "no doubling up while there are spots");
        let b = assign(7, 3, 2);
        assert_eq!(b.len(), 7);
        assert!(b.iter().all(|&i| i < 3));
        assert_eq!(&b[..3], &b[3..6]);
        assert!(assign(4, 0, 1).is_empty());
    }

    #[test]
    fn spot_round_trip() {
        #[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
        struct Set {
            #[serde(default)]
            spot: Vec<Spot>,
        }
        let s = Set { spot: vec![Spot::new(Vector::new(1.5, -2.0, 3.25), Vector::new(10.0, 90.0, 0.0))] };
        let text = to_text(&s).unwrap();
        assert_eq!(toml::from_str::<Set>(&text).unwrap(), s);
        assert!((s.spot[0].distance(Vector::new(1.5, -2.0, 4.25)) - 1.0).abs() < 1e-5);
    }
}
