//! The form editor: name and description on top, then the tabs Questions (list on the left, live
//! preview on the right), Review, Advanced and, once there are answers, Responses. The draft is
//! the form's setup as JSON (`brim_core::forms::Setup`) plus `req`, a copy of `body.who` that the
//! shared role lists of the giveaway form edit; `to_setup` folds it back in.
use crate::common::*;
use crate::form::{items, ListPick};
use crate::discord::MessagePreview;
use crate::giveaways::{fmt_duration, parse_duration, s, Roles};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// Said before a channel Brim makes is chosen, and before Accepting responses is switched off on a
/// form that has one.
pub const MADE_NOTE: &str = "The channel Brim made is removed when the form closes, also when you switch Accepting responses off. Its messages go with it.";

/// (key, label, group) of every question type, in the order of the add menu.
const KINDS: [(&str, &str, &str); 9] = [
    ("short", "Short answer", "Text"),
    ("paragraph", "Paragraph", "Text"),
    ("choice", "Multiple choice", "Choose"),
    ("checkboxes", "Checkboxes", "Choose"),
    ("dropdown", "Dropdown", "Choose"),
    ("member", "Member", "Pick from the server"),
    ("role", "Role", "Pick from the server"),
    ("channel", "Channel", "Pick from the server"),
    ("text", "Text block", "Show text"),
];

fn kind_label(k: &str) -> &'static str {
    KINDS.iter().find(|x| x.0 == k).map_or("Question", |x| x.1)
}
fn is_picker(k: &str) -> bool {
    matches!(k, "member" | "role" | "channel")
}
fn has_options(k: &str) -> bool {
    matches!(k, "choice" | "checkboxes" | "dropdown")
}
fn typed(k: &str) -> bool {
    matches!(k, "short" | "paragraph")
}

/// The draft of a saved or starter setup.
pub fn draft(mut setup: Value) -> Value {
    setup["req"] = setup["body"]["who"].clone();
    if !setup["req"].is_object() {
        setup["req"] = json!({});
    }
    setup
}

/// The draft as the server reads it.
fn to_setup(d: &Value) -> Value {
    let mut v = d.clone();
    v["body"]["who"] = v["req"].take();
    if let Some(o) = v.as_object_mut() {
        o.remove("req");
    }
    v
}

fn qs(v: &Value) -> Vec<Value> {
    v["body"]["questions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn qpos(v: &Value, id: &str) -> Option<usize> {
    v["body"]["questions"]
        .as_array()?
        .iter()
        .position(|q| q["id"] == id)
}

/// A new question id from the time `now` in milliseconds. A removed question's id must never come
/// back: the responses keep their answers by id.
fn new_id(v: &Value, now: u64) -> String {
    let top = qs(v)
        .iter()
        .filter_map(|q| {
            s(&q["id"])
                .strip_prefix('q')
                .and_then(|n| n.parse::<u64>().ok())
        })
        .max()
        .unwrap_or(0);
    format!("q{}", now.max(top + 1))
}

/// Local "2026-11-29T13:00" of an ISO time; empty when there is none.
fn local_of(iso: &Value) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(iso.as_str().unwrap_or("")));
    if d.get_time().is_nan() {
        return String::new();
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes()
    )
}

/// ISO time of a local "2026-11-29T13:00"; null when empty.
fn iso_of(local: &str) -> Value {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(local));
    if local.is_empty() || d.get_time().is_nan() {
        return Value::Null;
    }
    json!(String::from(d.to_iso_string()))
}

fn num(e: &leptos::ev::Event) -> Value {
    event_target_value(e)
        .trim()
        .parse::<u32>()
        .map_or(Value::Null, |n| json!(n))
}

/// How many Advanced settings differ from the start values, for the one-line summary.
fn advanced_on(v: &Value) -> usize {
    let r = &v["req"];
    let b = &v["body"];
    let list = |k: &str| r[k].as_array().is_some_and(|a| !a.is_empty());
    [
        list("required"),
        list("blocked"),
        list("bypass"),
        r["required_all"] == true,
        r["min_age_days"].as_u64().unwrap_or(0) > 0,
        r["min_member_hours"].as_u64().unwrap_or(0) > 0,
        r["block_raid_joiners"] == true,
        b["edit"] == true,
        b["several"] == true,
        b["cooldown_secs"].as_u64().unwrap_or(0) > 0,
        b["anonymous"] == true,
        b["ping_roles"].as_array().is_some_and(|a| !a.is_empty()),
        b["roles_on_submit"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        b["ticket_each"] == true,
        b["channel"]["mode"].as_str().is_some_and(|m| m != "none"),
        !v["opens_at"].is_null(),
        !v["closes_at"].is_null(),
    ]
    .into_iter()
    .filter(|x| *x)
    .count()
}

/// Takes into `d` and `sent` the values the server stores in another way than they were sent (it drops
/// a passed close time, or closes the form), so that the next save does not send the old ones back. A
/// value typed since the save stays.
fn take_stored(d: &mut Value, sent: &mut Value, stored: &Value) {
    for k in ["open", "opens_at", "closes_at"] {
        if d[k] == sent[k] {
            d[k] = stored[k].clone();
        }
        sent[k] = stored[k].clone();
    }
}

/// Number of Discord pop-ups the questions need: five parts each.
fn pages(v: &Value) -> usize {
    qs(v).len().div_ceil(5).max(1)
}

#[component]
pub fn FormEditor(
    guild: String,
    id: Option<i64>,
    setup: Value,
    total: i64,
    tab0: &'static str,
    data: RwSignal<Option<Value>>,
    dc: RwSignal<Value>,
    on_close: Callback<()>,
    reload: Callback<()>,
) -> impl IntoView {
    let g = StoredValue::new(guild.clone());
    let d = RwSignal::new(draft(setup));
    let orig = RwSignal::new(d.get_untracked());
    let id = RwSignal::new(id);
    let tab = RwSignal::new(tab0);
    let msg = Msg::default();
    let busy = RwSignal::new(false);
    let limits =
        move |k: &str| data.with(|v| v.as_ref().map_or(Value::Null, |v| v["limits"][k].clone()));
    let base = move || format!("/api/guilds/{}/forms", g.get_value());
    let why = move || -> Option<&'static str> {
        d.with(|v| {
            if s(&v["name"]).trim().is_empty() {
                Some("Type a name for the form.")
            } else if qs(v).iter().all(|q| q["kind"] == "text") {
                Some("Add at least one question.")
            } else {
                None
            }
        })
    };
    let save = move || {
        let mut sent = d.get_untracked();
        let setup = to_setup(&sent);
        let url = id
            .get_untracked()
            .map_or_else(base, |i| format!("{}/{i}", base()));
        busy.set(true);
        spawn_local(async move {
            let r = api("POST", &url, Some(setup)).await;
            // The stored form, read while Save is still off.
            let stored = match &r {
                Ok(v) if !busy.is_disposed() => match v["id"].as_i64().or_else(|| id.get_untracked()) {
                    Some(i) => Some(api("GET", &format!("{}/{i}", base()), None).await),
                    None => None,
                },
                _ => None,
            };
            if busy.is_disposed() {
                return;
            }
            busy.set(false);
            match r {
                Ok(v) => {
                    if id.get_untracked().is_none() {
                        id.set(v["id"].as_i64());
                    }
                    match stored {
                        Some(Ok(f)) => {
                            let mut now = d.get_untracked();
                            take_stored(&mut now, &mut sent, &draft(f["setup"].clone()));
                            if d.with_untracked(|d| *d != now) {
                                d.set(now);
                            }
                        }
                        Some(Err(e)) => msg.err(e),
                        None => {}
                    }
                    orig.set(sent);
                    msg.done("Saved.");
                    reload.try_run(());
                }
                Err(e) => {
                    msg.refused(e);
                    reload.try_run(());
                }
            }
        })
    };
    crate::guard::guard(
        move || {
            d.try_with(|v| orig.with(|o| !crate::same::same_draft(v, o)))
                .unwrap_or(false)
        },
        move || busy.try_get().unwrap_or(false),
        move || why().map(String::from),
        save,
    );
    // Leaving asks through the one leave guard: save, discard or stay.
    let back = move || crate::guard::leave(move || on_close.run(()));
    let as_template = move || {
        let v = to_setup(&d.get_untracked());
        ask(
            Ask::new("Save as a template")
                .text("Name of the template:")
                .input(s(&v["name"]))
                .yes("Save"),
            move |name| {
                let mut v = v;
                v["name"] = json!(name.trim());
                let url = format!("/api/guilds/{}/form-templates", g.get_value());
                spawn_local(async move {
                    match api("POST", &url, Some(v)).await {
                        Ok(_) => {
                            msg.done("Template saved.");
                            reload.try_run(());
                        }
                        Err(e) => {
                            msg.refused(e);
                            reload.try_run(());
                        }
                    }
                })
            },
        )
    };
    let set_kind = move |k: &'static str| {
        d.update(|v| {
            v["kind"] = json!(k);
            if k == "application" {
                v["body"]["anonymous"] = json!(false);
            }
        })
    };
    let summary = move || {
        let n = d.with(advanced_on);
        (n > 0).then(|| format!("Advanced: {n} setting{} on", if n == 1 { "" } else { "s" }))
    };
    let tabs = move || {
        let mut t = vec![
            Tab::state("questions", "Questions"),
            Tab::state("review", "Review"),
            Tab::state("advanced", "Advanced"),
        ];
        if total > 0 && id.get().is_some() {
            t.push(Tab::state("responses", "Responses"));
        }
        t
    };
    let g2 = guild.clone();
    view! {
        <div class="row"><crate::common::Back label="Forms" on_back=move |_| back() /><span class="sp"></span>
            <div class="tog"><label for="fm-open-now">"Accepting responses"</label>
                <input id="fm-open-now" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["open"] == true)
                    on:change=move |e| {
                        let c = event_target_checked(&e);
                        if !c && orig.with(|o| o["body"]["channel"]["mode"] == "made") {
                            // The switch stays on until staff confirm.
                            event_target::<web_sys::HtmlInputElement>(&e).set_checked(true);
                            ask(Ask::new("Switch Accepting responses off?").text(MADE_NOTE).yes("Switch off"),
                                move |_| d.update(|v| v["open"] = json!(false)));
                        } else {
                            d.update(|v| v["open"] = json!(c))
                        }
                    } /></div>
            <button class="ghost" disabled=move || busy.get() || why().is_some() on:click=move |_| as_template()>"Save as template"</button>
            <button disabled=move || busy.get() || why().is_some() title=move || why().unwrap_or("") on:click=move |_| save()>{busy_label(move || busy.get(), "Save")}</button></div>
        <div class="card">
            <div class="row"><label for="fm-name">"Name"</label>
                <input id="fm-name" maxlength=limits("name").as_i64().unwrap_or(45).to_string() placeholder="Staff application"
                    prop:value=move || d.with(|v| s(&v["name"])) on:input=move |e| { let t = event_target_value(&e); d.update(|v| v["name"] = json!(t)) } /></div>
            <div class="row"><label for="fm-desc">"Description"</label>
                <input id="fm-desc" maxlength=limits("description").as_i64().unwrap_or(1000).to_string() placeholder="Shown above the questions. Optional."
                    prop:value=move || d.with(|v| s(&v["description"])) on:input=move |e| { let t = event_target_value(&e); d.update(|v| v["description"] = json!(t)) } /></div>
        </div>
        {move || summary().map(|t| view! { <p class="muted small">{t}</p> })}
        <PageTabs tabs=tabs() active=Signal::derive(move || tab.get().to_string()) on_pick=Callback::new(move |k| tab.set(k)) />
        {move || match tab.get() {
            "review" => view! { <Review d dc set_kind /> }.into_any(),
            "advanced" => view! { <Advanced d dc orig data msg guild=guild.clone() /> }.into_any(),
            "responses" => view! { <crate::formresp::Responses guild=g2.clone() id=id.get_untracked().unwrap_or(0) kind=Signal::derive(move || d.with(|v| s(&v["kind"]))) dc /> }.into_any(),
            _ => view! { <Questions d id guild=g2.clone() limits=Signal::derive(move || data.with(|v| v.as_ref().map_or(Value::Null, |v| v["limits"].clone()))) /> }.into_any(),
        }}
        <Toast msg />
    }
}

#[component]
fn Review(
    d: RwSignal<Value>,
    dc: RwSignal<Value>,
    set_kind: impl Fn(&'static str) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let is = move |k: &'static str| d.with(|v| v["kind"] == k);
    view! {
        <div class="card">
            <h2>"What happens to a response"</h2>
            <div class="chipset" role="group" aria-label="what happens to a response">
                <button class="chip" class:on=move || is("application") on:click=move |_| set_kind("application")>"Accept or deny"</button>
                <button class="chip" class:on=move || is("form") on:click=move |_| set_kind("form")>"Only collect"</button>
            </div>
            <p class="muted small hint">{move || if is("application") { "Staff read each response and accept or deny it." } else { "Brim only collects the answers. Staff read them on the Responses tab." }}</p>
            <div class="row"><label>"Review channel"<crate::common::Tip text="Staff always read responses here on the dashboard. Pick a channel to show them there too." /></label>
                <ListPick items=Signal::derive(move || items(&dc.get(), "channels"))
                    get=Signal::derive(move || d.with(|v| s(&v["body"]["review_channel"])))
                    set=Callback::new(move |x: String| d.update(|v| v["body"]["review_channel"] = if x.is_empty() { Value::Null } else { json!(x) }))
                    none="no review channel" label="review channel" /></div>
        </div>
    }
}

/// The messages Brim sends for a form, as members and staff see them; each opens its editor.
#[component]
fn BotMessages(guild: String, d: RwSignal<Value>) -> impl IntoView {
    let is = move |k: &'static str| d.with(|v| v["kind"] == k);
    let title = move || d.with(|v| s(&v["name"]));
    let sample = move || -> Vec<(&'static str, String)> {
        vec![
            ("form_title", title()),
            ("response_number", "12".into()),
            ("applicant", "A member".into()),
            ("response_status", "Waiting".into()),
            ("answers", "**Question**\nAn answer".into()),
        ]
    };
    let pages = move || {
        d.with(|v| v["body"]["questions"].as_array().map_or(0, Vec::len))
            .div_ceil(5)
    };
    let sent = Signal::derive(move || {
        sample()
            .into_iter()
            .filter(|(k, _)| *k == "form_title" || *k == "response_number")
            .collect::<Vec<_>>()
    });
    let paged = Signal::derive(move || {
        vec![
            ("form_title", title()),
            ("page_number", "1".into()),
            ("page_count", pages().to_string()),
        ]
    });
    let result = Signal::derive(move || {
        vec![
            ("form_title", title()),
            ("guild.name", "Your server".into()),
            ("reason", "Thanks for applying.".into()),
        ]
    });
    let all = Signal::derive(sample);
    // Memos, so a change of the form draws no preview again.
    let in_parts = Memo::new(move |_| pages() > 1);
    let reviewed = Memo::new(move |_| is("application"));
    let g = StoredValue::new(guild);
    view! {
        <div class="card">
            <h2>"Messages Brim sends"</h2>
            <p class="muted small hint">"Brim adds the buttons itself."</p>
            <h3>"After a member sends"</h3>
            <MessagePreview guild=g.get_value() key="form.sent" vars=sent />
            {move || in_parts.get().then(|| view! {
                <h3>"After each pop-up"</h3>
                <MessagePreview guild=g.get_value() key="form.page_saved" vars=paged /> })}
            {move || reviewed.get().then(|| view! {
                <h3>"Post in the review channel"</h3>
                <MessagePreview guild=g.get_value() key="form.review" vars=all />
                <h3>"Message to an accepted member"</h3>
                <MessagePreview guild=g.get_value() key="form.accepted" vars=result />
                <h3>"Message to a denied member"</h3>
                <MessagePreview guild=g.get_value() key="form.denied" vars=result /> })}
        </div>
    }
}

#[component]
fn Advanced(
    guild: String,
    d: RwSignal<Value>,
    dc: RwSignal<Value>,
    orig: RwSignal<Value>,
    data: RwSignal<Option<Value>>,
    msg: Msg,
) -> impl IntoView {
    let flag = move |path: &'static str, key: &'static str| {
        move |e: leptos::ev::Event| {
            let c = event_target_checked(&e);
            d.update(|v| v[path][key] = json!(c))
        }
    };
    let on = move |path: &'static str, key: &'static str| move || d.with(|v| v[path][key] == true);
    let days = move |key: &'static str| {
        move |e: leptos::ev::Event| {
            let n = event_target_value(&e).parse::<u32>().unwrap_or(0);
            d.update(|v| v["req"][key] = json!(n))
        }
    };
    let mode = move |m: &'static str| {
        d.with(|v| {
            v["body"]["channel"]["mode"] == m
                || (m == "none" && v["body"]["channel"]["mode"].is_null())
        })
    };
    let set_mode = move |m: &'static str| {
        // A press on the chosen chip keeps the picked channel.
        if mode(m) {
            return;
        }
        d.update(|v| {
            v["body"]["channel"] = json!({"mode": m, "id": null});
        })
    };
    let ready = move || data.with(|v| v.as_ref().is_some_and(|v| v["anonymous_ready"] == true));
    let collects = move || d.with(|v| v["kind"] == "form");
    let tickets_ok = move || {
        data.with(|v| v.as_ref().is_some_and(|v| v["tickets"]["enabled"] == true))
            && !on("body", "anonymous")()
    };
    let ticket_types = Signal::derive(move || {
        data.with(|v| {
            v.as_ref()
                .and_then(|v| v["tickets"]["types"].as_array().cloned())
                .unwrap_or_default()
        })
        .iter()
        .map(|t| (s(&t["name"]), s(&t["name"])))
        .collect::<Vec<_>>()
    });
    view! {
        <div class="card">
            <h2>"Who can answer"</h2>
            <Roles dc d key="required" label="Needs these roles" />
            <div class="row"><label for="fm-all">"Needs all of them"</label>
                <input id="fm-all" type="checkbox" class="sw" role="switch" prop:checked=on("req", "required_all") on:change=flag("req", "required_all") /></div>
            <Roles dc d key="blocked" label="Never with these roles" />
            <Roles dc d key="bypass" label="These roles skip age, time and needed roles" />
            <div class="row"><label for="fm-age">"Account age (days)"</label>
                <input id="fm-age" type="number" min="0" prop:value=move || d.with(|v| v["req"]["min_age_days"].as_u64().unwrap_or(0).to_string()) on:change=days("min_age_days") /></div>
            <div class="row"><label for="fm-time">"Time in the server (hours)"</label>
                <input id="fm-time" type="number" min="0" prop:value=move || d.with(|v| v["req"]["min_member_hours"].as_u64().unwrap_or(0).to_string()) on:change=days("min_member_hours") /></div>
            <div class="row"><label for="fm-raid">"Block raid joiners"<crate::common::Tip text="Quarantined or timed out members cannot answer any form." /></label>
                <input id="fm-raid" type="checkbox" class="sw" role="switch" prop:checked=on("req", "block_raid_joiners") on:change=flag("req", "block_raid_joiners") /></div>
        </div>
        <div class="card">
            <h2>"Answering"</h2>
            <div class="row"><label for="fm-edit">"Members can change their answer"<crate::common::Tip text="Until staff decide on it." /></label>
                <input id="fm-edit" type="checkbox" class="sw" role="switch" prop:checked=on("body", "edit") on:change=flag("body", "edit") /></div>
            <div class="row"><label for="fm-several">"Members can answer more than once"</label>
                <input id="fm-several" type="checkbox" class="sw" role="switch" prop:checked=on("body", "several") on:change=flag("body", "several") /></div>
            <div class="row"><label for="fm-cool">"Wait between answers"</label>
                <input id="fm-cool" placeholder="none, or 1h, 7d"
                    prop:value=move || d.with(|v| v["body"]["cooldown_secs"].as_i64().filter(|n| *n > 0).map(fmt_duration).unwrap_or_default())
                    on:change=move |e| {
                        let t = event_target_value(&e);
                        match (t.trim().is_empty(), parse_duration(&t)) {
                            (true, _) => d.update(|v| v["body"]["cooldown_secs"] = json!(0)),
                            (_, Some(n)) => d.update(|v| v["body"]["cooldown_secs"] = json!(n)),
                            _ => msg.err("Type a time, for example 1h or 7d."),
                        }
                    } /></div>
            <div class="row"><label for="fm-open">"Opens at"</label>
                <input id="fm-open" type="datetime-local" prop:value=move || d.with(|v| local_of(&v["opens_at"]))
                    on:change=move |e| { let t = iso_of(&event_target_value(&e)); d.update(|v| v["opens_at"] = t) } /></div>
            <div class="row"><label for="fm-close">"Closes at"<crate::common::Tip text="Leave empty for no time. At most one year ahead." /></label>
                <input id="fm-close" type="datetime-local" prop:value=move || d.with(|v| local_of(&v["closes_at"]))
                    on:change=move |e| { let t = iso_of(&event_target_value(&e)); d.update(|v| v["closes_at"] = t) } /></div>
            <div class="row"><label for="fm-anon">"Anonymous"</label>
                <input id="fm-anon" type="checkbox" class="sw" role="switch" prop:checked=on("body", "anonymous")
                    disabled=move || !collects() || !ready() on:change=flag("body", "anonymous") /></div>
            <p class="muted small hint">{move || if !collects() { "Only for a form that only collects answers." } else if !ready() { "Needs the forms key on the server. See DEPLOY.md, Forms key." } else { "Brim keeps no member ID with the answers. Staff see Anonymous." }}</p>
        </div>
        <div class="card">
            <h2>"Roles and pings"</h2>
            <Roles dc d path="body" key="ping_roles" max=5 label="Ping these roles for each response" />
            <Roles dc d path="body" key="roles_on_submit" max=10 label="Give these roles when a member sends" />
            <p class="muted small hint">"Changing the roles Brim gives needs an Owner, Extra Owner or Trusted Admin and a fresh 2FA code."</p>
        </div>
        <div class="card">
            <h2>"Tickets"</h2>
            <div class="row"><label for="fm-tk">"Open a ticket for each response"</label>
                <input id="fm-tk" type="checkbox" class="sw" role="switch" prop:checked=on("body", "ticket_each")
                    disabled=move || !tickets_ok() on:change=flag("body", "ticket_each") /></div>
            <p class="muted small hint">{move || if tickets_ok() { "Staff can also press Open ticket on one response." } else { "Turn on Tickets to use this. Not for anonymous forms." }}</p>
            <div class="row"><label>"Ticket type"</label>
                <ListPick items=ticket_types
                    get=Signal::derive(move || d.with(|v| s(&v["body"]["ticket_type"])))
                    set=Callback::new(move |x: String| d.update(|v| v["body"]["ticket_type"] = json!(x)))
                    none="first type" label="ticket type" disabled=Signal::derive(move || !tickets_ok()) /></div>
        </div>
        <div class="card">
            <h2>"Channel for this form"</h2>
            <div class="chipset" role="group" aria-label="channel for this form">
                <button class="chip" class:on=move || mode("none") on:click=move |_| set_mode("none")>"None"</button>
                <button class="chip" class:on=move || mode("pick") on:click=move |_| set_mode("pick")>"Pick a channel"</button>
                <button class="chip" class:on=move || mode("made") on:click=move |_| set_mode("made")>"Brim makes one"</button>
            </div>
            {move || mode("pick").then(|| view! {
                <div class="row"><label>"Channel"</label>
                    <ListPick items=Signal::derive(move || items(&dc.get(), "channels"))
                        get=Signal::derive(move || d.with(|v| s(&v["body"]["channel"]["id"])))
                        set=Callback::new(move |x: String| d.update(|v| v["body"]["channel"]["id"] = if x.is_empty() { Value::Null } else { json!(x) }))
                        none="no channel" label="channel for this form" /></div>
            })}
            <p class="muted small hint">{move || match d.with(|v| s(&v["body"]["channel"]["mode"])).as_str() {
                "pick" => "Brim posts the form's button here when the form opens, and takes its own post away when it closes. The channel stays as it is.".to_string(),
                "made" => format!("Brim makes the channel when you save, so staff can announce the coming form there by hand. Brim posts the form's button there when the form opens. {MADE_NOTE}"),
                _ => "Staff can announce a coming form in a channel. Brim posts the form's button there when the form opens.".to_string(),
            }}</p>
            {move || (orig.with(|o| o["body"]["channel"]["mode"] == "made") && !mode("made")).then(|| view! {
                <p class="muted small hint">"Saving removes the channel Brim made. Its messages go with it."</p>
            })}
        </div>
        <BotMessages guild=guild.clone() d />
    }
}

/// The ways to answer, the questions and the preview.
#[component]
fn Questions(
    d: RwSignal<Value>,
    id: RwSignal<Option<i64>>,
    guild: String,
    limits: Signal<Value>,
) -> impl IntoView {
    let ids = Memo::new(move |_| d.with(|v| qs(v).iter().map(|q| s(&q["id"])).collect::<Vec<_>>()));
    let open = RwSignal::new(String::new());
    let fresh = RwSignal::new(String::new());
    let to_add = RwSignal::new("short");
    let pickers = move || d.with(|v| qs(v).iter().any(|q| is_picker(&s(&q["kind"]))));
    let reorder = move |(from, to): (usize, usize)| {
        d.update(|v| {
            if let Some(a) = v["body"]["questions"]
                .as_array_mut()
                .filter(|a| from != to && from < a.len() && to < a.len())
            {
                let q = a.remove(from);
                a.insert(to, q);
            }
        })
    };
    let sorter = Sorter::new(Callback::new(move |l: crate::sortplan::Landing| {
        reorder(l.pair())
    }));
    let max_q = move || limits.with(|l| l["questions"].as_u64().unwrap_or(100)) as usize;
    let add = move || {
        let k = to_add.get_untracked();
        d.update(|v| {
            let id = new_id(v, js_sys::Date::now() as u64);
            let mut q = json!({"id": id, "kind": k, "title": "", "required": k != "text"});
            if has_options(k) {
                q["options"] = json!([{"label": "Option 1"}, {"label": "Option 2"}]);
            }
            if v["body"]["questions"].is_null() {
                v["body"]["questions"] = json!([]);
            }
            if is_picker(k) {
                v["body"]["ways"]["dm"] = json!(false);
            }
            fresh.set(id.clone());
            open.set(id);
            if let Some(a) = v["body"]["questions"].as_array_mut() {
                a.push(q);
            }
        })
    };
    let pv = RwSignal::new("popup");
    // The form's page, once it is saved: staff can post it anywhere.
    let gl = StoredValue::new(guild.clone());
    let web_link = move || {
        id.get().map(|id| {
            let origin = web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default();
            format!("{origin}/#/form/{}/{id}", gl.get_value())
        })
    };
    let copied = RwSignal::new(None::<bool>);
    let on = move |w: &str| d.with(|v| v["body"]["ways"][w] == true || (w == "popup" && v["body"]["ways"]["popup"].is_null()));
    let ways_on = move || ["popup", "dm", "web"].iter().filter(|w| on(w)).count();
    let gm = StoredValue::new(guild.clone());
    let way = move |key: &'static str,
                    label: &'static str,
                    line: Signal<String>| {
        view! {
            <button class="chip" class:on=move || pv.get() == key
                title=move || line.get() on:click=move |_| pv.set(key)>{label}</button>
        }
    };
    let pop_line = Signal::derive(move || {
        let n = d.with(pages);
        if n > 1 {
            format!("{n} Discord pop-ups in a row")
        } else {
            "One Discord pop-up".into()
        }
    });
    let dm_line = Signal::derive(move || {
        if pickers() {
            "Member, role and channel questions cannot be answered in DMs.".into()
        } else {
            "One question at a time in a DM.".into()
        }
    });
    view! {
        <div class="fsplit">
            <div class="fside">
                <div class="card">
                    <h2>"Ways to answer"</h2>
                    <div class="chipset" role="group" aria-label="ways to answer">
                        {way("popup", "Pop-up", pop_line)}
                        {way("dm", "DM", dm_line)}
                        {way("web", "Website", Signal::derive(|| "A page with a Discord login.".to_string()))}
                    </div>
                    <div class="row"><div class="tog"><label for="fm-way">"Use this way"</label>
                        <input id="fm-way" type="checkbox" class="sw" role="switch" disabled=move || pv.get() == "dm" && pickers()
                            prop:checked=move || d.with(|v| v["body"]["ways"][pv.get()] != false && !(pv.get() == "dm" && pickers()))
                            on:change=move |e| { let on = event_target_checked(&e); d.update(|v| v["body"]["ways"][pv.get_untracked()] = json!(on)) } /></div></div>
                    {move || (pv.get() == "dm").then(|| view! {
                        <div class="row"><div class="tog"><label for="fm-dmembed">"Send as an embed"</label>
                            <input id="fm-dmembed" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["body"]["dm_embed"] == true)
                                on:change=move |e| { let on = event_target_checked(&e); d.update(|v| v["body"]["dm_embed"] = json!(on)) } /></div>
                            {move || d.with(|v| v["body"]["dm_embed"] == true).then(|| view! {
                                <MessagePreview guild=gm.get_value() key="form.dm_question" /> })}</div>
                    })}
                    {move || (pv.get() == "web").then(|| view! {
                        <div class="row"><div class="tog"><label for="fm-outcasts">"Banned and quarantined people may answer"<crate::common::Tip text="Only on the website. They log in with Discord and pick the server. Such a form cannot give roles or open tickets." /></label>
                            <input id="fm-outcasts" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["body"]["outcasts"] == true)
                                on:change=move |e| { let on = event_target_checked(&e); d.update(|v| v["body"]["outcasts"] = json!(on)) } /></div></div>
                        {web_link().map(|l| { let l2 = l.clone(); view! {
                            <div class="row"><code class="fullrow">{l}</code><button class="ghost" on:click=move |_| { let t = l2.clone(); spawn_local(async move { copied.set(Some(copy_text(&t).await)) }) }>{move || copy_label(copied.get())}</button></div> }})}
                    })}
                    {move || (ways_on() > 1).then(|| view! {
                        <div class="row"><label for="fm-opens">"Button opens"</label>
                            <select id="fm-opens" on:change=move |e| { let w = event_target_value(&e); d.update(|v| v["body"]["opens"] = json!(w)) }>
                                {[("popup", "Pop-up"), ("dm", "DM"), ("choose", "Let the member choose")].into_iter().map(|(k, l)| view! {
                                    <option value=k disabled=move || k != "choose" && !on(k)
                                        selected=move || d.with(|v| v["body"]["opens"].as_str().unwrap_or("popup") == k)>{l}</option> }).collect_view()}
                            </select></div> })}
                    <p class="muted small hint">{move || match pv.get() { "popup" => pop_line.get(), "dm" => dm_line.get(), _ => "A page with a Discord login.".to_string() }}</p>
                </div>
                <div class="row"><h2>"Questions"</h2><span class="sp"></span><Count n=Signal::derive(move || ids.with(Vec::len)) key="questions" /></div>
                <p class="sr" id="fq-hint">"Use the grip to drag a question."</p>
                {move || {
                    let list = ids.get();
                    if list.is_empty() {
                        return view! { <p class="muted">"No questions yet. Pick a type below and press Add question."</p> }.into_any();
                    }
                    let n = list.len();
                    list.into_iter().enumerate().map(|(i, id)| view! { <QRow i n id d open fresh sorter limits /> }).collect_view().into_any()
                }}
                <div class="row">
                    <select aria-label="kind to add" on:change=move |e| { let k = event_target_value(&e); to_add.set(KINDS.iter().find(|x| x.0 == k).map_or("short", |x| x.0)) }>
                        {["Text", "Choose", "Pick from the server", "Show text"].into_iter().map(|grp| view! {
                            <optgroup label=grp>{KINDS.iter().filter(|x| x.2 == grp).map(|x| view! { <option value=x.0 selected=x.0 == "short">{x.1}</option> }).collect_view()}</optgroup>
                        }).collect_view()}
                    </select>
                    <AddButton label="Add question" attr:disabled=move || { ids.with(Vec::len) >= max_q() } on:click=move |_| add() />
                </div>
            </div>
            <div class="fview">
                {move || match pv.get() {
                    "popup" => view! { <PopupPreview d /> }.into_any(),
                    "dm" => view! { <DmPreview d guild=guild.clone() /> }.into_any(),
                    _ => view! { <WebPreview d /> }.into_any(),
                }}
            </div>
        </div>
    }
}

/// One question: a row with its type and text, and the fields below when it is open.
#[component]
fn QRow(
    i: usize,
    n: usize,
    id: String,
    d: RwSignal<Value>,
    open: RwSignal<String>,
    fresh: RwSignal<String>,
    sorter: Sorter,
    limits: Signal<Value>,
) -> impl IntoView {
    let id = StoredValue::new(id);
    let q = move || {
        d.with(|v| {
            qpos(v, &id.get_value())
                .map(|p| v["body"]["questions"][p].clone())
                .unwrap_or(Value::Null)
        })
    };
    let kind = move || s(&q()["kind"]);
    let set = move |f: &dyn Fn(&mut Value)| {
        d.update(|v| {
            if let Some(p) = qpos(v, &id.get_value()) {
                f(&mut v["body"]["questions"][p])
            }
        })
    };
    let text = move |key: &'static str| {
        move |e: leptos::ev::Event| {
            let t = event_target_value(&e);
            set(&|q| q[key] = json!(t))
        }
    };
    let lim = move |k: &str, d: i64| limits.with(|l| l[k].as_i64().unwrap_or(d)).to_string();
    let chk = RwSignal::new(!s(&q()["pattern"]).is_empty());
    let is_open = Signal::derive(move || open.get() == id.get_value());
    let appear = fresh.get_untracked() == id.get_value();
    let remove = move || {
        d.update(|v| {
            if let Some(p) = qpos(v, &id.get_value()) {
                if let Some(a) = v["body"]["questions"].as_array_mut() {
                    a.remove(p);
                }
            }
        });
    };
    let duplicate = move || {
        d.update(|v| {
            if let Some(p) = qpos(v, &id.get_value()) {
                let mut c = v["body"]["questions"][p].clone();
                c["id"] = json!(new_id(v, js_sys::Date::now() as u64));
                if let Some(a) = v["body"]["questions"].as_array_mut() {
                    a.insert(p + 1, c);
                }
            }
        })
    };
    let change_kind = move |e: leptos::ev::Event| {
        let k = event_target_value(&e);
        let Some(k) = KINDS.iter().find(|x| x.0 == k).map(|x| x.0) else {
            return;
        };
        set(&|q| {
            q["kind"] = json!(k);
            if has_options(k) && q["options"].as_array().is_none_or(|a| a.len() < 2) {
                q["options"] = json!([{"label": "Option 1"}, {"label": "Option 2"}]);
            }
            if !typed(k) {
                q["pattern"] = json!("");
            }
        });
        if is_picker(k) {
            d.update(|v| v["body"]["ways"]["dm"] = json!(false));
        }
    };
    let summary = move || {
        let t = s(&q()["title"]);
        if t.is_empty() {
            "Untitled".to_string()
        } else {
            t
        }
    };
    view! {
        <div class="card fq" role="listitem" aria-describedby="fq-hint" data-i=i.to_string()>
            <div class="row fqh">
                <Grip sorter />
                <b class="fqt">{summary}</b>
                <button class="ghost" aria-expanded=move || is_open.get().to_string() on:click=move |_| open.set(if is_open.get_untracked() { String::new() } else { id.get_value() })>{move || if is_open.get() { "Close" } else { "Edit" }}</button>
            </div>
            <div class="row fqc"><span class="chip">{move || kind_label(&kind())}</span>
                {move || (q()["required"] == true && kind() != "text").then(|| view! { <span class="chip">"Required"</span> })}</div>
            <Grow when=is_open appear>
                <div class="fqb">
                    <div class="row"><label>"Type"</label>
                        <select aria-label="question type" on:change=change_kind>
                            {["Text", "Choose", "Pick from the server", "Show text"].into_iter().map(|grp| view! {
                                <optgroup label=grp>{KINDS.iter().filter(|x| x.2 == grp).map(|x| view! { <option value=x.0 selected=move || kind() == x.0>{x.1}</option> }).collect_view()}</optgroup>
                            }).collect_view()}
                        </select></div>
                    {move || (kind() != "text").then(|| view! {
                        <div class="row"><label>"Question"</label>
                            <input maxlength=lim("title", 45) prop:value=move || s(&q()["title"]) on:input=text("title") /></div>
                    })}
                    <div class="row"><label>{move || if kind() == "text" { "Text" } else { "Help text" }}</label>
                        <input maxlength=move || if kind() == "text" { lim("block", 1000) } else { lim("hint", 100) } prop:value=move || s(&q()["description"]) on:input=text("description") /></div>
                    {move || typed(&kind()).then(|| view! {
                        <div class="row"><label>"Example answer"</label>
                            <input maxlength=lim("hint", 100) prop:value=move || s(&q()["placeholder"]) on:input=text("placeholder") /></div>
                    })}
                    {move || (kind() != "text").then(|| view! {
                        <div class="row"><label>"Required"</label>
                            <input type="checkbox" class="sw" role="switch" aria-label="required" prop:checked=move || q()["required"] == true
                                on:change=move |e| { let c = event_target_checked(&e); set(&|q| q["required"] = json!(c)) } /></div>
                    })}
                    {move || has_options(&kind()).then(|| view! { <Options d id=id.get_value() limits /> })}
                    {move || typed(&kind()).then(|| view! {
                        <div class="row"><label>"Length"</label>
                            <input type="number" min="0" aria-label="fewest characters" placeholder="from" prop:value=move || q()["min"].as_u64().map(|n| n.to_string()).unwrap_or_default()
                                on:change=move |e| { let n = num(&e); set(&|q| q["min"] = n.clone()) } />
                            <input type="number" min="1" aria-label="most characters" placeholder="up to" prop:value=move || q()["max"].as_u64().map(|n| n.to_string()).unwrap_or_default()
                                on:change=move |e| { let n = num(&e); set(&|q| q["max"] = n.clone()) } /></div>
                        <div class="row"><button class="ghost" aria-expanded=move || chk.get().to_string() on:click=move |_| chk.update(|c| *c = !*c)>"Answer check"</button></div>
                        <Grow when=chk>
                            <div class="row"><label>"Pattern"<crate::common::Tip text="The whole answer must match this regular expression." /></label>
                                <input maxlength=lim("pattern", 300) placeholder="for example [0-9]+" prop:value=move || s(&q()["pattern"]) on:input=text("pattern") /></div>
                        </Grow>
                    })}
                    {move || (kind() == "checkboxes" || is_picker(&kind())).then(|| view! {
                        <div class="row"><label>"Picks"</label>
                            <input type="number" min="1" aria-label="fewest picks" placeholder="from" prop:value=move || q()["min_picks"].as_u64().map(|n| n.to_string()).unwrap_or_default()
                                on:change=move |e| { let n = num(&e); set(&|q| q["min_picks"] = n.clone()) } />
                            <input type="number" min="1" aria-label="most picks" placeholder="up to" prop:value=move || q()["max_picks"].as_u64().map(|n| n.to_string()).unwrap_or_default()
                                on:change=move |e| { let n = num(&e); set(&|q| q["max_picks"] = n.clone()) } /></div>
                    })}
                    <div class="row"><span class="sp"></span>
                        <button class="ghost" disabled=move || { n >= limits.with(|l| l["questions"].as_u64().unwrap_or(100)) as usize } on:click=move |_| duplicate()>"Duplicate"</button>
                        <button class="danger" on:click=move |_| remove()>"Remove"</button></div>
                </div>
            </Grow>
        </div>
    }
}

/// The options of a choice, checkboxes or dropdown question.
#[component]
fn Options(d: RwSignal<Value>, id: String, limits: Signal<Value>) -> impl IntoView {
    let id = StoredValue::new(id);
    let opts = move || {
        d.with(|v| {
            qpos(v, &id.get_value())
                .and_then(|p| v["body"]["questions"][p]["options"].as_array().cloned())
                .unwrap_or_default()
        })
    };
    let edit = move |f: &dyn Fn(&mut Vec<Value>)| {
        d.update(|v| {
            if let Some(p) = qpos(v, &id.get_value()) {
                if !v["body"]["questions"][p]["options"].is_array() {
                    v["body"]["questions"][p]["options"] = json!([]);
                }
                if let Some(a) = v["body"]["questions"][p]["options"].as_array_mut() {
                    f(a)
                }
            }
        })
    };
    let top = move || {
        let dropdown = d.with(|v| {
            qpos(v, &id.get_value())
                .is_some_and(|p| v["body"]["questions"][p]["kind"] == "dropdown")
        });
        limits.with(|l| {
            l[if dropdown { "dropdown" } else { "options" }]
                .as_u64()
                .unwrap_or(10)
        }) as usize
    };
    let sorter = Sorter::new(Callback::new(move |l: crate::sortplan::Landing| {
        let (from, to) = l.pair();
        edit(&|a| {
            if from != to && from < a.len() && to < a.len() {
                let o = a.remove(from);
                a.insert(to, o);
            }
        })
    }));
    view! {
        <div class="opts">
            {move || { let n = opts().len(); (0..n).map(|i| view! {
                <div class="row fo" data-i=i.to_string()>
                    <Grip sorter />
                    <input aria-label="option" maxlength="100" placeholder="Option" prop:value=move || s(&opts()[i]["label"]) on:input=move |e| { let t = event_target_value(&e); edit(&|a| a[i]["label"] = json!(t)) } />
                    <input aria-label="option help text" maxlength="100" placeholder="Help text" prop:value=move || s(&opts()[i]["description"]) on:input=move |e| { let t = event_target_value(&e); edit(&|a| a[i]["description"] = json!(t)) } />
                    <crate::common::CloseButton label="remove this option" disabled={move || opts().len() <= 2} on:click=move |_| edit(&|a| { a.remove(i); }) />
                </div>
            }).collect_view() }}
            <div class="row"><AddButton label="Add option" attr:disabled=move || { opts().len() >= top() } on:click=move |_| edit(&|a| a.push(json!({"label": ""}))) />
                <span class="muted small">{move || format!("{} / {}", opts().len(), top())}</span></div>
        </div>
    }
}

/// What a question looks like on the website: the real controls, switched off.
fn web_field(q: &Value) -> AnyView {
    let (k, title, hint) = (s(&q["kind"]), s(&q["title"]), s(&q["description"]));
    let star = q["required"] == true && k != "text";
    let ph = s(&q["placeholder"]);
    let opts: Vec<String> = q["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| s(&o["label"]))
        .collect();
    let control = match k.as_str() {
        "paragraph" => view! { <textarea rows="3" disabled placeholder=ph></textarea> }.into_any(),
        "choice" => opts
            .into_iter()
            .map(|o| view! { <label class="opt"><input type="radio" disabled />{o}</label> })
            .collect_view()
            .into_any(),
        "checkboxes" => opts
            .into_iter()
            .map(|o| view! { <label class="opt"><input type="checkbox" disabled />{o}</label> })
            .collect_view()
            .into_any(),
        "dropdown" => view! { <select disabled><option>"Choose"</option></select> }.into_any(),
        "member" | "role" | "channel" => {
            view! { <input disabled placeholder=format!("Pick a {k}") /> }.into_any()
        }
        "text" => ().into_any(),
        _ => view! { <input disabled placeholder=ph /> }.into_any(),
    };
    let head = (k != "text").then(|| view! { <label>{title}{star.then_some(" *")}</label> });
    view! { <div class="fqw">{head}{(!hint.is_empty()).then(|| view! { <p class="muted small">{hint}</p> })}{control}</div> }.into_any()
}

#[component]
fn WebPreview(d: RwSignal<Value>) -> impl IntoView {
    view! {
        <div class="card fprev">
            <h2>{move || d.with(|v| { let n = s(&v["name"]); if n.is_empty() { "Form".to_string() } else { n } })}</h2>
            {move || { let t = d.with(|v| s(&v["description"])); (!t.is_empty()).then(|| view! { <p class="muted">{t}</p> }) }}
            {move || d.with(|v| qs(v).iter().map(web_field).collect_view())}
            <button disabled>"Send"</button>
        </div>
    }
}

#[component]
fn PopupPreview(d: RwSignal<Value>) -> impl IntoView {
    let page = RwSignal::new(0usize);
    view! {
        {move || { let n = d.with(pages); (n > 1).then(|| view! {
            <div class="chipset" role="group" aria-label="pop-up page">{(0..n).map(|p| view! {
                <button class="chip" class:on=move || page.get().min(n - 1) == p on:click=move |_| page.set(p)>{format!("Page {}", p + 1)}</button> }).collect_view()}</div> }) }}
        <div class="fmodal fprev">{move || d.with(|v| {
            let n = pages(v);
            let p = page.get().min(n - 1);
            let name: String = { let t = s(&v["name"]); if t.is_empty() { "Form".into() } else { t } };
            let title = if n > 1 { format!("{} ({}/{n})", name.chars().take(40).collect::<String>(), p + 1) } else { name };
            view! { <h3>{title}</h3>{qs(v).iter().skip(p * 5).take(5).map(web_field).collect_view()}
                <div class="row"><span class="sp"></span><button disabled>{if p + 1 < n { "Continue" } else { "Submit" }}</button></div> }
        })}</div>
    }
}

#[component]
fn DmPreview(d: RwSignal<Value>, guild: String) -> impl IntoView {
    let at = RwSignal::new(0usize);
    // The server's own "Form question (DM)" message for this question, drawn by the server.
    let shown = RwSignal::new(Value::Null);
    let turn = crate::common::Newest::new();
    // A memo: the server is asked only when the address changes, and a moment after the last key.
    let url = Memo::new(move |_| {
        let (on, name, q, p, n) = d.with(|v| {
            let all: Vec<Value> = qs(v)
                .into_iter()
                .filter(|q| !is_picker(&s(&q["kind"])))
                .collect();
            let p = at.get().min(all.len().saturating_sub(1));
            let q = all.get(p).cloned().unwrap_or(Value::Null);
            (
                v["body"]["dm_embed"] == true,
                s(&v["name"]),
                q,
                p,
                all.len(),
            )
        });
        if !on || n == 0 {
            return None;
        }
        let enc = |t: String| {
            js_sys::encode_uri_component(&t)
                .as_string()
                .unwrap_or_default()
        };
        let ask = if s(&q["kind"]) == "text" {
            String::new()
        } else {
            s(&q["title"])
        };
        Some(format!(
            "/api/guilds/{guild}/bot-messages/form.dm_question/shown?form_title={}&question_number={}&question_count={n}&question_title={}&question_help={}",
            enc(name), p + 1, enc(ask), enc(s(&q["description"]))
        ))
    });
    Effect::new(move |_| {
        let Some(url) = url.get() else { return };
        let me = turn.start();
        crate::pageload::after_change(move || {
            if !me() {
                return;
            }
            leptos::task::spawn_local(async move {
                if let Ok(v) = api("GET", &url, None).await {
                    if me() {
                        shown.try_set(v["message"].clone());
                    }
                }
            });
        });
    });
    view! {
        {move || d.with(|v| {
            let all: Vec<Value> = qs(v).into_iter().filter(|q| !is_picker(&s(&q["kind"]))).collect();
            let n = all.len();
            let Some(q) = all.get(at.get().min(n.saturating_sub(1))) else {
                return view! { <p class="muted">"Add a question to see it here."</p> }.into_any();
            };
            let (k, p) = (s(&q["kind"]), at.get().min(n - 1));
            let opts: Vec<Value> = q["options"].as_array().cloned().unwrap_or_default();
            let mut comp = match k.as_str() {
                "choice" => json!(opts.chunks(5).map(|r| json!({"components": r.iter().map(|o| json!({"type": 2, "style": 2, "label": s(&o["label"])})).collect::<Vec<_>>()})).collect::<Vec<_>>()),
                "dropdown" | "checkboxes" => json!([{"components": [{"type": 3, "placeholder": "Choose", "options": opts}]}]),
                _ => json!([]),
            };
            // The last row Brim adds under each question (forms_dm.rs `question`).
            let mut last = vec![];
            if k == "text" {
                last.push(json!({"type": 2, "style": 1, "label": "Continue", "emoji": {"name": "{e:approve}"}}));
            } else if q["required"] == false {
                last.push(json!({"type": 2, "style": 2, "label": "Skip"}));
            }
            last.push(json!({"type": 2, "style": 2, "label": "Cancel", "emoji": {"name": "{e:deny}"}}));
            if let Some(a) = comp.as_array_mut() {
                a.push(json!({"components": last}));
            }
            let hint = s(&q["description"]);
            let ask = if k == "text" { String::new() } else { s(&q["title"]) };
            let m = if v["body"]["dm_embed"] == true {
                let lines = [format!("Question {} of {n}", p + 1), format!("**{ask}**"), hint.clone()];
                match shown.get() {
                    Value::Null => json!({"content": "", "embeds": [{"title": s(&v["name"]), "color": 0xE77E1B, "description": lines.iter().filter(|l| !l.is_empty()).cloned().collect::<Vec<_>>().join("\n")}], "components": comp}),
                    mut m => { m["components"] = comp; m }
                }
            } else {
                json!({"content": format!("**{}**\nQuestion {} of {n}\n{ask}{}", s(&v["name"]), p + 1,
                    if hint.is_empty() { String::new() } else { format!("\n{hint}") }), "components": comp})
            };
            view! {
                <div class="row"><button class="ghost" disabled=p == 0 on:click=move |_| at.set(p - 1)>"Back"</button>
                    <button class="ghost" disabled={ p + 1 >= n } on:click=move |_| at.set(p + 1)>"Next"</button>
                    <span class="muted small">{format!("Question {} of {n}", p + 1)}</span></div>
                {crate::discord::bot(&m)}
            }.into_any()
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_save_does_not_send_back_a_passed_close_time() {
        let mut sent = json!({"name": "a", "open": true, "opens_at": null, "closes_at": "2026-01-01T00:00:00Z"});
        // Staff typed another name while the save ran.
        let mut d = sent.clone();
        d["name"] = json!("b");
        let stored = json!({"name": "a", "open": true, "opens_at": null, "closes_at": null});
        take_stored(&mut d, &mut sent, &stored);
        assert_eq!(d, json!({"name": "b", "open": true, "opens_at": null, "closes_at": null}));
        assert_eq!(sent, stored);
        // A time picked while the save ran stays.
        d["closes_at"] = json!("2027-01-01T00:00:00Z");
        take_stored(&mut d, &mut sent, &stored);
        d["closes_at"] = json!("2028-01-01T00:00:00Z");
        take_stored(&mut d, &mut sent, &stored);
        assert_eq!(d["closes_at"], "2028-01-01T00:00:00Z");
    }

    #[test]
    fn a_removed_question_id_does_not_come_back() {
        let v = json!({"body": {"questions": [{"id": "q1"}]}});
        assert_eq!(new_id(&v, 1_700_000_000_000), "q1700000000000");
        // Two questions in one millisecond, or a clock that is behind: still a new id.
        let v = json!({"body": {"questions": [{"id": "q1700000000000"}]}});
        assert_eq!(new_id(&v, 1_700_000_000_000), "q1700000000001");
    }
}
