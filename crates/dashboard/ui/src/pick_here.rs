//! A channel asked for where it is missing: the picker and Save, in place of a link to the page
//! that holds the setting.

use crate::common::*;
use crate::form::{items, set_path, ListPick};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// Saves the picked channel at `path` of the settings section, then runs `saved`. `msg` and `need`
/// are the caller's: this part goes away once its channel is set.
#[component]
pub fn ChannelHere(
    guild: String,
    section: String,
    path: String,
    msg: Msg,
    need: RwSignal<bool>,
    saved: Callback<()>,
) -> impl IntoView {
    let (dc, channel) = (RwSignal::new(Value::Null), RwSignal::new(String::new()));
    let busy = RwSignal::new(false);
    let side = use_context::<crate::modules::Cfg>();
    let g = guild.clone();
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{g}/discord"), None).await {
            Ok(v) => {
                dc.try_set(v);
            }
            Err(e) => msg.err(format!(
                "The channel list could not be loaded. Reload the page: {e}"
            )),
        }
    });
    let at = StoredValue::new((guild, section, path));
    // The channel already saved: picked and not saved asks before leaving.
    let done = StoredValue::new(String::new());
    let save = move |_: ()| {
        run_change_resumable(
            move || {
                busy.try_set(true);
                let (g, section, path) = at.get_value();
                let id = channel.get_untracked();
                async move {
                    let r = async {
                        let now = api("GET", &format!("/api/guilds/{g}/config"), None).await?;
                        let mut value = now["config"][section.as_str()].clone();
                        if !value.is_object() {
                            value = json!({});
                        }
                        set_path(&mut value, &path, json!(id));
                        let body = json!({"expected_version": now["version"], "value": value});
                        let url = format!("/api/guilds/{g}/config/{section}");
                        let v = api("PUT", &url, Some(body)).await?;
                        if let Some(s) = side {
                            s.saved(v["version"].as_i64().unwrap_or(0), &section, &value);
                        }
                        Ok(v)
                    }
                    .await;
                    busy.try_set(false);
                    r
                }
            },
            msg,
            need,
            move |_| {
                done.try_set_value(channel.try_get_untracked().unwrap_or_default());
                msg.done("Saved.");
                saved.run(())
            },
        )
    };
    crate::guard::guard(
        move || {
            channel.try_with_untracked(|c| !c.is_empty() && done.try_with_value(|d| d != c) == Some(true))
                == Some(true)
        },
        move || busy.try_get_untracked() == Some(true),
        || None,
        move || save(()),
    )
    .discard(move || {
        channel.try_set(String::new());
    })
    .editor();
    view! {
        <div class="row pick-here">
            <ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=channel set=Callback::new(move |v| channel.set(v)) none="pick a channel" label="channel" />
            <button type="button" disabled=move || busy.get() || channel.get().is_empty() on:click=move |_| save(())>{busy_label(move || busy.get(), "Save")}</button>
        </div>
    }
}
