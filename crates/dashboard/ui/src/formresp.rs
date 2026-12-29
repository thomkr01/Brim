//! The Responses tab of a form: one page of responses at a time, a filter by status, and the
//! answers of one response with Accept and Deny (applications only).
use crate::common::*;
use crate::giveaways::{now, s};
use crate::records::{learn_names, who};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};
use std::collections::HashMap;

const FILTERS: [(&str, &str); 4] = [
    ("", "All"),
    ("open", "Waiting"),
    ("accepted", "Accepted"),
    ("denied", "Denied"),
];

fn status_label(st: &str) -> &'static str {
    match st {
        "open" => "Waiting",
        "accepted" => "Accepted",
        "denied" => "Denied",
        "withdrawn" => "Withdrawn",
        _ => "Received",
    }
}

/// What the bot wrote about the ticket of a response.
fn ticket_line(x: &Value) -> Option<String> {
    match (x["ticket"].as_i64(), x["ticket_note"].as_str().unwrap_or("")) {
        (Some(n), _) => Some(format!("Ticket #{n}")),
        (None, n) if !n.is_empty() => Some(format!("Ticket not opened: {n}")),
        _ => None,
    }
}

#[component]
pub fn Responses(
    guild: String,
    id: i64,
    #[prop(into)] kind: Signal<String>,
    dc: RwSignal<Value>,
) -> impl IntoView {
    let g = StoredValue::new(guild);
    let data = RwSignal::new(None::<Value>);
    let failed = RwSignal::new(None::<String>);
    let names = RwSignal::new(HashMap::<String, String>::new());
    let filter = RwSignal::new("");
    let page = RwSignal::new(0i64);
    let read = RwSignal::new(None::<(Value, Value)>);
    let msg = Msg::default();
    let busy = RwSignal::new(false);
    let again = RwSignal::new(0u32);
    let load = move || {
        let url = format!(
            "/api/guilds/{}/forms/{id}/responses?status={}&page={}",
            g.get_value(),
            filter.get_untracked(),
            page.get_untracked()
        );
        let (guild, asked) = (g.get_value(), (filter.get_untracked(), page.get_untracked()));
        spawn_local(async move {
            let r = api("GET", &url, None).await;
            if let Ok(v) = &r {
                learn_names(guild, shown_members(v), names).await;
            }
            // The page is gone, or a newer filter or page was asked for meanwhile.
            if (filter.try_get_untracked(), page.try_get_untracked()) != (Some(asked.0), Some(asked.1)) {
                return;
            }
            match r {
                Ok(v) => {
                    crate::common::read_ok(failed);
                    // After a decision the last page can be gone: go to the new last one.
                    let last = (v["total"].as_i64().unwrap_or(0) - 1).max(0)
                        / v["per_page"].as_i64().unwrap_or(25).max(1);
                    if page.get_untracked() > last {
                        page.set(last);
                        again.update(|n| *n += 1);
                        return;
                    }
                    data.set(Some(v))
                }
                Err(e) => read_failed(e, data, failed, msg),
            }
        })
    };
    Effect::new(move |_| {
        again.track();
        load();
    });
    // Whether Tickets are on.
    crate::modules::on_new_config(load);
    let pick = move |f: &'static str| {
        filter.set(f);
        page.set(0);
        load()
    };
    let decide = move |rid: i64, accept: bool| {
        let (title, yes) = if accept {
            ("Accept this response?", "Accept")
        } else {
            ("Deny this response?", "Deny")
        };
        let mut a = Ask::new(title)
            .text("Reason (optional):")
            .input("")
            .yes(yes);
        if !accept {
            a = a.danger();
        }
        ask(a, move |reason| {
            let url = format!("/api/guilds/{}/forms/{id}/responses/{rid}", g.get_value());
            busy.set(true);
            spawn_local(async move {
                let r = api(
                    "POST",
                    &url,
                    Some(json!({"accept": accept, "reason": reason})),
                )
                .await;
                if busy.is_disposed() {
                    return;
                }
                busy.set(false);
                match r {
                    Ok(_) => {
                        read.set(None);
                        msg.done(if accept { "Accepted." } else { "Denied." });
                        load()
                    }
                    // Decided meanwhile: the list shows it.
                    Err(e) => {
                        read.set(None);
                        msg.refused(e);
                        load()
                    }
                }
            })
        })
    };
    let open_ticket = move |rid: i64| {
        let url = format!(
            "/api/guilds/{}/forms/{id}/responses/{rid}/ticket",
            g.get_value()
        );
        busy.set(true);
        spawn_local(async move {
            let r = api("POST", &url, Some(json!({}))).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(_) => {
                    msg.done("Brim opens the ticket in a moment.");
                    // The bot writes the ticket, or why not, on the response a moment later.
                    // replay: the ticket of a response
                    set_timeout(
                        move || {
                            if !g.is_disposed() {
                                load()
                            }
                        },
                        std::time::Duration::from_secs(6),
                    );
                }
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        })
    };
    // An answer as text: a list joins with commas, a picked role or channel shows its name.
    let show = move |q: &Value, a: &Value| -> String {
        let k = s(&q["kind"]);
        let one = |x: &str| match k.as_str() {
            "role" => crate::form::name_of(&dc.get_untracked(), "roles", x),
            "channel" => crate::form::name_of(&dc.get_untracked(), "channels", x),
            "member" => names
                .with_untracked(|n| n.get(x).cloned())
                .unwrap_or_else(|| x.to_string()),
            _ => x.to_string(),
        };
        match a {
            Value::Array(l) => l.iter().map(|x| one(&s(x))).collect::<Vec<_>>().join(", "),
            Value::String(t) => one(t),
            _ => String::new(),
        }
    };
    let detail = move || {
        // Channel and role names can arrive after the response opened: draw it again then.
        dc.track();
        read.get().map(|(x, questions)| {
        let (rid, st) = (x["id"].as_i64().unwrap_or(0), s(&x["status"]));
        let close = move || read.set(None);
        let application = kind.get_untracked() == "application";
        let rows: Vec<(String, String)> = questions.as_array().into_iter().flatten()
            .filter(|q| q["kind"] != "text")
            .map(|q| (s(&q["title"]), show(q, &x["answers"][s(&q["id"])])))
            .collect();
        let tickets_on = data.with_untracked(|v| v.as_ref().is_some_and(|v| v["tickets"]["enabled"] == true)) && !s(&x["user"]).is_empty();
        // From the newest read of its row: the bot writes it after the press, and the dialog stays.
        let (opened, id) = (x.clone(), x["id"].clone());
        let ticket = move || {
            let row = data.with(|v| v.as_ref().and_then(|v| v["responses"].as_array()?.iter().find(|r| r["id"] == id).cloned()));
            ticket_line(row.as_ref().unwrap_or(&opened)).map(|l| view! { <p class="muted small">{l}</p> })
        };
        view! {
            <crate::common::Modal label="Response" close=Callback::new(move |_| close())><div class="card">
                <h2>{format!("Response #{}", x["number"])}</h2>
                <p class="muted small">{s(&x["user"]).is_empty().then_some("Anonymous").map(String::from).unwrap_or_default()}{(!s(&x["user"]).is_empty()).then(|| who(names, s(&x["user"])))}
                    {format!(" · {} · {}", status_label(&st), crate::discord::relative(x["at"].as_i64().unwrap_or(0) - now()))}</p>
                {rows.into_iter().map(|(q, a)| view! { <div class="fqw"><b>{q}</b><p class="ans">{if a.is_empty() { "No answer".to_string() } else { a }}</p></div> }).collect_view()}
                {(!x["reason"].is_null()).then(|| view! { <p class="muted small">{format!("Reason: {}", s(&x["reason"]))}</p> })}
                {ticket}
                <div class="row">
                    <button class="ghost" disabled=move || busy.get() || !tickets_on
                        title=if tickets_on { "" } else { "Turn on Tickets, and use a response with a member." }
                        on:click=move |_| open_ticket(rid)>"Open ticket"</button>
                    {(application && st == "open").then(|| view! {
                        <button class="danger" disabled=move || busy.get() on:click=move |_| decide(rid, false)>"Deny"</button>
                        <button disabled=move || busy.get() on:click=move |_| decide(rid, true)>"Accept"</button> })}
                    <span class="sp"></span>
                    <button class="ghost" on:click=move |_| close()>"Close"</button>
                </div>
            </div></crate::common::Modal>
        }
    })
    };
    let list = move || {
        if let Some(e) = failed.get() {
            return view! { <p class="err">{e}</p> }.into_any();
        }
        let Some(v) = data.get() else {
            return view! { <p><Working /></p> }.into_any();
        };
        let total = v["total"].as_i64().unwrap_or(0);
        let per = v["per_page"].as_i64().unwrap_or(25).max(1);
        let last = (total - 1).max(0) / per;
        let p = page.get_untracked();
        let questions = v["questions"].clone();
        if total == 0 {
            return view! { <p class="muted">"No responses here."</p> }.into_any();
        }
        view! {
            <table class="data"><thead><tr><th>"#"</th><th>"Member"</th><th>"Status"</th><th>"Sent"</th></tr></thead><tbody>
                {v["responses"].as_array().cloned().unwrap_or_default().into_iter().map(|x| {
                    let (q, x2) = (questions.clone(), x.clone());
                    view! {
                        <tr class="click" tabindex="0" on:click=move |_| read.set(Some((x2.clone(), q.clone())))>
                            <td data-label="#">{x["number"].to_string()}</td>
                            <td data-label="Member">{if s(&x["user"]).is_empty() { "Anonymous".into_any() } else { who(names, s(&x["user"])).into_any() }}</td>
                            <td data-label="Status"><span class="chip">{status_label(&s(&x["status"]))}</span></td>
                            <td data-label="Sent">{crate::discord::relative(x["at"].as_i64().unwrap_or(0) - now())}</td>
                        </tr> }
                }).collect_view()}
            </tbody></table>
            <div class="acts">
                <span class="muted small">{format!("{total} responses. Page {} of {}.", p + 1, last + 1)}</span><span class="sp"></span>
                <button class="ghost" disabled=p == 0 on:click=move |_| { page.set(p - 1); load() }>"Previous"</button>
                <button class="ghost" disabled={ p >= last } on:click=move |_| { page.set(p + 1); load() }>"Next"</button>
            </div>
        }.into_any()
    };
    view! {
        <div class="card">
            <h2>"Responses"</h2>
            {move || (kind.get() == "application").then(|| view! {
                <div class="chipset" role="group" aria-label="filter by status">{FILTERS.iter().map(|(k, l)| { let k = *k; view! {
                    <button class="chip" class:on=move || filter.get() == k on:click=move |_| pick(k)>{*l}</button> } }).collect_view()}</div>
            })}
            {list}
        </div>
        {detail}
        <Toast msg />
    }
}

/// Every member the responses list shows: who sent, who decided and each answer to a member question.
fn shown_members(v: &Value) -> Vec<String> {
    let asked: Vec<String> = v["questions"].as_array().into_iter().flatten().filter(|q| q["kind"] == "member").map(|q| s(&q["id"])).collect();
    let mut ids = Vec::new();
    for x in v["responses"].as_array().into_iter().flatten() {
        ids.extend([s(&x["user"]), s(&x["by"])]);
        for q in &asked {
            match &x["answers"][q] {
                Value::Array(l) => ids.extend(l.iter().map(s)),
                a => ids.push(s(a)),
            }
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_the_members_an_answer_names() {
        let v = json!({
            "questions": [{"id": "q1", "kind": "member"}, {"id": "q2", "kind": "role"}, {"id": "q3", "kind": "member"}],
            "responses": [{"user": "1", "by": "2", "answers": {"q1": "3", "q2": "9", "q3": ["4", "5"]}}],
        });
        let mut ids = shown_members(&v);
        ids.retain(|i| !i.is_empty());
        ids.sort();
        assert_eq!(ids, ["1", "2", "3", "4", "5"]);
    }
}
