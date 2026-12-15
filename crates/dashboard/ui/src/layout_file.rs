//! The "Server layout" card on the Backups page: export of the server's layout to a file (the
//! server's `layout_file` route). Owner and Extra Owner only.
use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::Value;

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
    .map(|(c, what)| format!("{c} {what}"))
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

#[component]
pub fn LayoutCard(guild: String) -> impl IntoView {
    let msg = Msg::default();
    let access = expect_context::<Access>();
    let guild = StoredValue::new(guild);
    let with_settings = RwSignal::new(true);
    let busy = RwSignal::new(false);
    let skipped = RwSignal::new(Vec::<String>::new());
    let locked = move || access.rank() < 4;
    let export = move |_| {
        let g = guild.get_value();
        let settings = with_settings.get_untracked();
        busy.set(true);
        spawn_local(async move {
            let got = api(
                "GET",
                &format!("/api/guilds/{g}/layout-file?settings={settings}"),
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
            <div class="row"><h2>"Server layout"</h2><span class="sp"></span>
                <button class="ghost" disabled=move || locked() || busy.get() title=move || locked().then_some("Needs the owner or an Extra Owner") on:click=export>{busy_label(move || busy.get(), "Export layout")}</button>
            </div>
            <p class="muted">"A layout file holds every role, channel and category of this server with all their settings and permissions, the server settings and the pictures. Use it to make another server the same."</p>
            <div class="row tog"><label>"Brim settings and messages too"</label>
                <input type="checkbox" class="sw" aria-label="Brim settings and messages too" prop:checked=move || with_settings.get() on:change=move |e| with_settings.set(event_target_checked(&e)) /></div>
            <Show when=move || !skipped.with(Vec::is_empty)>
                <p class="info" role="note">{move || format!("Not in the file: {}.", skipped.get().join(", "))}</p>
            </Show>
        </div>
        <Toast msg />
    }
}
