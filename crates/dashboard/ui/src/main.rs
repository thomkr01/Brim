use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

mod discord_edit;
mod motion;
mod pick_here;
#[path = "../../../core/src/push/merge.rs"]
mod draft_merge;
mod appeals;
mod formweb;
mod botmsgs;
mod channels;
mod chart;
mod commands;
mod colorpick;
mod common;
mod datareq;
mod discord;
mod embeds;
mod feeds;
mod form;
mod formedit;
mod formpanels;
mod formresp;
mod forms;
mod giveaway_plans;
mod giveaways;
mod greetings;
mod reaction_roles;
mod guard;
mod help;
mod histdiff;
mod home;
mod icons;
mod landing;
mod legal;
mod layout;
mod layout_file;
mod lockdown;
mod mcp;
mod md;
mod modules;
mod msgauto;
mod msgcats;
mod msgparts;
mod msgrules;
mod msgsticky;
mod msgtags;
mod msgtrig;
mod pageload;
mod pages;
mod pushbar;
mod permits;
mod profile;
mod raiders;
mod records;
mod recovery;
mod give_role;
mod roles;
mod rollback;
mod same;
mod search;
mod settings_import;
mod secure;
mod security_step;
mod setup;
mod sortplan;
mod stat_cards;
mod stats_page;
mod styleguide;
mod tickets;
mod update;
mod wizard;
use appeals::{AppealForm, AppealList, Blacklist};
use common::*;
use embeds::Embeds;
use form::Section;
use lockdown::{DiscordRules, LockdownManage, LockdownSettings};
use permits::Permits;
use records::{
    CaseList, CasePage, JoinGateLog, ModStats, NoteList, RaidLog, ReportList, TicketLog,
    VerificationLog, NotAltList,
};
/// The server list's empty state; its text is the marker that shows the help card.
const NO_SERVERS: &str = "No servers";

use channels::ChannelSetup;
use commands::Commands;
use datareq::DataRequests;
use mcp::McpTokens;
use pages::{
    Catch, Logging, LostControl, NukeCoverage, Rescue, RescuePrompt, Revert, Score, Tickets,
};
use raiders::{RaiderAppeal, RaiderMatches, RaiderReview};
use recovery::{Backups, Panic};
use search::{Search, SearchBox};
use setup::Wizard;
use update::Update;

/// Sidebar with only with the pages Brim has.
const TOP: &[(&str, &str)] = &[
    ("wizard", "Setup wizard"),
    ("overview", "Overview"),
    ("permits", "Permits"),
    ("channel_setup", "Channel Setup"),
];
const NAV: &[(&str, &[(&str, &str)])] = &[
    (
        "Auto Mod",
        &[
            ("automod", "General"),
            ("filters", "Filters"),
            ("discord_automod", "Discord"),
            ("whitelist", "Allow lists"),
        ],
    ),
    (
        "Anti Nuke",
        &[
            ("antinuke", "General"),
            ("antinuke_filters", "Limits"),
        ],
    ),
    (
        "Protection",
        &[
            ("lockdown", "Lockdown"),
            ("panic", "Panic Mode"),
            ("catch", "Golden Channel"),
            ("quarantine", "Quarantined"),
        ],
    ),
    (
        "Server Joins",
        &[
            ("verification", "Verification"),
            ("joingate", "Join Gate"),
            ("joinraid", "Join Raid"),
            ("raider_list", "Raider List"),
        ],
    ),
    (
        "Tickets",
        &[
            ("tickets", "Settings"),
            ("tickets/publish", "Panels"),
            ("tickets/cases", "All tickets"),
            ("tickets/stats", "Stats"),
        ],
    ),
    (
        "Logging",
        &[
            ("logging/brim", "Brim logs"),
            ("logging/discord", "Discord logs"),
        ],
    ),
    (
        "Moderation",
        &[
            ("cases", "Cases"),
            ("appeal_list", "Appeals"),
            ("report_list", "Reports"),
            ("notes", "Notes"),
            ("stats", "Statistics"),
            ("mod_settings", "Settings"),
        ],
    ),
    (
        "Messages",
        &[
            ("embeds", "Custom messages"),
            ("bot_messages", "Default messages"),
            ("feeds", "Webhooks"),
        ],
    ),
    (
        "Community",
        &[
            ("greetings", "Greetings"),
            ("giveaways", "Giveaways"),
            ("forms", "Forms"),
            ("reaction_roles", "Reaction roles"),
            ("sticky_roles", "Sticky roles"),
            ("voice", "Temporary channels"),
        ],
    ),
    (
        "Recovery",
        &[
            ("backups", "Backups"),
            ("revert", "Revert Center"),
            ("history", "History"),
        ],
    ),
    (
        "Tools",
        &[
            ("misc", "Bot settings"),
            ("bot_profile", "Bot Profile"),
            ("rescue", "Rescue Key"),
        ],
    ),
];
/// Icon per sidebar page key, group name or Filters card, from the emoji set.
fn page_icon(p: &str) -> &'static str {
    match p {
        "wizard" => "setup_wizard",
        "overview" => "info",
        "misc" => "sparkle",
        "permits" => "fingerprint",
        "logging" | "Logging" => "logs",
        "logging/brim" => "brim",
        "logging/discord" => "discord",
        "tickets/publish" => "announcement",
        "tickets/cases" => "case",
        "tickets/stats" => "analytics",
        "backups" => "tray",
        "channel_setup" => "channel_text",
        "lockdown" => "lockdown",
        "appeal_list" => "appeal",
        "Auto Mod" => "ban",
        "automod" => "anti_spam",
        "antinuke" => "anti_nuke",
        "filters" | "antinuke_filters" => "sliders",
        "discord_automod" => "discord",
        "whitelist" => "tag",
        "panic" => "alarm",
        "Protection" => "shield",
        "Recovery" => "restore",
        "mod_settings" => "settings",
        "quarantine" => "lock",
        "Anti Nuke" => "hand",
        "Server Joins" => "member_join",
        "joingate" => "join_gate",
        "joinraid" => "rocket",
        "verification" => "qr_code",
        "Moderation" => "moderator",
        "cases" => "case",
        "stats" => "analytics",
        "notes" => "note",
        "report_list" => "report",
        "tickets" | "Tickets" => "ticket",
        "catch" => "target",
        "raider_list" => "suspicious_account",
        "Tools" => "settings",
        "Messages" => "message",
        "revert" => "restore",
        "history" => "history",
        "embeds" => "palette",
        "bot_messages" => "message",
        "feeds" => "notifications_feed",
        "giveaways" => "trophy",
        "forms" => "page",
        "reaction_roles" => "autorole",
        "Community" => "members",
        "sticky_roles" => "role_add",
        "greetings" => "welcome",
        "voice" => "channel_voice",
        "rescue" => "rescue_key",
        "bot_profile" => "bot",
        "spam_text" => "chat_shield",
        "invites" => "invite",
        "malicious" => "shield",
        "nsfw" => "age_18",
        "words" => "word_censor",
        "links" => "link",
        _ => "",
    }
}
const LOCK_TABS: &[(&str, &str)] = &[("lockdown", "Manage"), ("lockdown_settings", "Settings")];
const APPEAL_TABS: &[(&str, &str)] = &[
    ("appeal_list", "List"),
    ("appeals", "Settings"),
    ("appeal_blacklist", "Blacklist"),
];
const MSG_TABS: &[(&str, &str)] = &[("embeds", "Messages"), ("automation", "Automation")];
const RAID_TABS: &[(&str, &str)] = &[("joinraid", "Settings"), ("raid_log", "Raid Log")];
const RAIDER_TABS: &[(&str, &str)] = &[("raider_list", "Settings"), ("raider_matches", "Matches")];
const VERIFY_TABS: &[(&str, &str)] = &[
    ("verification", "Settings"),
    ("verification_log", "Verification Log"),
    ("not_alt", "Not an Alt"),
];
const GATE_TABS: &[(&str, &str)] = &[("joingate", "Settings"), ("joingate_log", "Join Gate Log")];
const STATS_TABS: &[(&str, &str)] = &[
    ("stats", "Server"),
    ("mod_stats", "Staff activity"),
    ("stats/recent", "Recent"),
];
const REPORT_TABS: &[(&str, &str)] = &[("report_list", "List"), ("report_blacklist", "Blacklist")];
const WL_TABS: &[(&str, &str)] = &[
    ("whitelist", "Spam"),
    ("whitelist/invites", "Invite Links"),
    ("whitelist/mentions", "Mentions"),
    ("whitelist/everyone", "@everyone"),
];
const SPAM_TABS: &[(&str, &str)] = &[
    ("filters/spam_text", "Text messages"),
    ("filters/spam_mentions", "Mentions"),
    ("filters/spam_attach", "Attachments"),
];
/// (sub page, title, description) for the Filters index.
const FILTER_PAGES: &[(&str, &str, &str)] = &[
    (
        "spam_text",
        "Anti Spam",
        "Target message, mention, attachment spam and a lot more.",
    ),
    (
        "invites",
        "Invite Links",
        "Target Discord Server invites sent by advertisers.",
    ),
    (
        "malicious",
        "Malicious Links",
        "Target phishing/malicious/scam websites sent in your server.",
    ),
    (
        "nsfw",
        "NSFW Links",
        "Target NSFW websites posted in SFW channels.",
    ),
    (
        "words",
        "Word Blacklist",
        "Target premade profanity words or add your own.",
    ),
    (
        "links",
        "Link Blacklist",
        "Target websites found in messages that you manage.",
    ),
];

/// (small label, big title) page header; no title means the server name.
fn title(p: &str) -> (String, Option<String>) {
    let two = |a: &str, b: &str| (a.to_string(), Some(b.to_string()));
    match p {
        "permits" => two("Permits", "Who may do what with Brim"),
        "logging" => ("Logging".into(), None),
        _ if p.starts_with("lockdown") => two("Lockdown", "Manage your lockdown modes"),
        _ if p.starts_with("appeal") => ("Appeals".into(), None),
        _ if p.starts_with("report") => ("Reports".into(), None),
        "wizard" => ("Setup wizard".into(), Some(String::new())),
        "discord_automod" => ("Discord built-in AutoMod".into(), None),
        "automod" => two("Auto Mod", "General Settings"),
        "filters" => two("Auto Mod", "Filters"),
        "whitelist" => two("Auto Mod", "Allow lists"),
        "antinuke" => two("Anti Nuke", "General Settings"),
        "antinuke_filters" => two("Anti Nuke", "Limits"),
        "joingate" => two("Join Gate", "General Settings"),
        "joingate_log" => ("Join Gate".into(), None),
        "embeds" | "automation" => ("Custom messages".into(), None),
        "joinraid" | "raid_log" => ("Join Raid".into(), None),
        "raider_list" | "raider_matches" => ("Raider List".into(), None),
        "verification" => two("Verification", "General Settings"),
        "verification_log" | "not_alt" => ("Verification".into(), None),
        _ => (
            NAV.iter()
                .flat_map(|(_, i)| i.iter())
                .chain(TOP)
                .find(|(k, _)| *k == nav_key(p))
                .map_or_else(|| p.replace('_', " "), |(_, t)| t.to_string()),
            None,
        ),
    }
}

/// Brim beside a page's title: on guard on the security pages, looking closer on the logs and the
/// dashboard log, holding the key on Rescue Key (design system "Brim poses").
fn page_pose(p: &str) -> Option<Brim> {
    match p {
        "antinuke" | "antinuke_filters" | "panic" => Some(Brim::OnGuard),
        "history" | "logging" | "raid_log" | "joingate_log" | "verification_log" => {
            Some(Brim::LookingCloser)
        }
        "rescue" => Some(Brim::HoldingAKey),
        _ => None,
    }
}

/// The sidebar page a page belongs to: a tab page (Raid Log, Join Gate Log ...) counts as its first tab.
/// A settings section as the sidebar and the page titles name it: the module for its first page
/// ("Auto Mod"), "Module · Page" for another, the page title for a page outside the modules.
pub(crate) fn section_name(section: &str) -> Option<String> {
    for (group, items) in NAV {
        if modules::slug(group) == section {
            return Some(group.to_string());
        }
        if let Some(i) = items.iter().position(|(k, _)| *k == section) {
            if modules::GENERAL_GROUPS.contains(group) {
                return Some(items[i].1.to_string());
            }
            return Some(if i == 0 { group.to_string() } else { format!("{group} · {}", items[i].1) });
        }
    }
    TOP.iter().find(|(k, _)| *k == section).map(|(_, t)| t.to_string())
}

fn nav_key(p: &str) -> &str {
    match p {
        "raid_log" => "joinraid",
        "mod_stats" => "stats",
        "automation" => "embeds",
        "joingate_log" => "joingate",
        "verification_log" | "not_alt" => "verification",
        "raider_matches" => "raider_list",
        "lockdown_settings" => "lockdown",
        _ if p.starts_with("appeal") => "appeal_list",
        _ if p.starts_with("report") => "report_list",
        _ => p,
    }
}

/// How often, and how many times, the page of a server Brim has not joined yet asks again.
const JOIN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const JOIN_TRIES: u32 = 30;

/// The next access of a server from the answer `got` (None: it failed) and the access before it,
/// and how many times it was asked for while Brim was not there. A failed answer does not end the
/// wait. After [`JOIN_TRIES`] the page asks Discord too (`?look=true`): Brim is offline, or not there.
fn joining(got: Option<Value>, before: &Value, g: &str, tries: u32) -> (Value, u32) {
    let waited = before["waiting"] == true && before["guild"] == g;
    let looked = waited && tries >= JOIN_TRIES;
    match got {
        // A 200 without a body (proxy, cut answer) is no answer: it left the page on its skeleton.
        Some(v) if v["guild"].is_string() && v["waiting"] != true => (v, 0),
        Some(v) if v["guild"].is_string() => match (looked, v["offline"] == true) {
            (true, true) => (v, 0),
            (true, false) => (json!({"guild": g, "level": "none", "gone": true}), 0),
            _ => {
                let mut v = v;
                if waited {
                    v["offline"] = before["offline"].clone();
                }
                (v, tries + 1)
            }
        },
        _ if waited => (before.clone(), if looked { 0 } else { tries + 1 }),
        // The page is open: it stays, and the next page asks again. It can show what is shown once.
        _ if before["guild"] == g && blocked(before).is_none() => (before.clone(), 0),
        // Failed: nothing is shown as allowed (the server still refuses); the page offers a retry.
        _ => (json!({ "guild": g, "failed": true }), 0),
    }
}

/// The card in place of a page this person cannot open: `why` from `common::blocked`, else no access.
fn no_access(access: Access, guild: &str, why: &str, text: &'static str) -> AnyView {
    let again = move |_| access.tick.update(|n| *n += 1);
    if why == "waiting" {
        let offline = move || access.pages.with(|a| a["offline"] == true);
        return view! { <div class="card empty"><Pose pose=Brim::Waving class="pose-top" /><h2>{move || if offline() { "Brim is offline" } else { "Waiting for Brim to join" }}</h2><p>{move || if offline() { "Brim is in this server, but it does not run right now. This page opens by itself when Brim is back." } else { "After an invite this takes a few seconds. This page then opens by itself." }}</p><Working /></div> }.into_any();
    }
    if why == "gone" {
        return view! { <div class="card empty"><Pose pose=Brim::Shrug class="pose-top" /><h2>"Brim is not in this server"</h2><p>"Add Brim to the server first. If you just did, try again."</p><div class="setup-acts"><button class="ghost" on:click=again>"Try again"</button><a class="btn" href=format!("/invite?guild_id={guild}")>"Add to server"</a></div></div> }.into_any();
    }
    if why == "failed" {
        return view! { <div class="card empty"><Pose pose=Brim::Stop class="pose-top" /><h2>"Could not load your access"</h2><p>"Brim could not load what you may see on this server. Check your connection and try again."</p><button on:click=again>"Try again"</button></div> }.into_any();
    }
    view! { <div class="card empty"><Pose pose=Brim::Stop class="pose-top" /><h2>"No access"</h2><p>{text}</p></div> }.into_any()
}

/// "Module › Page" for a page in a sidebar group: ((group name, link to the group's first page this viewer
/// may open), page name).
fn module_of(
    guild: &str,
    p: &str,
    part: Option<&str>,
    visible: impl Fn(&str) -> bool,
) -> Option<((String, String), String)> {
    let key = nav_key(p);
    // A hub's part (Tickets > Panels) is a key like "tickets/publish".
    let own = part.map(|s| format!("{key}/{s}"));
    NAV.iter().find_map(|(grp, items)| {
        let (_, name) = items
            .iter()
            .find(|(k, _)| Some(*k) == own.as_deref())
            .or_else(|| items.iter().find(|(k, _)| *k == key))?;
        let first = items
            .iter()
            .find(|(k, _)| visible(k))
            .map_or(key, |(k, _)| *k);
        let href = if modules::is_module(grp) {
            format!("#/{guild}/module/{}", modules::slug(grp))
        } else {
            format!("#/{guild}/{first}")
        };
        Some(((grp.to_string(), href), name.to_string()))
    })
}

#[component]
fn Tabs(
    guild: String,
    items: &'static [(&'static str, &'static str)],
    #[prop(into)] active: Signal<String>,
) -> impl IntoView {
    let access = expect_context::<Access>();
    // A memo: the access is fetched again on every page change, and an unchanged answer must not build the row again.
    let shown = Memo::new(move |_| {
        items
            .iter()
            .filter(|(p, _)| access.of(p.split('/').next().unwrap_or(p)) != "hidden")
            .map(|(p, t)| (*p, *t, access.only(p)))
            .collect::<Vec<_>>()
    });
    view! { {move || {
        let tabs = shown.get().into_iter().map(|(p, t, only)| Tab::link(p, t, format!("#/{guild}/{p}")).read_only(only)).collect();
        view! { <PageTabs tabs active /> }
    }} }
}

#[component]
fn Bell(route: ReadSignal<Vec<String>>) -> impl IntoView {
    let rows = RwSignal::new(Vec::<Value>::new());
    let appeals = RwSignal::new(Vec::<Value>::new());
    let fetch = move || {
        spawn_local(async move {
            if let Ok(v) = api_quiet("GET", "/api/appeal/notifications", None).await {
                appeals.set(v.as_array().cloned().unwrap_or_default())
            }
        })
    };
    fetch();
    let guild = move || {
        route
            .get_untracked()
            .first()
            .cloned()
            .filter(|g| g.bytes().all(|b| b.is_ascii_digit()))
    };
    let load = move |_| {
        // Opening the bell shows the verdicts once; the next fetch no longer lists them.
        if !appeals.get_untracked().is_empty() {
            spawn_local(async move {
                let _ = api("POST", "/api/appeal/notifications", None).await;
            });
        }
        let Some(g) = guild() else { return };
        spawn_local(async move {
            if let Ok(v) = api("GET", &format!("/api/guilds/{g}/history"), None).await {
                rows.set(v.as_array().cloned().unwrap_or_default())
            }
        });
    };
    view! { <details class="ico" on:toggle=load><summary aria-label="notifications">{icons::icon("bell")}{move || (!appeals.get().is_empty()).then(|| format!(" {}", appeals.get().len()))}</summary><div>
        {move || appeals.get().into_iter().map(|a| view! { <a href=format!("#/appeal/{}", a["guild"].as_str().unwrap_or(""))>{format!("Your {} appeal #{} was {}", a["kind"].as_str().unwrap_or(""), a["id"], if a["status"] == "accepted" { "approved" } else { "denied" })}</a> }).collect_view()}
        {move || if rows.get().is_empty() { view! { <p class="muted">"No recent changes"</p> }.into_any() } else {
            let history = format!("#/{}/history", guild().unwrap_or_default());
            rows.get().into_iter().take(5).map(|r| view! { <a href=history.clone()>{r["name"].as_str().unwrap_or("").to_string()}</a> }).collect_view().into_any() }}
    </div></details> }
}

pub(crate) fn hash() -> Vec<String> {
    let h = web_sys::window()
        .unwrap()
        .location()
        .hash()
        .unwrap_or_default();
    // Page state (a filter, a tab) after "?" is not part of the route.
    h.trim_start_matches('#')
        .split('?')
        .next()
        .unwrap_or_default()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// The open "Diff vs current" box: the version, the current version and its lines (None while they load).
type DiffBox = Option<(i64, i64, Option<Result<Vec<histdiff::Line>, String>>)>;

#[component]
fn History(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    // The "Diff vs current" box: open, and its text (None while it loads).
    // `Some` while the box is open; the memo keeps the last one for the fade-out.
    let diff = RwSignal::new(None::<(i64, i64, Option<Result<Vec<histdiff::Line>, String>>)>);
    // The schema (labels) and the channel and role names, fetched once on the first diff that needs them.
    let (schema, dc) = (
        StoredValue::new(None::<Value>),
        StoredValue::new(None::<Value>),
    );
    let diff_shown =
        Memo::new(move |prev: Option<&DiffBox>| diff.get().or(prev.cloned().flatten()));
    // Counts the opens, so a slow answer to an earlier click cannot fill a later one.
    let diff_seq = StoredValue::new(0u32);
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    // The current version and its name, from the newest page: the rows show one page.
    let version = RwSignal::new(0i64);
    let current = RwSignal::new(String::new());
    let (page, action_page) = (RwSignal::new(0i64), RwSignal::new(0i64));
    let base = StoredValue::new(format!("/api/guilds/{guild}/history"));
    // The version the Roll back box is open for.
    let roll = RwSignal::new(None::<i64>);
    let access = expect_context::<Access>();
    let msg = Msg::default();
    let load = {
        let g = StoredValue::new(guild.clone());
        move || {
            let at = page.get_untracked();
            spawn_local(async move {
                let g = g.get_value();
                match api("GET", &format!("{}?page={at}", base.get_value()), None).await {
                    Ok(v) => {
                        let ids = v
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|r| r["changed_by"].as_str().unwrap_or_default().to_string())
                            .collect();
                        records::learn_names(g.clone(), ids, names).await;
                        // A slow answer for a page that was left is dropped.
                        if version.is_disposed() || page.get_untracked() != at {
                            return;
                        }
                        if at == 0 {
                            version.set(v[0]["version"].as_i64().unwrap_or(0));
                            current.set(v[0]["name"].as_str().unwrap_or_default().to_string());
                        }
                        set_rows.set(v.as_array().cloned().unwrap_or_default());
                    }
                    Err(e) if !version.is_disposed() => {
                        msg.err(format!("The history could not be loaded: {e}"))
                    }
                    Err(_) => {}
                }
            })
        }
    };
    load();
    let reads = RwSignal::new(Vec::<Value>::new());
    {
        let g = guild.clone();
        spawn_local(async move {
            if let Ok(v) = api("GET", &format!("/api/guilds/{g}/mcp-reads"), None).await {
                if !reads.is_disposed() {
                    reads.set(v.as_array().cloned().unwrap_or_default());
                }
            }
        });
    }
    // The changes that made no settings version, with the names of the members in them.
    let actions = RwSignal::new(Vec::<Value>::new());
    let load_actions = {
        let g = StoredValue::new(guild.clone());
        move || {
            let at = action_page.get_untracked();
            spawn_local(async move {
            let g = g.get_value();
            match api("GET", &format!("{}/actions?page={at}", base.get_value()), None).await {
                Ok(v) => {
                    let mut ids = lockdown::members_in(&v);
                    let rows = v.as_array().cloned().unwrap_or_default();
                    ids.extend(rows.iter().filter_map(|r| r["by"].as_str().map(String::from)));
                    records::learn_names(g, ids, names).await;
                    if !actions.is_disposed() && action_page.get_untracked() == at {
                        actions.set(rows);
                    }
                }
                Err(e) if !actions.is_disposed() => {
                    msg.err(format!("The other changes could not be loaded: {e}"))
                }
                Err(_) => {}
            }
            })
        }
    };
    load_actions();
    let (g1, layout_guild) = (guild.clone(), guild);
    view! {
        <recovery::RecoveryLinks guild=layout_guild.clone() here="history" />
        <rollback::RollbackBox guild=layout_guild.clone() version rows open=roll done=Callback::new(move |_| { page.set(0); load() }) />
        <div class="stack caselist"><For each=move || rows.get() key=|r| r["version"].as_i64() let:r>
            {
                let v = r["version"].as_i64().unwrap_or(0);
                let by = r["changed_by"].as_str().unwrap_or("?").to_string();
                let g1 = g1.clone();
                view! {
                    <div class="card bl"><div class="row">
                        <div class="grow"><b>{r["name"].as_str().unwrap_or("").to_string()}</b>
                        <div class="muted small">"by "{records::who(names, by)}<span class="nowrap">" at "{datareq::when(&r["at"])}</span></div>
                        {r["lines"].as_str().map(|t| view! { <div class="muted small">{t.to_string()}</div> })}</div>
                        <div class="row">
                        <button class="ghost" on:click=move |_| { let g = g1.clone(); let cur = version.get_untracked(); diff.set(Some((v, cur, None))); diff_seq.update_value(|n| *n += 1); let id = diff_seq.get_value(); spawn_local(async move {
                            let r = match api("GET", &format!("/api/guilds/{g}/history/{v}/{cur}"), None).await {
                                Ok(d) => {
                                    if schema.try_get_value().flatten().is_none() {
                                        if let Ok(s) = api("GET", &format!("/api/guilds/{g}/schema"), None).await { schema.try_set_value(Some(s)); }
                                    }
                                    let sc = schema.try_get_value().flatten().unwrap_or_default();
                                    if dc.try_get_value().flatten().is_none() && histdiff::needs_names(&d, &sc) {
                                        if let Ok(x) = api("GET", &format!("/api/guilds/{g}/discord"), None).await { dc.try_set_value(Some(x)); }
                                    }
                                    Ok(histdiff::lines(&d, &sc, &dc.try_get_value().flatten().unwrap_or_default()))
                                }
                                Err(e) => Err(format!("The changes could not be loaded: {e}")),
                            };
                            if !diff.is_disposed() && diff_seq.get_value() == id && diff.get_untracked().is_some() { diff.set(Some((v, cur, Some(r)))) }
                        }) }>"Diff vs current"</button>
                        <button disabled=move || access.rank() < 3 title=move || if access.rank() < 3 { "Only Trusted Admins and owners can roll back" } else { "" } on:click=move |_| roll.set(Some(v))>"Roll back"</button>
                        </div>
                    </div></div>
                }
            }
        </For></div>
        {records::pager(page, move || rows.get().len(), load)}
        <Toast msg />
        <Fade when=Signal::derive(move || diff.get().is_some())>{move || diff_shown.get().map(|(v, _, body)| {
            view! { <crate::common::Modal label="Diff vs current" close=Callback::new(move |_| { diff.set(None) })><div class="card">
                <b>{format!("Diff of {} vs current", rows.with(|r| version_name(r, v)))}</b>
                {match body {
                    None => view! { <p><Working /></p> }.into_any(),
                    Some(Ok(l)) if l.is_empty() => view! { <p class="muted">"No differences."</p> }.into_any(),
                    Some(Ok(l)) => {
                        let (was, now) = rows.with(|r| (version_name(r, v), format!("Current ({})", current.get())));
                        view! { <table class="data diffs"><thead><tr><th>"Setting"</th><th>{was.clone()}</th><th>{now.clone()}</th></tr></thead><tbody>
                            {l.into_iter().map(|l| view! { <tr><td><b>{l.what}</b></td><td class="err" data-label=was.clone()>{l.old}</td><td class="ok" data-label=now.clone()>{l.new}</td></tr> }).collect_view()}
                        </tbody></table> }.into_any()
                    }
                    Some(Err(e)) => view! { <p class="err">{e}</p> }.into_any(),
                }}
                <div class="row"><button class="ghost" on:click=move |_| diff.set(None)>"Close"</button></div>
            </div></crate::common::Modal> }
        })}</Fade>
        <layout::LayoutVersions guild=layout_guild />
        // A viewer does not see who changed what, as in the versions above.
        {move || (access.rank() > 1).then(|| view! {
            <h3>"Other changes"</h3>
            <p class="muted">"Changes that are not settings, such as feeds, forms, giveaways and backups. Settings changes older than the versions above are here too. Kept 90 days, and cannot be rolled back here."</p>
            {move || actions.get().is_empty().then(|| view! { <p class="muted">"No other changes yet."</p> })}
            <div class="stack caselist actionlist"><For each=move || actions.get() key=|r| r["id"].as_i64() let:r>
                {
                    let text = r["text"].as_str().unwrap_or("").to_string();
                    let by = r["by"].as_str().map(String::from);
                    view! {
                        <div class="card bl">
                            <div>{move || lockdown::named(&text, &names.with(|n| json!({"members": n.iter().filter(|(_, name)| !name.is_empty()).map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>()})))}</div>
                            <div class="muted small">"by "{match by { Some(id) => records::who(names, id).into_any(), None => view! { <b>"Brim"</b> }.into_any() }}<span class="nowrap">" at "{datareq::when(&r["at"])}</span></div>
                        </div>
                    }
                }
            </For></div>
            {records::pager(action_page, move || actions.get().len(), load_actions)}
        })}
        <h3>"AI reads (MCP)"</h3>
        <p class="muted">"Each time an AI client read this server's data through Brim's MCP server. Newest 100, kept 90 days."</p>
        {move || reads.get().is_empty().then(|| view! { <p class="muted">"No AI reads of this server."</p> })}
        <div class="stack caselist"><For each=move || reads.get() key=|r| r.to_string() let:r>
            <div class="card bl">
                <b>{r["tool"].as_str().unwrap_or("").to_string()}</b>
                <div class="muted small">{format!("by {} at {}", r["via"].as_str().unwrap_or("?"), datareq::when(&r["at"]))}</div>
            </div>
        </For></div>
    }
}

/// Closes every open dropdown (header menus and row ⋮ menus), except the one whose button `click`
/// hit (the browser toggles that). A click inside an open menu's list is outside its button, so a
/// list must stop its own clicks (Channel Setup) or close itself after a choice (Feeds).
fn close_menus(click: Option<web_sys::EventTarget>) {
    use wasm_bindgen::JsCast;
    let doc = web_sys::window().unwrap().document().unwrap();
    let Ok(open) = doc.query_selector_all("header details[open], details.rowmenu[open]") else {
        return;
    };
    let hit = click.and_then(|t| t.dyn_into::<web_sys::Node>().ok());
    for i in 0..open.length() {
        let Some(d) = open
            .item(i)
            .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
        else {
            continue;
        };
        let on_button = d
            .query_selector("summary")
            .ok()
            .flatten()
            .is_some_and(|s| s.contains(hit.as_ref()));
        if !on_button {
            let _ = d.remove_attribute("open");
        }
    }
}

#[component]
fn App() -> impl IntoView {
    let (route, set_route) = signal(hash());
    let (me, set_me) = signal(None::<Value>);
    window_event_listener(leptos::ev::hashchange, move |e| {
        let next = hash();
        // A new page (server or page part changed) starts at the top; tab switches keep the scroll.
        // Tickets keeps its parts mounted, so a switch between its tabs loses no edits and does not ask.
        let keeps = route.with_untracked(|r| {
            r.get(1).is_some_and(|p| p == "tickets") && body_of(r) == body_of(&next)
        });
        if !keeps && guard::hold(&e) {
            return;
        }
        if !route.get_untracked().iter().take(2).eq(next.iter().take(2)) {
            web_sys::window().unwrap().scroll_to_with_x_and_y(0.0, 0.0)
        }
        if me.with_untracked(Option::is_some) && route.with_untracked(|r| *r != next) {
            pageload::begin(&next);
        }
        set_route.set(next)
    });
    let (enrolled, set_enrolled) = signal(false);
    let (guilds, set_guilds) = signal(Vec::<Value>::new());
    // Servers the bot is not in yet but the person may add it to (the Servers page only).
    let (addable, set_addable) = signal(Vec::<Value>::new());
    provide_context(guilds);
    provide_context(me);
    let search = Search {
        q: RwSignal::new(String::new()),
        index: RwSignal::new(vec![]),
    };
    provide_context(search);
    // Per-page access from the server, refetched on every page change and after a permit save.
    let access = Access {
        pages: RwSignal::new(Value::Null),
        tick: RwSignal::new(0),
    };
    provide_context(access);
    let cfg = modules::Cfg::new();
    provide_context(cfg);
    // Newest config request and its server: an older answer or another server's must not show.
    let cfg_seq = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let cfg_guild = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let pages = StoredValue::new(
        TOP.iter()
            .chain(NAV.iter().flat_map(|(_, i)| i.iter()))
            .map(|(k, t)| (*k, t.to_string()))
            .chain(tab_pages())
            .collect::<Vec<_>>(),
    );
    let guild = Signal::derive(move || {
        route
            .get()
            .first()
            .cloned()
            .filter(|g| g.bytes().all(|b| b.is_ascii_digit()))
    });
    // The server the user last opened, so pages without a server (Update, Commands) can mark it in the menu.
    let storage = || web_sys::window().and_then(|w| w.local_storage().ok().flatten());
    let stored_last = move || {
        let g = storage().and_then(|s| s.get_item(LAST_GUILD).ok().flatten());
        // It goes into a request path, like the routed server.
        g.filter(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit()))
    };
    let page_tick = RwSignal::new(0u32);
    // How many times the open server's access was asked for while Brim was not in it yet.
    let join_tries = StoredValue::new(0u32);
    Effect::new(move |_| {
        access.tick.track();
        route.track();
        let routed = guild.get();
        // A page without a server (Commands) shows the last server's access. After a reload
        // nothing has fetched it yet, so it is fetched here, once, for a logged-in user.
        let unknown =
            move || me.with(Option::is_some) && access.pages.with_untracked(Value::is_null);
        let Some(g) = routed
            .clone()
            .or_else(|| unknown().then(stored_last).flatten())
        else {
            return;
        };
        let g2 = g.clone();
        let was_waiting = access
            .pages
            .with_untracked(|a| a["waiting"] == true && a["guild"] == g.as_str());
        if !was_waiting {
            join_tries.set_value(0);
        }
        let look = if join_tries.get_value() >= JOIN_TRIES { "?look=true" } else { "" };
        let (seq, n) = (cfg_seq.clone(), cfg_seq.get() + 1);
        let seq2 = seq.clone();
        seq.set(n);
        if *cfg_guild.borrow() != g {
            cfg.0.set(Value::Null);
            *cfg_guild.borrow_mut() = g.clone();
        }
        spawn_local(async move {
            let got = api_quiet("GET", &format!("/api/guilds/{g}/access{look}"), None).await.ok();
            // A late answer for a server the user already left must not overwrite the new one; on a
            // page without a server only the last server's answer counts.
            let Some(now) = guild.try_get_untracked() else {
                return;
            };
            // The same for an answer to an older request: the newer one has its own.
            if now.or_else(stored_last).as_deref() != Some(g.as_str()) || seq2.get() != n {
                return;
            }
            let (v, tries) = access
                .pages
                .with_untracked(|a| joining(got, a, &g, join_tries.get_value()));
            join_tries.set_value(tries);
            if v["waiting"] == true {
                let ask = move || {
                    if seq2.get() == n {
                        access.tick.update(|t| *t += 1);
                    }
                };
                // replay: none, the card of the wait stays as it is
                set_timeout(ask, JOIN_WAIT);
            } else if was_waiting && blocked(&v).is_none() {
                // Brim is in: the page opens from the start, with the settings it could not read before.
                access.pages.set(Value::Null);
                cfg.0.set(Value::Null);
                pageload::begin(&route.get_untracked());
                page_tick.update(|t| *t += 1);
                access.tick.update(|t| *t += 1);
                return;
            }
            access.pages.set(v);
        });
        // The settings have no answer before Brim is in.
        if routed.is_none() || (was_waiting && !cfg.0.with_untracked(Value::is_null)) {
            return;
        }
        // Module on/off state for the sidebar and module pages; a failure just shows no state.
        spawn_local(async move {
            let (g, v) = (
                g2.clone(),
                api_quiet("GET", &format!("/api/guilds/{g2}/config"), None)
                    .await
                    // Not null: the page waits while the config is null, and a failure must not keep it waiting.
                    .unwrap_or_else(|_| serde_json::json!({ "failed": true })),
            );
            if seq.get() == n && guild.try_get_untracked().flatten().as_deref() == Some(g.as_str())
            {
                cfg.0.set(v);
            }
        });
    });
    // The open page's access as one value. The access is fetched again on every page change; an
    // unchanged answer must not rebuild the page (that loaded its settings twice), and another
    // server's answer must not show while this one's is still on its way.
    // What the router builds, from the address: a tab click changes only the parts it must (see the page arm below).
    let frame_key = Memo::new(move |_| route.with(|r| frame_of(r)));
    // Every page opens the same way: hidden behind its outlines until all its parts are there (`pageload`). The page
    // head, and a page that is there at once, comes in from the side of its menu item: from below for an item below the
    // one open before, from above for one above (`motion::enter`). A first page, a page of another server and a tab
    // change do not move.
    let main_ref = NodeRef::<leptos::html::Main>::new();
    let last_item = StoredValue::new(None::<(String, usize)>);
    let last_frame = StoredValue::new(Vec::<String>::new());
    Effect::new(move |_| {
        route.track();
        page_tick.track();
        let Some(main) = main_ref.get() else { return };
        let (g, frame) = (guild.get_untracked(), frame_key.get_untracked());
        pageload::hide(&main, move || {
            let now = g.zip(motion::open_item());
            let before = last_item.try_update_value(|l| std::mem::replace(l, now.clone()))?;
            let was = last_frame.try_update_value(|f| std::mem::replace(f, frame.clone()))?;
            if was == frame {
                return None; // a tab of the same page
            }
            motion::menu_side(
                before.as_ref().map(|(g, i)| (g.as_str(), *i)),
                now.as_ref().map(|(g, i)| (g.as_str(), *i)),
            )
        });
    });
    // The first page of a server is built before the access answer is in. A placeholder keeps it hidden until then:
    // Home and Commands showed cards and buttons that the answer then took away.
    let access_in = Memo::new(move |_| match guild.get() {
        Some(g) => access.pages.with(|a| a["guild"].as_str() == Some(g.as_str())) && !cfg.0.with(Value::is_null),
        None => route.with(|r| r.first().is_none_or(|p| p != "commands")) || !access.pages.with(Value::is_null) || stored_last().is_none(),
    });
    let body_key = Memo::new(move |_| route.with(|r| body_of(r)));
    let top_key = Memo::new(move |_| {
        route.with(|r| {
            (
                r.get(1).cloned().unwrap_or_default(),
                r.get(2..).map(<[String]>::to_vec).unwrap_or_default(),
            )
        })
    });
    let page_access = Memo::new(move |_| {
        let r = route.get();
        match (r.first(), r.get(1)) {
            (Some(g), Some(p))
                if access
                    .pages
                    .with(|a| a["guild"].as_str() == Some(g.as_str())) =>
            {
                // Each kind apart from "hidden", so a retry that changes the kind rebuilds the card.
                if let Some(why) = access.pages.with(blocked) {
                    why.to_string()
                } else if cfg.0.with(Value::is_null) || !limits_loaded() {
                    // The page waits for the server config and the list limits too: a line that reads the config (the
                    // On/Off line of a module, the "is off" banner) or a list counter came after the page showed and
                    // pushed the page down or aside.
                    "loading".to_string()
                } else {
                    access.of(p)
                }
            }
            (Some(g), Some(_)) if g.bytes().all(|b| b.is_ascii_digit()) => "loading".to_string(),
            (_, Some(p)) => access.of(p),
            _ => String::new(),
        }
    });
    // Only a change between "may open" and loading, hidden or blocked builds the whole page again.
    let page_gate = Memo::new(move |_| {
        Some(page_access.get())
            .filter(|a| !matches!(a.as_str(), "full" | "read"))
            .unwrap_or_default()
    });
    // Home of a server with no level, or whose access is blocked. A memo, so an unchanged answer does not
    // rebuild the page. It holds the kind, so a retry that changes the kind rebuilds the card.
    let home_blocked = Memo::new(move |_| {
        let r = route.get();
        access.pages.with(|a| {
            (r.len() == 1
                && a["guild"].as_str() == r.first().map(String::as_str)
                && (a["level"] == "none" || blocked(a).is_some()))
            .then(|| blocked(a).unwrap_or("hidden"))
        })
    });
    // 2FA on request, for protected changes made in Discord (the bot checks this step-up).
    let two_fa = step_up();
    // The sidebar module switch: its toast and busy flag outlive the nav, which is rebuilt when the config changes.
    let (switch_msg, switch_busy) = (Msg::default(), RwSignal::new(false));
    provide_context(Kept(switch_msg));
    let old_msg = old_toast();
    let (last, set_last) = signal(stored_last());
    Effect::new(move |_| {
        if let Some(g) = guild.get() {
            // Only for a person who is logged in: the address still names the server after a logout.
            if let Some(s) = storage().filter(|_| me.with(Option::is_some)) {
                let _ = s.set_item(LAST_GUILD, &g);
            }
            set_last.set(Some(g));
        }
    });
    let server_list = move || {
        let cur = last.get();
        view! {
            <a href="#/">"Servers"</a>
            {guilds.get().into_iter().map(|x| {
                let id = x["id"].as_str().unwrap_or("").to_string();
                let name = x["name"].as_str().unwrap_or("").to_string();
                let icon = match x["icon"].as_str() {
                    Some(i) => view! { <img src=format!("https://cdn.discordapp.com/icons/{id}/{i}.png?size=64") alt="" /> }.into_any(),
                    None => view! { <i>{name.chars().next().unwrap_or('?').to_string()}</i> }.into_any(),
                };
                view! { <a class="gl" class:on=cur.as_deref() == Some(id.as_str()) href=format!("#/{id}")>{icon}<span>{name}</span></a> }
            }).collect_view()}
        }
    };
    let (nav_open, set_nav_open) = signal(false);
    window_event_listener(leptos::ev::keydown, move |e| {
        if e.key() == "Escape" {
            set_nav_open.set(false);
            close_menus(None)
        }
    });
    // A dropdown is a <details>: it stays open until closed, also across a page change.
    window_event_listener(leptos::ev::click, |e| close_menus(e.target()));
    window_event_listener(leptos::ev::hashchange, |_| close_menus(None));
    let (filter, set_filter) = signal(String::new());
    let (guilds_note, set_guilds_note) = signal(String::new());
    // True until the first answer of the list; its own flag, not a text.
    let guilds_loading = RwSignal::new(true);
    let load_guilds = move || async move {
        let answer = api_quiet("GET", "/api/guilds", None).await;
        guilds_loading.try_set(false);
        match answer {
            Ok(g) => {
                let (more, list): (Vec<Value>, Vec<Value>) = g
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .partition(|x| x["addable"] == true);
                // Only servers to add: the cards say so, not the "no servers you can manage" help.
                let none = list.is_empty() && more.is_empty();
                set_addable.set(more);
                set_guilds_note.set(if none {
                    NO_SERVERS.into()
                } else {
                    String::new()
                });
                set_guilds.set(list);
            }
            // "login required" (Discord refused the login) never lands here: `api` sends a 401 to sign-in.
            Err(e) => set_guilds_note.set(format!("Could not load servers: {e}")),
        }
    };
    // A server that is open but not in the list (Brim just joined it): the list again, once, for its name.
    let listed = StoredValue::new(String::new());
    Effect::new(move |_| {
        let Some(g) = guild.get() else { return };
        let open = access.pages.with(|a| {
            a["guild"] == g.as_str() && a["level"].as_str().is_some_and(|l| l != "none")
        });
        let known = || guilds.with_untracked(|l| l.iter().any(|x| x["id"] == g.as_str()));
        if open && !guilds_loading.get() && !known() && listed.get_value() != g {
            listed.set_value(g);
            spawn_local(load_guilds());
        }
    });
    // Refresh: the server list (name, icon) again, and the open page built anew so it fetches its
    // data again. Before, it fetched only the server list, so nothing on the page changed.
    let refreshing = RwSignal::new(false);
    let refresh = move || {
        let go = move || {
            refreshing.set(true);
            spawn_local(async move {
                load_guilds().await;
                let note = guilds_note.get_untracked();
                if note.starts_with("Could not") {
                    switch_msg.err(note);
                }
                match main_ref.get_untracked() {
                    Some(main) => pageload::begin_again(&main, &route.get_untracked()),
                    None => pageload::begin(&route.get_untracked()),
                }
                common::forget_old(true);
                page_tick.update(|n| *n += 1);
                refreshing.set(false);
            })
        };
        // A save bar shows unsaved edits; building the page anew would drop them. A bar inside `.out` is
        // fading away after Save or Cancel.
        let unsaved = document()
            .query_selector("main :not(.out) > .bar")
            .ok()
            .flatten()
            .is_some();
        if unsaved {
            ask(
                Ask::new("Refresh without saving?")
                    .text("The changes since the last save are lost.")
                    .yes("Refresh")
                    .danger(),
                move |_| go(),
            );
        } else {
            go();
        }
    };
    // The server under the logo: in the sidebar, and on phones in a line under the header.
    let srv_row = move |g: String| {
        let gi = guilds.get().into_iter().find(|x| x["id"] == g.as_str());
        let name = gi
            .as_ref()
            .and_then(|x| x["name"].as_str())
            .unwrap_or("Server")
            .to_string();
        let icon = match gi.as_ref().and_then(|x| x["icon"].as_str()) {
            Some(i) => view! { <img src=format!("https://cdn.discordapp.com/icons/{g}/{i}.png?size=64") alt="" loading="lazy" decoding="async" /> }.into_any(),
            None => view! { <i>{name.chars().next().unwrap_or('?').to_string()}</i> }.into_any(),
        };
        // The button sits next to the link, not inside it: a button inside a link is invalid HTML.
        view! { <div class="srv-row"><a class="srv" href="#/" title="Switch server">{icon}<span>{name}</span></a><button class="ghost refresh ib" title="Refresh the server and this page" aria-label="refresh the server and this page" disabled=move || refreshing.get() on:click=move |_| refresh()>{icons::icon("refresh")}</button></div> }
    };
    // Nothing is drawn until /api/me answers: the landing page drawn first showed for a moment
    // after every login before the app replaced it.
    let (checked, me_err) = (RwSignal::new(false), RwSignal::new(None::<String>));
    spawn_local(async move {
        let r = api_quiet("GET", "/api/me", None).await;
        // `me` first: the landing page must not show between the two sets.
        let ok = r.is_ok();
        match r {
            Ok(v) => {
                signed_in(&v);
                set_enrolled.set(v["totp_enrolled"].as_bool().unwrap_or(false));
                pageload::begin(&hash());
                set_me.set(Some(v));
            }
            // Only "not signed in" is the landing page; a failed server is said as it is.
            Err(e) if e != "login required" => me_err.set(Some(e)),
            Err(_) => {}
        }
        checked.set(true);
        if ok {
            load_guilds().await;
        }
    });
    // The header logo opens the public front page, also when signed in.
    let front = move || route.get().first().is_some_and(|a| a == "front");
    // The servers list and the public appeal page have no menu to open.
    let bare = move || {
        route
            .get()
            .first()
            .is_none_or(|a| ["appeal", "form", "my-forms"].contains(&a.as_str()))
    };
    // The setup wizard has the whole page: no side menu, search or header links.
    let focus = move || route.get().get(1).is_some_and(|p| p == "wizard") && !bare();
    let plain = move || bare() || focus();
    view! {
        <Show when=move || me.get().is_some() && !front() fallback=move || if !checked.get() { view! { <main class="boot"><Working /></main> }.into_any() } else if let Some(e) = me_err.get() { view! { <main><div class="card empty"><h2>"Brim could not load your sign-in"</h2><p>{e}</p><button on:click=|_| { let _ = web_sys::window().unwrap().location().reload(); }>"Try again"</button></div></main> }.into_any() } else if route.get().first().is_some_and(|a| a == "commands") { view! { <main><Commands /></main> }.into_any() } else if let Some(doc) = route.get().first().and_then(|a| legal_doc(a)) { view! { <main><legal::Legal doc /></main> }.into_any() } else { view! { <landing::Landing signed_in=me.get().is_some() /> }.into_any() }>
            <header>
                <button class="ghost menu-btn ib" class:hide=plain aria-label="menu" aria-expanded=move || nav_open.get().to_string() on:click=move |_| set_nav_open.update(|o| *o = !*o)>{icons::icon("menu")}</button>
                <a class="logo" href="#/front" aria-label="Brim front page"><img src="/logo.svg" alt="" width="32" height="32" /><span>"Brim"</span></a>{move || focus().then(|| { let name = guild.get().and_then(|g| guilds.get().into_iter().find(|x| x["id"] == g.as_str())).and_then(|x| x["name"].as_str().map(String::from)); view! { <span class="muted setup-server">{name}</span> } })}<Show when=move || guild.get().is_some() && !focus()><SearchBox guild pages=pages.get_value() /></Show><span class="sp"></span>
                <a class="ghost" class:hide=focus href="#/commands">"Commands"</a>
                <Show when=move || me.get().is_some_and(|m| m["bot_owner"] == true) && !focus()><a class="ghost" href="#/update">"Update"</a></Show>
                {move || focus().then(|| { let g = guild.get().unwrap_or_default(); view! { <a class="ghost setup-close" href=format!("#/{g}")>"Close setup"</a> } })}
                <Bell route />
                <details class="menu">
                    <summary aria-label="account menu">{move || me.get().and_then(|m| m["username"].as_str().and_then(|u| u.chars().next()).map(|c| c.to_uppercase().to_string())).unwrap_or_default()}</summary>
                    <div><a href="#/">"Servers"</a><a class="m-only" href="#/commands">"Commands"</a><Show when=move || me.get().is_some_and(|m| m["bot_owner"] == true)><a class="m-only" href="#/update">"Update"</a><a href="#/mcp-tokens">"MCP tokens"</a><a href="#/bot-stats">"Bot statistics"</a><a href="#/raiders">"Raider List review"</a><a href="#/data-requests">"Data requests"</a><a href="#/secure-account">"Secure my account"</a></Show><a href="#/raider-appeal">"Raider List status"</a><a href="#/my-forms">"Forms while banned"</a><button title="Lets you make protected changes in Discord for 10 minutes" on:click=move |_| two_fa.set(true)>"Confirm 2FA"</button><motion::MotionPick /><button on:click=move |_| spawn_local(async { let _ = api("POST", "/auth/logout", None).await; signed_out(); web_sys::window().unwrap().location().reload().ok(); })>"Logout"</button><button on:click=move |_| ask(Ask::new("Log out everywhere?").text("This ends your Brim logins on every device, this one too.").yes("Log out everywhere"), |_| spawn_local(async { let _ = api("POST", "/auth/logout-all", None).await; signed_out(); web_sys::window().unwrap().location().reload().ok(); }))>"Log out everywhere"</button></div>
                </details>
            </header>
            <Toast msg=switch_msg /><div class="oldread"><Toast msg=old_msg /></div><StepUp enrolled /><Dialog /><RescuePrompt guild page=Signal::derive(move || route.get().get(1).cloned()) />
            {move || guild.get().filter(|_| !route.get().is_empty() && !focus()).map(|g| view! { <div class="m-srv">{srv_row(g)}</div> })}
            <div class="shell">
                <Show when=move || nav_open.get()><div class="scrim" on:click=move |_| set_nav_open.set(false)></div></Show>
                <nav class:open=move || nav_open.get() class:hide=plain on:click=move |_| set_nav_open.set(false)>
                    {move || match route.get().first() {
                        None => ().into_any(),
                        Some(a) if ["commands", "update", "ui", "mcp-tokens", "raiders", "raider-appeal", "data-requests", "secure-account", "bot-stats", "privacy", "terms"].contains(&a.as_str()) => server_list().into_any(),
                        Some(a) if ["appeal", "form", "my-forms"].contains(&a.as_str()) => ().into_any(),
                        Some(g) => {
                            let g = g.clone();
                            let page = route.get().get(1).cloned().unwrap_or_default();
                            let hits = search::counts(search);
                            let open = if page == "module" { route.get().get(2).and_then(|s| modules::group_by_slug(s)) } else if modules::MODULE_ORDER.contains(&nav_key(&page)) { None } else { modules::group_of(&page).filter(|g| modules::is_module(g)) };
                            // Every module row with a single on/off shows its switch, open or not (owner decision 2026-11-21).
                            let switch = { let g = g.clone(); std::sync::Arc::new(move |entry: &str| modules::switch_of(entry).and_then(|(sec, key)| modules::switch_on(&cfg.0.get(), sec, key).map(|on| view! { <modules::ModuleSwitch guild=g.clone() section=sec key group=modules::label(entry) on msg=switch_msg need=two_fa busy=switch_busy /> }))) };
                            let link = { let (g, page, hits, switch) = (g.clone(), page.clone(), hits.clone(), switch.clone()); std::sync::Arc::new(move |p: &str, t: &str| { if access.of(p) == "hidden" { return ().into_any(); } let n: usize = hits.iter().filter(|(k, _)| *k == p || k.starts_with(&format!("{p}/"))).map(|(_, n)| n).sum(); let on = nav_key(&page) == p; let only = access.only(p); view! { <a class:on=on class:ro=only.is_some() title=only href=format!("#/{g}/{p}")>{icons::icon(page_icon(p))}<span>{t.to_string()}</span>{switch(p)}{(n > 0).then(|| view! { <span class="chip hits">{n}</span> })}</a> }.into_any() }) };
                            // A sidebar group opens its own page with a row per part.
                            let group = { let (g, hits, link, switch) = (g.clone(), hits.clone(), link.clone(), switch.clone()); std::sync::Arc::new(move |entry: &str| match NAV.iter().find(|(grp, _)| *grp == entry) {
                                None => link(entry, &modules::label(entry)),
                                Some((grp, items)) => {
                                    if items.iter().all(|(p, _)| access.of(p) == "hidden") { return ().into_any(); }
                                    let n: usize = hits.iter().filter(|(k, _)| items.iter().any(|(p, _)| k == p || k.starts_with(&format!("{p}/")))).map(|(_, n)| n).sum();
                                    let is_open = open == Some(*grp);
                                    view! { <a class:on=is_open href=format!("#/{g}/module/{}", modules::slug(grp))>{icons::icon(page_icon(grp))}<span>{*grp}</span>{switch(grp)}{(n > 0).then(|| view! { <span class="chip hits">{n}</span> })}</a> }.into_any()
                                }
                            }) };
                            let tools: Vec<(&str, &str)> = NAV.iter().filter(|(grp, _)| modules::GENERAL_GROUPS.contains(grp)).flat_map(|(_, items)| items.iter().copied()).collect();
                            // The section that holds the open page opens (`NavSection`).
                            let at = |e: &str| open == Some(e) || nav_key(&page) == e;
                            let general_here = page.is_empty() || TOP.iter().any(|(p, _)| at(p));
                            let modules_here = modules::MODULE_ORDER.iter().any(|e| at(e));
                            let tools_here = modules::TOOL_GROUPS.iter().any(|e| at(e)) || tools.iter().any(|(p, _)| at(p));
                            let general = { let (g, link) = (g.clone(), link.clone()); move || view! {
                                <a class:on=page.is_empty() href=format!("#/{g}")>{icons::icon("dashboard")}<span>"Home"</span></a>
                                {TOP.iter().filter(|(p, _)| !modules::MODULE_ORDER.contains(p)).map(|(p, t)| link(p, t)).collect_view()}
                            } };
                            let mods = { let group = group.clone(); move || modules::MODULE_ORDER.iter().map(|entry| group(entry)).collect_view() };
                            let tool_rows = move || view! {
                                {modules::TOOL_GROUPS.iter().map(|entry| group(entry)).collect_view()}
                                {tools.iter().map(|(p, t)| link(p, t)).collect_view()}
                            };
                            view! {
                                {srv_row(g.clone())}
                                <NavSection name="General" here=general_here>{general.clone()}</NavSection>
                                <NavSection name="Modules" here=modules_here>{mods.clone()}</NavSection>
                                <NavSection name="Tools" here=tools_here>{tool_rows.clone()}</NavSection>
                            }.into_any()
                        }
                    }}
                    <Show when=move || !route.get().is_empty()><Pose pose=Brim::Peeking class="peek" /></Show>
                </nav>
                <main node_ref=main_ref>
                    <div class="outlines" aria-hidden="true"></div>
                    {move || { page_tick.track(); match frame_key.get().as_slice() {
                        [] => view! {
                            <Head guild=String::new() page="Brim".into() big="Servers".into() />
                            <div class="row"><input placeholder="Search by name or ID" aria-label="filter servers" prop:value=filter on:input=move |e| set_filter.set(event_target_value(&e)) /><LostControl /><button class="ghost" on:click=move |_| { guilds_loading.set(true); spawn_local(load_guilds()) }>"Refresh servers"</button></div>
                            {move || if guilds_note.get() == NO_SERVERS { view! { <div class="card empty">
                                <Pose pose=Brim::Waving class="pose-top" />
                                <h2>"No servers you can manage."</h2>
                                <ol>
                                    <li>"To manage a server you need to be either:"<ul>
                                        <li>"The "<b>"physical"</b>" server owner (the one with the crown)."</li>
                                        <li>"An "<b>"Extra Owner"</b>" (added by the server owner in Permits)."</li>
                                        <li>"A "<b>"Trusted Admin"</b>" (added by the server owner in Permits)."</li>
                                        <li>"A member whose permit can view the dashboard."</li></ul></li>
                                    <li>"Is the server freshly made, or Brim just added? "<button class="go" on:click=move |_| { guilds_loading.set(true); spawn_local(load_guilds()) }>"Refresh"</button></li>
                                </ol></div> }.into_any() } else if guilds_loading.get() { view! { <p><Working /></p> }.into_any() } else { view! { <p class="muted">{guilds_note.get()}</p> }.into_any() }}
                            {move || {
                                let f = filter.get().to_lowercase();
                                let hit = move |g: &Value| g["name"].as_str().unwrap_or("").to_lowercase().contains(&f) || g["id"].as_str().unwrap_or("").contains(&f);
                                let card = |g: &Value| {
                                    let id = g["id"].as_str().unwrap_or("").to_string();
                                    let name = g["name"].as_str().unwrap_or("").to_string();
                                    // Discord's own sizes: banner 16:9 (480 wide), icon 128 shown at 64.
                                    let banner = g["banner"].as_str().map(|b| format!("https://cdn.discordapp.com/banners/{id}/{b}.png?size=512"));
                                    let icon = match g["icon"].as_str() {
                                        Some(i) => view! { <img class="gicon" src=format!("https://cdn.discordapp.com/icons/{id}/{i}.png?size=128") alt="" loading="lazy" decoding="async" /> }.into_any(),
                                        None => view! { <i class="gicon">{name.chars().next().unwrap_or('?').to_string()}</i> }.into_any(),
                                    };
                                    // No banner (most servers have none): the icon, enlarged and dimmed, so the card still looks like the server.
                                    let banner = match (banner, g["icon"].as_str()) {
                                        (Some(u), _) => view! { <img class="gbanner" src=u alt="" loading="lazy" decoding="async" /> }.into_any(),
                                        (None, Some(i)) => view! { <img class="gbanner gfill" src=format!("https://cdn.discordapp.com/icons/{id}/{i}.png?size=128") alt="" loading="lazy" decoding="async" /> }.into_any(),
                                        (None, None) => view! { <div class="gbanner"></div> }.into_any(),
                                    };
                                    let foot = if g["addable"] == true {
                                        view! { <a class="ghost" href=format!("/invite?guild_id={id}")>"Add to server"</a> }.into_any()
                                    } else {
                                        view! { <span class="muted">{g["level"].as_str().unwrap_or("").to_string()}</span> }.into_any()
                                    };
                                    let inner = view! { <div class="gtop">{banner}{icon}</div><div class="gbody"><b>{name}</b>{foot}</div> };
                                    if g["addable"] == true {
                                        view! { <div class="gcard">{inner}</div> }.into_any()
                                    } else {
                                        view! { <a class="gcard" href=format!("#/{id}")>{inner}</a> }.into_any()
                                    }
                                };
                                let mine: Vec<_> = guilds.get().iter().filter(|g| hit(g)).map(card).collect();
                                let more: Vec<_> = addable.get().iter().filter(|g| hit(g)).map(card).collect();
                                view! {
                                    <div class="gcards">{mine}</div>
                                    {(!more.is_empty()).then(|| view! { <h2 class="gsub">"Add Brim to"</h2><div class="gcards">{more}</div> })}
                                }
                            }}
                        }.into_any(),
                        [a] if a == "commands" => view! { <Commands /> }.into_any(),
                        [a] if legal_doc(a).is_some() => view! { <legal::Legal doc=legal_doc(a).unwrap_or_default() /> }.into_any(),
                        [a] if a == "update" => view! { <Update /> }.into_any(),
                        [a] if a == "ui" => view! { <styleguide::StylePage /> }.into_any(),
                        [a] if a == "mcp-tokens" => view! { <McpTokens /> }.into_any(),
                        [a] if a == "raiders" => view! { <RaiderReview /> }.into_any(),
                        [a] if a == "bot-stats" => view! { <Head guild=String::new() page="Brim".into() big="Statistics".into() /><stats_page::Stats guild=String::new() owner=true /> }.into_any(),
                        [a] if a == "data-requests" => view! { <DataRequests /> }.into_any(),
                        [a] if a == "secure-account" => view! { <secure::SecureAccount me=Signal::derive(move || me.get()) /> }.into_any(),
                        [a] if a == "raider-appeal" => view! { <RaiderAppeal /> }.into_any(),
                        [a, g] if a == "appeal" =>view! { <AppealForm guild=g.clone() /> }.into_any(),
                        [a, g, f] if a == "form" => view! { <formweb::FormPage guild=g.clone() form=f.clone() /> }.into_any(),
                        [a] if a == "my-forms" => view! { <formweb::MyForms /> }.into_any(),
                        // No level on this server, or its access did not load: no Home (it offered the wizard).
                        [g] if home_blocked.get().is_some() => view! { <Head guild=g.clone() page="Home".to_string() />{no_access(access, g, home_blocked.get_untracked().unwrap_or_default(), "You have no access to this server in Brim. Ask a server owner if you need it.")} }.into_any(),
                        [g] => view! { <Head guild=g.clone() page="Home".to_string() /><home::Home guild=g.clone() /> }.into_any(),
                        [g, _, ..] => {
                            let p = &route.with_untracked(|r| r[1].clone());
                            // Nothing of the page is built before its access is known, so a hidden page loads nothing.
                            let acc = page_gate.get();
                            if !acc.is_empty() {
                                let body = if acc != "loading" { no_access(access, g, &acc, if p == "wizard" { "Only the server owner and the people they add in Permits can set up Brim. Ask the owner to open the dashboard." } else { "Your permit does not give access to this page. Ask a server owner if you need it." }) } else { view! { <div class="skel" data-gate=""></div> }.into_any() };
                                let head = (p != "wizard").then(|| view! { <Head guild=g.clone() page=title(p).0 /> });
                                return view! { {head}{body} }.into_any();
                            }
                            // A tab click must not build the tab row or the page again (that blanked the page, faded it in twice
                            // and moved the underline late): the header, the tab row and the body each follow only their own part.
                            let read = Signal::derive(move || page_access.get() == "read");
                            let tabs = tab_group(p, route.with_untracked(|r| r.get(2).cloned()).as_deref()).map(|items| {
                                let active = Signal::derive(move || route.with(|r| tab_key(r.get(1).map_or("", String::as_str), r.get(2).map(String::as_str))));
                                view! { <Tabs guild=g.clone() items active /> }
                            });
                            let g2 = g.clone();
                            let top = move || top_key.with(|(p, rest)| if p.is_empty() { ().into_any() } else { page_top(&g2, p, rest, &page_access.get(), access) });
                            let g3 = g.clone();
                            let (tab, sub) = (part_at(route, 2), part_at(route, 3));
                            let body = move || body_key.with(|r| {
                                if r.len() < 2 { return ().into_any(); }
                                let page = page_body(&g3, &r[1], &r[2..], tab, sub);
                                if read.get() { view! { <fieldset class="ro" disabled>{page}</fieldset> }.into_any() } else { page }
                            });
                            view! { {top}{tabs}{body} }.into_any()
                        }
                    }}}
                    {move || (!access_in.get()).then(|| view! { <div class="skel" data-gate=""></div> })}
                </main>
            </div>
        </Show>
    }
}

/// The tab of a route tab row that an address opens: the page, or "page/part" for Filters and Whitelist.
fn tab_key(p: &str, part: Option<&str>) -> String {
    match part {
        Some(s) if p == "filters" || p == "whitelist" => format!("{p}/{s}"),
        Some("recent") if p == "stats" => "stats/recent".into(),
        _ => p.to_string(),
    }
}

/// Every route tab row.
const TAB_ROWS: &[&[(&str, &str)]] = &[
    LOCK_TABS,
    MSG_TABS,
    APPEAL_TABS,
    RAID_TABS,
    RAIDER_TABS,
    GATE_TABS,
    VERIFY_TABS,
    STATS_TABS,
    REPORT_TABS,
    WL_TABS,
    SPAM_TABS,
];

/// The tab pages behind the first tab of their row, for the search: "Statistics · Staff activity".
fn tab_pages() -> impl Iterator<Item = (&'static str, String)> {
    TAB_ROWS.iter().flat_map(|row| row.iter().skip(1)).map(|(k, t)| {
        let page = nav_key(k).split('/').next().unwrap_or(k);
        (*k, format!("{} · {t}", modules::label(page)))
    })
}

/// The route tab row a page belongs to.
fn tab_group(p: &str, part: Option<&str>) -> Option<&'static [(&'static str, &'static str)]> {
    let key = tab_key(p, part);
    TAB_ROWS.iter().copied().find(|t| t.iter().any(|(k, _)| *k == key))
}

/// The address without the parts a page switches itself (the tabs of Tickets and Logging).
fn body_of(r: &[String]) -> Vec<String> {
    match r.get(1).map(String::as_str) {
        Some("logging") => r[..2].to_vec(),
        Some("tickets") if !(r.len() == 5 && r[2] == "log") => r[..2].to_vec(),
        _ => r.to_vec(),
    }
}

/// `body_of`, with every page of one route tab row as one key: the header and the tab row stay, only the body changes.
fn frame_of(r: &[String]) -> Vec<String> {
    let f = body_of(r);
    match (
        f.first(),
        f.get(1)
            .and_then(|p| tab_group(p, f.get(2).map(String::as_str))),
    ) {
        (Some(g), Some(items)) => vec![g.clone(), format!("tabs:{}", items[0].0)],
        _ => f,
    }
}

/// One part of the address, as a signal.
fn part_at(route: ReadSignal<Vec<String>>, n: usize) -> Signal<String> {
    Signal::derive(move || route.with(|r| r.get(n).cloned().unwrap_or_default()))
}

/// The page key of the Terms or Privacy page (public, also before login).
fn legal_doc(key: &str) -> Option<&'static str> {
    ["privacy", "terms"].into_iter().find(|d| *d == key)
}

/// The body of a server page (below the header and its tab row). `tab` and `sub` are the address parts after the page,
/// for the pages that switch their own tabs (Tickets, Logging) without being built again.
fn page_body(
    g: &String,
    p: &str,
    rest: &[String],
    tab: Signal<String>,
    sub: Signal<String>,
) -> AnyView {
    let sec = |name: &str, part: &str| {
        view! { <Section guild=g.clone() name=name.to_string() part=part.to_string() /> }.into_any()
    };
    match (p, rest.first()) {
        ("module", Some(slug)) => match modules::group_by_slug(slug) { Some(grp) => view! { <modules::ModulePage guild=g.clone() group=grp /> }.into_any(), None => view! { <div class="card empty"><Pose pose=Brim::Shrug class="pose-top" /><h2>"No such module"</h2></div> }.into_any() },
        ("permits", _) => view! { <Permits guild=g.clone() /> }.into_any(),
        ("logging", _) => view! { <Logging guild=g.clone() tab sub /> }.into_any(),
        ("embeds", _) => view! { <Embeds guild=g.clone() open_id=rest.first().cloned().unwrap_or_default() open_tab=rest.get(1).cloned().unwrap_or_default() /> }.into_any(),
        ("automation", _) => view! { <msgauto::Automation guild=g.clone() /> }.into_any(),
        ("bot_messages", _) => view! { <botmsgs::BotMessages guild=g.clone() open_key=rest.first().cloned().unwrap_or_default() from=(rest.get(1).map(String::as_str) == Some("from")).then(|| rest[2..].join("/")) /> }.into_any(),
        ("feeds", _) => view! { <feeds::Feeds guild=g.clone() /> }.into_any(),
        ("giveaways", _) => view! { <giveaways::Giveaways guild=g.clone() /> }.into_any(),
        ("forms", _) => view! { <forms::Forms guild=g.clone() /> }.into_any(),
        ("reaction_roles", _) => view! { <reaction_roles::ReactionRoles guild=g.clone() /> }.into_any(),
        ("greetings", _) => view! { <greetings::Greetings guild=g.clone() /> }.into_any(),
        ("voice", _) => view! { {sec("voice", "")} }.into_any(),
        ("history", _) => view! { <History guild=g.clone() /> }.into_any(),
        ("overview", _) => view! { <Score guild=g.clone() /> }.into_any(),
        ("wizard", _) => view! { <Wizard guild=g.clone() /> }.into_any(),
        ("revert", _) => view! { <Revert guild=g.clone() /> }.into_any(),
        ("backups", _) => view! { <Backups guild=g.clone() open=rest.first().cloned().unwrap_or_default() /> }.into_any(),
        ("channel_setup", _) => view! { <ChannelSetup guild=g.clone() /> }.into_any(),
        ("panic", _) => view! { <Panic guild=g.clone() /> }.into_any(),
        ("tickets", Some(l)) if l == "log" && rest.len() == 3 => view! { <TicketLog guild=g.clone() channel=rest[1].clone() message=rest[2].clone() /> }.into_any(),
        ("tickets", _) => view! { <Tickets guild=g.clone() tab /> }.into_any(),
        ("rescue", _) => view! { <Rescue guild=g.clone() /> }.into_any(),
        ("bot_profile", _) => view! { <profile::BotProfile guild=g.clone() /> }.into_any(),
        ("misc", _) => sec("misc", "general").into_any(),
        ("mod_settings", _) => sec("misc", "moderation").into_any(),
        ("lockdown", _) => view! { <LockdownManage guild=g.clone() /> }.into_any(),
        ("lockdown_settings", _) => view! { <LockdownSettings guild=g.clone() /> }.into_any(),
        ("discord_automod", _) => view! { <DiscordRules guild=g.clone() /> }.into_any(),
        ("appeal_list", _) => view! { <AppealList guild=g.clone() /> }.into_any(),
        ("appeal_blacklist", _) => view! { <Blacklist guild=g.clone() base="appeals" purge=true /> }.into_any(),
        ("joinraid", _) => view! { {sec("joinraid", "")} }.into_any(),
        ("raid_log", _) => view! { <RaidLog guild=g.clone() /> }.into_any(),
        ("raider_list", _) => view! { {sec("raider_list", "")} }.into_any(),
        ("raider_matches", _) => view! { <RaiderMatches guild=g.clone() /> }.into_any(),
        ("joingate", _) => view! { {sec("joingate", "")} }.into_any(),
        ("joingate_log", _) => view! { <JoinGateLog guild=g.clone() /> }.into_any(),
        ("verification_log", _) => view! { <VerificationLog guild=g.clone() /> }.into_any(),
        ("not_alt", _) => view! { <NotAltList guild=g.clone() /> }.into_any(),
        ("catch", _) => view! { <Catch guild=g.clone() /> }.into_any(),
        ("cases", Some(no)) => view! { <CasePage guild=g.clone() no=no.clone() /> }.into_any(),
        ("cases", _) => view! { <CaseList guild=g.clone() /> }.into_any(),
        ("mod_stats", _) => view! { <ModStats guild=g.clone() /> }.into_any(),
        ("stats", Some(s)) if s == "recent" => view! { <stats_page::Recent guild=g.clone() /> }.into_any(),
        ("stats", _) => view! { <stats_page::Stats guild=g.clone() /> }.into_any(),
        ("notes", _) => view! { <NoteList guild=g.clone() /> }.into_any(),
        ("report_list", _) => view! { <ReportList guild=g.clone() /> }.into_any(),
        ("quarantine", _) => view! { <crate::records::QuarantineList guild=g.clone() /> }.into_any(),
        ("report_blacklist", _) => view! { <Blacklist guild=g.clone() base="reports" /> }.into_any(),
        ("appeals", _) => view! { {sec("appeals", "")} }.into_any(),
        ("filters", None) => view! { <div class="stack">{FILTER_PAGES.iter().map(|(sub, t, d)| view! { <a class="card link" href=format!("#/{g}/filters/{sub}")><span class="ico">{icons::icon(page_icon(sub))}</span><span><h3>{*t}</h3><span class="muted">{*d}</span></span><span class="sp"></span>{icons::icon("chevron_right")}</a> }).collect_view()}</div> }.into_any(),
        ("filters", Some(sub)) => {
                                                view! { <h3 class="center">{match sub.as_str() { "spam_text" => "Text Message Filters", "spam_mentions" => "Mention Filters", "spam_attach" => "Attachment Filters", _ => "" }}</h3>{sec("automod", sub)} }.into_any()
        }
        ("whitelist", sub) => {
            view! { <p class="muted">"The Owner, Extra Owners, Trusted Admins and every permit with Automod Immunity are always allowed. You give that on the "<a href=format!("#/{g}/permits")>"Permits"</a>" page."</p>{sec("whitelist", sub.map_or("general", String::as_str))} }.into_any()
        }
        ("automod", _) => sec("automod", "general"),
        ("antinuke", _) => view! { {sec("antinuke", "general")}<NukeCoverage guild=g.clone() /> }.into_any(),
        ("antinuke_filters", _) => sec("antinuke", "limits"),
        _ => sec(p, ""),
    }
}

/// The read-only note of a server page: one for every page, the setup wizard too.
fn read_note(p: &str, acc: &str, access: Access) -> Option<AnyView> {
    (acc == "read").then(|| {
        let only = untrack(|| access.only(p)).unwrap_or_else(|| "Your permit does not let you change it.".into());
        view! { <p class="card info" role="note">"You can view this page. "{only}</p> }.into_any()
    })
}

/// The header of a server page: crumb and title, the folded "How it works" box and the read-only note.
fn page_top(g: &String, p: &String, rest: &[String], acc: &str, access: Access) -> AnyView {
    // The setup wizard draws its own headings, but a read-only visitor still gets the read-only note.
    if p == "module" || p == "wizard" {
        return read_note(p, acc, access).into_any();
    }
    {
        let (page_name, big) = title(p);
        // Untracked: reading the access here rebuilt the whole page (and cleared typed text) each time the access was fetched again.
        let (module, page_name) = untrack(|| {
            module_of(
                g,
                p,
                if p == "logging" {
                    Some(if rest.first().is_some_and(|r| r == "discord") {
                        "discord"
                    } else {
                        "brim"
                    })
                } else {
                    rest.first().map(String::as_str)
                },
                |k| access.of(k) != "hidden",
            )
        })
        .map_or((None, page_name), |(m, n)| (Some(m), n));
        let help = help::steps(nav_key(p));
        // A detail page's crumb adds its parent ("Moderation › Filters › Anti Spam"); there is no back button.
        let detail = match (p.as_str(), rest.first()) {
            ("filters", Some(sub)) => Some((
                "Filters",
                "filters",
                FILTER_PAGES
                    .iter()
                    .find(|(s, ..)| {
                        sub.starts_with(s) || (*s == "spam_text" && sub.starts_with("spam_"))
                    })
                    .map_or(String::new(), |(_, t, _)| t.to_string()),
            )),
            ("cases", Some(no)) => Some(("Cases", "cases", format!("Case #{no}"))),
            ("backups", Some(code)) => Some(("Backups", "backups", format!("Backup #{code}"))),
            _ => None,
        };
        let (up, page_name, big) = match detail {
            Some((parent, path, name)) => (
                Some((parent.to_string(), format!("#/{g}/{path}"))),
                name.clone(),
                Some(name),
            ),
            None => (None, page_name, big),
        };
        // A page inside a module shows its own name as the big title.
        let big = big.or_else(|| module.as_ref().map(|_| page_name.clone()));
        let pose = page_pose(p);
        let head = match big {
            Some(b) => view! { <Head guild=g.clone() page=page_name big=b module up help pose /> }
                .into_any(),
            None => {
                view! { <Head guild=g.clone() page=page_name module up help pose /> }.into_any()
            }
        };
        let note = read_note(p, acc, access);
        // A protection this user may only turn on (an Editor on Auto Mod): say so before a save is refused.
        let weaker = (acc == "full").then(|| untrack(|| access.weaker(p))).flatten().map(|w| view! {
            <p class="card info" role="note">{format!("Only {w} can turn this off or change its other settings.")}</p>
        });
        // Hard pages open with a folded "How it works" box (the same steps as the header's "?").
        let how = help.map(|steps| view! { <details class="card how"><summary>"How it works"<crate::common::FoldArrow /></summary><ol>{steps.iter().map(|s| view! { <li>{*s}</li> }).collect_view()}</ol></details> });
        // Above the page, so a read-only Channel Setup keeps it working (Trusted Admin, the permit).
        let edit =
            (p == "channel_setup").then(|| view! { <discord_edit::DiscordEdit guild=g.clone() /> });
        let off = view! { <modules::OffBanner guild=g.clone() page=p.clone() /> };
        view! { {head}{off}{how}{note}{weaker}{edit} }.into_any()
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        console_error_panic_hook::hook(info);
        if let Some(body) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.body())
        {
            let _ = body.insert_adjacent_text("beforeend", &format!("Dashboard crashed: {info}"));
        }
    }));
    // The app gets its own box: the screen scale (`zoom`) sits there, not on the page root, so a
    // password manager's button added to the page is not scaled twice (style.css, --z).
    // The Motion setting is on the page before the first frame.
    motion::apply();
    common::ease_folds();
    common::ease_loads();
    motion::play_once();
    let app = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("app"))
        .and_then(|e| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(e).ok());
    match app {
        Some(el) => leptos::mount::mount_to(el, App).forget(),
        None => leptos::mount::mount_to_body(App),
    }
    // The start-up error catcher in index.html is off from here on.
    if let Some(b) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.body()) {
        let _ = b.set_attribute("data-up", "1");
    }
}

/// The side menu sections kept closed in this browser (`localStorage` key `nav_shut`, names split by commas), like the
/// Motion setting.
fn nav_shut() -> Vec<String> {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item("nav_shut").ok().flatten())
        .map(|v| v.split(',').filter(|n| !n.is_empty()).map(String::from).collect())
        .unwrap_or_default()
}

fn keep_nav_shut(name: &str, shut: bool) {
    let mut all = nav_shut();
    all.retain(|n| n != name);
    if shut {
        all.push(name.to_string());
    }
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item("nav_shut", &all.join(","));
    }
}

/// A side menu section: its title opens and closes the rows under it with the shared ease (`Grow`). Open by default;
/// the section that holds the open page (`here`) opens, so the open page never hides.
#[component]
fn NavSection(name: &'static str, here: bool, children: ChildrenFn) -> impl IntoView {
    if here {
        keep_nav_shut(name, false);
    }
    let open = RwSignal::new(!nav_shut().iter().any(|n| n == name));
    // The phone menu closes on a click inside it (a link opens its page); a title only opens or closes its rows.
    let flip = move |ev: web_sys::MouseEvent| {
        ev.stop_propagation();
        let now = !open.get_untracked();
        open.set(now);
        keep_nav_shut(name, !now);
    };
    view! {
        <button class="nav-label" aria-expanded=move || open.get().to_string() on:click=flip>
            <span>{name}</span>
            <FoldArrow open />
        </button>
        <Grow when=open><div class="nav-sec">{children()}</div></Grow>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every tab page belongs to a page of the menu and is in the search. Its address opens its own row.
    #[test]
    fn every_tab_page_is_found_from_the_menu_and_the_search() {
        for row in TAB_ROWS {
            for (k, _) in *row {
                let mut parts = k.split('/');
                let (p, part) = (parts.next().unwrap(), parts.next());
                assert!(modules::group_of(p).is_some(), "{k} is in no menu group");
                assert_eq!(tab_key(p, part), *k);
                assert_eq!(tab_group(p, part), Some(*row), "{k}");
            }
        }
        let named: Vec<_> = tab_pages().collect();
        for want in [("mod_stats", "Statistics · Staff activity"), ("raid_log", "Join Raid · Raid Log")] {
            assert!(named.iter().any(|(k, t)| (*k, t.as_str()) == want), "{want:?}");
        }
    }

    /// A page that waits for Brim goes on after one failed answer, and asks Discord before it says
    /// that Brim is not there.
    #[test]
    fn the_wait_for_brim_ends_only_with_an_answer() {
        let wait = json!({"guild": "5", "level": "none", "waiting": true, "offline": false});
        let (v, n) = joining(Some(wait.clone()), &Value::Null, "5", 0);
        assert_eq!((blocked(&v), n), (Some("waiting"), 1));
        assert_eq!(joining(None, &v, "5", n), (wait.clone(), 2));
        assert_eq!(blocked(&joining(None, &Value::Null, "5", 0).0), Some("failed"));
        // The long wait is over and Discord was asked.
        assert_eq!(blocked(&joining(Some(wait.clone()), &wait, "5", JOIN_TRIES).0), Some("gone"));
        let mut off = wait.clone();
        off["offline"] = json!(true);
        let (v, n) = joining(Some(off.clone()), &wait, "5", JOIN_TRIES);
        assert_eq!((blocked(&v), &v["offline"], n), (Some("waiting"), &json!(true), 0));
        let (v, n) = joining(Some(wait.clone()), &v, "5", n);
        assert_eq!((&v["offline"], n), (&json!(true), 1), "not asked this time");
        let open = json!({"guild": "5", "level": "owner", "pages": {}});
        assert_eq!(joining(Some(open.clone()), &off, "5", 3), (open, 0));
    }

    /// A page that is open stays when its access cannot be read again: it can show a key that is
    /// shown only once.
    #[test]
    fn a_failed_read_again_keeps_the_open_page() {
        let open = json!({"guild": "5", "level": "owner", "pages": {"rescue": "full"}});
        assert_eq!(joining(None, &open, "5", 0), (open.clone(), 0));
        // An answer about another server, or one that opened no page, is no reason to show one.
        assert_eq!(blocked(&joining(None, &open, "6", 0).0), Some("failed"));
        for shut in [json!({"guild": "5", "failed": true}), json!({"guild": "5", "level": "none", "gone": true})] {
            assert_eq!(blocked(&joining(None, &shut, "5", 0).0), Some("failed"));
        }
    }
}
