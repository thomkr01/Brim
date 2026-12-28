use crate::common::*;
use crate::form::{Field, Section};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The check's role and member mentions (`<@&id>`, `<@id>`) as names, members from `dc["members"]`;
/// a role missing from `dc` says so. A member reads as name (ID), as `records::who` shows one; a
/// member missing shows the ID alone.
/// The server names the channels itself, as Discord shows them.
pub(crate) fn named(text: &str, dc: &Value) -> String {
    let find = |key: &str, id: &str| {
        crate::form::items(dc, key)
            .into_iter()
            .find(|(i, _)| i == id)
            .map(|(_, l)| l)
    };
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        let Some(j) = rest[i..].find('>') else { break };
        out.push_str(&rest[..i]);
        let tok = &rest[i + 1..i + j];
        out.push_str(&if let Some(id) = tok.strip_prefix("@&") {
            find("roles", id).unwrap_or_else(|| "an unknown role".into())
        } else if let Some(id) = tok.strip_prefix('@') {
            dc["members"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|m| m["id"].as_str() == Some(id))
                .and_then(|m| m["name"].as_str())
                .map_or_else(|| id.to_string(), |n| format!("{n} ({id})"))
        } else {
            rest[i..=i + j].to_string()
        });
        rest = &rest[i + j + 1..];
        // The server writes a person as `<@id> (id)`: the ID shows once.
        if let Some(id) = tok.strip_prefix('@') {
            rest = rest.strip_prefix(&format!(" ({id})")).unwrap_or(rest);
        }
    }
    out.push_str(rest);
    out
}

/// The member ids the check's lines mention (`<@id>`), once each.
/// The member ids the lines mention (`<@id>`), in their title, text or detail.
pub(crate) fn members_in(problems: &Value) -> Vec<String> {
    let mut ids: Vec<String> = vec![];
    let all = problems.as_array().into_iter().flatten();
    for t in all.flat_map(|p| ["title", "text", "detail"].map(|k| s(&p[k]))) {
        for part in t.split("<@").skip(1) {
            let id: String = part.chars().take_while(char::is_ascii_digit).collect();
            if !id.is_empty() && part[id.len()..].starts_with('>') && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

/// A check line that Fix issues corrects: one that waits for its own press (`own`) is fixed from
/// its Overview row.
fn has_fix(p: &Value) -> bool {
    p["fixes"].as_array().is_some_and(|f| !f.is_empty()) && p["own"] != true
}

/// The lines of the page: title, what it does and the kind the server knows it by.
const LOCKS: [(&str, &str, &str); 4] = [
    (
        "Server channels",
        "Members can no longer send messages in any channel.",
        "server",
    ),
    (
        "Server roles",
        "Every role below the bot loses its dangerous permissions.",
        "role",
    ),
    (
        "Kick new members",
        "New members are kicked on join and invites are paused.",
        "kick",
    ),
    ("Ban new members", "New members are banned on join.", "ban"),
];

/// The state of a lock in words: on, on until its own timer, or what is left of an unlock.
fn lock_state(l: &Value) -> String {
    if l["left"] == true {
        return "Unlock not finished".into();
    }
    match l["until"].as_str().map(crate::discord::stamp) {
        Some(at) if !at.is_empty() => format!("Locked until {at}"),
        _ => "Locked".into(),
    }
}

#[component]
pub fn LockdownManage(guild: String) -> impl IntoView {
    // None until the first good read: the page says nothing of the locks before it.
    let status = RwSignal::new(None::<Value>);
    let msg = Msg::default();
    let (secs, single) = (RwSignal::new(0i64), RwSignal::new(false));
    let channel = RwSignal::new(String::new());
    let chans = RwSignal::new(Vec::<Value>::new());
    let g = StoredValue::new(guild);
    let load = move || {
        if g.is_disposed() {
            return;
        }
        let url = format!("/api/guilds/{}/lockdown", g.get_value());
        // Read with the locks: the picker hides the channels that are locked now.
        let list = format!("{url}/channels");
        let list = crate::common::start(async move { api("GET", &list, None).await });
        spawn_local(async move {
            match api("GET", &url, None).await {
                Ok(v) => status.set(Some(v)),
                Err(e) => msg.err(e),
            }
            match list.await {
                Ok(v) => chans.set(v.as_array().cloned().unwrap_or_default()),
                Err(e) => msg.err(format!("The channel list could not be loaded. Reload the page: {e}")),
            }
        })
    };
    load();
    let (hide, note, update) = (
        RwSignal::new(false),
        RwSignal::new(false),
        RwSignal::new(String::new()),
    );
    // One press at a time: a slow request cannot be sent twice.
    let busy = RwSignal::new(false);
    let act = move |path: &'static str, body: Value| {
        if busy.get_untracked() {
            return;
        }
        let url = format!("/api/guilds/{}/lockdown/{path}", g.get_value());
        let call = crate::common::guard(busy, async move { api("POST", &url, Some(body)).await });
        spawn_local(async move {
            match call.await {
                Ok(_) => {
                    msg.ok("Sent. It takes effect within a few seconds.");
                    // A sent update's text goes; a refused one stays to fix and send again.
                    if path == "update" {
                        update.try_set(String::new());
                        note.try_set(false);
                    }
                    // The locked channel leaves the picker.
                    if path == "lock" {
                        channel.try_set(String::new());
                    }
                    load();
                    // replay: the locks after a press
                    set_timeout(load, std::time::Duration::from_secs(6));
                }
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        })
    };
    let lock = move |kind: &'static str, channel: Option<String>| {
        act(
            "lock",
            json!({"kind": kind, "channel": channel, "duration_s": (secs.get_untracked() > 0).then(|| secs.get_untracked())}),
        )
    };
    // Every active lock; kinds are independent, but only one of them may be a join lock.
    let locks = move || {
        status.with(|v| v.as_ref().and_then(|v| v["locks"].as_array().cloned())).unwrap_or_default()
    };
    let join_locked = move || locks().iter().any(|l| !l["join"].is_null());
    // The locks of single channels, each with a line of its own.
    let one_channel = Memo::new(move |_| {
        let all = locks().into_iter();
        all.filter(|l| l["channel"].is_string()).collect::<Vec<_>>()
    });
    view! {
        <div class="stack">
        <div class="card row">
            <label>"Lock length"</label>
            <select aria-label="lock length" on:change=move |e| secs.set(event_target_value(&e).parse().unwrap_or(0))>
                <option value="0">"Until I unlock"</option><option value="900">"15 minutes"</option><option value="3600">"1 hour"</option>
                <option value="21600">"6 hours"</option><option value="86400">"24 hours"</option>
            </select>
            <button class="ghost" on:click=move |_| load()>"Refresh"</button>
        </div>
        {LOCKS.iter().map(|(title, what, kind)| {
            // The lock of this line; else what an unlock of it left, which is no lock.
            let of = move |left: bool| locks().into_iter().find(|l| l["left"] == left && l["parts"].as_array().is_some_and(|p| p.contains(&json!(kind))));
            let is_on = move || of(false).is_some();
            let rest = move || !is_on() && of(true).is_some();
            let join = matches!(*kind, "kick" | "ban");
            let hidden = move || of(false).is_some_and(|l| l["hidden"] == true);
            let paused = move || *kind == "kick" && locks().iter().any(|l| l["invites_paused"] == true);
            view! { <div class="card row lockrow">
                <h3 title=*what>{*title}</h3><span class="sp"></span>
                <Show when=move || *kind == "server" && hidden()><span class="chip">"Channels hidden"</span></Show>
                <Show when=paused><span class="chip">"Invites and DMs paused"</span></Show>
                <Show when=move || join && !is_on()><span class="chip">"Only one join lock at a time"</span></Show>
                <Show when=move || *kind == "server" && !is_on()><button class="ghost" title="Individual Channels" on:click=move |_| single.update(|x| *x = !*x)>"Individual channels"</button></Show>
                <Show when=is_on fallback=move || view! {
                    <Show when=rest fallback=move || status.with(Option::is_some).then(|| view! { <span class="chip ok">"Already unlocked"</span> })>
                        <span class="chip">{move || of(true).map_or(String::new(), |l| lock_state(&l))}</span>
                        <button class="go" disabled=move || busy.get() on:click=move |_| act("unlock", json!({"kind": kind}))>"Unlock again"</button>
                    </Show><button class="danger" disabled=move || busy.get() || (join && join_locked()) on:click=move |_| if *kind == "server" { hide.set(true) } else { lock(kind, None) }>"Lock"</button> }>
                    <span class="chip">{move || of(false).map_or(String::new(), |l| lock_state(&l))}</span>
                    <button class="go" disabled=move || busy.get() on:click=move |_| act("unlock", json!({"kind": kind}))>"Unlock"</button>
                </Show>
            </div> }
        }).collect_view()}
        <crate::common::Grow when=move || !one_channel.get().is_empty()>
            <div class="stack">{move || one_channel.get().into_iter().map(|l| {
                let channel = l["channel"].clone();
                view! { <div class="card row lockrow">
                    <h3>{s(&l["name"])}</h3><span class="sp"></span>
                    <span class="chip">{lock_state(&l)}</span>
                    <button class="go" disabled=move || busy.get() on:click=move |_| act("unlock", json!({"kind": "channel", "channel": channel}))>{if l["left"] == true { "Unlock again" } else { "Unlock" }}</button>
                </div> }
            }).collect_view()}</div>
        </crate::common::Grow>
        <crate::common::Grow when=move || hide.get()>
            <div class="card row">
                <label>"Hide the channels from members while they are locked?"</label>
                <button class="danger" on:click=move |_| { hide.set(false); lock("blind", None) }>"Hide all channels"</button>
                <button on:click=move |_| { hide.set(false); lock("server", None) }>"Keep them visible"</button>
                <button class="ghost" on:click=move |_| hide.set(false)>"Cancel"</button>
            </div>
        </crate::common::Grow>
        <crate::common::Grow when=move || locks().iter().any(|l| l["left"] != true)>
            <div class="card row">
                <button class="ghost" on:click=move |_| note.update(|x| *x = !*x)>"Send an update"</button>
                <crate::common::Grow when=move || note.get()>
                    <input placeholder="What members should know" aria-label="update for members" prop:value=update on:input=move |e| update.set(event_target_value(&e)) />
                    <button disabled=move || busy.get() on:click=move |_| { act("update", json!({"text": update.get_untracked()})) }>"Send"</button>
                </crate::common::Grow>
            </div>
        </crate::common::Grow>
        <crate::common::Grow when=move || single.get()>
            <div class="card row">
                <label>"Lock a single channel"</label>
                <crate::form::ListPick items=Signal::derive(move || chans.get().into_iter().filter(|c| c["locked"] != true).map(|c| {
                    let flags = if c["private"] == true { " (private)" } else { "" };
                    (s(&c["id"]), format!("#{}{flags}", s(&c["name"])))
                }).collect()) get=channel set=Callback::new(move |v| channel.set(v)) none="Choose a channel" label="channel to lock" />
                <button class="danger" disabled=move || channel.get().is_empty() on:click=move |_| lock("channel", Some(channel.get_untracked()))>"Lock"</button>
            </div>
        </crate::common::Grow>
        <Toast msg />
        </div>
    }
}

#[component]
pub fn LockdownSettings(guild: String) -> impl IntoView {
    let problems = RwSignal::new(None::<Vec<Value>>);
    let (msg, need) = (Msg::default(), step_up());
    let g = StoredValue::new(guild.clone());
    let dc = RwSignal::new(Value::Null);
    let check = move || {
        // Read before any await: the tab can be gone when an answer lands.
        let gid = g.get_value();
        spawn_local(async move {
            // The names first, so the list never shows bare ids.
            if dc.try_with_untracked(|d| d["roles"].is_null()) == Some(true) {
                match api("GET", &format!("/api/guilds/{gid}/discord"), None).await {
                    Ok(d) => dc.set(d),
                    // No roles are stored, so Check again tries the names again.
                    Err(e) => {
                        msg.err(format!("The role names could not be loaded, so the list says unknown: {e}"));
                    }
                }
            }
            match api("GET", &format!("/api/guilds/{gid}/lockdown/check"), None).await {
                Ok(v) => {
                    let found = crate::records::find_members(&gid, &members_in(&v)).await;
                    dc.update(|d| d["members"] = json!(found));
                    problems.set(v.as_array().cloned())
                }
                Err(e) => msg.err(e),
            }
        })
    };
    check();
    let busy = RwSignal::new(false);
    let fix = move || {
        // The automatic fixes on screen: the server refuses when it finds others by now.
        let shown: Vec<String> = problems.with_untracked(|p| {
            p.iter()
                .flatten()
                .filter(|p| has_fix(p))
                .map(|p| s(&p["id"]))
                .collect()
        });
        let n = shown.len();
        // What Fix issues leaves, and where it is fixed: its own Fix on Overview, or in Discord.
        let (own, manual) = problems.with_untracked(|p| {
            let rest: Vec<&Value> = p.iter().flatten().filter(|p| !has_fix(p)).collect();
            let own = rest.iter().filter(|p| p["own"] == true && p["fixes"].as_array().is_some_and(|f| !f.is_empty())).count();
            (own, rest.len() - own)
        });
        let body = json!({"shown": shown});
        let call = guard(busy, async move {
            api(
                "POST",
                &format!("/api/guilds/{}/lockdown/fix", g.get_value()),
                Some(body),
            )
            .await
        });
        run_act(
            or_read(call, msg, check),
            msg,
            need,
            move |_| {
                // The same words as Overview's Fix all, and what is left.
                let mut t = match n {
                    1 => "Done. 1 issue has been fixed.".to_string(),
                    n => format!("Done. {n} issues have been fixed."),
                };
                t.push_str(&match own {
                    0 => String::new(),
                    1 => " 1 is left: it has its own Fix on Overview.".into(),
                    k => format!(" {k} are left: each has its own Fix on Overview."),
                });
                t.push_str(&match manual {
                    0 => String::new(),
                    1 => " 1 is left that Brim cannot fix: its line says why.".into(),
                    k => format!(" {k} are left that Brim cannot fix: each line says why."),
                });
                msg.done(t);
                check()
            },
        )
    };
    view! {
        <div class="card">
            <div class="row"><h2>"Compatibility check"</h2>
                <Show when=move || problems.get().is_some_and(|p| !p.is_empty())><span class="chip">{move || match problems.get().map_or(0, |p| p.len()) { 1 => "1 ISSUE".to_string(), n => format!("{n} ISSUES") }}</span></Show>
                <Show when=move || problems.get().is_some_and(|p| p.iter().any(has_fix))><button on:click=move |_| fix() disabled=move || busy.get()>{busy_label(move || busy.get(), "Fix issues")}</button></Show></div>
            <p class="muted">"Checks that a lockdown stops every member. Staff roles below Brim's role keep writing during a lock, so they are not listed. Fix issues takes the permissions away from @everyone and the main roles, and from other roles that have them in every channel. Another role or a member allowed in one channel has its own Fix on Overview."</p>
            <Show when=move || problems.get().is_some_and(|p| p.is_empty())><p class="ok">"No issues found."</p></Show>
            <crate::common::Grow when=move || problems.get().is_some_and(|p| !p.is_empty())>
            <ul class="checks warn vlist">{move || problems.get().unwrap_or_default().into_iter().map(|p| {
                // Who and where first, as the Overview row says it, then why.
                let (title, text) = dc.with(|d| (named(&s(&p["title"]), d), named(&s(&p["text"]), d)));
                view! { <li><b>{title}</b>" "{text}</li> }
            }).collect_view()}</ul>
            </crate::common::Grow>
            <button class="ghost" on:click=move |_| check()>"Check again"</button>
            <Toast msg />
        </div>
        <Section guild=guild.clone() name="lockdown".to_string() on_save=Callback::new(move |_| check()) />
    }
}

const RULE_KINDS: [(&str, &str, &str); 4] = [
    (
        "Block Mention Spam",
        "mention",
        "Blocks messages that mention too many members or roles.",
    ),
    (
        "Block Commonly Flagged Words",
        "preset",
        "Discord's profanity, sexual content and slurs lists.",
    ),
    (
        "Block Suspected Spam Content",
        "spam",
        "Blocks messages Discord thinks are spam.",
    ),
    (
        "Block Custom Words",
        "keyword",
        "Blocks the words you list.",
    ),
];

const BOT_ACTIONS: [(&str, &str); 6] = [
    (
        "report",
        "Report the message flagged by Discord for moderators to take action.",
    ),
    ("warn", "Warn the member."),
    ("timeout", "Time the member out."),
    ("kick", "Kick the member."),
    ("ban", "Ban the member."),
    ("lock", "Lock the server; pick the lock mode below."),
];

fn blank_rule(name: &str, trigger: &str) -> Value {
    json!({"name": name, "enabled": true, "trigger": trigger, "block_message": true, "keywords": [], "allow": [], "presets": [1, 2, 3], "mention_limit": 20, "scope": "", "scope_triggers": 1, "scope_duration_s": 5,
        "custom_message": "", "alert_channel": "", "timeout_s": 0, "exempt_roles": [], "exempt_channels": [], "bot_actions": [], "lock": ""})
}

/// The row's own switch and Rename work while its rule is open in the editor, so the editor takes them over:
/// its Save sends the whole rule and would undo them. A name typed in the editor stays.
fn follow_row(val: &mut Value, start: &mut Value, row: &Value) {
    if val["name"] == start["name"] {
        val["name"] = row["name"].clone();
    }
    val["enabled"] = row["enabled"].clone();
    for k in ["name", "enabled"] {
        start[k] = row[k].clone();
    }
}

#[component]
fn RuleEditor(
    guild: String,
    rule: RwSignal<Option<Value>>,
    rules: RwSignal<Vec<Value>>,
    dc: RwSignal<Value>,
    done: impl Fn() + Clone + 'static,
    // Reads the rules again.
    reload: impl Fn() + Clone + 'static,
) -> impl IntoView {
    let val = RwSignal::new(rule.get_untracked().unwrap_or_default());
    let msg = Msg::default();
    let id = val.get_untracked()["id"].as_str().map(String::from);
    let creating = id.is_none();
    let trigger = move || s(&val.get()["trigger"]);
    let fld = move |path: &str, kind: &str, title: &str| view! { <Field f=json!({"path": path, "kind": kind, "title": title}) val dc /> };
    let busy = RwSignal::new(false);
    let start = StoredValue::new(val.get_untracked());
    provide_context(crate::form::Start(Signal::derive(move || {
        start.get_value()
    })));
    let of = id.clone();
    Effect::new(move |_| {
        let row = rules.with(|l| l.iter().find(|r| r["id"].as_str() == of.as_deref()).cloned());
        let Some(row) = row else { return };
        let (mut v, mut s) = (val.get_untracked(), start.get_value());
        follow_row(&mut v, &mut s, &row);
        start.set_value(s);
        val.set(v);
    });
    let save = {
        let done = done.clone();
        move || {
            busy.set(true);
            let (g, body, id, done) =
                (guild.clone(), val.get_untracked(), id.clone(), done.clone());
            let reload = reload.clone();
            spawn_local(async move {
                let r = match id {
                    Some(id) => {
                        api(
                            "PUT",
                            &format!("/api/guilds/{g}/discord-rules/{id}"),
                            Some(body),
                        )
                        .await
                    }
                    None => {
                        api(
                            "POST",
                            &format!("/api/guilds/{g}/discord-rules"),
                            Some(body),
                        )
                        .await
                    }
                };
                busy.try_set(false);
                match r {
                    Ok(_) => {
                        done();
                        // The save moved the config version.
                        crate::modules::Cfg::reload(&g).await;
                    }
                    Err(e) => {
                        msg.refused(e);
                        reload();
                    }
                }
            });
        }
    };
    let editor = {
        let save = save.clone();
        crate::guard::guard(
            move || {
                rule.try_with_untracked(Option::is_some) == Some(true)
                    && val.try_with_untracked(|v| start.try_with_value(|s| !crate::same::same_draft(v, s))) == Some(Some(true))
            },
            move || busy.try_get_untracked() == Some(true),
            || None,
            save,
        )
        .discard(move || {
            rule.try_set(None);
        })
        .editor()
    };
    view! {
        <div class="card">
            <span class="chip" title="Message Rule">"Message Rule"</span>
            {fld("name", "text", "Rule name")}
            <div class="row"><label>"Trigger"</label>
                <select on:change=move |e| val.update(|v| v["trigger"] = json!(event_target_value(&e)))>
                    {[("keyword", "Keywords"), ("spam", "Spam"), ("mention", "Mention spam"), ("preset", "Keyword preset")].into_iter().map(|(k, t)| view! { <option value=k prop:selected=move || trigger() == k>{t}</option> }).collect_view()}
                </select></div>
            <crate::common::Grow when=move || trigger() == "keyword"><h3>"1 Words"</h3>{fld("keywords", "list", "Add Word")}
                <details><summary>"Need help?"<crate::common::FoldArrow /></summary>
                    <p><code>"world"</code>" matches the whole word, "<code>"*world*"</code>" anywhere inside a word, "<code>"*world"</code>" at the end of a word and "<code>"world*"</code>" at the start."</p>
                </details></crate::common::Grow>
            <crate::common::Grow when=move || trigger() == "mention">{fld("mention_limit", "int", "mentions per message")}
                <div class="row"><label>"Mention scope"</label>
                    <select on:change=move |e| val.update(|v| v["scope"] = json!(event_target_value(&e)))>
                        {[("", "Limit per message only"), ("discord", "Discord Mention Scope (detects mention raids)"), ("user", "Brim Mention Scope: per user"), ("server", "Brim Mention Scope: whole server")].into_iter().map(|(k, t)| view! { <option value=k prop:selected=move || s(&val.get()["scope"]) == k>{t}</option> }).collect_view()}
                    </select></div>
                <crate::common::Grow when=move || matches!(s(&val.get()["scope"]).as_str(), "user" | "server")>
                    {fld("scope_triggers", "int", "Triggers")}{fld("scope_duration_s", "int", "Trigger Duration (seconds)")}
                </crate::common::Grow></crate::common::Grow>
            <crate::common::Grow when=move || trigger() == "preset"><div class="row"><label>"Presets"</label>
                {[(1, "Profanity"), (2, "Sexual content"), (3, "Slurs")].into_iter().map(|(n, t)| view! { <label><input type="checkbox" prop:checked=move || val.get()["presets"].as_array().is_some_and(|a| a.contains(&json!(n)))
                    on:change=move |e| val.update(|v| { let mut p: Vec<i64> = v["presets"].as_array().map(|a| a.iter().filter_map(Value::as_i64).filter(|x| *x != n).collect()).unwrap_or_default(); if event_target_checked(&e) { p.push(n); } v["presets"] = json!(p); }) /> {t}</label> }).collect_view()}</div></crate::common::Grow>
            <h3>"2 Discord Response"</h3>
            {fld("block_message", "bool", "Block Message")}
            {fld("custom_message", "text", "Add Custom Message")}
            {fld("alert_channel", "channel", "Send Alert")}
            <crate::common::Grow when=move || matches!(trigger().as_str(), "keyword" | "mention")>{fld("timeout_s", "int", "Timeout User (seconds, 0 = none)")}</crate::common::Grow>
            <crate::common::Grow when=move || val.get()["block_message"] == true><div class="row"><label>"Brim Response"</label><span class="muted">"You need at least 1 Brim action if you want Brim to consider this rule."</span>
                {BOT_ACTIONS.into_iter().map(|(a, tip)| view! { <label><input type="checkbox" prop:checked=move || val.get()["bot_actions"].as_array().is_some_and(|l| l.contains(&json!(a)))
                    on:change=move |e| val.update(|v| { let mut l: Vec<String> = v["bot_actions"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).filter(|x| x != a).collect()).unwrap_or_default(); if event_target_checked(&e) { l.push(a.into()); } v["bot_actions"] = json!(l); }) /> {a}" - "<span class="muted">{tip}</span></label> }).collect_view()}
                <crate::common::Grow when=move || val.get()["bot_actions"].as_array().is_some_and(|l| l.contains(&json!("lock")))>
                    <label>"Lock mode"</label>
                    <select on:change=move |e| val.update(|v| v["lock"] = json!(event_target_value(&e)))>
                        {[("", "Server lockdown settings"), ("channel", "One channel"), ("server", "Server channels"), ("kick", "Kick new members"), ("ban", "Ban new members"), ("invites", "Pause invites and DMs")].into_iter().map(|(k, t)| view! { <option value=k prop:selected=move || s(&val.get()["lock"]) == k>{t}</option> }).collect_view()}
                    </select></crate::common::Grow></div></crate::common::Grow>
            <h3>"3 Allowed Keywords"</h3>
            <crate::common::Grow when=move || matches!(trigger().as_str(), "keyword" | "preset")>{fld("allow", "list", "Add Keyword")}</crate::common::Grow>
            {fld("exempt_roles", "roles", "Allowed roles")}
            // Discord takes categories in the same exempt list as channels.
            {[("categories", "Allowed categories"), ("channels", "Allowed channels")].map(|(kind, title)| view! {
                <Field f=json!({"path": "exempt_channels", "kind": kind, "title": title, "shared": true}) val dc /> })}
            <div class="row"><button disabled=move || busy.get() on:click=move |_| save()>{if creating { "Create" } else { "Save" }}</button><button class="ghost" on:click=move |_| editor.close(move || rule.set(None))>"Cancel"</button><Toast msg /></div>
        </div>
    }
}

#[component]
pub fn DiscordRules(guild: String) -> impl IntoView {
    let rules = RwSignal::new(Vec::<Value>::new());
    let (msg, dc, editing) = (
        Msg::default(),
        RwSignal::new(json!({})),
        RwSignal::new(None::<Value>),
    );
    let (picking, loaded) = (RwSignal::new(false), RwSignal::new(false));
    let failed = RwSignal::new(false);
    let g = StoredValue::new(guild);
    let load = move || {
        if g.is_disposed() {
            return;
        }
        spawn_local(async move {
            match api(
                "GET",
                &format!("/api/guilds/{}/discord-rules", g.get_value()),
                None,
            )
            .await
            {
                Ok(v) => {
                    rules.set(v.as_array().cloned().unwrap_or_default());
                    // Only the error of an earlier read of this list goes: "Words migrated." and others stay.
                    if failed.try_get_untracked() == Some(true) {
                        failed.set(false);
                        msg.clear_error();
                    }
                }
                // A failed load is no empty list: only the error shows, and the loading sign goes.
                Err(e) => {
                    failed.set(true);
                    return msg.err(e);
                }
            }
            loaded.set(true);
        })
    };
    load();
    spawn_local(async move {
        if let Ok(d) = api(
            "GET",
            &format!("/api/guilds/{}/discord", g.get_value()),
            None,
        )
        .await
        {
            dc.set(d);
        } else {
            msg.err(
                "The channel and role names could not be loaded. Reload the page to try again.",
            );
        }
    });
    // One request after another, then one reload whatever the answers: a refused switch can still
    // have changed the rule in Discord, and parallel reloads could land out of order.
    // The buttons that send are off while a run goes: a second press sent everything again.
    let sending = RwSignal::new(false);
    let calls = move |list: Vec<(&'static str, String, Option<Value>)>| {
        sending.set(true);
        spawn_local(async move {
            let mut errs = vec![];
            for (method, path, body) in list {
                let path = format!("/api/guilds/{}/discord-rules{path}", g.get_value());
                match api(method, &path, body).await {
                    // A deleted rule takes its open editor with it.
                    Ok(_) if method == "DELETE" => {
                        editing.try_update(|e| {
                            if e.as_ref().is_some_and(|e| path.ends_with(&format!("/{}", s(&e["id"])))) {
                                *e = None
                            }
                        });
                    }
                    Ok(_) => {}
                    Err(e) => errs.push(e),
                }
                if g.is_disposed() {
                    return;
                }
            }
            // A rename and a delete of a rule with Brim actions save the settings: the menu needs that version.
            crate::modules::Cfg::reload(&g.get_value()).await;
            if g.is_disposed() {
                return;
            }
            let path = format!("/api/guilds/{}/discord-rules", g.get_value());
            let list = api("GET", &path, None).await;
            if g.is_disposed() {
                return;
            }
            match list {
                Ok(v) => rules.set(v.as_array().cloned().unwrap_or_default()),
                Err(e) => errs.push(e),
            }
            sending.try_set(false);
            if errs.is_empty() {
                msg.clear_error()
            } else {
                msg.refused(errs.join(" "))
            }
        })
    };
    let call = move |method: &'static str, path: String, body: Option<Value>| {
        calls(vec![(method, path, body)])
    };
    view! {
        <div class="card"><h2>"Discord built-in AutoMod"</h2><span class="muted">"Brim AutoMod Integration"</span></div>
        <div class="card row">
            <button on:click=move |_| load()>"Refresh"</button>
            <button class="ghost" title="Turn off every rule that is on" disabled=move || sending.get() || rules.get().iter().all(|r| r["enabled"] != true)
                on:click=move |_| calls(rules.get_untracked().iter().filter(|r| r["enabled"] == true).map(|r| ("POST", format!("/{}/enabled", s(&r["id"])), Some(json!({"enabled": false})))).collect())>"Deactivate"</button>
            <button class="go" title="Turn on every rule that is off" disabled=move || sending.get() || rules.get().iter().all(|r| r["enabled"] == true)
                on:click=move |_| calls(rules.get_untracked().iter().filter(|r| r["enabled"] != true).map(|r| ("POST", format!("/{}/enabled", s(&r["id"])), Some(json!({"enabled": true})))).collect())>"Activate"</button>
            <span class="sp"></span>
            <button class="ghost" title="Copy the local word blacklist into a Discord rule that Brim keeps in sync. The local lists stay for thread and reaction names"
                disabled=move || sending.get()
                on:click=move |_| ask(Ask::new("Copy your word blacklist into a Discord AutoMod rule?").text("Brim keeps the rule in sync with your lists, which stay for thread and reaction names.").yes("Migrate words"), move |_| {
                    sending.set(true);
                    spawn_local(async move {
                        let r = api("POST", &format!("/api/guilds/{}/discord-rules-migrate-words", g.get_value()), None).await;
                        sending.try_set(false);
                        match r {
                            Ok(_) => { load(); msg.ok("Words migrated."); if let Some(g) = g.try_get_value() { crate::modules::Cfg::reload(&g).await } }
                            Err(e) => { msg.refused(e); load() }
                        }
                    });
                })>"Migrate words to Discord's AutoMod"</button>
            <AddButton label="Add new rule" on:click=move |_| picking.set(true) />
            <Toast msg />
        </div>
        // The cards below wait for the list: they showed first and then moved down when it came.
        {move || if !loaded.get() && !failed.get() {
            view! { <p class="loading wait-below"><Working /></p> }.into_any()
        } else if loaded.get() && rules.with(Vec::is_empty) {
            view! { <p class="card empty muted">"No Discord AutoMod rules found."</p> }.into_any()
        } else {
            ().into_any()
        }}
        <Show when=move || picking.get()>
            <div class="card"><h2>"Create a rule"</h2>
                {RULE_KINDS.map(|(name, trigger, tip)| view! { <div class="row">
                    <button class="go" on:click=move |_| crate::guard::leave_editors(move || { picking.set(false); editing.set(Some(blank_rule(name, trigger))); })>{name}</button>
                    <span class="muted">{tip}</span></div> })}
                <button class="ghost" on:click=move |_| picking.set(false)>"Cancel"</button></div>
        </Show>
        <For each=move || rules.get() key=|r| r.to_string() let:r>
            {
                let (id, on) = (s(&r["id"]), r["enabled"].as_bool().unwrap_or(false));
                let (id3, id4, r2, r3) = (id.clone(), id.clone(), r.clone(), r.clone());
                let words = r["keywords"].as_array().map(Vec::len).filter(|_| r["trigger"] == "keyword");
                let mut discord = vec![];
                if r["block_message"] == true { discord.push("Block Message".to_string()); }
                if !s(&r["alert_channel"]).is_empty() { discord.push("Send Alert".into()); }
                if r["timeout_s"].as_u64().unwrap_or(0) > 0 { discord.push("Timeout".into()); }
                let bot: Vec<String> = r["bot_actions"].as_array().map(|l| l.iter().map(s).collect()).unwrap_or_default();
                view! { <div class="card row">
                    <div><h3>{s(&r["name"])}" "
                        // A save approves the rule, so a paused one is renamed only through "Review and approve".
                        {(r["approved"] != false).then(|| view! { <button class="ghost ib" title="Rename" disabled=move || sending.get() on:click=move |_| {
                            let (r3, id4) = (r3.clone(), id4.clone());
                            ask(Ask::new("Rename the rule").input(s(&r3["name"])).yes("Rename"), move |name| {
                                if !name.trim().is_empty() { let mut v = r3; v["name"] = json!(name); call("PUT", format!("/{id4}"), Some(v)); }
                            })
                        }>{crate::icons::icon("edit")}</button> })}
                        {words.map(|n| format!(" ({n} words)"))}</h3>
                        <span class="muted">{format!("trigger: {}", s(&r["trigger"]))}</span>
                        {discord.into_iter().map(|b| view! { <span class="chip">{b}</span> }).collect_view()}
                        {bot.into_iter().map(|b| view! { <span class="chip ok">{b}</span> }).collect_view()}</div><span class="sp"></span>
                    <span class="chip" class:ok=on>{if on { "Active" } else { "Off" }}</span>
                    {(r["approved"] == false).then(|| { let r4 = r.clone(); view! {
                        <span class="chip warn">"Paused"<crate::common::Tip text="Someone without a permit changed this rule in Discord. Brim ignores its hits until an Owner, Extra Owner, Trusted Admin or a permit with dashboard edit approves it.".to_string() /></span>
                        <button class="go" on:click=move |_| { let r4 = r4.clone(); crate::guard::leave_editors(move || editing.set(Some(r4))) }>"Review and approve"</button> } })}
                    <button class=if on { "ghost" } else { "go" } disabled=move || sending.get() on:click=move |_| call("POST", format!("/{id}/enabled"), Some(json!({"enabled": !on})))>{if on { "Deactivate" } else { "Activate" }}</button>
                    <button class="ghost" on:click=move |_| { let r2 = r2.clone(); if editing.with_untracked(|e| e.as_ref().is_none_or(|e| e["id"] != r2["id"])) { crate::guard::leave_editors(move || editing.set(Some(r2))) } }>"Edit"</button>
                    <button class="danger" disabled=move || sending.get() on:click=move |_| { let id3 = id3.clone(); ask(Ask::new("Delete this Discord AutoMod rule?").yes("Delete").danger(), move |_| call("DELETE", format!("/{id3}"), None)) }>"Delete"</button>
                </div> }
            }
        </For>
        <div class="card empty"><AddButton label="Add new rule" on:click=move |_| picking.set(true) /></div>
        {move || editing.get().map(|_| {
            let done = move || { editing.set(None); load(); };
            view! { <RuleEditor guild=g.get_value() rule=editing rules dc=dc done reload=load /> }
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::{follow_row, members_in, named};
    use serde_json::json;

    #[test]
    fn an_open_editor_keeps_the_switch_and_the_name_of_its_row() {
        let start = json!({"id": "1", "name": "Spam", "enabled": true, "keywords": []});
        let row = json!({"id": "1", "name": "Links", "enabled": false, "keywords": []});
        let (mut val, mut was) = (start.clone(), start.clone());
        val["keywords"] = json!(["a"]);
        follow_row(&mut val, &mut was, &row);
        assert_eq!(val, json!({"id": "1", "name": "Links", "enabled": false, "keywords": ["a"]}));
        assert_eq!(was, row);
        // A name typed in the editor stays.
        let (mut val, mut was) = (start.clone(), start);
        val["name"] = json!("Mine");
        follow_row(&mut val, &mut was, &row);
        assert_eq!(val["name"], "Mine");
    }

    #[test]
    fn mentions_become_names() {
        let dc = json!({"roles": [{"id": "2", "name": "Member"}], "members": [{"id": "8", "name": "Kim"}]});
        assert_eq!(
            named("#general lets <@&2> write there during a lock.", &dc),
            "#general lets @Member write there during a lock."
        );
        assert_eq!(
            named("<@&9> and <@7> and <@8> and <t:1>", &dc),
            "an unknown role and 7 and Kim (8) and <t:1>"
        );
        assert_eq!(named("a < b", &dc), "a < b");
        assert_eq!(
            named("<@8> (8) and <@7> (7) in <@&2> (2)", &dc),
            "Kim (8) and 7 in @Member (2)"
        );
        let p = json!([{"text": "#a lets <@&2> and <@7> and <@8> write"}, {"text": "#b lets <@7> write"}]);
        assert_eq!(members_in(&p), ["7", "8"]);
    }
}
