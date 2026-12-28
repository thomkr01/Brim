//! The "Automation" tab of Custom messages: every schedule, trigger, sticky message and tag of the
//! server in one list, so an owner sees all that Brim posts by itself. Each row opens its message
//! on the Automation tab, where it is changed.
use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::Value;

/// (kind, title, icon, what the part does), most used first.
const KINDS: &[(&str, &str, &str, &str)] = &[
    ("schedule", "Schedules", "clock", "Post a message at set times or after a number of messages."),
    ("trigger", "Triggers", "message", "Answer a member whose message holds a word or pattern."),
    ("sticky", "Sticky messages", "pin", "Keep a message as the last one in a channel."),
    ("tag", "Tags", "tag", "Staff post the message with /tag."),
];

#[component]
pub fn Automation(guild: String) -> impl IntoView {
    let rows = RwSignal::new(Vec::<Value>::new());
    let loaded = RwSignal::new(false);
    // None until the names are read: only then is a missing one a deleted channel.
    let names = RwSignal::new(None::<std::collections::HashMap<String, String>>);
    let msg = Msg::default();
    let g = StoredValue::new(guild);
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{}/embeds/automation", g.get_value()), None).await {
            Ok(v) if !rows.is_disposed() => {
                rows.set(v.as_array().cloned().unwrap_or_default());
                loaded.set(true)
            }
            Err(e) if !rows.is_disposed() => msg.err(e),
            _ => {}
        }
    });
    spawn_local(async move {
        let v = match api("GET", &format!("/api/guilds/{}/discord", g.get_value()), None).await {
            Ok(v) => v,
            Err(e) => return msg.err(format!("{}: {e}", crate::form::NAMES_FAILED)),
        };
        let m = v["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| Some((c["id"].as_str()?.to_string(), format!("#{}", c["name"].as_str()?))))
                .collect();
        names.try_set(Some(m));
    });
    let chan = move |id: &str| names.with(|n| match n {
        Some(n) => n.get(id).cloned().unwrap_or_else(|| "a deleted channel".into()),
        None => format!("channel {id}"),
    });
    let row = move |r: Value, icon: &'static str| {
        let on = r["enabled"] == true;
        let mut parts = vec![if on { "On".to_string() } else { "Off".to_string() }];
        if let Some(w) = r["what"].as_str().filter(|w| !w.is_empty()) {
            parts.push(w.to_string());
        }
        let chans: Vec<String> = r["channels"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
        let next = r["next"].as_i64().map(|n| format!("Next: {}", crate::discord::time(n, "f")));
        let issue = r["issue"].as_str().map(String::from);
        let href = format!("#/{}/embeds/{}/automate", g.get_value(), r["embed"]);
        view! {
            <li class="rcard" class:off=!on>
                <div><b>{crate::icons::icon(icon)}" "{r["name"].as_str().unwrap_or("").to_string()}</b>
                    <div class="muted small">{parts.join(" · ")}{move || (!chans.is_empty()).then(|| format!(" · in {}", chans.iter().map(|c| chan(c)).collect::<Vec<_>>().join(", ")))}</div>
                    {next.map(|t| view! { <div class="muted small">{t}</div> })}
                    {issue.map(|i| view! { <div class="err small">{i}</div> })}
                </div>
                <span class="sp"></span>
                <a class="btn ghost" href=href>"Open"</a>
            </li>
        }
    };
    let any = move || rows.with(|r| !r.is_empty());
    view! {
        <div class="intro"><p>"Everything Brim posts by itself. Open a message to change its schedules, triggers, sticky places or tag on its Automation tab."</p></div>
        <Show when=move || loaded.get() && !any()>
            <Empty title="Nothing posts by itself yet" hint="Open a message, then add a schedule, trigger, sticky place or tag on its Automation tab." label="Open messages"
                add=move |_| { let _ = web_sys::window().unwrap().location().set_hash(&format!("#/{}/embeds", g.get_value())); } />
        </Show>
        {move || any().then(|| KINDS.iter().map(|(kind, title, icon, what)| {
            let list: Vec<Value> = rows.with(|r| r.iter().filter(|x| x["kind"] == *kind).cloned().collect());
            view! {
                <div class="card sentlog rules">
                    <h2>{*title}</h2>
                    <p class="muted small">{*what}</p>
                    {if list.is_empty() {
                        view! { <p class="muted small">"None yet."</p> }.into_any()
                    } else {
                        view! { <ul>{list.into_iter().map(|r| row(r, icon)).collect_view()}</ul> }.into_any()
                    }}
                </div>
            }
        }).collect_view())}
        <Toast msg />
    }
}
