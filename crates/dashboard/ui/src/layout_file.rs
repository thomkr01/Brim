//! The "Server layout" card on the Backups page: export of the server's layout to a file, and the
//! load of a file with its preview first (the server's `layout_file` routes). Owner and Extra
//! Owner only; the load needs a fresh 2FA.
use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// What the last export left out, one line each, as the page says it.
fn left_out(f: &Value) -> Vec<String> {
    let l = &f["left_out"];
    let n = |k: &str| l[k].as_u64().unwrap_or(0);
    let mut out: Vec<String> = [
        (n("managed_roles"), "bot, booster and integration roles"),
        (
            n("managed_role_permissions"),
            "channel permissions for those roles",
        ),
        (
            n("member_permissions"),
            "channel permissions for single members",
        ),
        (
            n("short_lived_channels"),
            "ticket, form and temporary voice channels",
        ),
    ]
    .into_iter()
    .filter(|(c, _)| *c > 0)
    .map(|(c, what)| format!("{what} ({c})"))
    .collect();
    if l["may_miss_hidden"].as_bool() == Some(true) {
        out.push("channels Brim cannot see (Brim has no Administrator)".into());
    }
    out
}

/// Saves `text` as a file through a Blob: a layout with pictures is too long for a data link.
fn save(name: &str, text: &str) {
    let parts = js_sys::Array::of1(&wasm_bindgen::JsValue::from_str(text));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else {
        return;
    };
    // Not revoked: a browser may still read the link after the click returns.
    if let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) {
        download(name, &url);
    }
}

/// The last load: running, or what it did and whether the server matches the file.
fn report(v: &Value) -> Option<AnyView> {
    let r = &v["report"];
    Some(match v["state"].as_str()? {
        "queued" | "running" => view! { <p class="info" role="status">"A layout file is loading..."</p> }.into_any(),
        "failed" => view! { <p class="err" role="alert">{format!("The last load failed: {}", r["error"].as_str().unwrap_or("see the Server log"))}</p> }.into_any(),
        _ => {
            let differs: Vec<String> = r["differs"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
            let failed = r["failed"].as_u64().unwrap_or(0);
            let head = format!(
                "The last load made {} changes{}. Undo: load backup #{} above.",
                r["changes"].as_u64().unwrap_or(0),
                if failed > 0 { format!(", {failed} steps failed ({})", r["first_error"].as_str().unwrap_or("")) } else { String::new() },
                r["backup"].as_str().unwrap_or("")
            );
            view! {
                <p class="muted">{head}</p>
                {if r["unchecked"] == true { view! { <p class="info" role="note">"All steps went through, but Brim could not compare the server with the file."</p> }.into_any() } else if differs.is_empty() && failed > 0 { view! { <p class="info" role="note">"A step failed, so a part of the file can be missing."</p> }.into_any() } else if differs.is_empty() { view! { <p class="info" role="status">"The server matches the file."</p> }.into_any() } else { view! { <p class="info" role="note">{format!("{} things still differ from the file:", differs.len())}</p><pre>{differs.join("\n")}</pre> }.into_any() }}
            }.into_any()
        }
    })
}

#[component]
pub fn LayoutCard(
    guild: String,
    /// A load ended: it made a backup that the list above must show.
    changed: Callback<()>,
) -> impl IntoView {
    let msg = Msg::default();
    let access = expect_context::<Access>();
    let guild = StoredValue::new(guild);
    let with_settings = RwSignal::new(true);
    // Emojis, stickers and soundboard sounds: off by default, as they make the file large.
    let extras: [(&'static str, &'static str, RwSignal<bool>); 3] = [("emojis", "Emojis", RwSignal::new(false)), ("stickers", "Stickers", RwSignal::new(false)), ("sounds", "Soundboard sounds", RwSignal::new(false))];
    let busy = RwSignal::new(false);
    let skipped = RwSignal::new(Vec::<String>::new());
    let locked = move || access.rank() < 4;
    // The picked file, the choices for it, and the preview of the load.
    let file = RwSignal::new(Value::Null);
    let mode = RwSignal::new("add".to_string());
    let with_brim = RwSignal::new(true);
    let preview = RwSignal::new(None::<Value>);
    let need = step_up();
    // The last load: its state and report, read again every 3 seconds while it runs.
    let last = RwSignal::new(Value::Null);
    let read_state = move || {
        let g = guild.get_value();
        spawn_local(async move {
            match api("GET", &format!("/api/guilds/{g}/layout-file/state"), None).await {
                Ok(v) => {
                    let runs = |v: &Value| matches!(v["state"].as_str(), Some("queued" | "running"));
                    let Some(old) = last.try_get_untracked() else { return };
                    let ended = !old.is_null() && old != v && !runs(&v);
                    last.try_set(v);
                    if ended {
                        changed.try_run(());
                        // The file can carry Brim's settings.
                        crate::modules::Cfg::reload(&g).await;
                    }
                }
                // A read during the run is tried again in 3 seconds.
                Err(e) if last.try_with_untracked(Value::is_null) == Some(true) => {
                    msg.err(format!("Brim could not read if a layout file is loading now. Reload the page: {e}"))
                }
                Err(_) => {}
            }
        })
    };
    read_state();
    // replay: the run of a layout file
    let tick = set_interval_with_handle(
        move || {
            if matches!(
                last.get_untracked()["state"].as_str(),
                Some("queued" | "running")
            ) {
                read_state()
            }
        },
        std::time::Duration::from_secs(3),
    );
    on_cleanup(move || {
        if let Ok(h) = tick {
            h.clear()
        }
    });
    let body = move || json!({"file": file.get_untracked(), "mode": mode.get_untracked(), "settings": with_brim.get_untracked()});
    // Only the newest preview counts: an older answer could show less than Load would do.
    let seq = crate::common::Newest::new();
    let ask = move || {
        let (g, b) = (guild.get_value(), body());
        let mine = seq.start();
        busy.set(true);
        spawn_local(async move {
            let got = api(
                "POST",
                &format!("/api/guilds/{g}/layout-file/preview"),
                Some(b),
            )
            .await;
            if !mine() {
                return;
            }
            busy.set(false);
            match got {
                Ok(p) => preview.set(Some(p)),
                Err(e) => {
                    preview.set(None);
                    msg.err(e)
                }
            }
        })
    };
    // A preview still on its way must not open the box again.
    let close = move || {
        seq.drop_older();
        busy.set(false);
        preview.set(None);
    };
    let picker = NodeRef::<leptos::html::Input>::new();
    let read = move |e: leptos::ev::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&e);
        let Some(f) = input.files().and_then(|l| l.get(0)) else {
            return;
        };
        input.set_value("");
        spawn_local(async move {
            let text = wasm_bindgen_futures::JsFuture::from(f.text())
                .await
                .ok()
                .and_then(|t| t.as_string())
                .unwrap_or_default();
            if file.is_disposed() {
                return;
            }
            match serde_json::from_str::<Value>(&text) {
                Ok(v) if v["kind"] == "brim-layout" => {
                    with_brim.set(v["settings"].is_object());
                    file.set(v);
                    ask();
                }
                _ => msg.err("This is not a Brim layout file"),
            }
        })
    };
    let load = move |_| {
        let g = guild.get_value();
        run_change_resumable(
            move || {
                let (g, b) = (g.clone(), body());
                let call = async move {
                    api(
                        "POST",
                        &format!("/api/guilds/{g}/layout-file/import"),
                        Some(b),
                    )
                    .await
                };
                // Refused while another load runs: that one shows.
                guard(busy, or_read(call, msg, read_state))
            },
            msg,
            need,
            move |_| {
                preview.set(None);
                file.set(Value::Null);
                msg.done("Loading the layout file. Brim made a backup first.");
                read_state();
            },
        );
    };
    let export = move |_| {
        let g = guild.get_value();
        let settings = with_settings.get_untracked();
        let more: String = extras.iter().map(|(k, _, on)| format!("&{k}={}", on.get_untracked())).collect();
        busy.set(true);
        spawn_local(async move {
            let got = api(
                "GET",
                &format!("/api/guilds/{g}/layout-file?settings={settings}{more}"),
                None,
            )
            .await;
            busy.set(false);
            match got {
                Ok(f) => {
                    skipped.set(left_out(&f));
                    save(
                        &format!("brim-layout-{g}.json"),
                        &serde_json::to_string_pretty(&f).unwrap_or_default(),
                    );
                    msg.done("Exported!");
                }
                Err(e) => msg.err(e),
            }
        })
    };
    view! {
        <div class="card">
            <div class="row"><h2>"Server layout"</h2><span class="sp"></span><span class="acts">
                <button class="ghost" disabled=move || locked() || busy.get() title=move || locked().then_some("Needs the owner or an Extra Owner") on:click=move |_| { if let Some(i) = picker.get() { i.click() } }>"Load layout file"</button>
                <input type="file" accept=".json,application/json" hidden=true node_ref=picker on:change=read />
                <button class="ghost" disabled=move || locked() || busy.get() title=move || locked().then_some("Needs the owner or an Extra Owner") on:click=export>{busy_label(move || busy.get(), "Export layout")}</button>
            </span></div>
            <p class="muted">"A layout file holds every role, channel and category of this server with all their settings and permissions, the server settings and the pictures. Use it to make another server the same."</p>
            <p class="muted">"A load makes this server like the file. Brim shows every change first and makes a backup before it starts, so you can load that backup to undo it."</p>
            <div class="row tog"><label>"Brim settings and messages too"</label>
                <input type="checkbox" class="sw" aria-label="Brim settings and messages too" prop:checked=move || with_settings.get() on:change=move |e| with_settings.set(event_target_checked(&e)) /></div>
            {extras.into_iter().map(|(_, label, on)| view! {
                <div class="row tog"><label>{label}</label>
                    <input type="checkbox" class="sw" aria-label=label prop:checked=move || on.get() on:change=move |e| on.set(event_target_checked(&e)) /></div>
            }).collect_view()}
            <Show when=move || !skipped.with(Vec::is_empty)>
                <p class="info" role="note">{move || format!("Not in the file: {}.", skipped.get().join(", "))}</p>
            </Show>
            {move || report(&last.get())}
        </div>
        {move || preview.get().map(|p| {
            let lines = p["lines"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>()).unwrap_or_default();
            let warnings = p["warnings"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>()).unwrap_or_default();
            let blocked = p["blocked"].as_str().map(String::from);
            let (sections, messages) = (p["sections"].as_u64().unwrap_or(0), p["messages"].as_u64().unwrap_or(0));
            let skipped = left_out(&json!({"left_out": p["left_out"]}));
            let has_brim = file.with_untracked(|f| f["settings"].is_object());
            let pick = move |m: &'static str| move |_| { mode.set(m.into()); ask() };
            view! { <crate::common::Modal label="Load layout file" close=Callback::new(move |_| close())><div class="card">
                <b>"Load layout file"</b>
                <div class="row tog"><label>"Also delete what the file does not have"</label>
                    <input type="checkbox" class="sw" aria-label="Also delete what the file does not have" prop:checked=move || mode.get() == "match" on:change=move |e| { if event_target_checked(&e) { pick("match")(()) } else { pick("add")(()) } } /></div>
                {has_brim.then(|| view! {
                    <div class="row tog"><label>"Brim settings and messages too"</label>
                        <input type="checkbox" class="sw" aria-label="Brim settings and messages too" prop:checked=move || with_brim.get() on:change=move |e| { with_brim.set(event_target_checked(&e)); ask() } /></div>
                })}
                {if lines.is_empty() { view! { <p class="info">"No role, channel or server setting changes."</p> }.into_any() } else { view! { <p class="muted">{format!("This would change {} things:", lines.len())}</p><pre>{lines.join("\n")}</pre> }.into_any() }}
                {(sections > 0).then(|| view! { <p class="muted">{format!("Brim settings: {sections} parts are set from the file, with this server's new channels and roles.")}</p> })}
                {(messages > 0).then(|| view! { <p class="muted">{format!("Saved messages: {messages} in the file.")}</p> })}
                {(!skipped.is_empty()).then(|| view! { <p class="muted">{format!("Not in the file: {}.", skipped.join(", "))}</p> })}
                {warnings.into_iter().map(|w| view! { <p class="warn" role="note">{w}</p> }).collect_view()}
                {blocked.clone().map(|b| view! { <p class="err" role="alert">{b}</p> })}
                <div class="row">
                    <button class="ghost" on:click=move |_| close()>"Cancel"</button>
                    <button disabled=move || busy.get() || blocked.is_some() on:click=load>"Load"</button>
                </div>
            </div></crate::common::Modal> }
        })}
        <Toast msg />
    }
}
