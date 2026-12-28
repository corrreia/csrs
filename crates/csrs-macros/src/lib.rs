//! Attribute macros that register plugin handlers.
//!
//! Each macro keeps the function as written and adds an `extern "C"` wrapper
//! plus a registration entry in the plugin's handler table. The first
//! parameter may be `ctx: &mut Ctx`; further parameters are built from the
//! call (`Args`, `Event`, `Player`) or, for `#[handler]`, decoded from the
//! payload. `&T` parameters receive a reference to an owned `T`.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::{FnArg, Ident, ItemFn, LitStr, Pat, Token, Type};

use csrs_abi::actions as wire;

enum Arg {
    Name(LitStr),
    Kv(Ident, syn::Lit),
}

impl Parse for Arg {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.peek(LitStr) {
            return Ok(Arg::Name(input.parse()?));
        }
        let key: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        Ok(Arg::Kv(key, input.parse()?))
    }
}

#[derive(Default)]
struct Opts {
    name: Option<String>,
    /// The name as an expression, instead of `name`.
    name_expr: Option<TokenStream2>,
    /// Extra positional string literals (entity_output uses two).
    extra: Vec<String>,
    permission: String,
    usage: String,
    description: String,
    min_args: u32,
    who: u32,
    aliases: Vec<String>,
}

/// `names`: how many leading string literals the macro takes (`entity_output` two).
fn parse_opts(attr: TokenStream, allowed: &[&str], names: usize) -> syn::Result<Opts> {
    let args = Punctuated::<Arg, Token![,]>::parse_terminated.parse(attr)?;
    let mut o = Opts::default();
    for a in args {
        match a {
            Arg::Name(l) => {
                if o.name.is_some() as usize + o.extra.len() >= names {
                    return Err(syn::Error::new(l.span(), "unexpected name"));
                }
                if o.name.is_none() {
                    o.name = Some(l.value())
                } else {
                    o.extra.push(l.value())
                }
            }
            Arg::Kv(k, v) => {
                let key = k.to_string();
                if !allowed.contains(&key.as_str()) {
                    return Err(syn::Error::new(k.span(), format!("unknown option '{key}'; expected one of {allowed:?}")));
                }
                let text = |v: &syn::Lit| match v {
                    syn::Lit::Str(s) => Ok(s.value()),
                    other => Err(syn::Error::new_spanned(other, "expected a string")),
                };
                match key.as_str() {
                    "permission" => o.permission = text(&v)?,
                    "usage" => o.usage = text(&v)?,
                    "description" => o.description = text(&v)?,
                    "name" => o.name = Some(text(&v)?),
                    "aliases" => o.aliases = text(&v)?.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(),
                    "min_args" => match &v {
                        syn::Lit::Int(i) => o.min_args = i.base10_parse()?,
                        other => return Err(syn::Error::new_spanned(other, "expected an integer")),
                    },
                    "who" => o.who = who(&text(&v)?).ok_or_else(|| syn::Error::new_spanned(&v, "expected \"any\", \"player\" or \"console\""))?,
                    _ => unreachable!("checked against `allowed`"),
                }
            }
        }
    }
    Ok(o)
}

/// `who = "..."` as `HandlerDesc::who`.
fn who(text: &str) -> Option<u32> {
    match text {
        "any" => Some(csrs_abi::WHO_ANY),
        "player" => Some(csrs_abi::WHO_PLAYER),
        "console" => Some(csrs_abi::WHO_CONSOLE),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ParamMode {
    FromCall,
    Payload,
    /// Like Payload, and the return value is serialized as the reply.
    Export,
}

/// `EventPlayerDeath` etc.: generated typed events (not the raw `Event`).
fn typed_event(ty: &Type) -> Option<&Type> {
    let Type::Path(p) = ty else { return None };
    let last = p.path.segments.last()?.ident.to_string();
    (last.starts_with("Event") && last != "Event").then_some(ty)
}

fn expand(attr: TokenStream, item: TokenStream, kind: &str, allowed: &[&str], mode: ParamMode, default_name: bool) -> TokenStream {
    let names = if allowed.contains(&"name") { 1 } else { 0 };
    output(parse_opts(attr, allowed, names).and_then(|opts| expand_item(item, &opts, kind, mode, default_name)))
}

fn expand_item(item: TokenStream, opts: &Opts, kind: &str, mode: ParamMode, default_name: bool) -> syn::Result<TokenStream2> {
    let func: ItemFn = syn::parse(item)?;
    expand_fn(&func, opts, kind, mode, default_name)
}

fn output(r: syn::Result<TokenStream2>) -> TokenStream {
    match r {
        Ok(t) => t.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn expand_fn(func: &ItemFn, opts: &Opts, kind: &str, mode: ParamMode, default_name: bool) -> syn::Result<TokenStream2> {
    let fname = &func.sig.ident;
    // Typed events name themselves: `fn f(ctx, ev: EventPlayerDeath)` -> "player_death".
    let typed = func.sig.inputs.iter().find_map(|i| match i {
        FnArg::Typed(pt) => {
            let inner = match &*pt.ty {
                Type::Reference(r) => &*r.elem,
                t => t,
            };
            typed_event(inner).cloned()
        }
        _ => None,
    });
    let name_expr = match (&opts.name, &typed) {
        _ if opts.name_expr.is_some() => quote!(),
        (Some(n), _) => quote!(#n),
        (None, Some(ty)) if kind == "Event" || kind == "EventPre" => quote!(<#ty as ::csrs::GameEvent>::NAME),
        (None, _) => {
            let n = if default_name { fname.to_string() } else { String::new() };
            quote!(#n)
        }
    };
    let name_expr = opts.name_expr.clone().unwrap_or(name_expr);
    let wrapper = format_ident!("__csrs_handler_{}", fname);
    let reg = format_ident!("__CSRS_HANDLER_{}", fname.to_string().to_uppercase());
    let kind_ident = Ident::new(kind, Span::call_site());
    let (permission, usage, description, min_args, who) = (&opts.permission, &opts.usage, &opts.description, opts.min_args, opts.who);

    let mut prelude = Vec::new();
    let mut call_args = Vec::new();
    for (i, input) in func.sig.inputs.iter().enumerate() {
        let FnArg::Typed(pt) = input else {
            return Err(syn::Error::new_spanned(input, "handlers must be free functions"));
        };
        if i == 0
            && let Type::Reference(r) = &*pt.ty
            && r.mutability.is_some()
        {
            call_args.push(quote!(__ctx));
            continue;
        }
        let var = format_ident!("__arg{}", i);
        let (owned_ty, by_ref) = match &*pt.ty {
            Type::Reference(r) if r.mutability.is_none() => ((*r.elem).clone(), true),
            other => (other.clone(), false),
        };
        let build = match mode {
            // Typed events check that the event is theirs (`__private::typed_event`).
            ParamMode::FromCall => quote!(<#owned_ty as ::csrs::__private::FromCall>::from_call(__raw)?),
            ParamMode::Payload | ParamMode::Export => quote!(::csrs::__private::decode_payload::<#owned_ty>(__raw)?),
        };
        prelude.push(quote!(let #var: #owned_ty = #build;));
        call_args.push(if by_ref { quote!(&#var) } else { quote!(#var) });
        if let Pat::Ident(_) = &*pt.pat {
        } else {
            return Err(syn::Error::new_spanned(&pt.pat, "use a simple parameter name"));
        }
    }

    let finish = if mode == ParamMode::Export {
        quote!(::csrs::__private::export_reply(__raw, #fname(#(#call_args),*)))
    } else {
        quote!(::csrs::__private::IntoHandlerResult::into_result(#fname(#(#call_args),*)))
    };

    let registration = |reg: &Ident, name: &TokenStream2| {
        quote! {
            #[doc(hidden)]
            #[allow(non_upper_case_globals)]
            #[::csrs::__private::linkme::distributed_slice(::csrs::__private::HANDLERS)]
            #[linkme(crate = ::csrs::__private::linkme)]
            static #reg: ::csrs::__private::HandlerReg = ::csrs::__private::HandlerReg {
                kind: ::csrs::__private::abi::HandlerKind::#kind_ident,
                name: #name,
                permission: #permission,
                usage: #usage,
                description: #description,
                func: #wrapper,
                min_args: #min_args,
                who: #who,
            };
        }
    };
    // Command aliases: extra registrations pointing at the same wrapper.
    let alias_regs = opts.aliases.iter().enumerate().map(|(i, alias)| registration(&format_ident!("{}_ALIAS{}", reg, i), &quote!(#alias)));
    let main_reg = registration(&reg, &name_expr);

    Ok(quote! {
        #func
        #(#alias_regs)*

        #[doc(hidden)]
        #[allow(non_snake_case, unused_variables)]
        unsafe extern "C" fn #wrapper(call: *mut ::csrs::__private::abi::RawCall) -> i32 {
            unsafe {
                ::csrs::__private::run_handler(call, |__ctx, __raw| {
                    #(#prelude)*
                    #finish
                })
            }
        }

        #main_reg
    })
}

/// Console + chat command:
/// `#[command("slay", permission = "slay.use", usage = "<target>", description = "...", min_args = 1, who = "any")]`.
/// Registered as `cr_slay` in the console and `!slay` / `/slay` in chat. `who` is
/// `"any"` (default), `"player"` or `"console"`; with fewer than `min_args`
/// arguments the usage is shown instead.
#[proc_macro_attribute]
pub fn command(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "Command", &["name", "permission", "usage", "description", "min_args", "who", "aliases"], ParamMode::FromCall, true)
}

/// Game event handler: `#[event("player_death")]` (defaults to the function name).
#[proc_macro_attribute]
pub fn event(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "Event", &["name"], ParamMode::FromCall, true)
}

/// Named handler for `schedule_in`/`schedule_every`/`post`. The second
/// parameter (optional) is the payload, deserialized from what was scheduled.
#[proc_macro_attribute]
pub fn handler(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "Named", &["name"], ParamMode::Payload, true)
}

/// Runs after the plugin loads (and after every hot reload; see `ctx.is_reload()`).
#[proc_macro_attribute]
pub fn on_load(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "Load", &[], ParamMode::FromCall, false)
}

/// Runs before the plugin unloads (and before every hot reload).
#[proc_macro_attribute]
pub fn on_unload(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "Unload", &[], ParamMode::FromCall, false)
}

/// Runs every server frame. Keep it cheap.
#[proc_macro_attribute]
pub fn on_tick(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "Tick", &[], ParamMode::FromCall, false)
}

/// `#[on_button(Jump)] fn jumped(ctx: &mut Ctx, p: Player)`: a living player
/// pressed a button (a `csrs::buttons::Button`); `#[on_button(Use, released)]`,
/// let go of it. It runs once per press, not while it is held.
#[proc_macro_attribute]
pub fn on_button(attr: TokenStream, item: TokenStream) -> TokenStream {
    output((|| {
        let words: Vec<Ident> = Punctuated::<Ident, Token![,]>::parse_terminated.parse(attr)?.into_iter().collect();
        let (button, released) = match words.as_slice() {
            [button] => (button, false),
            [button, when] if when == "released" => (button, true),
            _ => return Err(syn::Error::new(Span::call_site(), "expected a button, and `released` for when it goes up: #[on_button(Jump)]")),
        };
        let func: ItemFn = syn::parse(item)?;
        let name = &func.sig.ident;
        let wrapper = format_ident!("__csrs_button_{}", name);
        Ok(quote! {
            #func
            #[::csrs::on_tick]
            #[doc(hidden)]
            fn #wrapper(ctx: &mut ::csrs::Ctx) {
                for p in ::csrs::buttons::__changed(ctx, ::csrs::buttons::Button::#button, #released) {
                    if let Err(e) = ::csrs::__private::IntoHandlerResult::into_result(#name(ctx, p)) {
                        ::csrs::error!("{}: {e:?}", stringify!(#name));
                    }
                }
            }
        })
    })())
}

/// Runs when a player (or bot) is put in the server: `fn(ctx: &mut Ctx, player: Player)`.
#[proc_macro_attribute]
pub fn on_player_connect(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "PlayerConnect", &[], ParamMode::FromCall, false)
}

/// Runs when a player disconnects: `fn(ctx: &mut Ctx, player: Player)`.
#[proc_macro_attribute]
pub fn on_player_disconnect(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "PlayerDisconnect", &[], ParamMode::FromCall, false)
}

#[proc_macro_attribute]
pub fn on_map_start(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "MapStart", &[], ParamMode::FromCall, false)
}

/// Runs when the supervisor announces a planned restart or stop:
/// `fn(ctx: &mut Ctx, n: &RestartNotice)` (`csrs::server::RestartNotice`).
/// Sent once when it's planned and again at each countdown step.
#[proc_macro_attribute]
pub fn on_restart_notice(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "RestartNotice", &[], ParamMode::FromCall, false)
}

/// Runs when a pending restart was called off:
/// `fn(ctx: &mut Ctx, c: &NoticeCancelled)` (`csrs::server::NoticeCancelled`).
#[proc_macro_attribute]
pub fn on_notice_cancelled(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "NoticeCancelled", &[], ParamMode::FromCall, false)
}

/// Runs right before a graceful stop of the server (restart, update, shutdown):
/// `fn(ctx: &mut Ctx)`. Last chance to save and tell players. Not run on a crash.
#[proc_macro_attribute]
pub fn on_server_stopping(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "ServerStopping", &[], ParamMode::FromCall, false)
}

/// Runs before a game event fires; return `HookResult::Handled` to block it,
/// or modify it with the typed setters. `#[event_pre("player_death")]`, or
/// infer the name from a typed event parameter.
#[proc_macro_attribute]
pub fn event_pre(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "EventPre", &["name"], ParamMode::FromCall, true)
}

/// Runs before any command, including game commands: `#[command_listener("jointeam")]`
/// (`"*"` = all). Return `HookResult::Handled` to block it. Parameters: `Args`.
#[proc_macro_attribute]
pub fn command_listener(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "CommandListener", &["name"], ParamMode::FromCall, true)
}

/// `fn(ctx: &mut Ctx, entity: Entity)` when any entity is created.
#[proc_macro_attribute]
pub fn on_entity_created(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "EntityCreated", &[], ParamMode::FromCall, false)
}

/// `fn(ctx: &mut Ctx, entity: Entity)` when any entity is spawned.
#[proc_macro_attribute]
pub fn on_entity_spawned(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "EntitySpawned", &[], ParamMode::FromCall, false)
}

/// `fn(ctx: &mut Ctx, entity: Entity)` when any entity is deleted.
#[proc_macro_attribute]
pub fn on_entity_deleted(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "EntityDeleted", &[], ParamMode::FromCall, false)
}

/// `fn(ctx: &mut Ctx, player: Player)` once Steam validated the player.
#[proc_macro_attribute]
pub fn on_player_authorized(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "PlayerAuthorized", &[], ParamMode::FromCall, false)
}

/// Function other plugins can call with `ctx.call("<plugin>", "<name>", &req)`:
/// `#[export] fn balance(ctx: &mut Ctx, player: Player) -> Result<i64>`.
#[proc_macro_attribute]
pub fn export(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "Export", &["name"], ParamMode::Export, true)
}

/// `#[on_signal("ranks", "rank_changed")] fn f(ctx: &mut Ctx, ev: RankChanged)`:
/// plugin `ranks` emitted that signal (`ctx.emit("rank_changed", &..)`) in the
/// last frame. The parameter is the payload (any serde type); leave it out
/// when it doesn't matter. Never runs if that plugin isn't installed.
#[proc_macro_attribute]
pub fn on_signal(attr: TokenStream, item: TokenStream) -> TokenStream {
    output(parse_opts(attr, &[], 2).and_then(|mut opts| {
        let (Some(plugin), [signal]) = (opts.name.take(), opts.extra.as_slice()) else {
            return Err(syn::Error::new(Span::call_site(), "expected the plugin and its signal: #[on_signal(\"ranks\", \"rank_changed\")]"));
        };
        opts.name = Some(csrs_abi::signal_name(&plugin, signal));
        expand_item(item, &opts, "Signal", ParamMode::Payload, false)
    }))
}

/// `fn(ctx: &mut Ctx, dmg: Damage) -> HookResult` before damage is applied;
/// `Handled` blocks it, `dmg.set_damage(..)` changes it.
#[proc_macro_attribute]
pub fn on_take_damage(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "TakeDamage", &[], ParamMode::FromCall, false)
}

/// `#[entity_output("func_button", "OnPressed")]` (either may be `"*"`):
/// `fn(ctx: &mut Ctx, out: Output) -> HookResult`; `Handled` blocks the output.
#[proc_macro_attribute]
pub fn entity_output(attr: TokenStream, item: TokenStream) -> TokenStream {
    output(parse_opts(attr, &[], 2).and_then(|mut opts| {
        let name = match (opts.name.take(), opts.extra.first()) {
            (Some(class), Some(output)) => format!("{class}:{output}"),
            (Some(output), None) if output.contains(':') => output,
            (Some(output), None) => format!("*:{output}"),
            _ => "*:*".to_string(),
        };
        opts.name = Some(name);
        expand_item(item, &opts, "EntityOutput", ParamMode::FromCall, false)
    }))
}

/// `fn(ctx: &mut Ctx, t: Transmit)` every tick: hide entities per player with
/// `for v in t.players() { v.hide(entity_index) }`. Keep it fast.
#[proc_macro_attribute]
pub fn on_check_transmit(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "CheckTransmit", &[], ParamMode::FromCall, false)
}

/// `#[on_client_usermessage(123)]` (or `"*"`): a client sent usermessage type 123
/// (e.g. custom HUD clicks). Parameter: `ClientMessage`. Return `HookResult::Handled` to drop it.
#[proc_macro_attribute]
pub fn on_client_usermessage(attr: TokenStream, item: TokenStream) -> TokenStream {
    let name = if attr.is_empty() {
        Ok(csrs_abi::ANY_NAME.to_string())
    } else {
        syn::parse::<syn::Lit>(attr).and_then(|lit| match &lit {
            syn::Lit::Int(i) => Ok(i.base10_digits().to_string()),
            syn::Lit::Str(s) if s.value() == csrs_abi::ANY_NAME || s.value().parse::<u32>().is_ok() => Ok(s.value()),
            other => Err(syn::Error::new_spanned(other, "expected a message type number or \"*\"")),
        })
    };
    output(name.and_then(|name| expand_item(item, &Opts { name: Some(name), ..Default::default() }, "ClientUserMessage", ParamMode::FromCall, false)))
}

/// The compile error for options given to a macro that takes none.
fn no_options(attr: TokenStream, name: &str) -> Option<TokenStream> {
    (!attr.is_empty()).then(|| syn::Error::new(Span::call_site(), format!("#[{name}] takes no options")).to_compile_error().into())
}

/// `#[menu_entries] fn entries(ctx: &mut Ctx, p: Player) -> Vec<ui::MenuEntry>`:
/// the tiles this plugin puts on the `!menu` hub for player `p` (called each time
/// the hub opens). One per plugin.
#[proc_macro_attribute]
pub fn menu_entries(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Some(e) = no_options(attr, "menu_entries") {
        return e;
    }
    let func: ItemFn = match syn::parse(item.clone()) {
        Ok(f) => f,
        Err(e) => return e.to_compile_error().into(),
    };
    let name = &func.sig.ident;
    let wrapper = syn::Ident::new(&format!("__csrs_menu_entries_{name}"), name.span());
    let export = csrs_abi::ui::MENU_EXPORT;
    let expanded = quote! {
        #func
        #[::csrs::export(name = #export)]
        fn #wrapper(ctx: &mut ::csrs::Ctx, slot: i32) -> ::csrs::Result<::std::vec::Vec<::csrs::__private::MenuEntrySpec>> {
            ::csrs::__private::host_only(ctx, #export)?;
            Ok(::csrs::ui::__encode_entries(#name(ctx, ::csrs::Player::from_slot(slot))))
        }
    };
    expanded.into()
}

/// `#[on_hud_click]`: a player clicked a `<Button>` of a custom HUD layout.
/// Parameter: `HudClick` (player, layout entity, button id).
#[proc_macro_attribute]
pub fn on_hud_click(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Some(e) = no_options(attr, "on_hud_click") {
        return e;
    }
    let opts = Opts { name: Some(csrs_abi::hud::CLICK_MESSAGE.to_string()), ..Default::default() };
    output(expand_item(item, &opts, "ClientUserMessage", ParamMode::FromCall, false))
}

#[proc_macro_attribute]
pub fn on_map_end(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr, item, "MapEnd", &[], ParamMode::FromCall, false)
}

// ---------------------------------------------------------------------------
// #[action] / #[view]: one declaration, every surface
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ActionOpts {
    name: Option<String>,
    title: Option<String>,
    summary: Option<String>,
    group: String,
    permission: String,
    image: String,
    confirm: String,
    danger: bool,
    aliases: String,
    hidden: String,
    order: i32,
    player_only: bool,
    when: Option<String>,
    close: bool,
    mode: bool,
    mode_stop: bool,
}

/// A literal, or a negated number literal (`min = -100`).
fn expr_lit(e: &syn::Expr) -> syn::Result<String> {
    match e {
        syn::Expr::Lit(l) => lit_string(&l.lit),
        syn::Expr::Unary(syn::ExprUnary { op: syn::UnOp::Neg(_), expr, .. }) => Ok(format!("-{}", expr_lit(expr)?)),
        other => Err(syn::Error::new_spanned(other, "expected a literal")),
    }
}

fn lit_string(lit: &syn::Lit) -> syn::Result<String> {
    match lit {
        syn::Lit::Str(s) => Ok(s.value()),
        syn::Lit::Int(i) => Ok(i.base10_digits().to_string()),
        syn::Lit::Float(f) => Ok(f.base10_digits().to_string()),
        syn::Lit::Bool(b) => Ok(b.value.to_string()),
        other => Err(syn::Error::new_spanned(other, "expected a literal")),
    }
}

fn flag(v: &str, at: &syn::Expr) -> syn::Result<bool> {
    match v {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(syn::Error::new_spanned(at, "expected true or false")),
    }
}

fn parse_action_opts(attr: TokenStream) -> syn::Result<ActionOpts> {
    let metas = Punctuated::<syn::Meta, Token![,]>::parse_terminated.parse(attr)?;
    let mut o = ActionOpts::default();
    for m in metas {
        match m {
            syn::Meta::Path(p) if p.is_ident("danger") => o.danger = true,
            syn::Meta::Path(p) if p.is_ident("player_only") => o.player_only = true,
            syn::Meta::Path(p) if p.is_ident("close") => o.close = true,
            syn::Meta::Path(p) if p.is_ident("mode") => o.mode = true,
            syn::Meta::Path(p) if p.is_ident("mode_stop") => o.mode_stop = true,
            syn::Meta::NameValue(nv) => {
                let key = nv.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
                let v = expr_lit(&nv.value)?;
                match key.as_str() {
                    "when" => o.when = Some(v),
                    "name" => o.name = Some(v),
                    "title" => o.title = Some(v),
                    "summary" => o.summary = Some(v),
                    "group" => o.group = v,
                    "permission" => o.permission = v,
                    "image" => o.image = v,
                    "confirm" => o.confirm = v,
                    "aliases" => o.aliases = v,
                    "hidden" => o.hidden = v,
                    "order" => o.order = v.parse().map_err(|_| syn::Error::new_spanned(&nv.value, "order must be an integer"))?,
                    "danger" => o.danger = flag(&v, &nv.value)?,
                    "player_only" => o.player_only = flag(&v, &nv.value)?,
                    _ => return Err(syn::Error::new_spanned(&nv.path, format!("unknown option `{key}`"))),
                }
            }
            other => return Err(syn::Error::new_spanned(other, "expected `key = \"value\"`, `danger`, `player_only`, `close`, `mode` or `mode_stop`")),
        }
    }
    Ok(o)
}

#[derive(Default)]
struct ParamOpts {
    title: String,
    desc: String,
    default: String,
    choices: String,
    presets: String,
    min: Option<f64>,
    max: Option<f64>,
    choices_from: Option<String>,
    presets_from: Option<String>,
}

fn parse_param_opts(attrs: &[syn::Attribute]) -> syn::Result<ParamOpts> {
    let mut o = ParamOpts::default();
    for a in attrs.iter().filter(|a| a.path().is_ident("param")) {
        let metas = a.parse_args_with(Punctuated::<syn::MetaNameValue, Token![,]>::parse_terminated)?;
        for nv in metas {
            let key = nv.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            let v = expr_lit(&nv.value)?;
            let num = || v.parse::<f64>().map_err(|_| syn::Error::new_spanned(&nv.value, "expected a number"));
            match key.as_str() {
                "title" => o.title = v,
                "desc" | "description" => o.desc = v,
                "default" => o.default = v,
                "choices" => o.choices = v,
                "presets" => o.presets = v,
                "choices_from" => o.choices_from = Some(v),
                "presets_from" => o.presets_from = Some(v),
                "min" => o.min = Some(num()?),
                "max" => o.max = Some(num()?),
                _ => return Err(syn::Error::new_spanned(&nv.path, format!("unknown param option `{key}`"))),
            }
        }
    }
    Ok(o)
}

/// The lines of the `///` comments in `attrs`, trimmed.
fn doc_lines(attrs: &[syn::Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(nv) => match &nv.value {
                syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value().trim().to_string()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn expand_action(attr: TokenStream, item: TokenStream, view: bool) -> syn::Result<TokenStream2> {
    let opts = parse_action_opts(attr)?;
    let mut func: ItemFn = syn::parse(item)?;
    let fname = func.sig.ident.clone();
    let name = opts.name.clone().unwrap_or_else(|| fname.to_string());
    let docs = doc_lines(&func.attrs);
    let summary = opts.summary.clone().unwrap_or_else(|| docs.iter().take_while(|l| !l.is_empty()).cloned().collect::<Vec<_>>().join(" "));
    let title = opts.title.clone().unwrap_or_else(|| csrs_abi::actions::label(&name));

    let mut params = Vec::new();
    let mut first = true;
    for input in func.sig.inputs.iter_mut() {
        let FnArg::Typed(pt) = input else { return Err(syn::Error::new_spanned(input, "actions are free functions")) };
        if first {
            first = false;
            if let Type::Reference(_) = &*pt.ty {
                continue;
            }
            return Err(syn::Error::new_spanned(&pt.ty, "the first parameter must be `ctx: &mut Ctx`"));
        }
        let popts = parse_param_opts(&pt.attrs)?;
        pt.attrs.retain(|a| !a.path().is_ident("param"));
        let pname = match &*pt.pat {
            Pat::Ident(i) => i.ident.to_string(),
            other => return Err(syn::Error::new_spanned(other, "use a plain name for action parameters")),
        };
        params.push((pname, (*pt.ty).clone(), popts));
    }

    let spec_fn = format_ident!("__csrs_action_spec_{}", fname);
    let brief_fn = format_ident!("__csrs_action_brief_{}", fname);
    let run_fn = format_ident!("__csrs_action_run_{}", fname);
    let cmd_fn = format_ident!("__csrs_action_cmd_{}", fname);
    let reg = format_ident!("__CSRS_ACTION_{}", fname.to_string().to_uppercase());
    let param_specs = params.iter().map(|(n, ty, o)| -> syn::Result<TokenStream2> {
        let (t, d, def, ch, pr) = (&o.title, &o.desc, &o.default, &o.choices, &o.presets);
        let min = match o.min {
            Some(v) => quote!(Some(#v)),
            None => quote!(None),
        };
        let max = match o.max {
            Some(v) => quote!(Some(#v)),
            None => quote!(None),
        };
        // `choices_from = "fn"` / `presets_from = "fn"`: fn(&Ctx) -> Vec<Choice>, called when
        // this action's spec is asked for (not when actions are listed: that happens on every menu draw).
        let dynamic = |f: &Option<String>, field: &str| -> syn::Result<TokenStream2> {
            Ok(match f {
                Some(path) => {
                    let path: syn::Path = syn::parse_str(path).map_err(|e| syn::Error::new(Span::call_site(), format!("{field}_from = \"{path}\": {e}")))?;
                    let field = format_ident!("{}", field);
                    quote! {
                        __p.dynamic = true;
                        if __complete {
                            __p.#field = #path(_ctx);
                        }
                    }
                }
                None => quote!(),
            })
        };
        let dc = dynamic(&o.choices_from, "choices")?;
        let dp = dynamic(&o.presets_from, "presets")?;
        let fix_kind = if o.choices_from.is_some() { quote!(__p.kind = ::csrs::action::kind::CHOICE.into();) } else { quote!() };
        Ok(quote!({
            #[allow(unused_mut)]
            let mut __p = ::csrs::action::param::<#ty>(#n, #t, #d, #def, #ch, #pr, #min, #max);
            #dc
            #dp
            #fix_kind
            __p
        }))
    });
    let param_specs = param_specs.collect::<syn::Result<Vec<_>>>()?;
    // The menu's listing only needs to know whether the first parameter is a required player.
    let takes_player = match param_specs.first() {
        Some(first) => quote!({
            let __complete = false;
            ::csrs::action::ActionSpec { params: ::std::vec![#first], ..::std::default::Default::default() }.takes_player()
        }),
        None => quote!(false),
    };
    let arg_idents: Vec<Ident> = (0..params.len()).map(|i| format_ident!("__a{}", i)).collect();
    let arg_parses = params.iter().enumerate().map(|(i, (_, ty, _))| {
        let id = &arg_idents[i];
        quote! {
            let #id: #ty = match ::csrs::action::arg::<#ty>(ctx, &__spec, args, #i) {
                Ok(v) => v,
                Err(e) => return ::csrs::action::Outcome::err(e),
            };
        }
    });
    let aliases: Vec<String> = opts.aliases.split(',').map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).collect();
    let hidden: Vec<String> = opts.hidden.split(',').map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).collect();
    let kind = if view { wire::KIND_VIEW } else { wire::KIND_ACTION };
    let (group, permission, image, confirm, danger, order, player_only) =
        (&opts.group, &opts.permission, &opts.image, &opts.confirm, opts.danger, opts.order, opts.player_only);
    let close = opts.close;
    let mode = opts.mode;
    let mode_stop = opts.mode_stop;
    // `when = "fn"` (fn(&Ctx) -> bool): hidden from the UI and API while it returns false.
    let when = match &opts.when {
        Some(path) => {
            let path: syn::Path = syn::parse_str(path)?;
            let (ui, api) = (wire::SURFACE_UI, wire::SURFACE_API);
            quote!(if !#path(_ctx) { __s.hidden.push(#ui.into()); __s.hidden.push(#api.into()); })
        }
        None => quote!(),
    };

    let hidden_on = |surface: &str| hidden.iter().any(|h| h == surface);
    let command = if hidden_on(wire::SURFACE_CHAT) && hidden_on(wire::SURFACE_CONSOLE) {
        quote!()
    } else {
        // One command serves chat and console: `who` keeps it to the one not hidden.
        let who = if player_only || hidden_on(wire::SURFACE_CONSOLE) {
            "player"
        } else if hidden_on(wire::SURFACE_CHAT) {
            "console"
        } else {
            "any"
        };
        let alias_list = aliases.join(",");
        // Never empty, so the command's usage is never shown: every surface
        // shows `ActionSpec::usage`, from the parameter types.
        let description = if summary.is_empty() { title.clone() } else { summary.clone() };
        quote! {
            #[::csrs::command(#name, permission = #permission, description = #description, aliases = #alias_list, who = #who)]
            #[doc(hidden)]
            fn #cmd_fn(ctx: &mut ::csrs::Ctx, args: ::csrs::Args) -> ::csrs::CmdResult {
                ::csrs::action::run_command(ctx, #name, &args)
            }
        }
    };

    Ok(quote! {
        #func

        #[doc(hidden)]
        #[allow(unused_variables)]
        fn #spec_fn(_ctx: &::csrs::Ctx, __complete: bool) -> ::csrs::action::ActionSpec {
            #[allow(unused_mut)]
            let mut __s = ::csrs::action::ActionSpec {
                name: #name.into(),
                title: #title.into(),
                summary: #summary.into(),
                group: #group.into(),
                permission: #permission.into(),
                image: #image.into(),
                confirm: #confirm.into(),
                danger: #danger,
                aliases: ::std::vec![#(#aliases.into()),*],
                params: ::std::vec![#(#param_specs),*],
                kind: #kind.into(),
                hidden: ::std::vec![#(#hidden.into()),*],
                order: #order,
                player_only: #player_only,
                close: #close,
                mode: #mode,
                mode_stop: #mode_stop,
                ..::std::default::Default::default()
            };
            #when
            __s
        }

        // What the menu asks for on every draw: only what decides who sees the action.
        #[doc(hidden)]
        #[allow(unused_variables)]
        fn #brief_fn(_ctx: &::csrs::Ctx) -> ::csrs::action::BriefSpec {
            #[allow(unused_mut)]
            let mut __s = ::csrs::action::BriefSpec {
                name: #name.into(),
                group: #group.into(),
                permission: #permission.into(),
                hidden: ::std::vec![#(#hidden.into()),*],
                takes_player: #takes_player,
            };
            #when
            __s
        }

        #[doc(hidden)]
        #[allow(clippy::needless_borrow)]
        fn #run_fn(ctx: &mut ::csrs::Ctx, args: &[::std::string::String]) -> ::csrs::action::Outcome {
            let __spec = #spec_fn(ctx, true);
            #(#arg_parses)*
            ::std::convert::Into::<::csrs::action::Outcome>::into(#fname(ctx, #(#arg_idents),*))
        }

        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        #[::csrs::__private::linkme::distributed_slice(::csrs::__private::ACTIONS)]
        #[linkme(crate = ::csrs::__private::linkme)]
        static #reg: ::csrs::action::ActionReg = ::csrs::action::ActionReg { name: #name, spec: #spec_fn, brief: #brief_fn, run: #run_fn };

        #command
    })
}

/// One declaration, every surface. `fn(ctx: &mut Ctx, params...) -> impl Into<Outcome>`:
///
/// ```text
/// /// Kick a player.
/// #[action(group = "players", permission = "admin.kick", image = "i-votekick", confirm = "Kick {target}?", danger)]
/// fn kick(ctx: &mut Ctx, target: Player, #[param(presets = "AFK,Toxic")] reason: Option<Rest>) -> Outcome { ... }
/// ```
///
/// Becomes the console/chat command `kick`, a UI form (typing `!kick` alone
/// opens it; so do tiles and buttons that name the action, and the "Players"
/// and "Commands" pages of `!menu`), and `POST /api/<plugin>/kick`. It is not
/// on `!menu` itself unless the plugin puts a tile there (`#[menu_entries]`). Options: `name`, `title`, `summary`
/// (default: the doc comment), `group`, `permission`, `image`, `confirm`,
/// `danger`, `aliases = "a,b"`, `hidden = "ui,api,chat,console"`, `order`,
/// `player_only`, `close` (in the UI, close the window after success: teleports,
/// spawns), `mode` (it starts a game mode: see `csrs::modes`), `mode_stop` (it ends it), `when = "fn"` (`fn(&Ctx) -> bool`: shown in the UI/API only
/// while true, e.g. a feature switched off in config). Parameter options (`#[param(...)]`): `title`, `desc`,
/// `default`, `choices = "a,b"`, `presets = "a,b"`, `min`, `max`,
/// `choices_from = "fn"` / `presets_from = "fn"` (`fn(&Ctx) -> Vec<Choice>`,
/// evaluated when this action's form or API spec is asked for, not when
/// actions are listed, e.g. a map pool from config; choices with an `image`
/// show as picture tiles in the UI).
#[proc_macro_attribute]
pub fn action(attr: TokenStream, item: TokenStream) -> TokenStream {
    match expand_action(attr, item, false) {
        Ok(t) => t.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

/// A read-only list (bans, players...): like `#[action]` but returns a `View`;
/// a command printing the rows, a UI page, and `GET /api/<plugin>/<name>`.
#[proc_macro_attribute]
pub fn view(attr: TokenStream, item: TokenStream) -> TokenStream {
    match expand_action(attr, item, true) {
        Ok(t) => t.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

/// `#[derive(Config)]`: makes a struct a plugin settings type (`ctx.config::<T>()`).
/// Its doc comment and its fields' doc comments become the comments of the
/// generated `config.toml`; plain fields become `crs_<plugin>_<field>` console
/// variables of their type (64-bit integers as text). `#[config(secret)]` on a
/// field keeps it out of the console. The settings are loaded as soon as the
/// plugin loads.
#[proc_macro_derive(Config, attributes(config))]
pub fn derive_config(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);
    let name = &input.ident;
    let doc_of = |attrs: &[syn::Attribute]| doc_lines(attrs).join("\n");
    /// `#[outer(inner)]` / `#[outer(inner = "x")]` (`#[serde(rename = "x")]`,
    /// `#[config(secret)]`): `Some(value)` if present. With `strict`, other
    /// options in `#[outer(...)]` are errors (ours); without, they are skipped (serde's).
    fn attr_flag(attrs: &[syn::Attribute], outer: &str, inner: &str, strict: bool) -> syn::Result<Option<Option<String>>> {
        let mut found = None;
        for a in attrs.iter().filter(|a| a.path().is_ident(outer)) {
            a.parse_nested_meta(|m| {
                if m.path.is_ident(inner) {
                    found = Some(if m.input.peek(Token![=]) { Some(m.value()?.parse::<LitStr>()?.value()) } else { None });
                } else if strict {
                    return Err(m.error(format!("unknown option; expected #[{outer}({inner})]")));
                } else if m.input.peek(Token![=]) {
                    let _: syn::Expr = m.value()?.parse()?;
                } else if m.input.peek(syn::token::Paren) {
                    let content;
                    syn::parenthesized!(content in m.input);
                    let _: TokenStream2 = content.parse()?;
                }
                Ok(())
            })?;
        }
        Ok(found)
    }
    /// Console variable kind from the field's type (None: decided from its default value).
    fn kind_of(ty: &Type) -> TokenStream2 {
        let Type::Path(p) = ty else { return quote!(None) };
        let Some(last) = p.path.segments.last() else { return quote!(None) };
        match last.ident.to_string().as_str() {
            "bool" => quote!(Some(::csrs::__private::abi::CONVAR_BOOL)),
            "f32" | "f64" => quote!(Some(::csrs::__private::abi::CONVAR_FLOAT)),
            "i8" | "i16" | "i32" | "u8" | "u16" | "u32" => quote!(Some(::csrs::__private::abi::CONVAR_INT)),
            // Console integers are 32-bit: bigger ones are kept whole as text.
            "i64" | "u64" | "isize" | "usize" | "i128" | "u128" | "String" => quote!(Some(::csrs::__private::abi::CONVAR_STRING)),
            _ => quote!(None),
        }
    }
    let named = match &input.data {
        syn::Data::Struct(syn::DataStruct { fields: syn::Fields::Named(named), .. }) => named,
        _ => return syn::Error::new_spanned(&input.ident, "#[derive(Config)] needs a struct with named fields").to_compile_error().into(),
    };
    if !input.generics.params.is_empty() {
        return syn::Error::new_spanned(&input.generics, "#[derive(Config)] doesn't support generic types").to_compile_error().into();
    }
    let mut infos = Vec::new();
    for f in &named.named {
        let ident = f.ident.as_ref().map(|i| i.to_string().trim_start_matches("r#").to_string()).unwrap_or_default();
        let rename = match attr_flag(&f.attrs, "serde", "rename", false) {
            Ok(r) => r.flatten(),
            Err(e) => return e.to_compile_error().into(),
        };
        let secret = match attr_flag(&f.attrs, "config", "secret", true) {
            Ok(s) => s.is_some(),
            Err(e) => return e.to_compile_error().into(),
        };
        let key = rename.unwrap_or(ident);
        let doc = doc_of(&f.attrs);
        let kind = kind_of(&f.ty);
        infos.push(quote! { ::csrs::config::FieldInfo { key: #key, doc: #doc, kind: #kind, secret: #secret } });
    }
    let header = doc_of(&input.attrs);
    let reg = format_ident!("__CSRS_CONFIG_{}", name.to_string().to_uppercase());
    let type_name = name.to_string();
    quote! {
        impl ::csrs::config::Config for #name {
            fn fields() -> &'static [::csrs::config::FieldInfo] {
                &[#(#infos),*]
            }
            fn header() -> &'static str {
                #header
            }
        }
        #[doc(hidden)]
        #[::csrs::__private::linkme::distributed_slice(::csrs::__private::CONFIGS)]
        #[linkme(crate = ::csrs::__private::linkme)]
        static #reg: ::csrs::config::ConfigReg = ::csrs::config::ConfigReg {
            name: #type_name,
            init: |ctx| {
                if let Err(e) = ctx.config::<#name>() {
                    ::csrs::warn!("config: {}", e.message());
                }
            },
            specs: ::csrs::config::specs::<#name>,
        };
    }
    .into()
}

/// Runs when one of the plugin's settings changed: an edit of `config.toml`,
/// or `crs_<plugin>_<setting>` set by a cfg file, the console or RCON. Optional
/// parameter: the settings that changed (`Vec<String>`). Read the new values
/// with `ctx.config::<T>()`.
#[proc_macro_attribute]
pub fn on_config_change(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Some(e) = no_options(attr, "on_config_change") {
        return e;
    }
    let mut func: ItemFn = match syn::parse(item) {
        Ok(f) => f,
        Err(e) => return e.to_compile_error().into(),
    };
    // Settings read earlier in this tick are stale now.
    func.block.stmts.insert(0, syn::parse_quote!(::csrs::__private::settings_changed();));
    let opts = Opts { name: Some(format!("{}_{}", csrs_abi::settings::CONFIG_CHANGE_PREFIX, func.sig.ident)), ..Default::default() };
    output(expand_fn(&func, &opts, "Named", ParamMode::Payload, true))
}

/// Registers a `csrs::screen::Screen`: a window the SDK keeps open, redraws and
/// closes. Goes on the `impl Screen for X` block. Options: `permission = "node"`
/// (who may open and use it) and `when = "path::to::fn"` (a `fn(&Ctx) -> bool`:
/// the screen exists only while it is true). Without a `type Click`, it is `()`.
#[proc_macro_attribute]
pub fn screen(attr: TokenStream, item: TokenStream) -> TokenStream {
    output(expand_screen(attr, item))
}

fn expand_screen(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream2> {
    let mut permission = String::new();
    let mut when = None;
    let options = syn::meta::parser(|m| {
        if m.path.is_ident("permission") {
            permission = m.value()?.parse::<LitStr>()?.value();
        } else if m.path.is_ident("when") {
            when = Some(m.value()?.parse::<LitStr>()?.parse::<syn::Path>()?);
        } else {
            return Err(m.error("unknown option; expected permission or when"));
        }
        Ok(())
    });
    options.parse(attr)?;
    let mut block: syn::ItemImpl = syn::parse(item)?;
    if !block.trait_.as_ref().is_some_and(|(_, path, _)| path.segments.last().is_some_and(|s| s.ident == "Screen")) {
        return Err(syn::Error::new_spanned(&block.self_ty, "#[screen] goes on an `impl Screen for ...` block"));
    }
    let ty = block.self_ty.clone();
    let name = match &*ty {
        Type::Path(p) if block.generics.params.is_empty() => p.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    };
    let Some(name) = name else {
        return Err(syn::Error::new_spanned(&ty, "#[screen] needs a plain struct"));
    };
    let click_type = block.items.iter().find(|i| matches!(i, syn::ImplItem::Type(t) if t.ident == "Click")).cloned();
    let handles_clicks = block.items.iter().any(|i| matches!(i, syn::ImplItem::Fn(f) if f.sig.ident == "click"));
    match &click_type {
        None => block.items.insert(0, syn::parse_quote!(type Click = ();)),
        Some(t) if !handles_clicks => return Err(syn::Error::new_spanned(t, "a screen with a Click type needs `fn click`")),
        Some(_) => {}
    }
    // With its module: two modules of a plugin may each have a `Settings` screen.
    let full_name = quote!(concat!(module_path!(), "::", #name));
    let handler_name = quote!(concat!("__screen_", module_path!(), "::", #name));
    let when = when.map_or_else(|| quote!(None), |f| quote!(Some(|ctx: &::csrs::Ctx| #f(ctx))));
    let func = format_ident!("__csrs_screen_{}", name);
    let handler: ItemFn = syn::parse_quote! {
        #[doc(hidden)]
        #[allow(non_snake_case)]
        fn #func(ctx: &mut ::csrs::Ctx, msg: ::csrs::screen::Msg) -> ::csrs::Result<()> {
            ::csrs::screen::dispatch::<#ty>(ctx, msg)
        }
    };
    let handler = expand_fn(&handler, &Opts { name_expr: Some(handler_name.clone()), ..Default::default() }, "Named", ParamMode::Payload, true)?;
    Ok(quote! {
        #block
        impl ::csrs::screen::ScreenInfo for #ty {
            const NAME: &'static str = #full_name;
            const HANDLER: &'static str = #handler_name;
            const PERMISSION: &'static str = #permission;
            const WHEN: Option<fn(&::csrs::Ctx) -> bool> = #when;
        }
        #handler
    })
}
