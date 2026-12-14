//! Export and import of settings: the whole server (Backups page, one switch per module) or one
//! module page (under its "Advanced" part). One preview and one server route for both.
use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// Sections an old export may still carry; the server skips them.
const REMOVED: [&str; 2] = ["channel_profiles", "ban_sync"];

/// Export and Import buttons with the preview box.
/// `only`: the page's own section; without it the file's modules each get a switch.
/// `version`: the saved settings version. `done`: runs after a good import.
#[component]
pub fn ImportPanel(
    guild: String,
    version: RwSignal<i64>,
    #[prop(optional, into)] only: Option<String>,
    done: Callback<()>,
) -> impl IntoView {
    let (msg, need) = (Msg::default(), step_up());
    let access = expect_context::<Access>();
    let only = StoredValue::new(only);
    let guild = StoredValue::new(guild);
    // The file's settings, its modules (name, title) and the ones switched on.
    let file = RwSignal::new(Value::Null);
    // The file's saved messages, and the export switch for them (the Backups page only).
    let messages = RwSignal::new(Value::Null);
    let with_messages = RwSignal::new(false);
    let mods = RwSignal::new(Vec::<(String, String)>::new());
    let chosen = RwSignal::new(Vec::<String>::new());
    // (the diff and the cleared ids) of the chosen modules; the memo keeps the last one for the fade-out.
    let preview = RwSignal::new(None::<Value>);
    let shown = Memo::new(move |prev: Option<&Option<Value>>| preview.get().or(prev.cloned().flatten()));
    // Counts the previews asked for, so a slow answer to an earlier switch cannot fill a later one.
    let seq = StoredValue::new(0u32);
    // True from a switch until its preview arrives: Import waits, so it never applies more than the diff shows.
    let wait = RwSignal::new(false);
    let ask = move |apply: bool| {
        let (g, cfg, secs, v) = (guild.get_value(), file.get_untracked(), chosen.get_untracked(), version.get_untracked());
        async move {
            api("POST", &format!("/api/guilds/{g}/import"), Some(json!({"expected_version": v, "config": cfg, "apply": apply, "sections": secs, "messages": messages.get_untracked()}))).await
        }
    };
    // Nothing chosen is nothing to ask the server.
    let refresh = move || {
        seq.update_value(|n| *n += 1);
        let mine = seq.get_value();
        if chosen.with_untracked(Vec::is_empty) {
            wait.set(false);
            return preview.set(Some(json!({"diff": [], "cleared": []})));
        }
        wait.set(true);
        run_resumable(move || ask(false), msg, need, move |p| {
            if !seq.is_disposed() && seq.get_value() == mine {
                preview.set(Some(p));
                wait.set(false);
            }
        });
    };
    let export = move |_| {
        let (g, only) = (guild.get_value(), only.get_value());
        let with = only.is_none() && with_messages.get_untracked();
        spawn_local(async move {
            let got = async {
                let v = api("GET", &format!("/api/guilds/{g}/config"), None).await?;
                let m = if with { Some(api("GET", &format!("/api/guilds/{g}/embeds/export"), None).await?) } else { None };
                Ok::<_, String>((v, m))
            }
            .await;
            match got {
                Ok((mut v, m)) => {
                    // The Community switch is always in the file: an import reads a file without it as made before the module.
                    if let Some(o) = v["config"]["modules"].as_object_mut() {
                        o.entry("community").or_insert(json!(true));
                    }
                    let (name, config) = match &only {
                        Some(s) => (format!("brim-{s}-{g}.json"), json!({ s: v["config"][s] })),
                        None => (format!("brim-settings-{g}.json"), v["config"].clone()),
                    };
                    let mut file = json!({"version": v["version"], "config": config});
                    if let Some(m) = m {
                        file["messages"] = m;
                    }
                    download(&name, &format!("data:application/json;charset=utf-8,{}", js_sys::encode_uri_component(&serde_json::to_string_pretty(&file).unwrap_or_default())));
                }
                Err(e) => msg.err(e),
            }
        })
    };
    let read = move |e: leptos::ev::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&e);
        let Some(f) = input.files().and_then(|l| l.get(0)) else { return };
        input.set_value("");
        spawn_local(async move {
            let text = wasm_bindgen_futures::JsFuture::from(f.text()).await.ok().and_then(|t| t.as_string()).unwrap_or_default();
            if version.is_disposed() {
                return;
            }
            let Ok(f) = serde_json::from_str::<Value>(&text) else {
                return msg.err("This file is not valid JSON");
            };
            let Some(cfg) = f["config"].as_object().cloned() else {
                return msg.err("This is not a Brim settings file");
            };
            let mut names: Vec<String> = cfg.keys().filter(|k| !REMOVED.contains(&k.as_str())).cloned().collect();
            if let Some(o) = only.get_value() {
                if !names.contains(&o) {
                    return msg.err("This file has no settings for this page");
                }
                names = vec![o];
            }
            let schema = api("GET", &format!("/api/guilds/{}/schema", guild.get_value()), None).await.unwrap_or_default();
            if version.is_disposed() {
                return;
            }
            let mut m: Vec<(String, String)> = names.iter().map(|n| (n.clone(), crate::section_name(n).unwrap_or_else(|| crate::histdiff::section_title(&schema, n)))).collect();
            m.sort_by(|a, b| a.1.cmp(&b.1));
            // Saved messages ride along in a file made with the export switch on.
            let msgs = f["messages"].clone();
            let has = only.get_value().is_none() && msgs.as_array().is_some_and(|a| !a.is_empty());
            messages.set(if has { msgs } else { Value::Null });
            if has {
                names.push("messages".into());
                m.push(("messages".into(), "Custom messages".into()));
            }
            chosen.set(names);
            mods.set(m);
            file.set(Value::Object(cfg));
            refresh();
        });
    };
    let switch = move |name: String, on: bool| {
        chosen.update(|c| {
            c.retain(|x| *x != name);
            if on {
                c.push(name);
            }
        });
        refresh();
    };
    let all = move |on: bool| {
        chosen.set(if on { mods.get_untracked().into_iter().map(|m| m.0).collect() } else { vec![] });
        refresh();
    };
    // A preview still on its way must not open the box again.
    let abort = move || {
        seq.update_value(|n| *n += 1);
        preview.set(None);
    };
    let apply = move |_| {
        preview.set(None);
        // The Import button is gone with the preview, so a 2FA code resumes this import itself.
        run_change_resumable(move || ask(true), msg, need, move |v| {
            done.run(());
            let cleared = csv(&v["cleared"]);
            let fixed = v["fixed"].as_array().map_or(0, Vec::len);
            let mut text = if cleared.is_empty() { "Imported!".to_string() } else { format!("Imported! Set these again, they had no value of yours to keep: {cleared}") };
            if let Some(n) = v["messages"]["new"].as_u64().filter(|n| *n > 0) {
                text.push_str(&format!(" {n} custom messages added."));
            }
            if fixed > 0 {
                text.push_str(&format!(" {fixed} values were not allowed and are set to their default."));
            }
            msg.done(text);
        });
    };
    let picker = NodeRef::<leptos::html::Input>::new();
    let locked = move || access.rank() < 2;
    view! {
        <div class="row">
            <button class="ghost" disabled=locked title=move || if locked() { "Viewers cannot export the settings" } else { "" } on:click=export>"Export settings"</button>
            <button class="ghost" disabled=locked on:click=move |_| { if let Some(i) = picker.get() { i.click() } }>"Import settings"</button>
            <input type="file" accept=".json,application/json" hidden=true node_ref=picker on:change=read />
        </div>
        {only.get_value().is_none().then(|| view! {
            <div class="row tog"><label>"Export custom messages too"</label>
                <input type="checkbox" class="sw" aria-label="Export custom messages too" prop:checked=move || with_messages.get() on:change=move |e| with_messages.set(event_target_checked(&e)) /></div>
        })}
        <p class="muted">{if only.get_value().is_none() { "A file holds the settings of every module, and custom messages when the switch is on. It leaves out buttons and menus, message rules, forms, panels, giveaway templates, feeds and reaction roles. An import keeps this server's own channels, roles and people." } else { "A file holds this page's settings only. An import keeps this server's own channels, roles and people." }}</p>
        <Fade when=Signal::derive(move || preview.get().is_some())>{move || shown.get().map(|p| {
            let changes = p["diff"].as_array().cloned().unwrap_or_default();
            let cleared = csv(&p["cleared"]);
            let fixed = p["fixed"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>()).unwrap_or_default();
            let lines = changes.iter().map(|c| format!("{}: {}", c["path"].as_str().unwrap_or(""), if c["new"].is_null() { "removed".into() } else { c["new"].to_string() })).collect::<Vec<_>>().join("\n");
            let said = &p["messages"];
            let (new_msgs, same_msgs) = (said["new"].as_u64().unwrap_or(0), said["same"].as_u64().unwrap_or(0));
            let skipped = csv(&said["skipped"]);
            let empty = changes.is_empty() && new_msgs == 0;
            let none_chosen = chosen.with(Vec::is_empty);
            let list = only.get_value().is_none().then(|| view! {
                <div class="row"><button class="ghost" on:click=move |_| all(true)>"All on"</button><button class="ghost" on:click=move |_| all(false)>"All off"</button></div>
                <For each=move || mods.get() key=|m| m.0.clone() let:m>{
                    let n = m.0.clone();
                    let (n1, n2) = (n.clone(), n.clone());
                    view! { <div class="row tog"><label>{m.1.clone()}</label>
                        <input type="checkbox" class="sw" aria-label=m.1.clone() prop:checked=move || chosen.with(|c| c.contains(&n1)) on:change=move |e| switch(n2.clone(), event_target_checked(&e)) /></div> }
                }</For>
            });
            view! { <crate::common::Modal label="Import settings" close=Callback::new(move |_| abort())><div class="card">
                <b>"Import settings"</b>
                {list}
                {if none_chosen { view! { <p class="muted">"Nothing is chosen."</p> }.into_any() } else if empty { view! { <p class="muted">"This file changes nothing on this server."</p> }.into_any() } else { view! { <p>{if changes.len() == 1 { "1 change:".to_string() } else { format!("{} changes:", changes.len()) }}</p><pre>{lines}</pre> }.into_any() }}
                {(new_msgs > 0 || same_msgs > 0 || !skipped.is_empty()).then(|| view! { <p>{format!("Custom messages: {new_msgs} to add, {same_msgs} already here.")}</p> })}
                {(!skipped.is_empty()).then(|| view! { <p class="info">{format!("These custom messages are left out: {skipped}")}</p> })}
                {(!fixed.is_empty()).then(|| view! { <p class="info">"These values are not allowed, so they are set to their default:"</p>{fixed.into_iter().map(|l| view! { <p class="wrapline">{l}</p> }).collect_view()} })}
                {(!cleared.is_empty()).then(|| view! { <p class="info">{format!("Ids from the other server are cleared where this server has no value to keep; set these after the import: {cleared}")}</p> })}
                <div class="row"><button class="ghost" on:click=move |_| abort()>"Cancel"</button><button disabled=move || empty || wait.get() on:click=apply>"Import"</button></div>
            </div></crate::common::Modal> }
        })}</Fade>
        <Toast msg />
    }
}
