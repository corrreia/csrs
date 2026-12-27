# Tags

Tags and colours in chat, as the chat-tag plugins of SourceMod and
CounterStrikeSharp servers do.

A player's tag is the first of these they have:

1. the one they bought and wear (`shop` plugin); the colours still come from 2
2. the first of the `[[tags]]` in `config.toml` that is theirs
3. their rank (`ranks` plugin, `rank_tag`)

`!tag` hides your tag, and shows it again.

```toml
[[tags]]
permission = "tags.vip"      # who has this permission...
steamid = ""                 # ...or this SteamID64
tag = "{gold}[VIP]"
name_color = "{team}"
text_color = ""
```

## Settings

`rank_tag`, `rank_color`, `dead_to_all` (the living see what the dead write),
`leave_alone` (lines starting with one of these characters stay the game's:
`.` keeps match's `.ready`), `log`, `tags`.

## How it works

The game can't colour a chat line, so the plugin stops `say` and `say_team` and
sends the line itself to those who would have got it. Players without a tag and
commands are left to the game. What people type can't bring colours of its own.
Players gagged by the `admin` plugin stay quiet (its `gagged` export).
