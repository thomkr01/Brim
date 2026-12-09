//! Reaction roles page: the posts with their role menus (Button, Menu or Reaction), the message as
//! members see it, "Create role", and posting in a channel. The text of the post is the `rr.post`
//! entry in Messages; Brim makes the buttons and lists itself. Needs a Trusted Admin or above.
use crate::common::*;
use crate::form::{items, name_of, ListPick, Section};
use crate::giveaways::s;
use crate::msgparts::{sub_view, Dest, EmojiField, Parts};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

const STYLES: [(&str, &str); 3] = [
    ("button", "Button: a private list opens"),
    ("menu", "Menu: a drop-down on the post"),
    ("reaction", "Reaction: members press a reaction"),
];

/// What Brim adds to the post, for the styles the post uses.
fn note(menus: &[Value]) -> String {
    let mut out: Vec<&str> = vec![];
    for (style, text) in [
        (
            "button",
            "Brim adds the button. It opens a list only the member sees.",
        ),
        ("menu", "Brim adds the drop-down under the post."),
        (
            "reaction",
            "Brim adds the reactions. A member presses one to get or lose its role.",
        ),
    ] {
        if menus.iter().any(|m| style_of(m) == style) {
            out.push(text)
        }
    }
    out.join(" ")
}

fn style_of(m: &Value) -> &str {
    m["style"].as_str().unwrap_or("button")
}

#[component]
pub fn ReactionRoles(guild: String) -> impl IntoView {
    let g = StoredValue::new(guild.clone());
    let base = move || format!("/api/guilds/{}/reaction-roles", g.get_value());
    let data = RwSignal::new(None::<Value>);
    let failed = RwSignal::new(None::<String>);
    let dc = RwSignal::new(json!({}));
    let msg = Msg::default();
    let busy = RwSignal::new(false);
    let tab = RwSignal::new("posts");
    // The post being made or changed: {"id": null | n, "name", "menus": [...]}.
    // Null while no post is open.
    let draft = RwSignal::new(Value::Null);
    let parts = Parts::new(draft, g);
    let channel = RwSignal::new(String::new());
    let preview = RwSignal::new(Value::Null);
    let turn = StoredValue::new(0u32);
    let load = move || {
        spawn_local(async move {
            let r = api("GET", &base(), None).await;
            if data.is_disposed() {
                return;
            }
            match r {
                Ok(v) => {
                    failed.set(None);
                    data.set(Some(v))
                }
                Err(e) => failed.set(Some(e)),
            }
        })
    };
    load();
    let load_roles = move || {
        spawn_local(async move {
            if let Ok(v) = api(
                "GET",
                &format!("/api/guilds/{}/discord", g.get_value()),
                None,
            )
            .await
            {
                dc.try_set(v);
            }
        })
    };
    load_roles();
    let menus = move || draft.with(|d| d["menus"].as_array().cloned().unwrap_or_default());
    let set_menus = move |m: Vec<Value>| {
        draft.update(|d| {
            if !d.is_null() {
                d["menus"] = json!(m)
            }
        })
    };
    let limit = move |k: &str, or: u64| {
        data.with(|v| v.as_ref().map_or(or, |v| v[k].as_u64().unwrap_or(or))) as usize
    };
    // The message as Discord gets it, drawn by the server.
    Effect::new(move |_| {
        let m = menus();
        if draft.with(Value::is_null)
            || m.is_empty()
            || m.iter()
                .any(|x| x["items"].as_array().is_none_or(Vec::is_empty))
        {
            preview.set(Value::Null);
            return;
        }
        let me = turn.get_value() + 1;
        turn.set_value(me);
        spawn_local(async move {
            let url = format!("{}/preview", base());
            if let Ok(v) = api("POST", &url, Some(json!({"menus": m}))).await {
                if turn.try_get_value() == Some(me) {
                    // Discord draws a role mention as the role's name; so does this preview.
                    let mut text = v["message"].to_string();
                    for (id, name) in items(&dc.get_untracked(), "roles") {
                        let name = serde_json::to_string(&name).unwrap_or_default();
                        text = text.replace(&format!("<@&{id}>"), name.trim_matches('"'));
                    }
                    preview.try_set(serde_json::from_str(&text).unwrap_or_default());
                }
            }
        })
    });
    // Every change asks the 2FA step-up (Trusted Admin with 2FA): after the code it goes on.
    let need = step_up();
    let act = move |url: String, done: &'static str| {
        let make = move || {
            let url = url.clone();
            async move {
                busy.set(true);
                let r = api("POST", &url, Some(json!({}))).await;
                busy.try_set(false);
                r
            }
        };
        run_resumable(make, msg, need, move |_| {
            msg.done(done);
            load()
        })
    };
    let save = move |post: bool| {
        let d = draft.get_untracked();
        if d.is_null() {
            return;
        }
        let id = d["id"].as_i64();
        let url = match id {
            Some(id) => format!("{}/{id}", base()),
            None => base(),
        };
        let ch = channel.get_untracked();
        let make = move || {
            let (d, url, ch) = (d.clone(), url.clone(), ch.clone());
            async move {
                busy.set(true);
                let body = json!({"name": d["name"], "menus": d["menus"]});
                let r = api("POST", &url, Some(body)).await;
                let r = match (r, post) {
                    (Ok(v), true) => {
                        let pid = id.or(v["id"].as_i64()).unwrap_or(0);
                        // A failed post leaves the saved post: the next press changes it, not a copy.
                        draft.try_update(|d| d["id"] = json!(pid));
                        api(
                            "POST",
                            &format!("{}/{pid}/post", base()),
                            Some(json!({"channel": ch})),
                        )
                        .await
                    }
                    (r, _) => r,
                };
                busy.try_set(false);
                r
            }
        };
        run_resumable(make, msg, need, move |_| {
            msg.done(if post { "Posted." } else { "Saved." });
            draft.set(Value::Null);
            load()
        })
    };
    let create_role = move |mi: usize, name: RwSignal<String>| {
        let text = name.get_untracked();
        let make = move || {
            let text = text.clone();
            async move {
                busy.set(true);
                let r = api(
                    "POST",
                    &format!("{}/create-role", base()),
                    Some(json!({"name": text})),
                )
                .await;
                busy.try_set(false);
                r
            }
        };
        run_resumable(make, msg, need, move |v| {
            name.try_set(String::new());
            load_roles();
            let mut l = menus();
            if let Some(a) = l.get_mut(mi).and_then(|m| m["items"].as_array_mut()) {
                a.push(
                    json!({"role": v["id"], "label": v["name"], "description": "", "emoji": ""}),
                );
            }
            set_menus(l);
            msg.done("Role made. It has no permissions.");
        })
    };
    let menu_card = move |mi: usize, m: Value| {
        let style = style_of(&m).to_string();
        let reaction = style == "reaction";
        let upd = move |k: &'static str, v: Value| {
            let mut l = menus();
            l[mi][k] = v;
            set_menus(l)
        };
        let item_upd = move |ii: usize, k: &'static str, v: Value| {
            let mut l = menus();
            l[mi]["items"][ii][k] = v;
            set_menus(l)
        };
        let made = RwSignal::new(String::new());
        let n = m["items"].as_array().map_or(0, Vec::len);
        let room = if reaction {
            limit("reactions", 20)
        } else {
            limit("list", 25)
        };
        let pick = s(&m["pick"]);
        let reorder = move |(from, to): (usize, usize)| {
            let mut l = menus();
            if let Some(a) = l[mi]["items"]
                .as_array_mut()
                .filter(|a| from != to && from < a.len() && to < a.len())
            {
                let x = a.remove(from);
                a.insert(to, x);
                set_menus(l)
            }
        };
        let sorter = Sorter::new(Callback::new(move |l: crate::sortplan::Landing| {
            reorder(l.pair())
        }));
        let rows = m["items"].as_array().cloned().unwrap_or_default().into_iter().enumerate().map(|(ii, x)| {
            let role = s(&x["role"]);
            let nm = Signal::derive(move || name_of(&dc.get(), "roles", &role).trim_start_matches('@').to_string());
            view! { <div class="card fq rr" role="listitem" data-i=ii.to_string()>
                <div class="row fqh"><Grip sorter /><b class="fqt">{move || format!("@{}", nm.get())}</b>
                    <button class="danger" aria-label="remove the role from the menu" on:click=move |_| { let mut l = menus(); if let Some(a) = l[mi]["items"].as_array_mut().filter(|a| ii < a.len()) { a.remove(ii); set_menus(l) } }>"Remove"</button></div>
                <div class="fqb">
                    <div class="row"><label>"Text"</label>
                        <input placeholder=move || nm.get() maxlength="100" prop:value=s(&x["label"]) on:change=move |e| item_upd(ii, "label", json!(event_target_value(&e))) /></div>
                    {(!reaction).then(|| view! { <div class="row"><label>"Description"</label>
                        <input maxlength="100" prop:value=s(&x["description"]) on:change=move |e| item_upd(ii, "description", json!(event_target_value(&e))) /></div> })}
                    <div class="row"><label>"Emoji"</label>
                        <EmojiField p=parts dest=Dest::Rr(mi, ii, reaction) value=Signal::derive(move || draft.with(|d| s(&d["menus"][mi]["items"][ii]["emoji"]))) />
                        {reaction.then(|| view! { <span class="muted small">"needed"</span> })}</div>
                </div>
            </div> }
        }).collect_view();
        let on: Vec<String> = m["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| s(&x["role"]))
            .collect();
        let left = move || {
            items(&dc.get(), "roles")
                .into_iter()
                .filter(|(id, _)| !on.contains(id))
                .collect::<Vec<_>>()
        };
        view! { <div class="card">
            <div class="row"><h3>{format!("Menu {}", mi + 1)}</h3><span class="sp"></span>
                <button class="danger" aria-label="remove this menu" on:click=move |_| { let mut l = menus(); if mi < l.len() { l.remove(mi); set_menus(l) } }>"Remove menu"</button></div>
            <div class="row"><label>"Style"</label>
                <select aria-label="style" on:change=move |e| upd("style", json!(event_target_value(&e)))>
                    {STYLES.iter().map(|(v, l)| { let sel = style == *v; view! { <option value=*v prop:selected=sel>{*l}</option> } }).collect_view()}
                </select></div>
            {(!reaction).then(|| view! {
                <div class="row"><label>{if style == "menu" { "Drop-down text" } else { "Button text" }}</label>
                    <input placeholder=if style == "menu" { "none" } else { "Pick roles" } maxlength="80" prop:value=s(&m["label"]) on:change=move |e| upd("label", json!(event_target_value(&e))) /></div>
            })}
            {(style == "button").then(|| view! {
                <div class="row"><label>"Button emoji"</label>
                    <EmojiField p=parts dest=Dest::Rr(mi, usize::MAX, false) value=Signal::derive(move || draft.with(|d| s(&d["menus"][mi]["emoji"]))) /></div>
            })}
            <div role="list">{rows}</div>
            <div class="row"><label>"Add a role"</label>
                <ListPick items=Signal::derive(left) get=Signal::derive(String::new)
                    set=Callback::new(move |r: String| { let mut l = menus(); if let Some(a) = l[mi]["items"].as_array_mut() { a.push(json!({"role": r, "label": "", "description": "", "emoji": ""})) } set_menus(l) })
                    none="pick a role" label="add a role" disabled=Signal::derive(move || n >= room) /></div>
            <div class="row"><label>"New role"</label>
                <input placeholder="a name; Brim makes the role with no permissions" maxlength="100" prop:value=move || made.get()
                    on:input=move |e| made.set(event_target_value(&e)) />
                <button class="ghost" disabled={move || busy.get() || made.get().trim().is_empty() || n >= room} on:click=move |_| create_role(mi, made)>"Create role"</button></div>
            <p class="muted small hint">{format!("{n} of {room} roles.")}</p>
            {(!reaction).then(|| view! {
                <div class="row"><label>"Members may pick"</label>
                    <select aria-label="how many" on:change=move |e| upd("pick", json!(event_target_value(&e)))>
                        <option value="any" prop:selected=pick != "one">"Any number"</option>
                        <option value="one" prop:selected=pick == "one">"One role: a new pick takes the old one"</option>
                    </select>
                    {(pick != "one").then(|| view! {
                        <input type="number" min="0" max="25" aria-label="most roles" placeholder="no limit" prop:value=m["max"].as_u64().filter(|n| *n > 0).map(|n| n.to_string()).unwrap_or_default()
                            on:change=move |e| upd("max", json!(event_target_value(&e).parse::<u64>().unwrap_or(0).min(25))) />
                    })}</div>
                {(pick != "one").then(|| { let mode = s(&m["mode"]); view! { <details class="more"><summary>"Advanced"</summary>
                    <div class="row"><label>"A pick may"</label>
                        <select aria-label="a pick may" on:change=move |e| upd("mode", json!(event_target_value(&e)))>
                            <option value="both" prop:selected=mode != "add" && mode != "remove">"Give and take roles"</option>
                            <option value="add" prop:selected=mode == "add">"Only give roles (members cannot take one back)"</option>
                            <option value="remove" prop:selected=mode == "remove">"Only take roles (members cannot get one)"</option>
                        </select></div>
                </details> } })}
            })}
        </div> }
    };
    let editor = move || {
        let d = draft.get();
        if d.is_null() {
            return None;
        }
        let id = d["id"].as_i64();
        let m = menus();
        let max = limit("menus", 5);
        Some(view! {
            <div class="row"><button class="ghost" on:click=move |_| draft.set(Value::Null)>"← Posts"</button></div>
            <div class="fsplit"><div class="fside">
            <div class="card">
                <h2>{if id.is_some() { "Edit post" } else { "New post" }}</h2>
                <p class="muted small hint">"One post can hold up to 5 button or drop-down menus. A reaction menu takes the whole post."</p>
                <div class="row"><label>"Name"</label>
                    <input maxlength="45" placeholder="only you see it" prop:value=s(&d["name"]) on:change=move |e| { let v = event_target_value(&e); draft.update(|d| d["name"] = json!(v)) } /></div>
                {m.into_iter().enumerate().map(|(i, x)| menu_card(i, x)).collect_view()}
                <div class="row"><AddButton label="Add a menu" attr:disabled={move || menus().len() >= max || menus().first().is_some_and(|x| style_of(x) == "reaction")}
                    on:click=move |_| { let mut l = menus(); l.push(json!({"style": "button", "items": []})); set_menus(l) } /></div>
            </div>
            <div class="card">
                <h2>"Post it"</h2>
                <div class="row"><label>"Channel"</label>
                    <ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=Signal::derive(move || channel.get())
                        set=Callback::new(move |c: String| channel.set(c)) none="pick a channel" label="channel" /></div>
                <p class="muted small hint">"Posting again puts a new message and takes the old one down. Saving changes the post in place."</p>
                <div class="row"><span class="sp"></span>
                    <button class="ghost" disabled=move || busy.get() || menus().is_empty() on:click=move |_| save(false)>"Save"</button>
                    <button disabled=move || busy.get() || menus().is_empty() || channel.get().is_empty() on:click=move |_| save(true)>"Save and post"</button></div>
            </div>
            </div><div class="fview">
            <div class="card">
                <h2>"The message"</h2>
                {move || { let m = preview.get(); (!m.is_null()).then(|| view! {
                    {crate::discord::bot(&m)}
                    <p class="added-note">{crate::icons::icon("info")}<span><b>{note(&menus())}</b></span></p> }) }}
                <div class="row"><button class="ghost" on:click=move |_| {
                    let to = format!("/{}/bot_messages/rr.post", g.get_value());
                    crate::guard::leave(move || { let _ = web_sys::window().unwrap().location().set_hash(&to); }) }>"Edit message"</button></div>
            </div>
            </div></div>
        })
    };
    let list = move || {
        if let Some(e) = failed.get() {
            return view! { <p class="err">{e}</p> }.into_any();
        }
        let Some(v) = data.get() else {
            return view! { <p><Working /></p> }.into_any();
        };
        let all = v["posts"].as_array().cloned().unwrap_or_default();
        let can_add = all.len() < v["limit"].as_u64().unwrap_or(25) as usize;
        let none = all.is_empty();
        view! {
            <div class="row"><h2>"Posts"</h2><span class="sp"></span>
                <AddButton label="New post" attr:disabled=!can_add on:click=move |_| { channel.set(String::new()); draft.set(json!({"id": null, "name": "", "menus": [{"style": "button", "items": []}]})) } /></div>
            {none.then(|| view! { <p class="muted">"No posts yet. A post is a message where members pick their roles."</p> })}
            <ul class="stack">{all.into_iter().map(|p| {
                let id = p["id"].as_i64().unwrap_or(0);
                let name = s(&p["name"]);
                let n: usize = p["menus"].as_array().into_iter().flatten().map(|m| m["items"].as_array().map_or(0, Vec::len)).sum();
                let posted = s(&p["channel"]);
                let gone = p["gone"] == true;
                let posted2 = posted.clone();
                let line = move || if gone { "The post was deleted in Discord".to_string() }
                    else if posted2.is_empty() { "Not posted yet".to_string() }
                    else { format!("Posted in {}", name_of(&dc.get(), "channels", &posted2)) };
                let (d, nm) = (json!({"id": id, "name": name.clone(), "menus": p["menus"]}), name.clone());
                view! { <li class="card"><div class="row">
                    <div class="grow">
                        <div class="row"><b>{name}</b></div>
                        <div class="muted small">{move || format!("{n} role{} · {}", if n == 1 { "" } else { "s" }, line())}</div>
                    </div>
                    <div class="row">
                        <button class="ghost" disabled=move || busy.get() on:click=move |_| { channel.set(posted.clone()); draft.set(d.clone()) }>"Edit"</button>
                        <button class="danger" aria-label="delete this post" disabled=move || busy.get() on:click=move |_| ask(
                            Ask::new(format!("Delete “{nm}”?")).text("The message is taken down. Members keep the roles they picked.").yes("Delete").danger(),
                            move |_| act(format!("{}/{id}/delete", base()), "Deleted."))>"Delete"</button>
                    </div>
                </div></li> }
            }).collect_view()}</ul>
        }.into_any()
    };
    let g2 = guild.clone();
    view! {
        <PageTabs tabs=vec![Tab::state("posts", "Posts"), Tab::state("messages", "Messages"), Tab::state("settings", "Settings")]
            active=Signal::derive(move || tab.get().to_string()) on_pick=Callback::new(move |k| tab.set(k)) />
        {move || match tab.get() {
            "settings" => view! { <Section guild=guild.clone() name="reaction_roles".to_string() on_save=Callback::new(move |_| load()) /> }.into_any(),
            "messages" => view! { <crate::botmsgs::MessageSwitch guild=g2.clone() keys=vec![("rr.post", "The post"), ("rr.list", "The private list"), ("rr.picked", "Roles saved"), ("rr.verify_first", "Verify first"), ("rr.held", "Roles held back")] /> }.into_any(),
            _ => match editor() { Some(e) => e.into_any(), None => list() },
        }}
        {sub_view(parts)}
        <Toast msg />
    }
}
