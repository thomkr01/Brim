//! A form on the website (`#/form/<server>/<form>`): the whole form on one page after a Discord
//! login, every question type included, and the answer that waits with Withdraw. `#/my-forms`
//! lists the forms a banned or quarantined person may answer. The page reuses the appeal page's
//! parts; the server checks every rule.
use crate::appeals::{about, panel};
use crate::common::*;
use crate::form::{ListPick, UserPick};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Map, Value};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn picked(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().map(s).collect())
        .unwrap_or_default()
}

#[component]
pub fn FormPage(guild: String, form: String) -> impl IntoView {
    let base = StoredValue::new(format!("/api/form/{guild}/{form}"));
    let g = StoredValue::new(guild);
    let info = RwSignal::new(Value::Null);
    let (fail, msg) = (RwSignal::new(None::<String>), Msg::default());
    let answers = RwSignal::new(Map::new());
    let (sending, sent) = (RwSignal::new(false), RwSignal::new(None::<Value>));
    let load = move || {
        if base.is_disposed() {
            return;
        }
        spawn_local(async move {
            match api("GET", &base.get_value(), None).await {
                // Drawn again only for a change: a refused answer often changes nothing.
                Ok(v) => {
                    if info.try_with_untracked(|old| *old != v) == Some(true) {
                        answers.try_update(|a| keep_shown(a, &v["questions"]));
                        info.try_set(v);
                    }
                }
                // A form already on the page stays, with what is typed in it.
                Err(e) if info.try_with_untracked(Value::is_null) == Some(false) => msg.err(e),
                Err(e) => {
                    fail.try_set(Some(e));
                }
            }
        })
    };
    load();
    let send = move |_| {
        sending.set(true);
        spawn_local(async move {
            let body = json!({"answers": answers.get_untracked(), "seen": info.with_untracked(|i| s(&i["seen"]))});
            let r = api("POST", &base.get_value(), Some(body)).await;
            sending.try_set(false);
            match r {
                Ok(v) => {
                    // The next form starts empty: its fields are drawn empty.
                    answers.try_set(Map::new());
                    sent.try_set(Some(v));
                    load()
                }
                // The form can have changed: the new questions show, with what is typed.
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        })
    };
    let withdraw = move |_| {
        let url = format!("{}/withdraw", base.get_value());
        let call = guard(sending, async move { api("POST", &url, None).await });
        spawn_local(async move {
            match call.await {
                Ok(_) => {
                    // The fields are drawn again empty, so nothing typed before may stay.
                    answers.try_set(Map::new());
                    sent.try_set(None);
                    msg.ok("Withdrawn. You can answer again.");
                    load()
                }
                // Decided meanwhile.
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        })
    };
    let waits = move || info.with(|i| i["waits"] == true);
    let withdraw_card = move || {
        // The answers staff read now: the server sends only the logged-in person's own.
        let lines = info.with(|i| i["sent"].as_array().cloned().unwrap_or_default());
        waits().then(|| view! { <div class="card">
            <div class="row"><span class="chip">"Waiting for staff"</span>
                <span class="sp"></span><button class="ghost" disabled=move || sending.get() on:click=withdraw>"Withdraw"</button></div>
            {(!lines.is_empty()).then(|| view! { <h3>"Your answers"</h3> })}
            {lines.into_iter().map(|l| view! { <p class="muted small">{s(&l[0])}</p><p class="keepws">{s(&l[1])}</p> }).collect_view()}
        </div> })
    };
    // Answers typed and not sent: a link, Back or a closed tab asks first.
    crate::guard::guard(
        move || {
            sent.try_with_untracked(Option::is_none) == Some(true)
                && answers.try_with_untracked(|a| {
                    a.values().any(|v| match v {
                        Value::String(t) => !t.trim().is_empty(),
                        Value::Array(l) => !l.is_empty(),
                        v => !v.is_null(),
                    })
                }) == Some(true)
        },
        move || sending.try_get_untracked() == Some(true),
        || None,
        || (),
    )
    .unsent();
    view! {
        <div class="appeal">
        <Toast msg />
        {move || if let Some(v) = sent.get() {
            let line = format!("Your response number is {}.", v["number"]);
            view! { {panel(Brim::ThumbsUp, if v["edited"] == true { "Answers changed" } else { "Form sent" }, line)}{withdraw_card} }.into_any()
        } else if let Some(e) = fail.get() {
            if e == "not found" { panel(Brim::Shrug, "This form is not on the website", "Ask the server's staff for the right link.").into_any() } else { panel(Brim::Stop, "Could not load the form", e).into_any() }
        } else if info.with(Value::is_null) {
            view! { <p class="center"><Working /></p> }.into_any()
        } else {
            let i = info.get();
            match i["state"].as_str() {
                Some("outside") => panel(Brim::Stop, "Only for members", "You must be in the server to answer this form.").into_any(),
                Some("refused") => view! {
                    <div class="card">{about(&i, g.get_value())}<h2>{s(&i["name"])}</h2><p>{s(&i["text"])}</p></div>
                    {withdraw_card}
                }.into_any(),
                _ => {
                    let picks = i["picks"].clone();
                    let search = format!("{}/members", base.get_value());
                    view! {
                        {withdraw_card}
                        <div class="card">
                            {about(&i, g.get_value())}
                            <h2>{s(&i["name"])}</h2>
                            {(!s(&i["description"]).is_empty()).then(|| view! { <p class="muted">{s(&i["description"])}</p> })}
                            {(i["anonymous"] == true).then(|| view! { <p class="muted">"Your answers are anonymous: staff do not see who sent them."</p> })}
                            {i["questions"].as_array().cloned().unwrap_or_default().into_iter().map(|q| field(q, answers, &picks, &search)).collect_view()}
                            <button class="send" disabled=move || sending.get() on:click=send>{busy_label(move || sending.get(), if waits() { "Send changes" } else { "Send" })}</button>
                        </div>
                    }.into_any()
                }
            }
        }}
        </div>
    }
}

/// Keeps the answers that the fields of `questions` show: another one would be sent unseen.
fn keep_shown(answers: &mut Map<String, Value>, questions: &Value) {
    answers.retain(|id, v| {
        let Some(q) = questions.as_array().into_iter().flatten().find(|q| s(&q["id"]) == *id) else {
            return false;
        };
        let has = |o: &Value| q["options"].as_array().into_iter().flatten().any(|x| x["label"] == *o);
        match q["kind"].as_str().unwrap_or("") {
            "text" => false,
            "choice" | "dropdown" => has(v),
            "checkboxes" => v.as_array_mut().is_some_and(|l| {
                l.retain(has);
                !l.is_empty()
            }),
            "member" | "role" | "channel" => v.is_array(),
            _ => v.is_string(),
        }
    });
}

/// One question as a field writing into `answers` under its id: text as a string, a choice as
/// the option's text, several picks as a list.
fn field(q: Value, answers: RwSignal<Map<String, Value>>, picks: &Value, search: &str) -> AnyView {
    let id = StoredValue::new(s(&q["id"]));
    let (kind, title, help) = (s(&q["kind"]), s(&q["title"]), s(&q["description"]));
    let set = move |v: Value| {
        answers.update(|a| {
            a.insert(id.get_value(), v);
        })
    };
    let list = move || answers.with(|a| picked(a.get(&id.get_value())));
    let toggle = move |o: String, on: bool| {
        let mut l = list();
        l.retain(|x| *x != o);
        if on {
            l.push(o)
        }
        set(json!(l))
    };
    let opts: Vec<String> = q["options"]
        .as_array()
        .map(|o| o.iter().map(|x| s(&x["label"])).collect())
        .unwrap_or_default();
    if kind == "text" {
        return view! { <p class="muted">{help}</p> }.into_any();
    }
    let max = q["max"].as_u64().unwrap_or(4000).to_string();
    let ph = s(&q["placeholder"]);
    // A form drawn again shows what was typed before.
    let had = answers.with_untracked(|a| a.get(&id.get_value()).cloned()).unwrap_or_default();
    let (text, on) = (s(&had), picked(Some(&had)));
    let input = match kind.as_str() {
        "paragraph" => view! { <textarea class="short" aria-label=title.clone() maxlength=max placeholder=ph prop:value=text on:input=move |e| set(json!(event_target_value(&e)))></textarea> }.into_any(),
        "choice" => view! { <div class="choices" role="radiogroup" aria-label=title.clone()>{opts.into_iter().map(|o| { let v = o.clone(); view! {
            <label class="opt"><input type="radio" name=id.get_value() checked=o == text on:change=move |_| set(json!(v.clone())) /> {o}</label> } }).collect_view()}</div> }.into_any(),
        "checkboxes" => view! { <div class="choices" role="group" aria-label=title.clone()>{opts.into_iter().map(|o| { let v = o.clone(); view! {
            <label class="opt"><input type="checkbox" checked=on.contains(&o) on:change=move |e| toggle(v.clone(), event_target_checked(&e)) /> {o}</label> } }).collect_view()}</div> }.into_any(),
        "dropdown" => view! { <select aria-label=title.clone() on:change=move |e| set(json!(event_target_value(&e)))><option value="">"Choose"</option>
            {opts.into_iter().map(|o| { let v = o.clone(); let selected = o == text; view! { <option value=v selected=selected>{o}</option> } }).collect_view()}</select> }.into_any(),
        "member" => view! { <UserPick get=Signal::derive(move || json!(list())) set=Callback::new(move |v: Value| set(v)) at=search.to_string() /> }.into_any(),
        "role" | "channel" => {
            let items: Vec<(String, String)> = picks[if kind == "role" { "roles" } else { "channels" }]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| (s(&p[0]), s(&p[1])))
                .collect();
            let names = StoredValue::new(items.clone());
            let (none, label) = if kind == "role" { ("Pick a role", "role") } else { ("Pick a channel", "channel") };
            view! { <div class="pick">
                {move || list().into_iter().map(|v| {
                    let name = names.with_value(|n| n.iter().find(|x| x.0 == v).map_or_else(|| v.clone(), |x| x.1.clone()));
                    view! { <span class="chip">{name}" "<crate::common::CloseButton label="remove" on:click=move |_| toggle(v.clone(), false) /></span> }
                }).collect_view()}
                <ListPick items=items get=Signal::derive(String::new) set=Callback::new(move |v: String| if !v.is_empty() { toggle(v, true) }) none label />
            </div> }.into_any()
        }
        _ => view! { <input aria-label=title.clone() maxlength=max placeholder=ph prop:value=text on:input=move |e| set(json!(event_target_value(&e))) /> }.into_any(),
    };
    let req = q["required"] != false;
    view! {
        <div class="row"><label>{title}{req.then_some(" *")}</label>{input}</div>
        {(!help.is_empty()).then(|| view! { <p class="muted small">{help}</p> })}
    }
    .into_any()
}

/// The forms a banned or quarantined person may answer: the servers where Brim's own records
/// say so, each with its forms. Each form page checks the pick with Discord.
#[component]
pub fn MyForms() -> impl IntoView {
    let (list, fail) = (RwSignal::new(None::<Vec<Value>>), RwSignal::new(None::<String>));
    spawn_local(async move {
        match api("GET", "/api/form/mine", None).await {
            Ok(v) => {
                list.try_set(Some(v.as_array().cloned().unwrap_or_default()));
            }
            Err(e) => {
                fail.try_set(Some(e));
            }
        }
    });
    view! {
        <div class="appeal">
        {move || match (list.get(), fail.get()) {
            (_, Some(e)) => panel(Brim::Stop, "Could not load your forms", e).into_any(),
            (None, _) => view! { <p class="center"><Working /></p> }.into_any(),
            (Some(l), _) if l.is_empty() => panel(Brim::ThumbsUp, "No forms for you", "No server lets you answer a form while you are banned or quarantined there.").into_any(),
            (Some(l), _) => l.into_iter().map(|g| {
                let id = s(&g["id"]);
                view! { <div class="card">
                    {about(&g, id.clone())}
                    {g["forms"].as_array().cloned().unwrap_or_default().into_iter().map(|f| view! {
                        <div class="row"><b>{s(&f["name"])}</b><span class="sp"></span><a class="ghost" href=format!("#/form/{id}/{}", f["id"])>"Open"</a></div>
                    }).collect_view()}
                </div> }
            }).collect_view().into_any(),
        }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_form_keeps_only_the_answers_it_shows() {
        let questions = json!([
            {"id": "a", "kind": "short"},
            {"id": "b", "kind": "choice", "options": [{"label": "Yes"}]},
            {"id": "c", "kind": "checkboxes", "options": [{"label": "Red"}]},
        ]);
        let mut answers = json!({"a": "typed", "b": "No", "c": ["Red", "Blue"], "gone": "x"});
        let answers = answers.as_object_mut().unwrap();
        keep_shown(answers, &questions);
        assert_eq!(json!(answers), json!({"a": "typed", "c": ["Red"]}));
    }
}
