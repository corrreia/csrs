# Shop

Credits for playing, and a shop to spend them in. Inspired by the store
plugins of SourceMod servers (Zephyrus' Store and its successors).

| Command | Permission | What |
|---|---|---|
| `!shop` | `shop.use` (everyone) | The shop's window; without the UI kit, the list in chat. |
| `!buy <item>` | `shop.use` | Buys an item, or puts on or takes off one you own. |
| `!credits [player]` | `shop.use` | Credits and place, yours or another player's. |
| `!topcredits` | `shop.use` | The richest players. |
| `!givecredits <player> <amount>` | `shop.give` | Gives credits; a negative amount takes them. |

It is in `!menu` under your own section, "Shop".

## What is for sale

`[[items]]` in `config.toml`, each with an `id`, a `title`, a `price`, a
`kind` and a `value`:

| `kind` | `value` | The player gets |
|---|---|---|
| `weapon` | a weapon's name (`weapon_awp`) | the weapon, for this life |
| `effect` | a colour (`#ff3030`) | on each kill the screen flashes in it and a text rises from the victim |
| `tag` | a chat tag (`{gold}[KING]`) | the tag in chat, shown by the `tags` plugin |

Effects and tags are kept and one of each is worn. Players own them by `id`:
change a title or a price freely, not the id.

## Settings

`credits_kill`, `credits_headshot` (on top), `credits_round_win`,
`credits_minute`, `min_players` (nobody earns with fewer people on a team),
`bots_count`, `weapons_in_modes` (weapons can't be bought while a game mode
runs unless this is on), `items`.

## For other plugins

The types are in `api.rs` (the crate `shop_api` for plugins that depend on
`shop`):

- export `balance` (SteamID64): the player's credits.
- export `pay` (`Pay { steamid, amount }`): gives or takes credits and returns
  what is left. It fails, changing nothing, if the player can't afford it.
- export `tag` (SteamID64): the tag they wear, or an empty text.
- signals `bought` (`Bought`) and `tag_changed` (`TagChanged`).
