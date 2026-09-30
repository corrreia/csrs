//! Permission groups: who is in which group (permissions.toml, via csrs).
//!
//! Rules: needs `admin.perms`; nobody may give or take a group heavier than their
//! own heaviest group unless they have `admin.perms.any`; the target's immunity
//! (online) or heaviest group (offline) must not be above the admin's; changing
//! your own groups needs `admin.perms.any`. The console may do anything.

use csrs::prelude::*;

use crate::actions::{self, Done, has, need, s, tell, touch, touch_offline, tr};
use crate::store::LogEntry;
use crate::util;

/// Every group except the implicit `default`, lightest first.
pub fn groups(ctx: &Ctx) -> Vec<(String, i32)> {
    let mut g: Vec<(String, i32)> = ctx.permission_groups().into_iter().filter(|(n, _)| n != "default").collect();
    g.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    g
}

/// The caller's heaviest group weight (`None` = console).
pub fn caller_weight(ctx: &Ctx) -> Option<i32> {
    ctx.caller().player().map(|p| actions::weight_of(ctx, p.steamid()))
}

/// Whether the caller may give or take a group of this weight.
pub fn may_set(ctx: &Ctx, weight: i32) -> bool {
    util::may_grant(caller_weight(ctx), has(ctx, "admin.perms.any"), weight)
}

/// Adds (`on`) or removes a SteamID's group.
pub fn set(ctx: &Ctx, sid: u64, group: &str, on: bool) -> Done {
    need(ctx, "admin.perms")?;
    let all = groups(ctx);
    let Some((group, weight)) = all.iter().find(|(n, _)| n.eq_ignore_ascii_case(group)).cloned() else {
        return Err(tr(ctx, "unknown_group", &[("group", s(group)), ("groups", s(all.iter().map(|g| g.0.clone()).collect::<Vec<_>>().join(", ")))]));
    };
    if sid == 0 {
        return Err(tr(ctx, "not_for_bots", &[]));
    }
    let target = actions::online(ctx, sid);
    let is_self = ctx.caller().player().is_some_and(|me| me.steamid() == sid);
    if is_self {
        if !has(ctx, "admin.perms.any") {
            return Err(tr(ctx, "not_yourself", &[]));
        }
    } else if let Some(p) = target {
        touch(ctx, p, false)?;
    } else {
        touch_offline(ctx, sid)?;
    }
    if !may_set(ctx, weight) {
        return Err(tr(ctx, "group_too_heavy", &[("group", s(&group))]));
    }
    let member = ctx.user_groups(sid).iter().any(|g| g.eq_ignore_ascii_case(&group));
    if member == on {
        return Err(tr(ctx, if on { "already_in_group" } else { "not_in_group" }, &[("group", s(&group))]));
    }
    if !ctx.set_user_group(sid, &group, on) {
        return Err(tr(ctx, "failed", &[]));
    }
    let name = target.map(|p| p.name()).unwrap_or_default();
    LogEntry::new(ctx, if on { "group_add" } else { "group_remove" }).target_sid(&name, sid).extra(&group).write(ctx);
    let name = actions::label(&name, sid);
    let args = [("admin", s(ctx.caller().name())), ("name", s(&name)), ("group", s(&group))];
    if let Some(p) = target {
        tell(ctx, p, if on { "you_group_added" } else { "you_group_removed" }, &args);
    }
    Ok(tr(ctx, if on { "ok_group_added" } else { "ok_group_removed" }, &args[1..]))
}

/// "vip, mod" or "none".
pub fn describe(ctx: &Ctx, reader: Option<Player>, sid: u64) -> String {
    let g = ctx.user_groups(sid);
    if g.is_empty() { ctx.t(reader, "no_groups", &[]) } else { g.join(", ") }
}
