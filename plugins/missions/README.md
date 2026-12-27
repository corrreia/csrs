# Missions

A few goals a day, the same for everyone, paid in the `shop` plugin's credits.

`!missions` (or `!quests`) opens today's missions and how far you are; the
window follows while you play. Without the UI kit it is a list in chat. It is
in `!menu` under your own section, "Missions".

The day picks `per_day` missions from the list; a restart keeps the same ones.
Kills count against the other team only, and bots don't count unless
`bots_count` is on.

Rewards need the `shop` plugin. Without it missions still count, and what a
player is owed is paid once the shop is there and they join, finish another
mission or open the window.

## Settings

`per_day`, `reset_hour` (when a new day starts, server time), `bots_count`,
`keep_days` (how long progress is kept) and the missions:

```toml
[[missions]]
id = "awp"          # keep it: progress is saved by id
goal = "kill"       # kill, headshot, assist, round_win, mvp, bomb_plant, bomb_defuse
weapon = "awp"      # for kill: only with this weapon
count = 8
reward = 60
title = ""          # your own text instead of the built-in one
```

Changing the list changes today's missions too.

## For other plugins

Signal `mission_done` (`MissionDone { steamid, mission, reward, all_done }`),
with its type in `api.rs` (the crate `missions_api`).
