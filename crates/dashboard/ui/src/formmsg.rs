//! A message Brim sends for a form, as members see it: the server's copy with example values, the
//! buttons Brim adds under it (never edited here), the one shared notice, and Edit message.
use crate::common::*;
use crate::embeds::{added_notice, with_added};
use leptos::prelude::*;
use serde_json::Value;

/// `key` is the entry's key (`form.review`); `vars` are the values for its variables, by code name.
#[component]
pub fn FormMessage(
    guild: String,
    key: &'static str,
    #[prop(into)] vars: Signal<Vec<(&'static str, String)>>,
) -> impl IntoView {
    let g = StoredValue::new(guild);
    let shown = RwSignal::new(Value::Null);
    let turn = StoredValue::new(0u32);
    Effect::new(move |_| {
        let enc = |t: &str| {
            js_sys::encode_uri_component(t)
                .as_string()
                .unwrap_or_default()
        };
        let q: Vec<String> = vars
            .get()
            .iter()
            .map(|(k, v)| format!("{k}={}", enc(v)))
            .collect();
        let url = format!(
            "/api/guilds/{}/bot-messages/{key}/shown?{}",
            g.get_value(),
            q.join("&")
        );
        let me = turn.get_value() + 1;
        turn.set_value(me);
        leptos::task::spawn_local(async move {
            if let Ok(v) = api("GET", &url, None).await {
                if turn.try_get_value() == Some(me) {
                    shown.try_set(v);
                }
            }
        });
    });
    let edit = move |_| {
        let to = format!("/{}/bot_messages/{key}", g.get_value());
        crate::guard::leave(move || {
            let _ = web_sys::window().unwrap().location().set_hash(&to);
        })
    };
    view! {
        {move || { let c = shown.get(); (!c.is_null()).then(|| view! {
            {crate::discord::bot(&with_added(&c, c["message"].clone()))}
            {added_notice(&c)} }) }}
        <div class="row"><button class="ghost" on:click=edit>"Edit message"</button></div>
    }
}
