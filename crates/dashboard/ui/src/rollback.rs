//! The Roll back box on the History page: one switch for each part that differs from the chosen
//! version. The permits are off by default, and nobody is put back on a permit.
use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::json;

/// Sections an old version may still carry; a rollback never brings them back.
const REMOVED: [&str; 2] = ["channel_profiles", "ban_sync"];

/// The box for rolling back to version `open` (`None`: closed). `version` is the saved settings
/// version; `done` runs after a good rollback.
#[component]
pub fn RollbackBox(
    guild: String,
    version: RwSignal<i64>,
    rows: ReadSignal<Vec<serde_json::Value>>,
    open: RwSignal<Option<i64>>,
    done: Callback<()>,
) -> impl IntoView {
    let (msg, need) = (Msg::default(), step_up());
    let busy = RwSignal::new(false);
    let guild = StoredValue::new(guild);
    // The parts that differ (name, title), None while they load, and the ones switched on.
    let parts = RwSignal::new(None::<Result<Vec<(String, String)>, String>>);
    let chosen = RwSignal::new(Vec::<String>::new());
    // Counts the opens, so a slow answer to an earlier click cannot fill a later one.
    let seq = StoredValue::new(0u32);
    let shown = Memo::new(move |prev: Option<&Option<i64>>| open.get().or(prev.cloned().flatten()));
    Effect::new(move |_| {
        let Some(v) = open.get() else { return };
        seq.update_value(|n| *n += 1);
        let mine = seq.get_value();
        parts.set(None);
        let (g, cur) = (guild.get_value(), version.get_untracked());
        spawn_local(async move {
            let found = async {
                let d = api("GET", &format!("/api/guilds/{g}/history/{v}/{cur}"), None).await.map_err(|e| format!("The changes could not be loaded: {e}"))?;
                let schema = api("GET", &format!("/api/guilds/{g}/schema"), None).await.unwrap_or_default();
                let mut names: Vec<String> = d.as_array().into_iter().flatten().filter_map(|c| c["path"].as_str()).filter_map(|p| p.trim_start_matches('/').split('/').next()).filter(|n| !REMOVED.contains(n)).map(String::from).collect();
                names.sort();
                names.dedup();
                let mut list: Vec<(String, String)> = names.into_iter().map(|n| { let t = crate::section_name(&n).unwrap_or_else(|| crate::histdiff::section_title(&schema, &n)); (n, t) }).collect();
                list.sort_by(|a, b| a.1.cmp(&b.1));
                Ok::<_, String>(list)
            }
            .await;
            if seq.is_disposed() || seq.get_value() != mine {
                return;
            }
            // Every part but the permits starts on.
            chosen.set(found.as_ref().map(|l| l.iter().map(|m| m.0.clone()).filter(|n| n != "permits").collect()).unwrap_or_default());
            parts.set(Some(found));
        });
    });
    let switch = move |name: String, on: bool| {
        chosen.update(|c| {
            c.retain(|x| *x != name);
            if on {
                c.push(name);
            }
        })
    };
    let go = move |v: i64| {
        let (g, secs, cur) = (guild.get_value(), chosen.get_untracked(), version.get_untracked());
        open.set(None);
        // Resumable: the box and its button are gone by the time the 2FA prompt asks for the code.
        let make = move || {
            let (g, secs) = (g.clone(), secs.clone());
            guard(busy, async move {
                let r = api("POST", &format!("/api/guilds/{g}/history/{v}/rollback"), Some(json!({"expected_version": cur, "sections": secs}))).await;
                done.run(());
                r
            })
        };
        // `run_save` then reads the good answer: the new version and what the rollback held or moved.
        run_change_resumable(make, msg, need, move |r| run_save(async move { Ok(r) }, version, msg, need));
    };
    view! {
        <Fade when=Signal::derive(move || open.get().is_some())>{move || shown.get().map(|v| {
            let body = move || match parts.get() {
                None => view! { <p><Working /></p> }.into_any(),
                Some(Err(e)) => view! { <p class="err">{e}</p> }.into_any(),
                Some(Ok(l)) if l.is_empty() => view! { <p class="muted">"This version is the same as the current one."</p> }.into_any(),
                Some(Ok(l)) => view! {
                    <p class="muted">"Pick what goes back to this version. Everything else stays as it is now."</p>
                    {l.into_iter().map(|m| {
                        let n = m.0.clone();
                        let (n1, n2, permits) = (n.clone(), n.clone(), n == "permits");
                        view! { <div class="row tog"><div class="tt"><label>{m.1.clone()}</label>{permits.then(|| view! { <small class="muted">"Permit roles and level roles. Nobody is added back as a member."</small> })}</div>
                            <input type="checkbox" class="sw" aria-label=m.1.clone() prop:checked=move || chosen.with(|c| c.contains(&n1)) on:change=move |e| switch(n2.clone(), event_target_checked(&e)) /></div> }
                    }).collect_view()}
                }.into_any(),
            };
            view! { <crate::common::Modal label="Roll back" close=Callback::new(move |_| { open.set(None) })><div class="card rb">
                <b>{format!("Roll back to {}", rows.with(|r| version_name(r, v)))}</b>
                {body}
                <div class="row"><button class="ghost" on:click=move |_| open.set(None)>"Cancel"</button><button disabled=move || chosen.with(Vec::is_empty) || busy.get() on:click=move |_| go(v)>{busy_label(move || busy.get(), "Roll back")}</button></div>
            </div></crate::common::Modal> }
        })}</Fade>
        <Toast msg />
    }
}
