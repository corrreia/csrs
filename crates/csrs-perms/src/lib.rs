//! LuckPerms-style permission engine.
//!
//! - Dotted nodes (`plugin.category.action`), lowercased.
//! - `plugin.*` / `*` wildcards; the most specific match wins, an exact node
//!   always beats any wildcard.
//! - `-node` (value = false) negates.
//! - Groups with weights and inheritance (depth-first, higher weight first),
//!   an implicit `default` group, contexts (`map=de_dust2`), expiring nodes,
//!   and string meta (`immunity`, `prefix`, ...).
//! - Plugins register nodes with a default (`true`, `false`, `op`, `!op`) and
//!   optional children.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

pub const DEFAULT_GROUP: &str = "default";
/// Node that makes a player an "operator" for `default = op` permissions.
pub const OP_NODE: &str = "csrs.op";

/// Lowercases and validates a node key. Accepts `-` prefix for negation and
/// returns `(key, value)`.
pub fn parse_node(raw: &str) -> Result<(String, bool), PermError> {
    let raw = raw.trim();
    let (raw, value) = match raw.strip_prefix('-') {
        Some(rest) => (rest, false),
        None => (raw, true),
    };
    let key = raw.to_ascii_lowercase();
    validate_key(&key)?;
    Ok((key, value))
}

fn validate_key(key: &str) -> Result<(), PermError> {
    if key.is_empty() {
        return Err(PermError::InvalidNode(key.to_string()));
    }
    let segments: Vec<&str> = key.split('.').collect();
    for (i, seg) in segments.iter().enumerate() {
        let ok = if *seg == "*" {
            i == segments.len() - 1
        } else {
            !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        };
        if !ok {
            return Err(PermError::InvalidNode(key.to_string()));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermError {
    InvalidNode(String),
    UnknownGroup(String),
    Io(String),
    Parse(String),
}

impl fmt::Display for PermError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PermError::InvalidNode(n) => write!(f, "invalid permission node '{n}'"),
            PermError::UnknownGroup(g) => write!(f, "unknown group '{g}'"),
            PermError::Io(e) => write!(f, "io error: {e}"),
            PermError::Parse(e) => write!(f, "parse error: {e}"),
        }
    }
}

impl std::error::Error for PermError {}

/// Context the check happens in, e.g. `map=de_dust2`, `server=main`.
/// Keys and values are lowercase, as written in permissions.toml or live.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String, String>")]
pub struct Contexts(pub BTreeMap<String, String>);

impl From<BTreeMap<String, String>> for Contexts {
    fn from(map: BTreeMap<String, String>) -> Contexts {
        map.iter().fold(Contexts::new(), |c, (k, v)| c.with(k, v))
    }
}

impl Contexts {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Where a running server checks: `server` (the instance's name) and
    /// `map` (the running map; none between maps).
    pub fn live(server: &str, map: &str) -> Self {
        let c = Contexts::new().with("server", server);
        if map.is_empty() { c } else { c.with("map", map) }
    }
    pub fn with(mut self, key: &str, value: &str) -> Self {
        self.0.insert(key.to_ascii_lowercase(), value.to_ascii_lowercase());
        self
    }
    /// A node applies if every context key it sets matches the current value.
    pub fn satisfies(&self, required: &Contexts) -> bool {
        required.0.iter().all(|(k, v)| self.0.get(k).is_some_and(|cur| cur == v))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub key: String,
    pub value: bool,
    #[serde(default, skip_serializing_if = "Contexts::is_empty")]
    pub context: Contexts,
    /// Unix timestamp after which the node no longer applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
}

impl Node {
    /// `key` may be negated (`-x`): `-x` with `value` true is false; there is
    /// no double negation (`-x` with `value` false is false too).
    pub fn parse(key: &str, value: bool, context: Contexts, expires: Option<u64>) -> Result<Node, PermError> {
        let (key, positive) = parse_node(key)?;
        Ok(Node { key, value: value && positive, context, expires })
    }
    /// A node without context or expiry ([`Node::parse`]).
    pub fn new(key: &str, value: bool) -> Result<Node, PermError> {
        Node::parse(key, value, Contexts::default(), None)
    }
    fn active(&self, ctx: &Contexts, now: u64) -> bool {
        self.expires.is_none_or(|e| e > now) && ctx.satisfies(&self.context)
    }
}

/// Parent group reference; can be contextual/temporary like nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Parent {
    pub group: String,
    #[serde(default, skip_serializing_if = "Contexts::is_empty")]
    pub context: Contexts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Holder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub weight: i32,
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "parent_list")]
    pub parents: Vec<Parent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "node_list")]
    pub permissions: Vec<Node>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, String>,
}

impl Holder {
    /// Sets (replacing) a node with the same key and context.
    pub fn set_node(&mut self, node: Node) {
        self.permissions.retain(|n| !(n.key == node.key && n.context == node.context));
        self.permissions.push(node);
    }
    /// Removes nodes with this key (any context). Returns whether anything was removed.
    pub fn unset_node(&mut self, key: &str) -> bool {
        let key = key.trim_start_matches('-').to_ascii_lowercase();
        let before = self.permissions.len();
        self.permissions.retain(|n| n.key != key);
        before != self.permissions.len()
    }
    pub fn add_parent(&mut self, group: &str) {
        let group = group.to_ascii_lowercase();
        if !self.parents.iter().any(|p| p.group == group) {
            self.parents.push(Parent { group, context: Contexts::default(), expires: None });
        }
    }
    pub fn remove_parent(&mut self, group: &str) -> bool {
        let group = group.to_ascii_lowercase();
        let before = self.parents.len();
        self.parents.retain(|p| p.group != group);
        before != self.parents.len()
    }
    /// Meta keys are case-insensitive (stored lowercase).
    pub fn set_meta(&mut self, key: &str, value: &str) {
        self.meta.insert(key.to_ascii_lowercase(), value.to_string());
    }
    fn is_empty(&self) -> bool {
        self.name.is_none() && self.weight == 0 && self.parents.is_empty() && self.permissions.is_empty() && self.meta.is_empty()
    }
}

fn is_zero(v: &i32) -> bool {
    *v == 0
}

/// `permissions = ["a.b", "-c.d", { key = "e", context = { map = "x" } }]`
mod node_list {
    use super::*;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Short(String),
        Full {
            #[serde(alias = "node")]
            key: String,
            #[serde(default = "yes")]
            value: bool,
            #[serde(default)]
            context: Contexts,
            #[serde(default)]
            expires: Option<u64>,
        },
    }
    fn yes() -> bool {
        true
    }
    pub fn serialize<S: serde::Serializer>(nodes: &[Node], s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(nodes.len()))?;
        for n in nodes {
            if n.context.is_empty() && n.expires.is_none() {
                let short = if n.value { n.key.clone() } else { format!("-{}", n.key) };
                seq.serialize_element(&short)?;
            } else {
                seq.serialize_element(n)?;
            }
        }
        seq.end()
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Node>, D::Error> {
        let entries = Vec::<Entry>::deserialize(d)?;
        entries
            .into_iter()
            .map(|e| match e {
                Entry::Short(s) => Node::new(&s, true),
                Entry::Full { key, value, context, expires } => Node::parse(&key, value, context, expires),
            }
            .map_err(serde::de::Error::custom))
            .collect()
    }
}

/// `parents = ["admin", { group = "vip", expires = 123 }]`
mod parent_list {
    use super::*;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Short(String),
        Full(Parent),
    }
    pub fn serialize<S: serde::Serializer>(parents: &[Parent], s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(parents.len()))?;
        for p in parents {
            if p.context.is_empty() && p.expires.is_none() {
                seq.serialize_element(&p.group)?;
            } else {
                seq.serialize_element(p)?;
            }
        }
        seq.end()
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Parent>, D::Error> {
        Ok(Vec::<Entry>::deserialize(d)?
            .into_iter()
            .map(|e| match e {
                Entry::Short(g) => Parent { group: g.to_ascii_lowercase(), context: Contexts::default(), expires: None },
                Entry::Full(mut p) => {
                    p.group = p.group.to_ascii_lowercase();
                    p
                }
            })
            .collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Default {
    True,
    False,
    Op,
    #[serde(rename = "!op", alias = "notop", alias = "not_op")]
    NotOp,
}

impl Default {
    /// `csrs_abi::PermDefault` as a plugin declared it; a value this csrs
    /// doesn't know is `False` (nobody gets the node by default).
    pub fn from_abi(v: u32) -> Default {
        use csrs_abi::PermDefault as Abi;
        match v {
            x if x == Abi::True as u32 => Default::True,
            x if x == Abi::Op as u32 => Default::Op,
            x if x == Abi::NotOp as u32 => Default::NotOp,
            _ => Default::False,
        }
    }
    fn eval(self, is_op: bool) -> bool {
        match self {
            Default::True => true,
            Default::False => false,
            Default::Op => is_op,
            Default::NotOp => !is_op,
        }
    }
}

/// A node declared by a plugin.
#[derive(Debug, Clone)]
pub struct Registered {
    pub key: String,
    pub default: Default,
    pub description: String,
    pub children: Vec<(String, bool)>,
    pub plugin: String,
}

impl Registered {
    /// A plugin's declaration: `node` and its `children` (`"a.b,-c.d"`) as
    /// written. Invalid child nodes are left out and named in `Err` along
    /// with the rest; an invalid `node` is only an error.
    pub fn parse(node: &str, default: Default, description: &str, children: &str, plugin: &str) -> Result<Registered, (Option<Registered>, Vec<PermError>)> {
        let key = match parse_node(node) {
            Ok((key, true)) => key,
            Ok((key, false)) => return Err((None, vec![PermError::InvalidNode(format!("-{key}"))])),
            Err(e) => return Err((None, vec![e])),
        };
        let mut errors = Vec::new();
        let children = children
            .split(',')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .filter_map(|c| parse_node(c).map_err(|e| errors.push(e)).ok())
            .collect();
        let reg = Registered { key, default, description: description.to_string(), children, plugin: plugin.to_string() };
        if errors.is_empty() { Ok(reg) } else { Err((Some(reg), errors)) }
    }
}

/// Where a check result came from (for verbose output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Exact(String),
    Wildcard(String),
    Default(Default),
    Console,
    Unset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub value: bool,
    pub source: Source,
}

/// On-disk format (`permissions.toml`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Data {
    #[serde(default)]
    pub groups: BTreeMap<String, Holder>,
    /// Keyed by SteamID64 as a string.
    #[serde(default)]
    pub users: BTreeMap<String, Holder>,
}

impl Data {
    pub fn load(path: &Path) -> Result<Data, PermError> {
        let text = std::fs::read_to_string(path).map_err(|e| PermError::Io(e.to_string()))?;
        Self::parse(&text)
    }
    pub fn parse(text: &str) -> Result<Data, PermError> {
        let mut data: Data = toml::from_str(text).map_err(|e| PermError::Parse(e.to_string()))?;
        data.groups = std::mem::take(&mut data.groups).into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
        Ok(data)
    }
    pub fn to_toml(&self) -> Result<String, PermError> {
        toml::to_string_pretty(self).map_err(|e| PermError::Parse(e.to_string()))
    }
    /// Written atomically: a crash mid-write leaves the old file.
    pub fn save(&self, path: &Path) -> Result<(), PermError> {
        csrs_util::fs::write_atomic(path, self.to_toml()?.as_bytes()).map_err(|e| PermError::Io(e.to_string()))
    }
}

/// Flattened permissions of one subject in one context.
#[derive(Debug, Default)]
struct Resolved {
    exact: HashMap<String, (bool, String)>,
    /// `a.b.*` stored as `a.b` → value.
    wildcards: HashMap<String, bool>,
    root: Option<bool>,
    meta: HashMap<String, String>,
    groups: Vec<String>,
    /// Earliest expiry that affected this result; recompute after it.
    valid_until: u64,
}

type ResolveCache = HashMap<(Option<u64>, Contexts), (u64, std::sync::Arc<Resolved>)>;

/// Resolved subjects kept at most (players × contexts such as maps add up
/// over a long uptime); the cache starts over when it is full.
const CACHE_LIMIT: usize = 1024;

pub struct PermissionEngine {
    data: Data,
    registered: HashMap<String, Registered>,
    generation: u64,
    cache: Mutex<ResolveCache>,
}

impl std::default::Default for PermissionEngine {
    fn default() -> Self {
        Self::new(Data::default())
    }
}

impl PermissionEngine {
    pub fn new(data: Data) -> Self {
        PermissionEngine { data, registered: HashMap::new(), generation: 1, cache: Mutex::new(HashMap::new()) }
    }

    pub fn data(&self) -> &Data {
        &self.data
    }

    /// Replaces all group/user data (e.g. after the file changed on disk).
    pub fn replace_data(&mut self, data: Data) {
        self.data = data;
        self.invalidate();
    }

    fn invalidate(&mut self) {
        self.generation += 1;
        self.cache.lock().unwrap().clear();
    }

    /// Registers a plugin's node (`Registered::parse` makes one from what the plugin wrote).
    pub fn register(&mut self, mut reg: Registered) {
        reg.key = reg.key.trim().to_ascii_lowercase();
        self.registered.insert(reg.key.clone(), reg);
        self.invalidate();
    }

    pub fn unregister_plugin(&mut self, plugin: &str) {
        self.registered.retain(|_, r| r.plugin != plugin);
        self.invalidate();
    }

    pub fn registered(&self) -> impl Iterator<Item = &Registered> {
        self.registered.values()
    }

    pub fn user(&self, steamid: u64) -> Option<&Holder> {
        self.data.users.get(&steamid.to_string())
    }

    pub fn user_mut(&mut self, steamid: u64) -> &mut Holder {
        self.invalidate();
        self.data.users.entry(steamid.to_string()).or_default()
    }

    pub fn group_mut(&mut self, name: &str) -> Result<&mut Holder, PermError> {
        self.invalidate();
        self.data.groups.get_mut(&name.to_ascii_lowercase()).ok_or_else(|| PermError::UnknownGroup(name.to_string()))
    }

    pub fn has_group(&self, name: &str) -> bool {
        self.data.groups.contains_key(&name.to_ascii_lowercase())
    }

    /// Makes `group` a direct parent of a user.
    pub fn add_user_group(&mut self, steamid: u64, group: &str) -> Result<(), PermError> {
        if !self.has_group(group) {
            return Err(PermError::UnknownGroup(group.to_string()));
        }
        self.user_mut(steamid).add_parent(group);
        Ok(())
    }

    /// Takes `group` away from a user's direct parents (and drops a user left
    /// with nothing). Returns whether it was one.
    pub fn remove_user_group(&mut self, steamid: u64, group: &str) -> bool {
        let id = steamid.to_string();
        let Some(user) = self.data.users.get_mut(&id) else { return false };
        let removed = user.remove_parent(group);
        if user.is_empty() {
            self.data.users.remove(&id);
        }
        self.invalidate();
        removed
    }

    pub fn create_group(&mut self, name: &str) -> Result<(), PermError> {
        let key = name.to_ascii_lowercase();
        validate_key(&key)?;
        self.invalidate();
        self.data.groups.entry(key).or_default();
        Ok(())
    }

    pub fn delete_group(&mut self, name: &str) -> bool {
        self.invalidate();
        self.data.groups.remove(&name.to_ascii_lowercase()).is_some()
    }

    /// Full check for a player (`None` = server console, always allowed).
    pub fn check(&self, subject: Option<u64>, node: &str, ctx: &Contexts) -> Decision {
        self.check_at(subject, node, ctx, csrs_util::time::unix_secs())
    }

    /// [`check`](Self::check) at Unix time `now`.
    fn check_at(&self, subject: Option<u64>, node: &str, ctx: &Contexts, now: u64) -> Decision {
        let Some(steamid) = subject else {
            return Decision { value: true, source: Source::Console };
        };
        let key = node.trim().to_ascii_lowercase();
        let resolved = self.resolve(Some(steamid), ctx, now);
        if let Some(d) = lookup(&resolved, &key) {
            return d;
        }
        if let Some(reg) = self.registered.get(&key) {
            let is_op = lookup(&resolved, OP_NODE).is_some_and(|d| d.value);
            return Decision { value: reg.default.eval(is_op), source: Source::Default(reg.default) };
        }
        Decision { value: false, source: Source::Unset }
    }

    pub fn has(&self, subject: Option<u64>, node: &str, ctx: &Contexts) -> bool {
        self.check(subject, node, ctx).value
    }

    /// Meta value (first found along the inheritance order).
    pub fn meta(&self, subject: Option<u64>, key: &str, ctx: &Contexts) -> Option<String> {
        self.resolve(subject, ctx, csrs_util::time::unix_secs()).meta.get(&key.to_ascii_lowercase()).cloned()
    }

    /// Groups the subject inherits (in resolution order).
    pub fn groups_of(&self, subject: Option<u64>, ctx: &Contexts) -> Vec<String> {
        self.resolve(subject, ctx, csrs_util::time::unix_secs()).groups.clone()
    }

    fn resolve(&self, subject: Option<u64>, ctx: &Contexts, now: u64) -> std::sync::Arc<Resolved> {
        let cache_key = (subject, ctx.clone());
        if let Some((generation, r)) = self.cache.lock().unwrap().get(&cache_key)
            && *generation == self.generation
            && now < r.valid_until
        {
            return r.clone();
        }
        let r = std::sync::Arc::new(self.compute(subject, ctx, now));
        let mut cache = self.cache.lock().unwrap();
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(cache_key, (self.generation, r.clone()));
        r
    }

    fn compute(&self, subject: Option<u64>, ctx: &Contexts, now: u64) -> Resolved {
        // The result holds until the first node or parent that applies expires.
        let mut valid_until = u64::MAX;

        // 1. Holder order: user, then groups depth-first pre-order (higher weight first), then `default`.
        let user = subject.and_then(|id| self.data.users.get(&id.to_string()));
        let mut order: Vec<(&str, &Holder)> = Vec::new();
        let mut visited: HashSet<&str> = HashSet::new();
        if let Some(u) = user {
            order.push(("", u));
            self.visit_parents(u, ctx, now, &mut order, &mut visited, &mut valid_until);
        }
        if !visited.contains(DEFAULT_GROUP)
            && let Some((name, g)) = self.data.groups.get_key_value(DEFAULT_GROUP)
        {
            visited.insert(name.as_str());
            order.push((name.as_str(), g));
            self.visit_parents(g, ctx, now, &mut order, &mut visited, &mut valid_until);
        }
        let mut track_expiry = |e: Option<u64>| {
            if let Some(e) = e
                && e > now
            {
                valid_until = valid_until.min(e);
            }
        };

        // 2+3. Flatten with first-wins; more specific context first, temporary first, false first.
        let mut out = Resolved::default();
        for (name, holder) in &order {
            if !name.is_empty() {
                out.groups.push(name.to_string());
            }
            let mut nodes: Vec<&Node> = holder.permissions.iter().filter(|n| n.active(ctx, now)).collect();
            nodes.sort_by(|a, b| {
                b.context.0.len().cmp(&a.context.0.len()).then_with(|| match (a.expires, b.expires) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }).then_with(|| a.value.cmp(&b.value))
            });
            let origin = if name.is_empty() { "user".to_string() } else { format!("group.{name}") };
            for n in nodes {
                track_expiry(n.expires);
                self.insert_with_children(&mut out, &n.key, n.value, &origin, 0);
            }
            for (k, v) in &holder.meta {
                out.meta.entry(k.to_ascii_lowercase()).or_insert_with(|| v.clone());
            }
        }

        for (key, (value, _)) in &out.exact {
            if key == "*" {
                out.root = Some(*value);
            } else if let Some(prefix) = key.strip_suffix(".*") {
                out.wildcards.insert(prefix.to_string(), *value);
            }
        }
        out.valid_until = valid_until;
        out
    }

    /// `valid_until`: lowered to the expiry of every temporary parent that applies.
    fn visit_parents<'a>(
        &'a self,
        holder: &'a Holder,
        ctx: &Contexts,
        now: u64,
        order: &mut Vec<(&'a str, &'a Holder)>,
        visited: &mut HashSet<&'a str>,
        valid_until: &mut u64,
    ) {
        let active: Vec<&Parent> = holder.parents.iter().filter(|p| p.expires.is_none_or(|e| e > now) && ctx.satisfies(&p.context)).collect();
        for e in active.iter().filter_map(|p| p.expires) {
            *valid_until = (*valid_until).min(e);
        }
        let mut parents: Vec<(&'a str, &'a Holder)> = active.iter().filter_map(|p| self.data.groups.get_key_value(&p.group).map(|(k, g)| (k.as_str(), g))).collect();
        // Stable sort keeps declaration order among equal weights.
        parents.sort_by_key(|p| std::cmp::Reverse(p.1.weight));
        for (name, group) in parents {
            // `visited` also ends inheritance cycles.
            if visited.insert(name) {
                order.push((name, group));
                self.visit_parents(group, ctx, now, order, visited, valid_until);
            }
        }
    }

    fn insert_with_children(&self, out: &mut Resolved, key: &str, value: bool, origin: &str, depth: usize) {
        if depth > 16 || out.exact.contains_key(key) {
            return;
        }
        out.exact.insert(key.to_string(), (value, origin.to_string()));
        if let Some(reg) = self.registered.get(key) {
            for (child, child_value) in &reg.children {
                // A child mapped to true inherits the parent's value; false inverts it.
                self.insert_with_children(out, child, value == *child_value, origin, depth + 1);
            }
        }
    }
}

fn lookup(r: &Resolved, key: &str) -> Option<Decision> {
    if let Some((v, origin)) = r.exact.get(key) {
        return Some(Decision { value: *v, source: Source::Exact(origin.clone()) });
    }
    let mut prefix = key;
    while let Some(idx) = prefix.rfind('.') {
        prefix = &prefix[..idx];
        if let Some(v) = r.wildcards.get(prefix) {
            return Some(Decision { value: *v, source: Source::Wildcard(format!("{prefix}.*")) });
        }
    }
    r.root.map(|v| Decision { value: v, source: Source::Wildcard("*".into()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u64 = 76561198000000001;

    fn engine(toml: &str) -> PermissionEngine {
        PermissionEngine::new(Data::parse(toml).unwrap())
    }

    #[test]
    fn exact_wildcard_and_negation() {
        let e = engine(
            r#"
            [users.76561198000000001]
            permissions = ["slay.*", "-slay.all", "fun.fly"]
            "#,
        );
        let c = Contexts::new();
        assert!(e.has(Some(ME), "slay.use", &c));
        assert!(!e.has(Some(ME), "slay.all", &c));
        assert!(e.has(Some(ME), "FUN.FLY", &c));
        assert!(!e.has(Some(ME), "fun.other", &c));
        assert!(!e.has(Some(2), "slay.use", &c));
        assert!(e.has(None, "anything", &c), "console passes");
    }

    #[test]
    fn most_specific_wildcard_wins_and_exact_beats_wildcard() {
        let e = engine(
            r#"
            [groups.admin]
            permissions = ["a.b"]
            [users.76561198000000001]
            parents = ["admin"]
            permissions = ["*", "-a.*", "a.b.c.*"]
            "#,
        );
        let c = Contexts::new();
        assert!(e.has(Some(ME), "x.y", &c)); // root
        assert!(!e.has(Some(ME), "a.z", &c)); // a.* = false
        assert!(e.has(Some(ME), "a.b.c.d", &c)); // more specific wildcard
        assert!(e.has(Some(ME), "a.b", &c), "exact from group beats user wildcard");
    }

    #[test]
    fn inheritance_weight_and_user_override() {
        let e = engine(
            r#"
            [groups.default]
            permissions = ["basic.use"]
            [groups.mod]
            weight = 10
            permissions = ["-kick.use"]
            [groups.admin]
            weight = 100
            parents = ["mod"]
            permissions = ["kick.use", "ban.use"]
            meta = { immunity = "100" }
            [users.76561198000000001]
            parents = ["mod", "admin"]
            permissions = ["-ban.use"]
            "#,
        );
        let c = Contexts::new();
        assert!(e.has(Some(ME), "kick.use", &c), "higher weight group wins");
        assert!(!e.has(Some(ME), "ban.use", &c), "user node beats group");
        assert!(e.has(Some(ME), "basic.use", &c), "implicit default group");
        assert!(e.has(Some(5), "basic.use", &c), "unknown users get default");
        assert_eq!(e.meta(Some(ME), "immunity", &c).as_deref(), Some("100"));
        assert_eq!(e.groups_of(Some(ME), &c), vec!["admin", "mod", "default"]);
    }

    #[test]
    fn contexts_and_expiry() {
        let past = csrs_util::time::unix_secs() - 10;
        let future = csrs_util::time::unix_secs() + 1000;
        let toml = format!(
            r#"
            [users.76561198000000001]
            permissions = [
              {{ key = "fly", context = {{ map = "de_dust2" }} }},
              {{ key = "old", expires = {past} }},
              {{ key = "new", expires = {future} }},
            ]
            "#
        );
        let e = engine(&toml);
        assert!(e.has(Some(ME), "fly", &Contexts::new().with("map", "de_dust2")));
        assert!(!e.has(Some(ME), "fly", &Contexts::new().with("map", "de_inferno")));
        assert!(!e.has(Some(ME), "old", &Contexts::new()));
        assert!(e.has(Some(ME), "new", &Contexts::new()));
    }

    /// The live context is lowercased (`Contexts::with`), so a context
    /// written as `server = "Main"` never matched.
    #[test]
    fn contexts_in_the_file_match_whatever_their_case() {
        let e = engine(
            r#"
            [groups.vip]
            permissions = [{ key = "fly", context = { Server = "Main" } }]
            [users.76561198000000001]
            parents = [{ group = "vip", context = { MAP = "De_Dust2" } }]
            "#,
        );
        assert!(e.has(Some(ME), "fly", &Contexts::live("Main", "de_dust2")));
        assert!(!e.has(Some(ME), "fly", &Contexts::live("main", "de_mirage")));
        assert!(!e.has(Some(ME), "fly", &Contexts::live("main", "")), "between maps there is no map");
    }

    #[test]
    fn registered_defaults_and_children() {
        let mut e = engine(
            r#"
            [users.76561198000000001]
            permissions = ["csrs.op", "slay.admin"]
            "#,
        );
        e.register(Registered { key: "slay.use".into(), default: Default::Op, description: String::new(), children: vec![], plugin: "slay".into() });
        e.register(Registered { key: "slay.help".into(), default: Default::True, description: String::new(), children: vec![], plugin: "slay".into() });
        e.register(Registered {
            key: "slay.admin".into(),
            default: Default::False,
            description: String::new(),
            children: vec![("slay.all".into(), true), ("slay.safe".into(), false)],
            plugin: "slay".into(),
        });
        let c = Contexts::new();
        assert!(e.has(Some(ME), "slay.use", &c), "op default for op");
        assert!(!e.has(Some(7), "slay.use", &c), "op default for non-op");
        assert!(e.has(Some(7), "slay.help", &c));
        assert!(e.has(Some(ME), "slay.all", &c), "child true");
        assert!(!e.has(Some(ME), "slay.safe", &c), "child false inverts");
        e.unregister_plugin("slay");
        assert!(!e.has(Some(7), "slay.help", &c));
    }

    #[test]
    fn roundtrip_toml_and_mutation() {
        let mut e = PermissionEngine::default();
        e.create_group("admin").unwrap();
        e.group_mut("admin").unwrap().set_node(Node::new("*", true).unwrap());
        e.user_mut(ME).add_parent("admin");
        e.user_mut(ME).set_node(Node::new("-x.y", true).unwrap());
        let text = e.data().to_toml().unwrap();
        let e2 = engine(&text);
        let c = Contexts::new();
        assert!(e2.has(Some(ME), "anything", &c));
        assert!(!e2.has(Some(ME), "x.y", &c));
    }

    #[test]
    fn node_validation() {
        assert!(parse_node("bad..node").is_err());
        assert!(parse_node("a.*.b").is_err());
        assert_eq!(parse_node(" -Slay.Use"), Ok(("slay.use".into(), false)));
    }

    /// A temporary group-to-group parent stayed in effect from the cache
    /// after it expired: only the user's own parents' expiries were tracked.
    #[test]
    fn inherited_temporary_parents_expire() {
        let now = csrs_util::time::unix_secs();
        let soon = now + 2;
        let e = engine(&format!(
            r#"
            [groups.vip]
            permissions = ["fly.use"]
            [groups.trial]
            parents = [{{ group = "vip", expires = {soon} }}]
            [users.76561198000000001]
            parents = ["trial"]
            "#
        ));
        let c = Contexts::new();
        assert!(e.check_at(Some(ME), "fly.use", &c, now).value);
        assert!(!e.check_at(Some(ME), "fly.use", &c, soon).value, "the cached answer ends when the inherited parent expires");
    }

    #[test]
    fn user_groups_and_registration_are_normalized() {
        let mut e = engine("[groups.admin]\n[groups.default]\n");
        assert_eq!(e.add_user_group(ME, "nope"), Err(PermError::UnknownGroup("nope".into())));
        e.add_user_group(ME, "ADMIN").unwrap();
        assert!(e.user(ME).is_some_and(|u| u.parents[0].group == "admin"));
        assert!(e.remove_user_group(ME, "admin"));
        assert!(e.user(ME).is_none(), "an empty user isn't kept");
        let (reg, errors) = Registered::parse("Slay.Use", Default::True, "", "Slay.All, bad..x", "slay").unwrap_err();
        assert_eq!(errors.len(), 1);
        let reg = reg.unwrap();
        assert_eq!((reg.key.as_str(), reg.children.as_slice()), ("slay.use", &[("slay.all".to_string(), true)][..]));
        e.register(reg);
        assert!(e.has(Some(7), "slay.use", &c()));
        assert_eq!(Default::from_abi(csrs_abi::PermDefault::NotOp as u32), Default::NotOp);
        assert_eq!(Default::from_abi(99), Default::False);
    }

    fn c() -> Contexts {
        Contexts::new()
    }
}
