# Fun

Big heads and a third-person camera.

| Command | Who | What |
|---|---|---|
| `!bighead [size]` | everyone (`fun.bighead`) | Your own head size; with no size it switches between normal and `bighead_scale` (2x). |
| `!bigheadkd [on]` | admins (`fun.admin`) | Everyone's head follows their scoreboard KD: 1x at KD 1, `kd_step` (0.5) bigger per 1 of KD above, smaller below, between `min_scale` and `max_scale`. |
| `!thirdperson` / `!3p` | admins by default (`fun.thirdperson`) | Third person. Admins only by default because the camera sees around corners; give the permission to everyone for a fun server. |

All of them are in `!menu` under Play, "Fun". Settings are in `config.toml`
(and `crs_fun_<setting>` in server.cfg): `bighead_scale`, `min_scale`,
`max_scale`, `kd_heads` (KD heads from the start), `kd_step`, `tp_distance`,
`tp_height`.

How it works: the head size is the player's `m_flBigHeadScale`, the field
behind the game's Big Head mutator. Third person puts a `point_camera` behind
the player every tick (stopping before walls) and makes it their view
(`CPlayer_CameraServices::m_hViewEntity`).

Credits: third person follows
[criskkky's SwiftlyS2 ThirdPerson](https://github.com/criskkky/sws2-thirdperson)
(Apache-2.0).
