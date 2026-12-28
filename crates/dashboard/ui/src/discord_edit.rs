//! The Edit in Discord card on top of Channel Setup: turn the mode on for 1 to 60 minutes (2FA),
//! see who has it and until when, End now, and Save or Discard the work. Save asks for each new
//! channel or category who can see it and, for a text channel, who can write. Trusted Admin and
//! above, or the permit "Edit Channels in Discord"; the server (`crates/dashboard/src/discord_edit.rs`)
//! checks every call.
use crate::common::*;
use leptos::prelude::*;
use serde_json::{json, Value};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// "14:05" in the person's own time, from Unix seconds.
fn clock(secs: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(secs as f64 * 1000.0));
    format!("{:02}:{:02}", d.get_hours(), d.get_minutes())
}

/// The answer a row starts with: the server's default, else "Some roles" with no role yet
/// (no verification: the owner picks on purpose, @everyone included).
fn first_pick(c: &Value) -> Value {
    match c["default"].as_str() {
        Some(d) => json!({"see": d}),
        None => json!({"see": "roles", "roles": []}),
    }
}

/// A row's answer is complete.
fn ready(p: &Value) -> bool {
    p["see"] != "roles" || p["roles"].as_array().is_some_and(|r| !r.is_empty())
}

#[component]
pub fn DiscordEdit(guild: String) -> impl IntoView {
    let g = StoredValue::new(guild);
    let path = move || format!("/api/guilds/{}/discord-edit", g.get_value());
    let (msg, need) = (Msg::default(), step_up());
    let state = RwSignal::new(Value::Null);
    let minutes = RwSignal::new(30_i64);
    let saving = RwSignal::new(false);
    // The first answer came (or failed): until then the page below waits, as the card came after
    // the page showed and moved it down.
    let answered = RwSignal::new(false);
    // Why the first read failed; there is no card to show it in.
    let failed = RwSignal::new(None::<String>);
    // Tells the Channel Setup page below that a Save or Discard started a push.
    let pushed = expect_context::<crate::channels::Pushed>().0;
    // Channel id -> its answer, while the Save list is open.
    let picks = RwSignal::new(json!({}));
    let load = move || {
        leptos::task::spawn_local(async move {
            let r = api("GET", &path(), None).await;
            let _ = answered.try_set(true);
            match r {
                Ok(v) => {
                    let _ = failed.try_set(None);
                    if !state.is_disposed() && state.with_untracked(|o| *o != v) {
                        if state.with_untracked(Value::is_null) {
                            minutes.set(v["minutes"]["default"].as_i64().unwrap_or(30));
                        }
                        state.set(v);
                    }
                }
                // A later read that fails keeps the card as it was. A person with no access has no card.
                Err(e) => {
                    if state.try_with_untracked(Value::is_null) == Some(true)
                        && !e.contains("insufficient dashboard access")
                    {
                        let _ = failed.try_set(Some(e));
                    }
                }
            }
        })
    };
    load();
    // Read again every 10 seconds while the mode is on: its list grows with the work in Discord.
    // replay: the changes of Edit in Discord
    let tick = set_interval_with_handle(
        move || {
            if state.with_untracked(|v| v["mode"]["state"] == "on") {
                load()
            }
        },
        std::time::Duration::from_secs(10),
    );
    on_cleanup(move || {
        if let Ok(h) = tick {
            h.clear()
        }
    });
    // A save takes a while: a second press would be refused and show an error around the save that worked.
    let busy = RwSignal::new(false);
    let post = move |to: &'static str, body: Value| {
        let p = if to.is_empty() {
            path()
        } else {
            format!("{}/{to}", path())
        };
        if busy.get_untracked() {
            return;
        }
        run_resumable(
            move || {
                let (p, b) = (p.clone(), body.clone());
                let call = async move { api("POST", &p, Some(b)).await };
                crate::common::guard(busy, or_read(call, msg, load))
            },
            msg,
            need,
            move |v| {
                if let Some(d) = v["did"].as_str() {
                    msg.ok(if d == "saved" {
                        "Saved. Brim sets the permissions in Discord now."
                    } else {
                        "Discarded. Brim puts the saved layout back now."
                    });
                    pushed.update(|n| *n += 1);
                }
                saving.set(false);
                load()
            },
        );
    };
    let start = move || {
        let m = minutes.get_untracked();
        let a = Ask::new(format!("Turn on Edit in Discord for {m} minutes?"))
            .text("Brim takes a backup, then gives you a role that can make, rename and move channels in Discord. Only you. It ends by itself.")
            .yes("Turn on");
        ask(a, move |_| post("", json!({"minutes": m})));
    };
    let end_now = move |_| post("end", json!({}));
    let discard = move |_| {
        let a = Ask::new("Discard the changes?")
            .text("Brim puts the saved layout back: new channels are deleted, changed ones go back, deleted ones are made again, empty. Messages of a deleted channel cannot come back.")
            .yes("Discard")
            .danger();
        ask(a, move |_| post("discard", json!({})));
    };
    let open_save = move |_| {
        let p: serde_json::Map<String, Value> = state.with_untracked(|v| {
            v["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["what"] == "new")
                .map(|c| (s(&c["id"]), first_pick(c)))
                .collect()
        });
        picks.set(Value::Object(p));
        saving.set(true);
    };
    let save = move |_| post("save", json!({"picks": picks.get_untracked()}));

    let status = move || {
        let v = state.get();
        let m = &v["mode"];
        let changes = v["changes"].as_array().map_or(0, Vec::len);
        let by = s(&v["by_name"]);
        let mine = m["started_by"] == v["you"];
        match m["state"].as_str() {
            Some("on") => {
                let who = if mine { "you".to_string() } else { by };
                view! {
                    <p class="line">{format!("On for {who} until {}. {}.", clock(m["ends_at"].as_i64().unwrap_or(0)), count(changes as u64, "change"))}</p>
                    <div class="row end">
                        <button class="ghost" on:click=end_now>"End now"</button>
                        <button class="ghost" disabled=changes == 0 on:click=discard>"Discard"</button>
                        <button class="go" disabled=changes == 0 on:click=open_save>"Save"</button>
                    </div>
                }
                .into_any()
            }
            _ if changes > 0 => view! {
                <p class="line">{format!("Edit in Discord ended. {} not saved yet.", count(changes as u64, "change"))}</p>
                <div class="row end">
                    <button class="ghost" on:click=discard>"Discard"</button>
                    <button class="go" on:click=open_save>"Save"</button>
                </div>
            }
            .into_any(),
            _ => view! {
                <div class="row">
                    <label for="de-min">"Minutes"</label>
                    <input id="de-min" class="num" type="number" min="1" max="60" prop:value=move || minutes.get().to_string()
                        on:change=move |e| minutes.set(event_target_value(&e).parse::<i64>().unwrap_or(30).clamp(1, 60)) />
                    <span class="sp"></span>
                    <div class="tog"><label for="de-on">"Edit in Discord"</label>
                        <input id="de-on" type="checkbox" class="sw" role="switch" prop:checked=false
                            on:change=move |e| {
                                // The switch shows on once the server says so.
                                event_target::<web_sys::HtmlInputElement>(&e).set_checked(false);
                                start();
                            } /></div>
                </div>
            }
            .into_any(),
        }
    };

    let row = move |c: Value| {
        let id = s(&c["id"]);
        // The icon shows the kind, as in Discord: no "#" in front of the name.
        let name = s(&c["name"]);
        let place = c["category"]
            .as_str()
            .map(|n| format!(" in {n}"))
            .unwrap_or_default();
        let icon_name = crate::channels::kind_icon(c["kind"].as_u64().unwrap_or(0));
        let head = view! { <div class="row"><span class="ic">{crate::icons::icon(icon_name)}</span><b>{name}</b><span class="muted">{place}</span></div> };
        if c["what"] != "new" {
            let t = if c["what"] == "deleted" {
                "Deleted in Discord. Its messages cannot come back."
            } else {
                "Renamed or moved. It keeps its permissions."
            };
            return view! { <div class="de-row">{head}<p class="line muted">{t}</p></div> }
                .into_any();
        }
        let verified = state.with_untracked(|v| v["verified"] == true);
        let in_cat = c["kind"] != 4 && c["category"].is_string();
        let text_like = matches!(c["kind"].as_u64(), Some(0 | 5));
        let members = crate::channels::members_name(verified);
        let sid = StoredValue::new(id);
        let get = move |k: &str| picks.with(|p| p[sid.get_value()][k].clone());
        let set = move |k: &'static str, v: Value| {
            picks.update(|p| {
                p[sid.get_value()][k] = v;
            })
        };
        // What the category gives: a new category's answer as it is picked above, else what the
        // server says. That answer is not offered twice; "Some roles" stays (other roles).
        let cat = StoredValue::new((s(&c["category_id"]), s(&c["category_gives"])));
        let cat_see = move || {
            let (id, gives) = cat.get_value();
            picks.with(|p| p[&id]["see"].as_str().map(String::from)).unwrap_or(gives)
        };
        let see = move || {
            let same = if in_cat { cat_see() } else { String::new() };
            let opts = crate::channels::see_answers(
                in_cat.then_some(same.as_str()),
                &["members", "staff", "roles"],
                members,
            );
            // An answer equal to the category's shows as "Category: <its answer>".
            let same = StoredValue::new(same);
            opts.into_iter()
                .map(|(k, text)| {
                    let on = move || {
                        let see = get("see");
                        see == k || (k == "category" && same.with_value(|x| x != "roles" && see == x.as_str()))
                    };
                    view! { <button class="ghost" class:on=on aria-pressed=move || on().to_string() on:click=move |_| set("see", json!(k))>{text}</button> }
                })
                .collect_view()
        };
        let roles: Vec<(String, String)> = state.with_untracked(|v| {
            v["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| (s(&r[0]), s(&r[1])))
                .collect()
        });
        let role = Signal::derive(move || {
            get("roles")
                .as_array()
                .and_then(|r| r.first())
                .map(s)
                .unwrap_or_default()
        });
        view! {
            <div class="de-row">
                {head}
                <div class="lbl">"Who can see it"</div>
                <div class="seg lv" role="group" aria-label="who can see it">{see}</div>
                {move || (get("see") == "roles").then(|| {
                    let roles = roles.clone();
                    view! { <crate::form::ListPick items=Signal::derive(move || roles.clone()) get=role
                        set=Callback::new(move |v: String| set("roles", if v.is_empty() { json!([]) } else { json!([v]) })) none="Select a role" label="role that can see it" /> }
                })}
                // Open to the members, also through its category: who can write.
                {move || (text_like && (get("see") == "members" || (get("see") == "category" && cat_see() == "members"))).then(|| view! {
                    <div class="lbl">"Who can write"</div>
                    <div class="seg lv" role="group" aria-label="who can write">
                        <button class="ghost" class:on=move || get("write") != "staff" on:click=move |_| set("write", Value::Null)>{members}</button>
                        <button class="ghost" class:on=move || get("write") == "staff" on:click=move |_| { set("see", json!("members")); set("write", json!("staff")) }>"Staff only"</button>
                    </div>
                })}
            </div>
        }
        .into_any()
    };

    let save_view = move || {
        let v = state.get_untracked();
        let list = v["changes"].as_array().cloned().unwrap_or_default();
        let mine = v["mode"]["started_by"] == v["you"];
        let by = s(&v["by_name"]);
        let hint = (!mine).then(|| view! { <p class="line muted">{format!("{by} did this work. It is best that {by} saves it.")}</p> });
        let can = move || picks.with(|p| p.as_object().is_none_or(|o| o.values().all(ready)));
        view! {
            <crate::common::Modal label="Save Edit in Discord" close=Callback::new(move |_| saving.set(false))><div class="card">
                <h2>"Save your changes"</h2>
                <p class="muted">"Brim sets the permissions itself, the same way Channel Setup does. Anything set by hand in Discord is not kept."</p>
                {hint}
                <div class="de-list">{list.into_iter().map(row).collect_view()}</div>
                <div class="row end">
                    <button class="ghost" on:click=move |_| saving.set(false)>"Cancel"</button>
                    <button class="go" disabled=move || !can() || busy.get() on:click=save>"Save"</button>
                </div>
            </div></crate::common::Modal>
        }
    };

    view! {
        {move || (!answered.get()).then(|| view! { <p class="loading wait-below"><Working /></p> })}
        {move || failed.get().map(|e| view! { <p class="err">{format!("Edit in Discord could not be loaded. Reload the page: {e}")}</p> })}
        <div class="card" hidden=move || state.with(Value::is_null)>
            <h2>"Edit in Discord"</h2>
            <p class="muted">"Make, rename and move channels and categories in Discord itself. Then come back here and press Save. Brim sets the permissions."</p>
            {status}
            <Toast msg />
        </div>
        <Fade when=Signal::derive(move || saving.get())>{move || saving.get().then(save_view)}</Fade>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_without_a_safe_default_waits_for_a_role() {
        let p = first_pick(&json!({"default": null}));
        assert!(!ready(&p));
        assert!(ready(&json!({"see": "roles", "roles": ["5"]})));
        assert!(ready(&first_pick(&json!({"default": "members"}))));
    }
}
