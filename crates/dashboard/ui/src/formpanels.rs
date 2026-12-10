//! Forms > Panels: a panel is one message with a button for each form it lists. Pick the forms, set
//! the button texts, see the message as members see it, and post it in a channel. Brim makes the
//! buttons itself (`added_notice`); the message text is the `form.panel` entry.
use crate::common::*;
use crate::form::{items, ListPick};
use crate::giveaways::s;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

#[component]
pub fn Panels(
    guild: String,
    /// The forms of the server, as the Forms page loaded them.
    data: RwSignal<Option<Value>>,
    dc: RwSignal<Value>,
) -> impl IntoView {
    let g = StoredValue::new(guild);
    let base = move || format!("/api/guilds/{}/form-panels", g.get_value());
    let panels = RwSignal::new(None::<Value>);
    let failed = RwSignal::new(None::<String>);
    let msg = Msg::default();
    let busy = RwSignal::new(false);
    // The panel being made or changed: its id (none: new) and its buttons.
    let editing = RwSignal::new(None::<(Option<i64>, Value)>);
    // The panel as it was opened: leaving with a different one asks first.
    let opened = RwSignal::new(None::<(Option<i64>, Value)>);
    let channel = RwSignal::new(String::new());
    let preview = RwSignal::new(Value::Null);
    let turn = StoredValue::new(0u32);
    let load = move || {
        spawn_local(async move {
            match api("GET", &base(), None).await {
                Ok(v) => {
                    failed.try_set(None);
                    panels.try_set(Some(v));
                }
                Err(e) => {
                    failed.try_set(Some(e));
                }
            }
        })
    };
    load();
    let forms = move || {
        data.with(|v| {
            v.as_ref()
                .map(|v| v["forms"].as_array().cloned().unwrap_or_default())
                .unwrap_or_default()
        })
    };
    let name_of = move |id: i64| {
        forms()
            .iter()
            .find(|f| f["id"].as_i64() == Some(id))
            .map_or_else(|| "Removed form".to_string(), |f| s(&f["name"]))
    };
    let buttons = move || {
        editing.with(|e| {
            e.as_ref()
                .and_then(|(_, b)| b.as_array().cloned())
                .unwrap_or_default()
        })
    };
    let set_buttons = move |b: Vec<Value>| {
        editing.update(|e| {
            if let Some((_, v)) = e {
                *v = json!(b)
            }
        })
    };
    // The message as Discord gets it, drawn by the server from the saved copy.
    Effect::new(move |_| {
        let b = buttons();
        if editing.with(|e| e.is_none()) || b.is_empty() {
            preview.set(Value::Null);
            return;
        }
        let me = turn.get_value() + 1;
        turn.set_value(me);
        spawn_local(async move {
            let url = format!("{}/preview", base());
            if let Ok(v) = api("POST", &url, Some(json!({"buttons": b}))).await {
                if turn.try_get_value() == Some(me) {
                    preview.try_set(v["message"].clone());
                }
            }
        })
    });
    let act = move |url: String, body: Value, done: &'static str, leave: bool| {
        busy.set(true);
        spawn_local(async move {
            let r = api("POST", &url, Some(body)).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(_) => {
                    msg.done(done);
                    if leave {
                        editing.set(None);
                    }
                    load()
                }
                Err(e) => msg.err(e),
            }
        })
    };
    let save = move |post: bool| {
        let Some((id, b)) = editing.get_untracked() else {
            return;
        };
        let url = match id {
            Some(id) => format!("{}/{id}", base()),
            None => base(),
        };
        let ch = channel.get_untracked();
        busy.set(true);
        spawn_local(async move {
            let r = api("POST", &url, Some(json!({"buttons": b}))).await;
            let r = match (r, post) {
                (Ok(v), true) => {
                    let pid = id.or(v["id"].as_i64()).unwrap_or(0);
                    // A failed post leaves the saved panel: the next press changes it, not a copy.
                    editing.try_update(|e| {
                        if let Some(e) = e {
                            e.0 = Some(pid)
                        }
                    });
                    api(
                        "POST",
                        &format!("{}/{pid}/post", base()),
                        Some(json!({"channel": ch})),
                    )
                    .await
                }
                (r, _) => r,
            };
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(_) => {
                    msg.done(if post { "Posted." } else { "Saved." });
                    editing.set(None);
                    load()
                }
                Err(e) => msg.err(e),
            }
        })
    };
    let web_on = move |fid: i64| forms().iter().any(|f| f["id"].as_i64() == Some(fid) && f["ways"]["web"] == true);
    let editor = move || {
        let (id, _) = editing.get()?;
        let b = buttons();
        let on: Vec<i64> = b.iter().filter_map(|x| x["form"].as_i64()).collect();
        let left: Vec<(String, String)> = forms()
            .iter()
            .filter(|f| !on.contains(&f["id"].as_i64().unwrap_or(0)))
            .map(|f| (f["id"].to_string(), s(&f["name"])))
            .collect();
        let max = panels.with(|p| {
            p.as_ref()
                .map_or(25, |p| p["buttons"].as_u64().unwrap_or(25))
        }) as usize;
        Some(view! {
            <div class="row"><crate::common::Back label="Panels" on_back=move |_| crate::guard::leave(move || editing.set(None)) /></div>
            <div class="card">
                <h2>{if id.is_some() { "Edit panel" } else { "New panel" }}</h2>
                <p class="muted small hint">"One button for each form. A form on the website gets a second button that opens its page."</p>
                <ul class="stack">{b.iter().enumerate().map(|(i, x)| {
                    let fid = x["form"].as_i64().unwrap_or(0);
                    let upd = move |k: &'static str, v: String| {
                        let mut l = buttons();
                        l[i][k] = json!(v);
                        set_buttons(l)
                    };
                    view! { <li class="card"><div class="row"><b>{name_of(fid)}</b><span class="sp"></span>
                        <button class="ghost" disabled=i == 0 aria-label="move up" on:click=move |_| { let mut l = buttons(); l.swap(i, i - 1); set_buttons(l) }>"↑"</button>
                        <button class="ghost" disabled={ i + 1 >= buttons().len() } aria-label="move down" on:click=move |_| { let mut l = buttons(); l.swap(i, i + 1); set_buttons(l) }>"↓"</button>
                        <button class="danger" aria-label="remove from the panel" on:click=move |_| { let mut l = buttons(); l.remove(i); set_buttons(l) }>"Remove"</button></div>
                        <div class="row"><label>"Button text"</label>
                            <input placeholder=name_of(fid) prop:value=s(&x["label"]) maxlength="80" on:change=move |e| upd("label", event_target_value(&e)) /></div>
                        <div class="row"><label>"Button emoji"</label>
                            <input placeholder="none, or like {e:docs}" prop:value=s(&x["emoji"]) maxlength="80" on:change=move |e| upd("emoji", event_target_value(&e)) /></div>
                        {web_on(fid).then(|| view! {
                            <div class="row"><label>"Website button text"</label>
                                <input placeholder=format!("{} on the website", name_of(fid)) prop:value=s(&x["web_label"]) maxlength="80" on:change=move |e| upd("web_label", event_target_value(&e)) /></div>
                            <div class="row"><label>"Website button emoji"</label>
                                <input placeholder="none, or like {e:website}" prop:value=s(&x["web_emoji"]) maxlength="80" on:change=move |e| upd("web_emoji", event_target_value(&e)) /></div>
                        })}
                    </li> }
                }).collect_view()}</ul>
                <div class="row"><label>"Add a form"</label>
                    <ListPick items=Signal::derive(move || left.clone()) get=Signal::derive(String::new)
                        set=Callback::new(move |f: String| { if let Ok(f) = f.parse::<i64>() { let mut l = buttons(); l.push(json!({"form": f, "label": "", "emoji": ""})); set_buttons(l) } })
                        none="pick a form" label="add a form" disabled=Signal::derive(move || buttons().len() >= max) /></div>
            </div>
            <div class="card">
                <h2>"The message"</h2>
                {move || { let m = preview.get(); (!m.is_null()).then(|| view! {
                    {crate::discord::bot(&m)}
                    <p class="added-note">{crate::icons::icon("info")}<span><b>"Brim adds the buttons itself."</b></span></p> }) }}
                <div class="row"><button class="ghost" on:click=move |_| {
                    let to = format!("/{}/bot_messages/form.panel", g.get_value());
                    crate::guard::leave(move || { let _ = web_sys::window().unwrap().location().set_hash(&to); }) }>"Edit message"</button></div>
            </div>
            <div class="card">
                <h2>"Post it"</h2>
                <div class="row"><label>"Channel"<crate::common::Tip text="Posting again puts a new message and takes the old one down." /></label>
                    <ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=Signal::derive(move || channel.get())
                        set=Callback::new(move |c: String| channel.set(c)) none="pick a channel" label="channel" /></div>
                <div class="row"><span class="sp"></span>
                    <button class="ghost" disabled=move || busy.get() || buttons().is_empty() on:click=move |_| save(false)>"Save"</button>
                    <button disabled=move || busy.get() || buttons().is_empty() || channel.get().is_empty() on:click=move |_| save(true)>"Save and post"</button></div>
            </div>
        })
    };
    let list = move || {
        if let Some(e) = failed.get() {
            return view! { <p class="err">{e}</p> }.into_any();
        }
        let Some(v) = panels.get() else {
            return view! { <p><Working /></p> }.into_any();
        };
        let all = v["panels"].as_array().cloned().unwrap_or_default();
        let can_add = all.len() < v["limit"].as_u64().unwrap_or(25) as usize && !forms().is_empty();
        let none = all.is_empty();
        view! {
            <div class="row"><h2>"Panels"</h2><span class="sp"></span>
                <AddButton label="New panel" attr:disabled=!can_add on:click=move |_| { channel.set(String::new()); { opened.set(Some((None, json!([])))); editing.set(Some((None, json!([])))) } } /></div>
            {none.then(|| view! { <p class="muted">{if forms().is_empty() { "Make a form first." } else { "No panels yet. A panel is a message with a button for each form." }}</p> })}
            <ul class="stack">{all.into_iter().map(|p| {
                let id = p["id"].as_i64().unwrap_or(0);
                let b = p["buttons"].clone();
                let names: Vec<String> = b.as_array().into_iter().flatten().map(|x| name_of(x["form"].as_i64().unwrap_or(0))).collect();
                let posted = s(&p["channel"]);
                let line = if posted.is_empty() { "Not posted yet".to_string() } else { format!("Posted in {}", crate::form::name_of(&dc.get_untracked(), "channels", &posted)) };
                view! { <li class="card"><div class="row">
                    <div class="grow">
                        <div class="row"><b>{names.join(", ")}</b></div>
                        <div class="muted small">{line}</div>
                    </div>
                    <div class="row">
                        <button class="ghost" disabled=move || busy.get() on:click=move |_| { channel.set(posted.clone()); { opened.set(Some((Some(id), b.clone()))); editing.set(Some((Some(id), b.clone()))) } }>"Edit"</button>
                        <button class="danger" aria-label="delete this panel" disabled=move || busy.get() on:click=move |_| ask(
                            Ask::new("Delete this panel?").text("The message is taken down. The forms stay.").yes("Delete").danger(),
                            move |_| act(format!("{}/{id}/delete", base()), json!({}), "Deleted.", false))>"Delete"</button>
                    </div>
                </div></li> }
            }).collect_view()}</ul>
        }.into_any()
    };
    crate::guard::guard(
        move || editing.try_with(|e| e.as_ref().is_some_and(|(_, b)| opened.with(|o| o.as_ref().is_none_or(|(_, ob)| ob != b)))).unwrap_or(false),
        move || busy.try_get().unwrap_or(false),
        || None,
        move || save(false),
    );
    view! {
        {move || match editor() { Some(e) => e.into_any(), None => list().into_any() }}
        <Toast msg />
    }
}
