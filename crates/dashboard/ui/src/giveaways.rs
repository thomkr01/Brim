//! Giveaways page: the settings card (on/off and the defaults of a new giveaway), links to the
//! three messages in the Message Builder, the Start form, and the running and ended giveaways with
//! their actions. Needs the Manage Giveaways permit perm (the server says so on refusal).
use crate::common::*;
use crate::form::{items, one_member, ListPick, Section};
use crate::giveaway_plans as plans;
use crate::records::{learn_names, named, who};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(crate) fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

pub(crate) fn now() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

/// "2d 12h", "90m", "1w": seconds; `None` when a part is not a number and a unit.
pub(crate) fn parse_duration(t: &str) -> Option<i64> {
    let mut total = 0i64;
    let mut any = false;
    for part in t.split_whitespace() {
        let (n, unit) = part.split_at(part.find(|c: char| !c.is_ascii_digit())?);
        let n: i64 = n.parse().ok()?;
        let unit = match unit {
            "s" => 1,
            "m" => 60,
            "h" => 3600,
            "d" => 86_400,
            "w" => 604_800,
            _ => return None,
        };
        total = total.checked_add(n.checked_mul(unit)?)?;
        any = true;
    }
    any.then_some(total)
}

/// Seconds as the text the "Runs for" box reads: "2d 3h 5m".
pub(crate) fn fmt_duration(secs: i64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    let t: Vec<String> = [(d, "d"), (h, "h"), (m, "m")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, u)| format!("{n}{u}"))
        .collect();
    if t.is_empty() {
        "1m".into()
    } else {
        t.join(" ")
    }
}

/// Role chips plus the shared picker, for one role list of the entry rules.
#[component]
pub(crate) fn Roles(
    dc: RwSignal<Value>,
    d: RwSignal<Value>,
    key: &'static str,
    label: &'static str,
    /// Where the list is: "req" (the entry rules) or "body" of a form.
    #[prop(default = "req")]
    path: &'static str,
    /// At most this many roles; 0: no limit here.
    #[prop(default = 0)]
    max: usize,
) -> impl IntoView {
    let get = move || crate::form::strs(&d.with(|v| v[path][key].clone()));
    let set = move |l: Vec<String>| d.update(|v| v[path][key] = json!(l));
    view! { <div class="row"><label>{label}</label><div class="pick">
        {move || get().into_iter().map(|id| {
            let name = items(&dc.get(), "roles").into_iter().find(|(i, _)| *i == id).map_or_else(|| id.clone(), |(_, l)| l);
            view! { <span class="chip">{name}" "<crate::common::CloseButton label={format!("remove from {label}")} on:click=move |_| { let mut l = get(); l.retain(|x| *x != id); set(l) } /></span> }
        }).collect_view()}
        <ListPick items=Signal::derive(move || { let on = get(); items(&dc.get(), "roles").into_iter().filter(|(i, l)| !on.contains(i) && !(path == "extras" && l == "@everyone")).collect() })
            get=Signal::derive(String::new) none="" label=label disabled=Signal::derive(move || max > 0 && get().len() >= max)
            set=Callback::new(move |id: String| { let mut l = get(); if !id.is_empty() && !l.contains(&id) { l.push(id); set(l) } }) />
    </div></div> }
}

/// How many ended giveaways the page's own read brings at most; "Show older" brings the ones after them.
const FIRST_ENDED: usize = 25;

/// The ended and cancelled giveaways of an answer.
fn ended_of(v: &Value) -> Vec<Value> {
    let all = v["giveaways"].as_array().into_iter().flatten();
    all.filter(|x| x["status"] != "running").cloned().collect()
}

/// At least `want` ended giveaways after the ones in `shown`, page by page, and whether more are left. One that ended
/// after the page was read moves the others a place down, so a row that is there already is left out.
async fn older_rows<F: std::future::Future<Output = Result<Value, String>>>(
    shown: &[Value],
    want: usize,
    read: impl Fn(usize) -> F,
) -> Result<(Vec<Value>, bool), String> {
    let (mut rows, mut skip) = (Vec::<Value>::new(), shown.len());
    loop {
        let v = read(skip).await?;
        let page = ended_of(&v);
        skip += page.len();
        for x in &page {
            if !shown.iter().chain(&rows).any(|o| o["id"] == x["id"]) {
                rows.push(x.clone());
            }
        }
        let left = v["more"] == true && !page.is_empty();
        if rows.len() >= want || !left {
            return Ok((rows, left));
        }
    }
}

#[component]
pub fn Giveaways(guild: String) -> impl IntoView {
    let g = StoredValue::new(guild.clone());
    let base = move || format!("/api/guilds/{}/giveaways", g.get_value());
    let data = RwSignal::new(None::<Value>);
    let failed = RwSignal::new(None::<String>);
    let dc = RwSignal::new(json!({}));
    let names = RwSignal::new(HashMap::<String, String>::new());
    let msg = Msg::default();
    let busy = RwSignal::new(false);
    // The open Start or Edit form ("id" null: a new giveaway). Made here, not in a click handler.
    let draft = RwSignal::new(None::<Value>);
    let d = RwSignal::new(Value::Null);
    let (host, sponsor) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let length = RwSignal::new(String::from("1d"));
    // The giveaway whose entrants are open, with the page.
    let people = RwSignal::new(None::<(i64, i64, Value)>);
    // Ended giveaways past the first page ("Show older"), and whether more are kept.
    let older = RwSignal::new(Vec::<Value>::new());
    let more = RwSignal::new(false);
    // The names of the people of the giveaways in an answer.
    let learn = move |rows: &[Value]| {
        let mut ids: Vec<String> = vec![];
        for x in rows {
            ids.extend(crate::form::strs(&x["winner_ids"]));
            ids.extend(crate::form::strs(&x["replaced"]));
            ids.extend([s(&x["host"]), s(&x["sponsor"])]);
        }
        learn_names(g.try_get_value().unwrap_or_default(), ids, names)
    };
    let ended_page = move |skip: usize| {
        let path = g.try_get_value().map(|g| format!("/api/guilds/{g}/giveaways/ended?skip={skip}"));
        async move { api("GET", &path.ok_or("")?, None).await }
    };
    // How many rows of "Show older" the page holds, or will hold once the read that runs is back.
    let want = StoredValue::new(0usize);
    // Only the newest read counts. `reading` keeps "Show older" off, as its place in the list can move.
    let (turn, reading) = (crate::common::Newest::new(), RwSignal::new(false));
    // Reads all that the page shows, the rows of "Show older" too: an action can change any of them.
    let load = move || {
        if g.is_disposed() {
            return;
        }
        let mine = turn.start();
        reading.set(true);
        spawn_local(async move {
            let r = async {
                let v = api("GET", &base(), None).await?;
                let first = ended_of(&v);
                let (old, left) = match want.try_get_value() {
                    Some(n) if n > 0 && first.len() >= FIRST_ENDED => older_rows(&first, n, ended_page).await?,
                    _ => (vec![], first.len() >= FIRST_ENDED),
                };
                learn(&[v["giveaways"].as_array().cloned().unwrap_or_default(), old.clone()].concat()).await;
                Ok((v, old, left))
            }
            .await;
            if !mine() {
                return;
            }
            reading.set(false);
            match r {
                Ok((v, old, left)) => {
                    crate::common::read_ok(failed);
                    more.set(left);
                    want.set_value(old.len());
                    // The same answer again draws nothing again.
                    if older.with_untracked(|o| *o != old) {
                        older.set(old);
                    }
                    if data.with_untracked(|d| d.as_ref() != Some(&v)) {
                        data.set(Some(v))
                    }
                }
                Err(e) => read_failed(e, data, failed, msg),
            }
        })
    };
    load();
    crate::modules::on_new_config(load);
    crate::form::load_discord(g.get_value(), dc, move |e| msg.err(e));
    let plans_url = move || format!("/api/guilds/{}/giveaway-plans", g.get_value());
    // One action at a time; the list reads again after it.
    let send = move |url: String, body: Value, done: &'static str| {
        busy.set(true);
        spawn_local(async move {
            let r = api("POST", &url, Some(body)).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(_) => {
                    draft.set(None);
                    msg.done(done);
                    // The bot draws, posts and cancels a moment later.
                    // replay: the giveaways after a press
                    set_timeout(load, std::time::Duration::from_secs(6));
                }
                Err(e) => msg.refused(e),
            }
            load();
        })
    };
    let act = move |path: String, body: Value, done: &'static str| {
        let url = if path.is_empty() {
            base()
        } else {
            format!("{}/{path}", base())
        };
        send(url, body, done)
    };
    // A saved template or plan with no claim time follows the server's default.
    let claim_default = move || {
        data.with_untracked(|v| v.as_ref().map(|v| v["limits"]["claim_default"].clone()))
            .unwrap_or_else(|| json!(48))
    };
    // Host, sponsor and length as the form opened them: they are kept beside the draft.
    let side = move || (host.get_untracked(), sponsor.get_untracked(), length.get_untracked());
    let start_side = StoredValue::new(None);
    let open_form = move |mut v: Value| {
        if v["claim_hours"].is_null() {
            v["claim_hours"] = claim_default();
        }
        host.set(s(&v["host"]));
        sponsor.set(s(&v["sponsor"]));
        if let Some(secs) = v["duration_secs"].as_i64() {
            length.set(fmt_duration(secs));
        }
        start_side.set_value(Some(side()));
        d.set(v.clone());
        draft.set(Some(v));
    };
    let start_new = move || {
        let defaults = data
            .with_untracked(|v| v.as_ref().map(|v| v["defaults"].clone()))
            .unwrap_or_else(|| json!({}));
        length.set("1d".into());
        let claim = data
            .with_untracked(|v| v.as_ref().map(|v| v["limits"]["claim_default"].clone()))
            .unwrap_or_else(|| json!(48));
        let extras = data
            .with_untracked(|v| v.as_ref().map(|v| v["extras"].clone()))
            .unwrap_or_else(|| json!({}));
        open_form(
            json!({"id": null, "channel": "", "prize": "", "winners": 1, "req": defaults, "claim_hours": claim, "extras": extras, "code": ""}),
        );
    };
    let new_plan = move || {
        start_new();
        d.update(|v| *v = plans::as_plan(v.take()));
        draft.set(Some(d.get_untracked()));
    };
    // A saved template or plan, or a giveaway, as a new Start form: same settings, no entry code.
    let copy_into_form = move |mut v: Value| {
        v["id"] = Value::Null;
        v["code"] = json!("");
        v["kind"] = Value::Null;
        if v["channel"].is_null() {
            v["channel"] = json!("");
        }
        open_form(v);
    };
    let duplicate = move |x: Value| {
        let mut v = x.clone();
        let secs = x["ends_at"].as_i64().unwrap_or(0) - x["created"].as_i64().unwrap_or(0);
        v["duration_secs"] = json!((secs / 60 * 60).max(60));
        copy_into_form(v);
    };
    let edit_saved = move |mut v: Value| {
        v["kind"] = json!(if v["spec"].is_null() {
            "template"
        } else {
            "plan"
        });
        if v["channel"].is_null() {
            v["channel"] = json!("");
        }
        open_form(v);
    };
    // The settings of a template go into the open form; the name, channel and schedule stay.
    let apply_template = move |t: Value| {
        host.set(s(&t["host"]));
        sponsor.set(s(&t["sponsor"]));
        length.set(fmt_duration(t["duration_secs"].as_i64().unwrap_or(86_400)));
        d.update(|v| {
            for k in ["prize", "winners", "claim_hours", "req", "extras"] {
                v[k] = t[k].clone();
            }
            if v["claim_hours"].is_null() {
                v["claim_hours"] = claim_default();
            }
        });
    };
    let delete_saved = move |v: Value| {
        let (id, name) = (v["id"].as_i64().unwrap_or(0), s(&v["name"]));
        ask(
            Ask::new(format!("Delete “{name}”?"))
                .text("Giveaways it already started keep running.")
                .yes("Delete")
                .danger(),
            move |_| {
                send(
                    format!("{}/{id}/delete", plans_url()),
                    json!({}),
                    "Deleted.",
                )
            },
        )
    };
    let save_form = move || {
        let mut v = d.get_untracked();
        let new = v["id"].is_null();
        v["host"] = json!(host.get_untracked());
        v["sponsor"] = json!(sponsor.get_untracked());
        let saved = matches!(v["kind"].as_str(), Some("plan" | "template"));
        if saved {
            v["duration_secs"] = json!(parse_duration(&length.get_untracked()).unwrap_or(0));
            if v["kind"] == "template" {
                v["channel"] = Value::Null;
                v["spec"] = Value::Null;
            }
            send(plans_url(), v, "Saved.");
        } else if new {
            v["duration_secs"] = json!(parse_duration(&length.get_untracked()).unwrap_or(0));
            act(
                String::new(),
                v,
                "Giveaway saved. Brim posts it in a few seconds.",
            );
        } else {
            act(
                v["id"].to_string(),
                v,
                "Saved! The message shows it within a minute.",
            );
        }
    };
    // Leaving the page with an open, changed Start form asks first.
    let editor = crate::guard::guard(
        move || {
            draft.try_with_untracked(|o| {
                o.as_ref().is_some_and(|o| {
                    d.try_with_untracked(|v| !crate::same::same_draft(v, o)) == Some(true)
                        || start_side.try_get_value().flatten() != Some(side())
                })
            }) == Some(true)
        },
        move || busy.try_get_untracked() == Some(true),
        || None,
        save_form,
    )
    // Save on a new giveaway starts it, so leaving never offers it.
    .unsent_as("Not started yet", "The giveaway is not started. Discard it?", move || {
        draft.try_get_untracked().flatten().is_some_and(|o| {
            o["id"].is_null() && !matches!(o["kind"].as_str(), Some("plan" | "template"))
        })
    })
    .discard(move || {
        draft.try_set(None);
    })
    .editor();
    // The open Start form as a template (a name is asked first).
    let save_template = move || {
        let mut v = d.get_untracked();
        v["host"] = json!(host.get_untracked());
        v["sponsor"] = json!(sponsor.get_untracked());
        let Some(secs) = parse_duration(&length.get_untracked()) else {
            return msg.err("Type how long it runs first, for example 2d or 1h 30m.");
        };
        v["duration_secs"] = json!(secs);
        v["id"] = Value::Null;
        v["channel"] = Value::Null;
        v["spec"] = Value::Null;
        ask(
            Ask::new("Save as a template")
                .text("Name of the template:")
                .input("")
                .yes("Save"),
            move |name| {
                v["name"] = json!(name.trim());
                send(plans_url(), v, "Template saved.");
            },
        )
    };
    let chan = move |id: &str| crate::form::name_of(&dc.get(), "channels", id);
    let form_view = move || {
        draft.get().map(|start| {
            let kind = s(&start["kind"]);
            let saved = kind == "plan" || kind == "template";
            let new = start["id"].is_null();
            // The fields of a whole giveaway: a new one, or a template or plan.
            let full = new || saved;
            let template = kind == "template";
            let title = match (kind.as_str(), new) {
                ("plan", true) => "New plan",
                ("plan", false) => "Change plan",
                ("template", _) => "Change template",
                (_, true) => "Start a giveaway",
                _ => "Change giveaway",
            };
            let templates = data
                .with_untracked(|v| v.as_ref().map(|v| v["plans"]["templates"].as_array().cloned().unwrap_or_default()))
                .unwrap_or_default();
            let close = move || editor.close(move || draft.set(None));
            let limits = data.with_untracked(|v| v.as_ref().map(|v| v["limits"].clone())).unwrap_or_default();
            let max_w = limits["winners"].as_i64().unwrap_or(100);
            let why = move || -> Option<&'static str> {
                let v = d.get();
                if saved && s(&v["name"]).trim().is_empty() {
                    return Some("Type a name.");
                }
                if full && !template && s(&v["channel"]).is_empty() {
                    return Some("Pick a channel.");
                }
                if s(&v["prize"]).trim().is_empty() {
                    return Some("Type the prize.");
                }
                if full && parse_duration(&length.get()).is_none() {
                    return Some("Type how long it runs, for example 2d or 1h 30m.");
                }
                if !saved && v["extras"]["reaction"] == true && !s(&v["code"]).trim().is_empty() {
                    return Some("An entry code needs the Enter button: turn reaction entry off.");
                }
                None
            };
            let num = move |key: &'static str| move |e: leptos::ev::Event| {
                let n: i64 = event_target_value(&e).parse().unwrap_or(0);
                d.update(|v| match key {
                    "winners" | "claim_hours" => v[key] = json!(n),
                    // An emptied field goes back to the default, not to 1 hour.
                    "role_hours" => v["extras"][key] = json!(if n < 1 { 168 } else { n }),
                    "thread_hours" => v["extras"][key] = json!(if n < 1 { 72 } else { n }),
                    _ => v["req"][key] = json!(n.max(0)),
                })
            };
            view! {
                <crate::common::Modal label={title} close=Callback::new(move |_| close())><div class="card">
                    <h2>{title}</h2>
                    {(new && !templates.is_empty()).then(|| view! {
                        <div class="row"><label>"Template"</label><div class="chipset" role="group" aria-label="templates">
                            {templates.iter().cloned().map(|t| view! { <button class="chip" on:click=move |_| apply_template(t.clone())>{s(&t["name"])}</button> }).collect_view()}
                        </div></div>
                    })}
                    {saved.then(|| view! {
                        <div class="row"><label for="gw-name">"Name"</label>
                            <input id="gw-name" maxlength=limits["name"].as_i64().unwrap_or(60).to_string() prop:value=move || d.with(|v| s(&v["name"])) on:input=move |e| { let t = event_target_value(&e); d.update(|v| v["name"] = json!(t)) } /></div>
                    })}
                    {(full && !template).then(|| view! {
                        <div class="row"><label>"Channel"</label>
                            <ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=Signal::derive(move || d.with(|v| s(&v["channel"]))) set=Callback::new(move |x: String| d.update(|v| v["channel"] = json!(x))) none="choose a channel" label="channel" /></div>
                    })}
                    <div class="row"><label for="gw-prize">"Prize"</label>
                        <input id="gw-prize" maxlength=limits["prize"].as_i64().unwrap_or(200).to_string() prop:value=move || d.with(|v| s(&v["prize"])) on:input=move |e| { let t = event_target_value(&e); d.update(|v| v["prize"] = json!(t)) } placeholder="Nitro for a month" /></div>
                    <div class="row"><label for="gw-winners">"Winners"</label>
                        <input id="gw-winners" type="number" min="1" max=max_w.to_string() prop:value=move || d.with(|v| v["winners"].to_string()) on:change=num("winners") /></div>
                    {full.then(|| view! {
                        <div class="row"><label for="gw-length">"Runs for"</label>
                            <input id="gw-length" prop:value=move || length.get() on:input=move |e| length.set(event_target_value(&e)) placeholder="2d, 12h or 1h 30m" /></div>
                        <div class="row"><label for="gw-claim">"Claim time (hours)"<crate::common::Tip text="Each winner presses Claim within this time. If not, Brim draws that place again (at most 3 times); a new winner has 24 hours." /></label>
                            <input id="gw-claim" type="number" min="1" max=limits["claim_hours"].as_i64().unwrap_or(720).to_string() prop:value=move || d.with(|v| v["claim_hours"].to_string()) on:change=num("claim_hours") /></div>
                        <div class="row"><label>"Host"</label>{one_member(host)}</div>
                        <div class="row"><label>"Sponsor"<crate::common::Tip text="Both are optional. The host cannot enter. The sponsor is shown on the message and cannot enter; the winners' message names them." /></label>{one_member(sponsor)}</div>
                    })}
                    <details class="more"><summary>"Who can enter"<crate::common::FoldArrow /></summary>
                        <Roles dc d key="required" label="Needs one of these roles" />
                        <Roles dc d key="blocked" label="Never with these roles" />
                        <Roles dc d key="bypass" label="These roles skip age, time and needed roles" />
                        <div class="row"><label for="gw-age">"Account age (days)"</label>
                            <input id="gw-age" type="number" min="0" prop:value=move || d.with(|v| v["req"]["min_age_days"].as_i64().unwrap_or(0).to_string()) on:change=num("min_age_days") /></div>
                        <div class="row"><label for="gw-member">"Time in the server (hours)"</label>
                            <input id="gw-member" type="number" min="0" prop:value=move || d.with(|v| v["req"]["min_member_hours"].as_i64().unwrap_or(0).to_string()) on:change=num("min_member_hours") /></div>
                        <div class="row"><label for="gw-raid">"Block raid joiners"<crate::common::Tip text="Quarantined members, Raider List entries and members the Join Gate caught can never enter." /></label>
                            <input id="gw-raid" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["req"]["block_raid_joiners"] == true) on:change=move |e| { let c = event_target_checked(&e); d.update(|v| v["req"]["block_raid_joiners"] = json!(c)) } /></div>
                        <Extra dc d max=limits["extra"].as_i64().unwrap_or(50) />
                    </details>
                    <details class="more"><summary>"Extras"<crate::common::FoldArrow /></summary>
                        {full.then(|| view! {
                            <Roles dc d path="extras" max=5 key="ping_roles" label="Ping these roles" />
                            <p class="muted small hint">"At most 5. Brim pings them above the message once, when the giveaway opens. Not on edits or the end."</p>
                            {move || { let l = crate::form::strs(&d.with(|v| v["extras"]["ping_roles"].clone())); (!l.is_empty()).then(|| { let r = items(&dc.get(), "roles"); let t = l.iter().map(|id| r.iter().find(|(i, _)| i == id).map_or(id.as_str(), |(_, n)| n.as_str())).collect::<Vec<_>>().join(" "); view! { <p class="small">"Above the message: "<b>{t}</b></p> } }) }}
                        })}
                        <div class="row"><label>"Winner role"</label>
                            <ListPick items=Signal::derive(move || items(&dc.get(), "roles")) get=Signal::derive(move || d.with(|v| s(&v["extras"]["winner_role"]))) set=Callback::new(move |x: String| d.update(|v| v["extras"]["winner_role"] = if x.is_empty() { Value::Null } else { json!(x) })) none="no role" label="winner role" /></div>
                        <div class="row"><label for="gw-rolehours">"Keep the role for (hours)"</label>
                            <input id="gw-rolehours" type="number" min="1" max="8760" prop:value=move || d.with(|v| v["extras"]["role_hours"].as_i64().unwrap_or(168).to_string()) on:change=num("role_hours") /></div>
                        <div class="row"><label for="gw-thread">"Winner thread"</label>
                            <input id="gw-thread" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["extras"]["thread"] == true) on:change=move |e| { let c = event_target_checked(&e); d.update(|v| v["extras"]["thread"] = json!(c)) } /></div>
                        <div class="row"><label for="gw-threadhours">"Close the thread after (hours)"<crate::common::Tip text="Winners get the role at the draw and lose it after this time. The winner thread is private: the winners, the host and the sponsor. Brim closes it after this time." /></label>
                            <input id="gw-threadhours" type="number" min="1" max="720" prop:value=move || d.with(|v| v["extras"]["thread_hours"].as_i64().unwrap_or(72).to_string()) on:change=num("thread_hours") /></div>
                        {full.then(|| view! {
                            <div class="row"><label for="gw-react">"Enter by reaction"</label>
                                <input id="gw-react" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["extras"]["reaction"] == true) on:change=move |e| { let c = event_target_checked(&e); d.update(|v| v["extras"]["reaction"] = json!(c)) } /></div>
                        })}
                        {(!saved && new).then(|| view! {
                            <div class="row"><label for="gw-code">"Entry code"<crate::common::Tip text="Reaction: members react with the button emoji instead of the button, and get no private answer. Entry code: members press Enter and type it; 3 wrong codes give a 10 minute wait. Brim keeps only a hash, so you cannot see the code again; a template, plan or duplicate never keeps it. Both stay as set once the giveaway starts." /></label>
                                <input id="gw-code" maxlength="50" prop:value=move || d.with(|v| s(&v["code"])) on:input=move |e| { let t = event_target_value(&e); d.update(|v| v["code"] = json!(t)) } placeholder="optional" /></div>
                        })}
                    </details>
                    {(kind == "plan").then(|| view! { <plans::When d url=plans_url() /> })}
                    <div class="acts">
                        <button class="ghost" on:click=move |_| close()>"Cancel"</button>
                        {(new && !saved).then(|| view! { <button class="ghost" disabled=move || busy.get() on:click=move |_| save_template()>"Save as template"</button> })}
                        <button disabled=move || why().is_some() || busy.get() title=move || why().unwrap_or("") on:click=move |_| save_form()>{busy_label(move || busy.get(), if new && !saved { "Start" } else { "Save" })}</button>
                    </div>
                </div></crate::common::Modal>
            }
        })
    };
    let asked = crate::common::Newest::new();
    let open_people = move |id: i64, page: i64| {
        let mine = asked.start();
        spawn_local(async move {
            let r = api("GET", &format!("{}/{id}/entries?page={page}", base()), None).await;
            // Closed, or another page or giveaway was asked for.
            if !mine() {
                return;
            }
            match r {
                Ok(v) => people.set(Some((id, page, v))),
                Err(e) => msg.err(e),
            }
        })
    };
    let people_named = named(g, people, names, |p: &Option<(i64, i64, Value)>| {
        p.iter().flat_map(|(.., v)| v["entries"].as_array()).flatten().map(|e| s(&e["user"])).collect()
    });
    let people_view = move || {
        people_named.get().map(|(id, page, v)| {
            let close = move || {
                asked.drop_older();
                people.set(None)
            };
            let total = v["total"].as_i64().unwrap_or(0);
            let per = v["per_page"].as_i64().unwrap_or(50).max(1);
            let last = (total - 1).max(0) / per;
            view! {
                <crate::common::Modal label="Entrants" close=Callback::new(move |_| close())><div class="card">
                    <h2>{format!("Entrants of giveaway #{id}")}</h2>
                    <p class="muted small">{format!("{total} entrants. Page {} of {}.", page + 1, last + 1)}</p>
                    <table class="data"><thead><tr><th>"Member"</th><th>"Entries"</th></tr></thead><tbody>
                        {v["entries"].as_array().cloned().unwrap_or_default().into_iter().map(|e| view! {
                            <tr><td>{who(names, s(&e["user"]))}</td><td data-label="Entries">{e["weight"].to_string()}</td></tr>
                        }).collect_view()}
                    </tbody></table>
                    <div class="acts">
                        <button class="ghost" disabled=page == 0 on:click=move |_| open_people(id, page - 1)>"Previous"</button>
                        <button class="ghost" disabled={ page >= last } on:click=move |_| open_people(id, page + 1)>"Next"</button>
                        <span class="sp"></span>
                        <button on:click=move |_| close()>"Close"</button>
                    </div>
                </div></crate::common::Modal>
            }
        })
    };
    let row_view = move |x: Value| {
        let id = x["id"].as_i64().unwrap_or(0);
        let running = x["status"] == "running";
        let prize = s(&x["prize"]);
        let when = |t: &Value| crate::discord::relative(t.as_i64().unwrap_or(0) - now());
        let mut line = vec![
            chan(&s(&x["channel"])),
            format!(
                "{} winner{}",
                x["winners"],
                if x["winners"] == 1 { "" } else { "s" }
            ),
            format!("{} entrants", x["entries"]),
        ];
        line.push(match x["status"].as_str() {
            Some("running") => format!("ends {}", when(&x["ends_at"])),
            Some("cancelled") => "cancelled".into(),
            _ => format!("ended {}", when(&x["ended_at"])),
        });
        if x["paused"] == true {
            line.push("paused".into());
        }
        if x["has_code"] == true {
            line.push("entry code".into());
        }
        if x["extras"]["reaction"] == true {
            line.push("reaction entry".into());
        }
        if running && x["message"].is_null() && x["issue"].is_null() {
            line.push("not posted yet".into());
        }
        let issue = x["issue"].as_str().map(String::from);
        let missing = running && x["message"].is_null() && issue.is_some();
        let pick = RwSignal::new(String::new());
        let winners = crate::form::strs(&x["winner_ids"]);
        let replaced = crate::form::strs(&x["replaced"]);
        let claims = x["claims"].as_array().cloned().unwrap_or_default();
        let claim_of = move |w: &str| -> String {
            match claims.iter().find(|c| c["user"] == w) {
                Some(c) if !c["claimed"].is_null() => "claimed".into(),
                Some(c) => format!(
                    "claim {}",
                    crate::discord::relative(c["deadline"].as_i64().unwrap_or(0) - now())
                ),
                None => String::new(),
            }
        };
        let (p1, p2, p3) = (prize.clone(), prize.clone(), prize.clone());
        let x2 = x.clone();
        let x3 = x.clone();
        view! {
            <li class="card">
                <div class="row">
                    <div class="grow">
                    <div class="row"><b>{format!("#{id} {prize}")}</b><span class="sp"></span>
                        {(!running && x["status"] == "cancelled").then(|| view! { <span class="chip">"Cancelled"</span> })}</div>
                    <div class="muted small">{line.join(" · ")}</div>
                    </div>
                    <div class="row">
                        <button class="ghost" disabled=move || busy.get() on:click=move |_| duplicate(x3.clone())>"Duplicate"</button>
                        <button class="ghost" on:click=move |_| open_people(id, 0)>"Entrants"</button>
                        {running.then(|| view! {
                            <button class="ghost" disabled=move || busy.get() on:click=move |_| open_form(x2.clone())>"Edit"</button>
                            <button class="ghost" disabled=move || busy.get() on:click=move |_| ask(Ask::new("Change the end time").text("Type + or - and a time, for example +1h or -30m.").input("+1h").yes("Change"), move |t| {
                                let t = t.trim().to_string();
                                let (sign, rest) = if let Some(r) = t.strip_prefix('-') { (-1, r.to_string()) } else { (1, t.trim_start_matches('+').to_string()) };
                                match parse_duration(&rest) {
                                    Some(secs) => act(format!("{id}/time"), json!({"secs": sign * secs}), "End time changed."),
                                    None => msg.err("Type + or - and a time, for example +1h or -30m."),
                                }
                            })>"Time"</button>
                            <button class="ghost" disabled=move || busy.get() on:click=move |_| ask(Ask::new(format!("End “{p1}” now?")).text("Brim draws the winners now.").yes("End now"), move |_| act(format!("{id}/end"), json!({}), "Ending. The winners show here in a few seconds."))>"End now"</button>
                            <button class="danger" disabled=move || busy.get() on:click=move |_| ask(Ask::new(format!("Cancel “{p2}”?")).text("No winners are drawn. The message says the giveaway was cancelled.").yes("Cancel giveaway").danger(), move |_| act(format!("{id}/cancel"), json!({}), "Cancelled."))>"Cancel"</button>
                        })}
                        {(x["status"] == "ended").then(|| { let p = prize.clone(); view! {
                            <button class="ghost" disabled=move || busy.get() on:click=move |_| ask(Ask::new("Change the claim time").text("Hours from now that every winner who has not claimed yet has to press Claim (1 to 720).").input("48").yes("Change"), move |t| {
                                match t.trim().parse::<i64>() {
                                    Ok(h) if (1..=720).contains(&h) => act(format!("{id}/claim"), json!({"hours": h}), "Claim time changed."),
                                    _ => msg.err("Type a number of hours from 1 to 720."),
                                }
                            })>"Claim time"</button>
                            <button class="ghost" disabled=move || busy.get() on:click=move |_| { let p = p.clone(); ask(Ask::new(format!("Reroll “{p}”?")).text("Brim draws all winners again. Past winners cannot win again.").yes("Reroll"), move |_| act(format!("{id}/reroll"), json!({}), "Rerolling. The new winners show here in a few seconds.")) }>"Reroll"</button>
                        } })}
                    </div>
                </div>
                {issue.map(|i| view! { <div class="err small">{i}</div> })}
                {missing.then(|| view! {
                    <div class="row"><label>"Post in"</label>
                        <ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=Signal::derive(move || pick.get()) set=Callback::new(move |c: String| pick.set(c)) none="choose a channel" label="new channel" />
                        <button disabled=move || busy.get() || pick.get().is_empty() on:click=move |_| act(format!("{id}/channel"), json!({"channel": pick.get_untracked()}), "Brim posts the giveaway there in a few seconds.")>"Post here"</button></div>
                })}
                {(!winners.is_empty()).then(|| view! {
                    <div class="muted">"Winners:"</div>
                    {winners.clone().into_iter().map(|w| { let w2 = w.clone(); let p = p3.clone(); view! {
                        <div class="row person"><span class="grow">{who(names, w.clone())}{let c = claim_of(&w); (!c.is_empty()).then(|| view! { <span class="muted small">" · "{c}</span> })}</span>
                            <button class="ghost" aria-label="redraw this winner" disabled=move || busy.get() on:click=move |_| {
                                let w = w2.clone();
                                ask(Ask::new(format!("Redraw a winner of “{p}”?")).text("Brim draws a new winner for this place and tells them. Reason (staff only, on the History page):").input("").yes("Redraw"),
                                    move |reason| act(format!("{id}/reroll"), json!({"users": [w], "reason": reason}), "Redrawing. The new winner shows here in a few seconds."))
                            }>"Redraw"</button></div>
                    } }).collect_view()}
                })}
                {(!replaced.is_empty()).then(|| view! {
                    <div class="muted">"Replaced winners:"</div>
                    {replaced.into_iter().map(|w| view! { <div class="row person"><span class="grow">{who(names, w)}</span></div> }).collect_view()}
                })}
            </li>
        }
    };
    // "Show older": the next 25 ended giveaways after the ones shown, added below the Ended list.
    let show_older = move || {
        let mut shown = data.with_untracked(|v| v.as_ref().map(ended_of)).unwrap_or_default();
        shown.extend(older.get_untracked());
        let mine = turn.start();
        // A read that an action starts meanwhile brings these rows too.
        want.update_value(|n| *n += 1);
        reading.set(true);
        spawn_local(async move {
            let r = older_rows(&shown, 1, ended_page).await;
            learn(r.as_ref().map_or(&[], |(rows, _)| rows)).await;
            if !mine() {
                return;
            }
            reading.set(false);
            match r {
                Ok((rows, left)) => {
                    older.update(|o| o.extend(rows));
                    more.set(left);
                }
                Err(e) => msg.err(e),
            }
            want.set_value(older.with_untracked(Vec::len));
        })
    };
    // The ended rows ease in and out (`Grow`), so the rows below slide and never snap.
    let ended_rows = eased(
        move || {
            let mut rows = data.with(|v| v.as_ref().map(ended_of)).unwrap_or_default();
            rows.extend(older.get());
            rows
        },
        |r: &Value| r["id"].to_string(),
    );
    let ended_section = move || {
        if data.get().is_none() {
            return ().into_any();
        }
        let row = row_view;
        // A row that stays in the list is drawn once: it reads its own values again, so that an action shows.
        let ended_values = Signal::derive(move || ended_rows.with(|l| l.iter().map(|x| x.0.clone()).collect::<Vec<_>>()));
        view! {
            <h2>"Ended"</h2>
            {move || ended_rows.with(|r| r.is_empty()).then(|| view! { <p class="muted">"No ended giveaways yet."</p> })}
            <ul class="stack">
                <For each=move || ended_rows.get() key=|(r, ..)| r["id"].to_string() children=move |(r, open, appear)| { let cur = crate::pages::now(ended_values, r); view! { <Grow when=open appear>{move || row(cur.get())}</Grow> } } />
                {move || more.get().then(|| view! { <li class="center"><button class="ghost" disabled=move || busy.get() || reading.get() on:click=move |_| show_older()>"Show older"</button></li> })}
            </ul>
        }
        .into_any()
    };
    let list = move || {
        if let Some(e) = failed.get() {
            return view! { <p class="err">{e}</p> }.into_any();
        }
        let Some(v) = data.get() else {
            return view! { <p><Working /></p> }.into_any();
        };
        dc.track();
        let all = v["giveaways"].as_array().cloned().unwrap_or_default();
        let (run, _): (Vec<Value>, Vec<Value>) =
            all.into_iter().partition(|x| x["status"] == "running");
        let on = v["on"] == true;
        view! {
            <div class="row"><h2>"Running"</h2><span class="sp"></span>
                <AddButton label="Start a giveaway" attr:disabled=move || busy.get() || !on attr:title=(!on).then_some("Turn giveaways on in the settings first") on:click=move |_| start_new() /></div>
            {(!on).then(|| view! { <p class="muted">"Giveaways are off, so you cannot start one. Turn them on in Settings."</p> })}
            {if run.is_empty() { view! { <p class="muted">"No giveaway is running."</p> }.into_any() } else { view! { <ul class="stack">{run.into_iter().map(row_view).collect_view()}</ul> }.into_any() }}
            <plans::Lists data chan busy on_new=Callback::new(move |_| new_plan()) on_use=Callback::new(copy_into_form)
                on_edit=Callback::new(edit_saved) on_delete=Callback::new(delete_saved) />
            {ended_section}
        }.into_any()
    };
    // Tabs, so a page of settings, messages and giveaways shows one part at a time.
    let tab = crate::common::url_tab("tab", &["giveaways", "messages", "settings"], "giveaways");
    let (g1, g2) = (guild.clone(), guild);
    view! {
        <PageTabs tabs=vec![Tab::state("giveaways", "Giveaways"), Tab::state("messages", "Messages"), Tab::state("settings", "Settings")]
            active=Signal::derive(move || tab.get().to_string()) on_pick=Callback::new(move |k| tab.set(k)) />
        {move || match tab.get() {
            "settings" => view! { <Section guild=g1.clone() name="giveaways".to_string() /> }.into_any(),
            "messages" => view! { <crate::botmsgs::MessageSwitch guild=g2.clone() keys=vec![("giveaway.running", "Running"), ("giveaway.ended", "Ended"), ("giveaway.winners", "Winners post"), ("giveaway.winner_dm", "Winner DM")] /> }.into_any(),
            _ => view! { {list}{form_view}{people_view} }.into_any(),
        }}
        <Toast msg />
    }
}

/// Extra entries: a role and how many entries its members get (the highest one counts).
#[component]
fn Extra(dc: RwSignal<Value>, d: RwSignal<Value>, max: i64) -> impl IntoView {
    let rows = move || d.with(|v| v["req"]["extra"].as_array().cloned().unwrap_or_default());
    let pick = RwSignal::new(String::new());
    let count = RwSignal::new(2i64);
    view! {
        <div class="row"><label>"Extra entries"</label><div class="pick">
            {move || rows().into_iter().enumerate().map(|(i, e)| {
                let name = items(&dc.get(), "roles").into_iter().find(|(id, _)| *id == s(&e["role"])).map_or_else(|| s(&e["role"]), |(_, l)| l);
                view! { <span class="chip">{format!("{name}: {} entries", e["entries"])}" "<crate::common::CloseButton label="remove extra entries" on:click=move |_| d.update(|v| { if let Some(a) = v["req"]["extra"].as_array_mut() { a.remove(i); } }) /></span> }
            }).collect_view()}
        </div></div>
        <div class="row">
            <ListPick items=Signal::derive(move || items(&dc.get(), "roles")) get=Signal::derive(move || pick.get()) set=Callback::new(move |r: String| pick.set(r)) none="choose a role" label="role with extra entries" />
            <input type="number" min="2" max=max.to_string() aria-label="entries" prop:value=move || count.get().to_string() on:change=move |e| count.set(event_target_value(&e).parse().unwrap_or(2)) />
            <button class="ghost" disabled=move || pick.get().is_empty() on:click=move |_| {
                let (r, n) = (pick.get_untracked(), count.get_untracked().clamp(2, max));
                d.update(|v| {
                    if !v["req"]["extra"].is_array() { v["req"]["extra"] = json!([]); }
                    if let Some(a) = v["req"]["extra"].as_array_mut() { a.retain(|e| e["role"] != r.as_str()); a.push(json!({"role": r, "entries": n})); }
                });
                pick.set(String::new());
            }>"Add"</button>
        </div>
        <p class="muted small hint">"A member counts with the highest number of their roles. Everyone else has 1 entry."</p>
    }
}

#[cfg(test)]
mod tests {
    use super::{fmt_duration, older_rows, parse_duration};
    use serde_json::{json, Value};

    /// Ended giveaways as the server lists them, newest first, 25 on a page.
    fn page_of(all: &[i64], skip: usize) -> Result<Value, String> {
        let rows = all.iter().skip(skip).take(25).map(|id| json!({"id": id, "status": "ended"}));
        Ok(json!({"giveaways": rows.collect::<Vec<_>>(), "more": all.len() > skip + 25}))
    }
    fn ids(rows: &[Value]) -> Vec<i64> {
        rows.iter().filter_map(|r| r["id"].as_i64()).collect()
    }
    fn on_page(ids: std::ops::Range<i64>) -> Vec<Value> {
        ids.rev().map(|id| json!({"id": id, "status": "ended"})).collect()
    }

    #[test]
    fn older_giveaways_show_once_when_one_ended_meanwhile() {
        // The page shows 60 to 36. Then 61 ended, so the next 25 of the server begin with 36 again.
        let all: Vec<i64> = (1..62).rev().collect();
        let got = crate::records::at_once(older_rows(&on_page(36..61), 1, |s| std::future::ready(page_of(&all, s))));
        let (rows, left) = got.unwrap();
        assert_eq!(ids(&rows), (12..36).rev().collect::<Vec<_>>());
        assert!(left);
    }

    #[test]
    fn every_shown_page_of_older_giveaways_is_read_again() {
        let all: Vec<i64> = (1..81).rev().collect();
        let asked = std::cell::Cell::new(0);
        let read = |s| {
            asked.set(asked.get() + 1);
            std::future::ready(page_of(&all, s))
        };
        let (rows, left) = crate::records::at_once(older_rows(&on_page(56..81), 50, read)).unwrap();
        assert_eq!((ids(&rows), left, asked.get()), ((6..56).rev().collect(), true, 2));
        // The last page ends the list, also when more was asked for.
        let (rows, left) = crate::records::at_once(older_rows(&on_page(56..81), 75, read)).unwrap();
        assert_eq!((rows.len(), left), (55, false));
    }

    #[test]
    fn a_length_written_back_reads_the_same() {
        for secs in [60, 3600, 5400, 86_400, 183_900, 7_776_000] {
            assert_eq!(parse_duration(&fmt_duration(secs)), Some(secs));
        }
        assert_eq!(fmt_duration(0), "1m");
    }

    #[test]
    fn durations_read_like_the_command() {
        assert_eq!(parse_duration("2d"), Some(172_800));
        assert_eq!(parse_duration("1h 30m"), Some(5400));
        assert_eq!(parse_duration("1w"), Some(604_800));
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("soon"), None);
        assert_eq!(parse_duration("5x"), None);
        assert_eq!(parse_duration("99999999999999999w"), None);
    }
}
