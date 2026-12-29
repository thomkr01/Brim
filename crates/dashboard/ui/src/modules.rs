//! Module pages (`#/<server>/module/<slug>`): one row per part of a sidebar module, with a short line and an
//! arrow. A module that is one page with tabs ([`ONE_PAGE`]) has none: the menu opens the page. The open module's master switch sits in the sidebar
//! ([`ModuleSwitch`], review, question Q2 option b); the module's General page has the same switch.
use crate::{common::*, icons, nav_key, page_icon, NAV, TOP};
use leptos::prelude::*;
use serde_json::{json, Value};

/// The server config the sidebar and the module pages read their on/off state from.
#[derive(Clone, Copy)]
pub struct Cfg(pub RwSignal<Value>);

thread_local! {
    /// The one config signal of the page, for code that runs outside a component (`post_fresh`).
    static SHARED: std::cell::Cell<Option<Cfg>> = const { std::cell::Cell::new(None) };
}

impl Cfg {
    /// The one config signal; made once, at the app root.
    pub fn new() -> Self {
        let c = Cfg(RwSignal::new(Value::Null));
        SHARED.with(|s| s.set(Some(c)));
        c
    }

    /// The server changed the config by itself (a one-click setup): reads it again, so the sidebar,
    /// the off banner and the module pages show the new state at once.
    pub async fn reload(guild: &str) {
        let Some(c) = SHARED.with(|s| s.get()) else {
            return;
        };
        if let Ok(v) = crate::common::api("GET", &format!("/api/guilds/{guild}/config"), None).await {
            c.take(&v);
        }
    }
    /// Takes in a config that was read outside the router, when it is newer than the one here. True when it was.
    pub fn take(&self, v: &Value) -> bool {
        let newer = self.0.try_with_untracked(|cur| {
            cur["config"].is_object() && v["config"].is_object() && v["version"].as_i64() > cur["version"].as_i64()
        }) == Some(true);
        if newer {
            self.0.set(v.clone());
        }
        newer
    }
    /// A save just sent `value` as `section` and got `answer`: every copy of the config (the sidebar, the module
    /// pages, the Overview, the open form) reads this one signal, so none of them is left on the old version.
    pub fn saved(&self, section: &str, value: &Value, answer: &Value) {
        self.0.try_update(|c| {
            if c["config"].is_object() {
                c["version"] = answer["version"].clone();
                apply_save(&mut c["config"], section, value, answer);
            }
        });
    }
}

/// Runs `then` after each newer config of the server (a switch in the menu or on a banner, a save, a setup).
/// A page that read a state the config decides reads it again here. `then` keeps what a person typed.
pub(crate) fn on_new_config(then: impl Fn() + 'static) {
    let Some(Cfg(cfg)) = use_context::<Cfg>() else {
        return;
    };
    let version = Memo::new(move |_| cfg.with(|c| c["version"].as_i64()));
    Effect::new(move |seen: Option<Option<i64>>| {
        let v = version.get();
        // The first config is the one the page's own reads saw.
        if seen.flatten().is_some() {
            untrack(&then);
        }
        v
    });
}

/// Puts into `config` what a save of `section` stored: `value` as sent, then what the server stored in another way
/// (`changed` of the answer: the channels it made, a module it turned on).
pub fn apply_save(config: &mut Value, section: &str, value: &Value, answer: &Value) {
    config[section] = value.clone();
    for (k, stored) in answer["changed"].as_object().into_iter().flatten() {
        config[k.as_str()] = stored.clone();
    }
}

/// [`apply_save`] for the boxes of a form: what was typed while the save ran stays. `sent` is the config that was
/// saved from.
pub fn take_changed(boxes: &mut Value, sent: &Value, answer: &Value) {
    for (k, stored) in answer["changed"].as_object().into_iter().flatten() {
        let k = k.as_str();
        let (now, was) = (&mut boxes[k], &sent[k]);
        let (Some(now), Some(stored)) = (now.as_object_mut(), stored.as_object()) else {
            if *now == *was {
                *now = stored.clone();
            }
            continue;
        };
        let keys: Vec<String> = now.keys().chain(stored.keys()).cloned().collect();
        for f in keys {
            if now.get(&f) == was.get(&f) {
                match stored.get(&f) {
                    Some(x) => now.insert(f, x.clone()),
                    None => now.remove(&f),
                };
            }
        }
    }
}

/// Sidebar "Modules", in order. A NAV group name opens its module page; a page key opens that page.
pub const MODULE_ORDER: &[&str] = &[
    "Auto Mod",
    "Anti Nuke",
    "Server Joins",
    "Protection",
    "Moderation",
    "Tickets",
    "Messages",
    "Logging",
    "Community",
];

/// NAV groups that are no module: their pages are general sidebar links.
pub const GENERAL_GROUPS: &[&str] = &["Tools"];

/// NAV groups under "Tools" that open a page with a row per part, like a module.
pub const TOOL_GROUPS: &[&str] = &["Recovery"];

/// Modules that are one page with tabs: the menu opens that page at once, with no page of rows before it.
pub const ONE_PAGE: &[&str] = &["Anti Nuke", "Tickets", "Logging"];

/// The first page of a module that is one page: Logging's is `logging`, with its tabs behind it.
fn one_page(group: &str) -> Option<&'static str> {
    let (_, items) = NAV
        .iter()
        .find(|(g, _)| *g == group && ONE_PAGE.contains(g))?;
    items[0].0.split('/').next()
}

/// The address a module's name opens: its one page, else its page of rows.
pub fn home(guild: &str, group: &str) -> String {
    match one_page(group) {
        Some(p) => format!("#/{guild}/{p}"),
        None => format!("#/{guild}/module/{}", slug(group)),
    }
}

/// The address parts of the open page. A server with no page named opens its Overview. The page of rows that Anti Nuke,
/// Tickets and Logging had before opens their one page, so an old link still works.
pub fn moved(mut route: Vec<String>) -> Vec<String> {
    if route.len() == 1 && route[0].bytes().all(|b| b.is_ascii_digit()) {
        route.push("overview".into());
    }
    let to = match route.get(1).zip(route.get(2)) {
        Some((m, s)) if m == "module" => group_by_slug(s).and_then(one_page),
        _ => None,
    };
    if let Some(p) = to {
        route.truncate(1);
        route.push(p.into());
    }
    route
}

pub fn slug(group: &str) -> String {
    group.to_lowercase().replace(' ', "_")
}

pub fn is_module(group: &str) -> bool {
    MODULE_ORDER.contains(&group) || TOOL_GROUPS.contains(&group)
}

/// The module (NAV group) a page belongs to.
pub fn group_of(p: &str) -> Option<&'static str> {
    let key = nav_key(p);
    NAV.iter()
        // Logging has a menu key per tab, and its page is the part before the "/".
        .find(|(_, items)| items.iter().any(|(k, _)| *k == key || k.split('/').next() == Some(key)))
        .map(|(g, _)| *g)
}

/// The config section whose `enabled` switch says whether a part is on. Parts without one always show an arrow.
fn flag(page: &str) -> Option<&'static str> {
    [
        "automod",
        "antinuke",
        "joingate",
        "joinraid",
        "verification",
        "tickets",
        "catch",
        "raider_list",
        "giveaways",
        "reaction_roles",
        "voice",
        "sticky_roles",
        "greetings",
    ]
    .into_iter()
    .find(|k| *k == page)
}

/// The module key a part belongs to (same as `brim_core::sections::module_of`).
pub fn module_key(part: &str) -> Option<&'static str> {
    match part {
        "joingate" | "joinraid" | "verification" | "raider_list" => Some("server_joins"),
        "giveaways" | "reaction_roles" | "sticky_roles" | "greetings" | "voice" => {
            Some("community")
        }
        "catch" | "panic" => Some("protection"),
        _ => None,
    }
}

/// The off module a part waits on: its own setting may be on, but nothing runs.
fn module_off(cfg: &Value, part: &str) -> Option<&'static str> {
    module_key(part).filter(|m| cfg["config"]["modules"][*m].as_bool() == Some(false))
}

/// The module of a part that is kept on while its module is off: turning the part on means turning
/// the module on.
pub(crate) fn kept_on(cfg: &Value, part: &str) -> Option<&'static str> {
    module_off(cfg, part).filter(|_| cfg["config"][part]["enabled"] == true)
}

/// Whether a part runs; `None` when it has no switch or the config is not loaded. A part of an off
/// module shows off, so its switch does not ask to stop what already does not run.
pub fn part_on(cfg: &Value, page: &str) -> Option<bool> {
    let section = flag(page)?;
    if module_off(cfg, page).is_some() && cfg["config"].is_object() {
        return Some(false);
    }
    cfg["config"][section]["enabled"]
        .as_bool()
        .or_else(|| cfg["config"].is_object().then_some(false))
}

/// The config section and key behind a module's master switch. Auto Mod, Anti Nuke and Tickets use
/// their own `enabled`; the others a key of the `modules` section.
pub fn switch_of(group: &str) -> Option<(&'static str, &'static str)> {
    match group {
        "Auto Mod" => Some(("automod", "enabled")),
        "Anti Nuke" => Some(("antinuke", "enabled")),
        "tickets" | "Tickets" => Some(("tickets", "enabled")),
        "Server Joins" => Some(("modules", "server_joins")),
        "Protection" => Some(("modules", "protection")),
        "Moderation" => Some(("modules", "moderation")),
        "Messages" => Some(("modules", "messages")),
        "Community" => Some(("modules", "community")),
        "logging" | "Logging" => Some(("modules", "logging")),
        _ => None,
    }
}

/// Whether a switch is on; `None` while the config is not loaded. A missing module key is on (the
/// server's default), a missing `enabled` is off.
pub fn switch_on(cfg: &Value, section: &str, key: &str) -> Option<bool> {
    if section != "modules" {
        return part_on(cfg, section);
    }
    cfg["config"]["modules"][key]
        .as_bool()
        .or_else(|| cfg["config"].is_object().then_some(true))
}

/// The module's own on/off state, for modules with a master switch.
pub fn module_on(cfg: &Value, group: &str) -> Option<bool> {
    let (section, key) = switch_of(group)?;
    switch_on(cfg, section, key)
}

/// What turning the module off stops, for the confirm question (same words as the General page's help line).
pub(crate) fn off_effect(section: &str) -> &'static str {
    match section {
        "server_joins" => "New members are not checked: Verification, Join Gate, Join Raid and the Raider List stop. Their settings are kept.",
        "moderation" => "Staff lose the moderation commands: ban, kick, timeout, warn, purge, slowmode, cases, notes and the others. Members cannot report messages. These still work: lock, unlock, unquarantine, anpanic, unban, untimeout, unwarn, closecase, backups, raider, verify, notalt and revert. Anti Nuke and Auto Mod still punish and record cases. Their settings are kept.",
        "messages" => "Triggers, sticky messages, schedules, tags and automatic feed posts stop. Their settings are kept.",
        "community" => "Greetings, giveaways, forms, reaction roles, sticky roles and temporary channels stop. Running giveaways still end and draw their winners. Members do not get their roles back when they rejoin. Open temporary channels stay until they are empty. Their settings are kept.",
        "reaction_roles" => "The menus stop giving roles. Brim then holds roles from Discord's join questions until a member verifies.",
        "sticky_roles" => "Members do not get their roles back when they rejoin.",
        "greetings" => "Brim no longer says hi or bye to members.",
        "protection" => "Panic Mode does not start and the golden channel punishes nobody. Lockdown, the lock and unlock commands and the Quarantined list still work. Their settings are kept.",
        "logging" => "Event logs (messages, members, channels, roles and more) stop. Security and moderation logs still post.",
        "antinuke" => "Nobody is counted or punished for dangerous actions. Changes only permit holders may make (dangerous permissions, the vanity URL) are still undone.",
        "automod" => "Auto Mod checks no messages on this server.",
        "tickets" => "Members can no longer open new tickets.",
        "joingate" => "New members are no longer checked against your join filters.",
        "joinraid" => "Brim no longer looks for many accounts joining in a short time. Voice Raid has its own switch and keeps running.",
        "verification" => "New members no longer pass a check. If your channels are open only to a main role, new members see no channels, because nothing gives them that role.",
        "catch" => "Brim no longer punishes anyone who writes in the golden channel.",
        "raider_list" => "New members are no longer checked against the Raider List.",
        "appeals" => "Punished members cannot ask for the punishment to be lifted.",
        "backups" => "No backups are made, by hand or on a schedule.",
        "giveaways" => "Nobody can start or enter a giveaway. Running giveaways still end and draw their winners.",
        "voice" => "Members can no longer make a temporary voice channel. Open ones stay until they are empty.",
        _ => "",
    }
}

/// Whether this person may flip the switch of `section`.
pub(crate) fn may_flip(access: Access, cfg: RwSignal<Value>, section: &'static str) -> impl Fn() -> bool + Copy {
    // `modules` is no page: its bar is a Trusted Admin (the server checks it, and the 2FA step-up).
    // A part of an off module turns the module on too, so it needs that bar as well.
    move || match section {
        "modules" => access.rank() >= 3,
        _ if module_off(&cfg.get(), section).is_some() => {
            access.rank() >= 3 && access.of(section) == "full"
        }
        _ => access.of(section) == "full",
    }
}

/// Turns the switch `key` of `section` over: one way for the menu, the module pages and the "is off" line. It saves
/// through `PUT /config/<section>`, asks before it turns something off, and reads the new state back.
#[allow(clippy::too_many_arguments)]
fn flip(
    guild: &str,
    section: &'static str,
    key: &'static str,
    group: &str,
    cfg: RwSignal<Value>,
    msg: Msg,
    need: RwSignal<bool>,
    busy: RwSignal<bool>,
) {
    let v = cfg.get_untracked();
    if busy.get_untracked() {
        return;
    }
    if v["unread"]
        .as_array()
        .is_some_and(|u| u.iter().any(|x| x == section))
    {
        return msg.err(format!(
            "Brim could not read the {group} settings, so open its page to see why."
        ));
    }
    let (g, group, version, now) = (
        guild.to_string(),
        group.to_string(),
        v["version"].as_i64().unwrap_or(0),
        switch_on(&v, section, key).unwrap_or(false),
    );
    let (section, key) = match kept_on(&v, section) {
        Some(m) => ("modules", m),
        None => (section, key),
    };
    let mut value = if v["config"][section].is_object() {
        v["config"][section].clone()
    } else {
        json!({})
    };
    value[key] = json!(!now);
    let go = move |_: String| {
        busy.set(true);
        run_act(
            async move {
                let mut r = api(
                    "PUT",
                    &format!("/api/guilds/{g}/config/{section}"),
                    Some(json!({"expected_version": version, "value": value})),
                )
                .await;
                // The config is read again, except while the 2FA prompt is open: rebuilding the nav would
                // drop the control that is clicked again after the code. A conflict means another tab saved first.
                if r.as_ref().err().is_none_or(|e| e != "step_up_required")
                    && crate::hash().first().map(String::as_str) == Some(g.as_str())
                {
                    match api("GET", &format!("/api/guilds/{g}/config"), None).await {
                        Ok(c) => _ = cfg.try_set(c),
                        // The switch still shows the old state: say so, not "Saved!".
                        Err(_) if r.is_ok() => r = Err("Saved, but the page could not load the new state. Reload the page.".into()),
                        Err(_) => {}
                    }
                }
                busy.try_set(false);
                r
            },
            msg,
            need,
            move |_| msg.done("Saved!"),
        )
    };
    if now {
        ask(
            Ask::new(format!("Turn {group} off?"))
                .text(effect(section, key))
                .yes("Turn off")
                .danger(),
            go,
        )
    } else {
        go(String::new())
    }
}

/// The on/off switch of a module (sidebar) or a part (module page). It saves the section through the same
/// `PUT /config/<section>` as the section's own page ([`flip`]), so access and the 2FA step-up are the server's. Turning
/// off asks first; a section the bot could not read is left to its own page, which shows the problem.
#[component]
pub fn ModuleSwitch(
    guild: String,
    section: &'static str,
    #[prop(default = "enabled")] key: &'static str,
    group: String,
    on: bool,
    msg: Msg,
    need: RwSignal<bool>,
    busy: RwSignal<bool>,
) -> impl IntoView {
    let access = expect_context::<Access>();
    let cfg = expect_context::<Cfg>().0;
    let aria = format!("{group} on or off");
    let may = may_flip(access, cfg, section);
    let click = move |e: leptos::ev::MouseEvent| {
        // The switch sits in the module's link: no navigation, and the checkbox follows the saved state only.
        e.prevent_default();
        e.stop_propagation();
        flip(&guild, section, key, &group, cfg, msg, need, busy)
    };
    view! { <input type="checkbox" class="sw" role="switch" aria-label=aria prop:checked=on disabled=move || busy.get() || !may() on:click=click /> }
}

pub fn blurb(p: &str) -> &'static str {
    match p {
        "automod" => "Heat, strikes, auto timeouts, auto lockdown and auto slowmode.",
        "filters" => "Spam, invite links, malicious and NSFW links, word and link blacklists.",
        "discord_automod" => "Rules for Discord's built-in AutoMod.",
        "whitelist" => "What Auto Mod leaves alone.",
        "antinuke" => "Limits for dangerous actions and what happens when one is passed.",
        "panic" => "Locks the server when many accounts are quarantined or punished in a short time.",
        "lockdown" => "Lock channels or the whole server, by hand or on a timer.",
        "quarantine" => "Who is quarantined now, why, and Release.",
        "mod_settings" => "Moderation commands, DMs, timeouts, warn points and invites.",
        "revert" => "Undo what one member did: bans, kicks, deleted channels and roles.",
        "history" => "Every settings change, and Roll back to an earlier version.",
        "joingate" => "Checks new members against your filters when they join.",
        "joinraid" => "Looks for many accounts joining in a short time.",
        "verification" => "New members pass a check before they get access.",
        "cases" => "Every punishment: who, why and when.",
        "stats" => "What Brim and your staff did, for the whole server and per staff member.",
        "notes" => "Notes about members.",
        "report_list" => "Reports members sent about others.",
        "appeal_list" => "Punished members ask for the punishment to be lifted, and staff decide.",
        "tickets" => "Members DM Brim, and staff answer in a private ticket channel.",
        "catch" => "A channel that punishes anyone who writes in it, for hacked accounts.",
        "raider_list" => "Accounts caught raiding many servers, checked by the bot owner.",
        "embeds" => "Build your own messages, then post them now, on a schedule or by tag.",
        "bot_messages" => "The messages Brim sends by itself, which you can edit.",
        "feeds" => "New YouTube videos and RSS posts, posted in your channels.",
        "giveaways" => "Members press Enter to join; Brim draws the winners at the end time.",
        "forms" => "Ask members questions, for example for staff applications, and review the answers.",
        "reaction_roles" => "Members press a button, menu or reaction on a post to get or lose a role.",
        "sticky_roles" => "Members get their roles back when they rejoin.",
        "greetings" => "Brim says hi when a member joins, and bye when one leaves if you want.",
        "voice" => "Members join a channel to get their own voice channel with a control panel. Brim removes it when it is empty.",
        "permits" => "Who may do what with Brim.",
        "backups" => "Backups of your server, by hand or on a schedule.",
        "logging/brim" => "The channel for Brim's logs and mod logs, and what to ignore.",
        "logging/discord" => {
            "Where messages, members, channels, roles and other Discord events are logged."
        }
        "tickets/publish" => "Post the ticket panels in a channel. Members press one to open a ticket.",
        "tickets/cases" => "Open and closed tickets.",
        "tickets/stats" => "How many tickets, and how fast staff answer.",
        "wizard" => "Roles, log channels and the main protections, set up step by step.",
        _ => "",
    }
}

/// What stops while a module is off, from the same words as its switch's confirm question
/// (`off_effect`), so the module page, the page banner and the switch say one thing.
fn stops(group: &str) -> &'static str {
    switch_of(group).map_or("", |(sec, key)| effect(sec, key))
}

fn effect(section: &str, key: &str) -> &'static str {
    off_effect(if section == "modules" { key } else { section })
}

/// The section with a page's own on/off switch.
fn part_of(page: &str) -> Option<&'static str> {
    match nav_key(page) {
        "appeal_list" => Some("appeals"),
        "backups" => Some("backups"),
        p => flag(p),
    }
}

/// What a page waits on while it is off: the name, the switch behind it, and what stops. `None` in `stops`: nothing of
/// the page runs.
#[derive(Clone, PartialEq, Debug)]
struct Off {
    name: String,
    section: &'static str,
    key: &'static str,
    stops: Option<&'static str>,
}

impl Off {
    fn line(&self) -> String {
        // "Tickets are off", but "Server Joins" is the name of one module.
        let are = self.name.ends_with('s') && self.name != "Server Joins";
        let rest = if self.stops.is_none() { ", so nothing here runs" } else { "" };
        format!("{} {} off{rest}.", self.name, if are { "are" } else { "is" })
    }
}

/// The off switch that stops `page`: its module's first, then its own.
fn off_now(cfg: &Value, page: &str) -> Option<Off> {
    if !cfg["config"].is_object() {
        return None;
    }
    let key = nav_key(page);
    let voice = cfg["config"]["joinraid"]["voice"]["enabled"] == true;
    // Pages of which some part goes on say what stops instead.
    let idle = |of_module: bool| match key {
        "joinraid" => of_module || !voice,
        "automod" | "filters" | "whitelist" | "joingate" | "verification" | "raider_list" | "catch" | "panic" => true,
        _ => false,
    };
    let off = |name: String, section, key, of_module| Off {
        name,
        section,
        key,
        stops: (!idle(of_module)).then(|| effect(section, key)),
    };
    if let Some((g, (section, k))) = group_of(page).and_then(|g| Some((g, switch_of(g)?))) {
        if switch_on(cfg, section, k) == Some(false) {
            return Some(off(g.to_string(), section, k, true));
        }
    }
    let section = part_of(page)?;
    (cfg["config"][section]["enabled"] != true)
        .then(|| off(label(key), section, "enabled", false))
}

/// The one line at the top of a page that is off, with a button that turns it on.
#[component]
pub fn OffBanner(guild: String, page: String) -> impl IntoView {
    let access = expect_context::<Access>();
    let cfg = expect_context::<Cfg>().0;
    let (msg, need, busy) = (Msg::default(), step_up(), RwSignal::new(false));
    let off = Memo::new(move |_| off_now(&cfg.get(), &page));
    // The line keeps its words while it eases away.
    let shown = Memo::new(move |was: Option<&Option<Off>>| off.get().or_else(|| was.cloned().flatten()));
    view! {
        <Toast msg />
        <Grow when=Signal::derive(move || off.get().is_some())>{
            let guild = guild.clone();
            move || shown.get().map(|o| {
                let (guild, line, turn) = (guild.clone(), o.line(), format!("Turn on {}", o.name));
                let may = may_flip(access, cfg, o.section);
                view! { <div class="row note chk offline" role="note">
                    <div><b class="warn">{icons::icon("warning")}" "{line}</b>{o.stops.map(|t| view! { " "<span class="muted">{t}</span> })}</div>
                    <Show when=may><span class="acts"><button class="go" disabled=move || busy.get() on:click={
                        let (guild, name) = (guild.clone(), o.name.clone());
                        move |_| flip(&guild, o.section, o.key, &name, cfg, msg, need, busy)
                    }>{turn.clone()}</button></span></Show>
                </div> }
            })
        }</Grow>
    }
}

/// The one line under a page's title that says what the page is about, for a page whose name does not.
pub fn lead(page: &str) -> Option<Signal<String>> {
    let cfg = expect_context::<Cfg>().0;
    match nav_key(page) {
        "raider_list" => Some(Signal::derive(|| "A list of known raiders, checked by the bot owner. Brim acts when one of them joins.".into())),
        "automod" | "filters" => Some(Signal::derive(move || {
            let max = cfg.with(|c| c["config"]["automod"]["heat"]["max"].as_f64()).unwrap_or(100.0);
            format!("Each message adds heat. At {max}, Brim acts.")
        })),
        _ => None,
    }
}

/// The module's On/Off line under its title (nothing while the config loads). The line holds only its two short texts,
/// on top of each other, so it has the same height on every module page and in both states. What stops while the
/// module is off eases in under it (`Grow`), so the cards below slide instead of jumping.
#[component]
pub fn ModState(group: String) -> impl IntoView {
    let cfg = expect_context::<Cfg>().0;
    let g = group.clone();
    let off = Signal::derive(move || module_on(&cfg.get(), &g) == Some(false));
    let stops = stops(&group);
    view! {
        {move || module_on(&cfg.get(), &group).map(|on| view! { <p class="mod-state"><span class="chip" class:green=on>{if on { "On" } else { "Off" }}</span><span class="muted ms-text"><span class:hid=!on>"Turn it on or off with the switch in the menu."</span><span class:hid=on>"Turn it on with the switch in the menu."</span></span></p> })}
        <Grow when=off><p class="muted mod-stops">{stops}</p></Grow>
    }
}

#[component]
pub fn ModulePage(guild: String, group: &'static str) -> impl IntoView {
    let access = expect_context::<Access>();
    let cfg = expect_context::<Cfg>().0;
    let items = NAV
        .iter()
        .find(|(g, _)| *g == group)
        .map_or(&[][..], |(_, i)| *i);
    let g = guild.clone();
    let (msg, need, busy) = (Msg::default(), step_up(), RwSignal::new(false));
    view! {
        <Head guild=guild.clone() page="Modules".to_string() big=group.to_string() />
        <Toast msg />
        <ModState group=group.to_string() />
        <div class="stack">
            {items.iter().filter(|(p, _)| access.of(p) != "hidden").map(|(p, t)| {
                let (g, p, t) = (g.clone(), *p, *t);
                let g2 = g.clone();
                // A part with its own on/off shows its switch; the others are pages without one.
                let href = format!("#/{g}/{p}");
                view! { <a class="card link" href=href>
                    <span class="ico">{icons::icon(page_icon(p))}</span>
                    <span><h3>{t}</h3><span class="muted">{blurb(p)}</span></span>
                    <span class="sp"></span>
                    {move || part_on(&cfg.get(), p).map(|on| view! { <ModuleSwitch guild=g2.clone() section=p group=t.to_string() on msg need busy /> })}
                    {icons::icon("chevron_right")}
                </a> }
            }).collect_view()}
        </div>
    }
}

/// The group a `module` route names.
pub fn group_by_slug(s: &str) -> Option<&'static str> {
    NAV.iter()
        .map(|(g, _)| *g)
        .find(|g| is_module(g) && slug(g) == s)
}

/// Sidebar title of a module entry (a group name or a page key).
pub fn label(entry: &str) -> String {
    TOP.iter()
        .chain(NAV.iter().flat_map(|(_, i)| i.iter()))
        .find(|(k, _)| *k == entry)
        .map_or(entry.to_string(), |(_, t)| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An old link to the page of rows of a module that is one page opens that page.
    #[test]
    fn an_old_module_link_opens_the_one_page() {
        let go = |s: &str| moved(s.split('/').map(String::from).collect()).join("/");
        assert_eq!(go("5/module/tickets"), "5/tickets");
        assert_eq!(go("5/module/logging"), "5/logging");
        assert_eq!(go("5/module/anti_nuke"), "5/antinuke");
        assert_eq!(go("5/module/auto_mod"), "5/module/auto_mod");
        assert_eq!(go("5/tickets/publish"), "5/tickets/publish");
        // The menu shows the open page of each.
        for (p, g) in [("logging", "Logging"), ("tickets", "Tickets"), ("antinuke_filters", "Anti Nuke")] {
            assert_eq!(group_of(p), Some(g));
        }
        assert_eq!(home("5", "Tickets"), "#/5/tickets");
        assert_eq!(home("5", "Community"), "#/5/module/community");
    }

    #[test]
    fn only_a_newer_config_is_taken_in() {
        let v = |n: i64, on: bool| json!({"version": n, "config": {"automod": {"enabled": on}}});
        let cfg = Cfg(RwSignal::new(Value::Null));
        // Nothing before the router's own read: the page waits for that.
        assert!(!cfg.take(&v(2, true)));
        cfg.0.set(v(2, false));
        assert!(!cfg.take(&v(1, true)) && !cfg.take(&json!({"failed": true})));
        assert_eq!(cfg.0.get_untracked(), v(2, false));
        assert!(cfg.take(&v(3, true)));
        assert_eq!(cfg.0.get_untracked(), v(3, true));
    }

    /// A switch of such a part has to save the module, as the server only turns it on for a part that
    /// goes from off to on.
    #[test]
    fn a_part_kept_on_in_an_off_module_names_its_module() {
        let cfg = |module: bool, part: bool| {
            json!({"config": {"modules": {"server_joins": module}, "joingate": {"enabled": part}}})
        };
        assert_eq!(kept_on(&cfg(false, true), "joingate"), Some("server_joins"));
        assert_eq!(kept_on(&cfg(true, true), "joingate"), None);
        assert_eq!(kept_on(&cfg(false, false), "joingate"), None);
    }

    /// A server opens on its Overview, also from an old link or bookmark of its start page.
    #[test]
    fn a_server_opens_on_its_overview() {
        let go = |s: &str| moved(s.split('/').filter(|p| !p.is_empty()).map(String::from).collect()).join("/");
        assert_eq!(go("5"), "5/overview");
        for other in ["5/cases", "commands", ""] {
            assert_eq!(go(other), other);
        }
    }

    /// One line per page says what is off: the module first, then the page's own switch. It says that nothing runs only
    /// where that is so.
    #[test]
    fn the_off_line_says_what_stops() {
        let line = |c: Value, p: &str| off_now(&json!({ "config": c }), p).map(|o| (o.line(), o.section, o.stops.is_some()));
        let said = |t: &str, s, more| Some((t.to_string(), s, more));
        assert_eq!(line(json!({}), "joingate"), said("Join Gate is off, so nothing here runs.", "joingate", false));
        assert_eq!(line(json!({}), "joingate_log"), said("Join Gate is off, so nothing here runs.", "joingate", false));
        let on = json!({"joingate": {"enabled": true}});
        assert_eq!(line(on, "joingate"), None);
        let module = json!({"modules": {"server_joins": false}, "joingate": {"enabled": true}});
        assert_eq!(line(module, "joingate"), said("Server Joins is off, so nothing here runs.", "modules", false));
        // Voice Raid has its own switch and goes on, but not while its module is off.
        let voice = json!({"joinraid": {"enabled": false, "voice": {"enabled": true}}});
        assert_eq!(line(voice.clone(), "joinraid"), said("Join Raid is off.", "joinraid", true));
        let mut all = voice;
        all["modules"] = json!({"server_joins": false});
        assert_eq!(line(all, "raid_log"), said("Server Joins is off, so nothing here runs.", "modules", false));
        assert_eq!(line(json!({}), "antinuke_filters"), said("Anti Nuke is off.", "antinuke", true));
        assert_eq!(line(json!({}), "filters"), said("Auto Mod is off, so nothing here runs.", "automod", false));
        assert_eq!(line(json!({}), "giveaways"), said("Giveaways are off.", "giveaways", true));
        assert_eq!(line(json!({}), "appeal_blacklist"), said("Appeals are off.", "appeals", true));
        // A page with no switch, and a config that is not loaded.
        assert_eq!(line(json!({}), "lockdown"), None);
        assert_eq!(off_now(&Value::Null, "joingate"), None);
    }

    #[test]
    fn part_of_off_module_shows_off() {
        let cfg = json!({"config": {"modules": {"server_joins": false}, "joingate": {"enabled": true}, "automod": {"enabled": true}}});
        assert_eq!(part_on(&cfg, "joingate"), Some(false));
        assert_eq!(module_off(&cfg, "joingate"), Some("server_joins"));
        assert_eq!(part_on(&cfg, "automod"), Some(true));
        let on = json!({"config": {"joingate": {"enabled": true}}});
        assert_eq!(part_on(&on, "joingate"), Some(true));
        assert_eq!(part_on(&json!(null), "joingate"), None);
        // The Community parts follow the Community switch, not Messages.
        let c = json!({"config": {"modules": {"messages": false}, "sticky_roles": {"enabled": true}, "reaction_roles": {"enabled": true}}});
        assert_eq!(part_on(&c, "sticky_roles"), Some(true));
        assert_eq!(part_on(&c, "reaction_roles"), Some(true));
        let c = json!({"config": {"modules": {"community": false}, "sticky_roles": {"enabled": true}}});
        assert_eq!(module_off(&c, "sticky_roles"), Some("community"));
        assert_eq!(module_on(&c, "Community"), Some(false));
        // Temporary channels follow Community; the golden channel follows Protection, not Moderation.
        let c = json!({"config": {"modules": {"community": false, "moderation": false}, "voice": {"enabled": true}, "catch": {"enabled": true}}});
        assert_eq!(module_off(&c, "voice"), Some("community"));
        assert_eq!(part_on(&c, "catch"), Some(true));
        assert_eq!(module_on(&c, "Protection"), Some(true));
        let c = json!({"config": {"modules": {"protection": false}, "catch": {"enabled": true}}});
        assert_eq!(module_off(&c, "catch"), Some("protection"));
        assert_eq!(part_on(&c, "catch"), Some(false));
        // Panic Mode has no switch, in an off module too.
        assert_eq!(part_on(&c, "panic"), None);
        assert_eq!(module_on(&c, "Protection"), Some(false));
    }
}

#[cfg(test)]
mod save_tests {
    use serde_json::json;

    #[test]
    fn a_save_takes_in_what_the_server_stored_in_another_way() {
        let sent = json!({"voice": {"enabled": true, "open": false}, "modules": {"community": false}});
        let answer = json!({"changed": {
            "voice": {"enabled": true, "open": false, "creators": [{"channel": "9"}]},
            "modules": {"community": true},
        }});
        let mut orig = sent.clone();
        super::apply_save(&mut orig, "voice", &sent["voice"], &answer);
        assert_eq!(orig, answer["changed"]);
        // "open" was switched on while the save ran: it stays, and the made channel comes in.
        let mut boxes = sent.clone();
        boxes["voice"]["open"] = json!(true);
        super::take_changed(&mut boxes, &sent, &answer);
        assert_eq!(boxes["voice"], json!({"enabled": true, "open": true, "creators": [{"channel": "9"}]}));
        assert_eq!(boxes["modules"]["community"], true);
    }
}
