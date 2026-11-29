//! The Sharing tab of the bot owner's Bot statistics page: what this copy sends to the one count
//! of every copy, and, on the owner's main copy, the list of copies with Count and Drop
//! (server side `crates/dashboard/src/count.rs`).
use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::Value;

/// A Worker time (seconds) as "2026-11-29 22:10" (UTC).
fn at(v: &Value) -> String {
    v.as_f64()
        .map(|s| {
            String::from(js_sys::Date::new(&(s * 1000.0).into()).to_iso_string())
                .chars()
                .take(16)
                .collect::<String>()
                .replace('T', " ")
        })
        .unwrap_or_default()
}

fn status(c: &Value) -> String {
    if c["own"] == 1 {
        "This copy".into()
    } else if let Some(h) = c["held"].as_str() {
        format!("Held: {h}")
    } else {
        "Counted".into()
    }
}

#[component]
pub fn Sharing(info: RwSignal<Value>, reload: Callback<()>) -> impl IntoView {
    let (msg, need) = (Msg::default(), step_up());
    let shown = RwSignal::new(false);
    let act = move |id: String, what: &'static str, short: String| {
        let go = move || {
            let id = id.clone();
            run_act(
                async move { api("POST", &format!("/api/count/installs/{id}/{what}"), None).await },
                msg,
                need,
                move |_| {
                    msg.ok(if what == "count" { "Counted." } else { "Dropped." });
                    reload.run(());
                },
            )
        };
        if what == "drop" {
            ask(
                Ask::new(format!("Drop the copy {short}?"))
                    .text("Its numbers leave the count for good, and it can never send again.")
                    .yes("Drop")
                    .danger(),
                move |_| go(),
            )
        } else {
            go()
        }
    };
    let sent = move || {
        info.with(|i| {
            i["last_sent_at"]
                .as_str()
                .map(|t| t.chars().take(16).collect::<String>().replace('T', " "))
                .unwrap_or_else(|| "not yet".into())
        })
    };
    let body = move || {
        info.with(|i| serde_json::to_string_pretty(&i["last_body"]).unwrap_or_default())
    };
    let rows = move || {
        info.with(|i| i["installs"].as_array().cloned().unwrap_or_default())
            .into_iter()
            .map(|c| {
                let full = c["full"].as_str().unwrap_or_default().to_string();
                let short = c["id"].as_str().unwrap_or_default().to_string();
                let held = c["held"].is_string() && c["own"] != 1;
                view! {
                    <tr>
                        <td><code>{short.clone()}</code></td>
                        <td data-label="Kind">{if c["grp"] == "verified" { "Verified" } else { "Other" }}</td>
                        <td data-label="Last send">{at(&c["last_at"])}</td>
                        <td data-label="Version">{c["version"].as_str().unwrap_or_default().to_string()}</td>
                        <td data-label="Servers">{c["servers_now"].as_i64().unwrap_or(0).to_string()}</td>
                        <td data-label="Status">{status(&c)}</td>
                        <td class="tact">
                            {held.then(|| { let (f, s) = (full.clone(), short.clone()); view! { <button class="go" on:click=move |_| act(f.clone(), "count", s.clone())>"Count"</button> } })}
                            {(c["own"] != 1).then(|| view! { <button class="danger" on:click=move |_| act(full.clone(), "drop", short.clone())>"Drop"</button> })}
                        </td>
                    </tr>
                }
            })
            .collect_view()
    };
    view! {
        <div class="card">
            <h3>"What this copy sends"</h3>
            <p class="muted">"Once a day, Brim sends its counts to the Brim owner: how many bans, raids, giveaways and so on happened each day, and how many servers and members it has. It never sends a server, member, staff or bot ID, any text, or any detail."</p>
            <table class="data stats">
                <tbody>
                    <tr><td>"Last sent"</td><td>{sent}</td></tr>
                    <tr><td>"Install ID"</td><td><code>{move || info.with(|i| i["id"].as_str().unwrap_or("not made yet").to_string())}</code></td></tr>
                </tbody>
            </table>
            <Show when=move || info.with(|i| !i["last_body"].is_null())>
                <div class="row"><button class="ghost" on:click=move |_| shown.update(|v| *v = !*v)>{move || if shown.get() { "Hide what was sent" } else { "Show what was sent" }}</button></div>
                <Show when=move || shown.get()><pre class="scroll">{body}</pre></Show>
            </Show>
        </div>
        <Show when=move || info.with(|i| i["central"] == true)>
            <div class="card scroll">
                <h3>"Copies"<Tip text="Every copy of Brim that sends its counts. Verified copies run on your own machines. Held copies are out of the count until you choose Count or Drop. Count and Drop need 2FA." /></h3>
                {move || info.with(|i| i["error"].as_str().map(|e| view! { <p class="err">{e.to_string()}</p> }))}
                <Show when=move || info.with(|i| i["installs"].as_array().is_some_and(|a| !a.is_empty()))
                    fallback=|| view! { <p class="muted">"No copy has sent its counts yet."</p> }>
                    <table class="data stats copies">
                        <thead><tr><th>"ID"</th><th>"Kind"</th><th>"Last send"</th><th>"Version"</th><th>"Servers"</th><th>"Status"</th><th></th></tr></thead>
                        <tbody>{rows}</tbody>
                    </table>
                </Show>
            </div>
        </Show>
        <Toast msg />
    }
}

/// Loads `/api/count` into `info`.
pub fn load(info: RwSignal<Value>) {
    spawn_local(async move {
        if let Ok(v) = api("GET", "/api/count", None).await {
            if !info.is_disposed() {
                info.set(v);
            }
        }
    });
}
