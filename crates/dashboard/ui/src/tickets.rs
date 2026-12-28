//! The Tickets page's cards under the settings: Panels, the ticket list and the 30-day stats.
use crate::common::*;
use crate::form::{items, name_of};
use crate::records::{learn_names, pager, who};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// "45 s", "12 min", "3 h", "2 days": a length of time in its largest unit.
fn span(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s @ 3600..86400 => format!("{} h", s / 3600),
        s => format!("{} days", s / 86400),
    }
}

/// "12 min ago" for a unix time in seconds.
fn ago(at: i64) -> String {
    let now = (js_sys::Date::now() / 1000.0) as i64;
    format!("{} ago", span(now - at))
}

/// Posts one message with a button (or a dropdown entry) per picked panel.
#[component]
pub fn Publish(guild: String, saved: RwSignal<u32>) -> impl IntoView {
    let (msg, need) = (Msg::default(), step_up());
    let (panels, dc) = (RwSignal::new(Vec::<Value>::new()), RwSignal::new(json!({})));
    let loaded = RwSignal::new(false);
    let (channel, picked, menu) = (
        RwSignal::new(String::new()),
        RwSignal::new(Vec::<String>::new()),
        RwSignal::new(false),
    );
    // Panel messages outside the public ticket channel, offered for deletion once it exists.
    let others = RwSignal::new(Vec::<(String, String)>::new());
    let g = StoredValue::new(guild);
    let path = g.get_value();
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{path}/discord"), None).await {
            Ok(d) => dc.set(d),
            Err(e) => msg.err(format!("{}: {e}", crate::form::NAMES_FAILED)),
        }
    });
    // The saved panels, read again after each save: only enabled ones can be posted.
    Effect::new(move || {
        saved.track();
        let path = format!("/api/guilds/{}/config", g.get_value());
        spawn_local(async move {
            let r = api("GET", &path, None).await;
            if panels.is_disposed() {
                return;
            }
            match r {
                Ok(c) => {
                    let on: Vec<Value> = c["config"]["tickets"]["panels"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|p| p["enabled"] != false)
                        .cloned()
                        .collect();
                    picked.update(|ids| ids.retain(|id| on.iter().any(|p| p["id"] == id.as_str())));
                    panels.set(on);
                    loaded.set(true);
                    let public = s(&c["config"]["tickets"]["public_channel_id"]);
                    if public.is_empty() {
                        return others.set(vec![]);
                    }
                    let posts = api(
                        "GET",
                        &format!("/api/guilds/{}/tickets/panels/posts", g.get_value()),
                        None,
                    )
                    .await;
                    if let Err(e) = &posts {
                        msg.err(format!("Brim could not read if an old panel message is still posted: {e}"));
                    }
                    if let Ok(p) = posts {
                        let list = p["posts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|p| (s(&p["message"]), s(&p["channel"])))
                            .filter(|(_, ch)| *ch != public)
                            .collect();
                        if !others.is_disposed() {
                            others.set(list)
                        }
                    }
                }
                Err(e) => msg.err(e),
            }
        });
    });
    let (busy, removing) = (RwSignal::new(false), RwSignal::new(false));
    let publish = move |_| {
        let g = g.get_value();
        let body = json!({"channel": channel.get_untracked(), "panels": picked.get_untracked(), "menu": menu.get_untracked()});
        run_act(
            guard(busy, async move {
                crate::common::post_fresh(&g, &format!("/api/guilds/{g}/tickets/panels/publish"), body).await
            }),
            msg,
            need,
            move |_| msg.done("Published!"),
        );
    };
    view! { <div class="card">
        <h2>"Publish panels"</h2>
        <p class="muted">"Posts one message in the channel with the panels you tick. Members open a ticket from it. Save your panel changes first."</p>
        <div class="row" role="group" aria-label="Channel"><label>"Channel"</label>
            <crate::form::ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=channel set=Callback::new(move |v| channel.set(v)) none="choose a channel" label="channel" />
        </div>
        <div class="row" role="group" aria-label="Panels"><label>"Panels"</label>
            <div class="pick">
                <Show when=move || loaded.get() && panels.with(Vec::is_empty)><span class="muted">"No enabled panels saved yet."</span></Show>
                {move || panels.get().into_iter().map(|p| {
                    let (id, id2) = (s(&p["id"]), s(&p["id"]));
                    view! { <label><input type="checkbox" prop:checked=move || picked.get().contains(&id) on:change=move |e| picked.update(|ids| { ids.retain(|x| *x != id2); if event_target_checked(&e) { ids.push(id2.clone()) } }) />" "{s(&p["name"])}</label> }
                }).collect_view()}
            </div>
        </div>
        <div class="row" role="group" aria-label="Look"><label>"Look"</label>
            <div class="chips">
                <button class="ghost" class:on=move || !menu.get() on:click=move |_| menu.set(false)>"Buttons"</button>
                <button class="ghost" class:on=move || menu.get() on:click=move |_| menu.set(true)>"Dropdown"</button>
            </div>
        </div>
        <button class="go" disabled=move || channel.get().is_empty() || picked.get().is_empty() || busy.get() on:click=publish>{busy_label(move || busy.get(), "Publish")}</button>
        {move || others.get().into_iter().map(|(m, ch)| {
            let name = name_of(&dc.get(), "channels", &ch);
            let remove = move |_| {
                let (g, m, name) = (g.get_value(), m.clone(), name.clone());
                ask(
                    Ask::new("Delete the old panel message?")
                        .text(format!("Members now open tickets in #open-a-ticket. The panel message in {name} stops working once it is deleted."))
                        .yes("Delete")
                        .danger(),
                    move |_| run_act(
                        { let path = format!("/api/guilds/{g}/tickets/panels/posts/{m}/delete"); guard(removing, async move { api("POST", &path, None).await }) },
                        msg,
                        need,
                        move |_| { others.update(|o| o.retain(|(x, _)| *x != m)); msg.done("Deleted!") },
                    ),
                )
            };
            view! { <p class="info">{format!("A panel message is also posted in {}. ", name_of(&dc.get(), "channels", &ch))}
                <button class="danger" disabled=move || removing.get() on:click=remove>{busy_label(move || removing.get(), "Delete it")}</button></p> }
        }).collect_view()}
        <Toast msg />
    </div> }
}

/// Open or closed tickets, newest first, a page at a time.
#[component]
pub fn Cases(
    guild: String,
    /// Loads again each time the tab opens (the Tickets page keeps it while hidden).
    #[prop(optional, into)]
    open: Option<Signal<bool>>,
) -> impl IntoView {
    let (rows, more, msg, loaded) = (
        RwSignal::new(Vec::<Value>::new()),
        RwSignal::new(false),
        Msg::default(),
        RwSignal::new(false),
    );
    let (status, page) = (RwSignal::new("open"), RwSignal::new(0i64));
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let g = StoredValue::new(guild);
    let load = move || {
        if g.is_disposed() {
            return;
        }
        let st = status.get_untracked();
        let guild = g.get_value();
        let list = format!("/api/guilds/{guild}/tickets/cases?status={st}&page=");
        spawn_local(async move {
            let read = |at| {
                let path = format!("{list}{at}");
                async move { api("GET", &path, None).await }
            };
            let Some(r) = crate::records::read_page(page, read).await else { return };
            let pg = page.get_untracked();
            if let Ok(v) = &r {
                let ids = v["rows"].as_array().into_iter().flatten().flat_map(|r| [s(&r["user"]), s(&r["claimed_by"])]).collect();
                learn_names(guild, ids, names).await;
            }
            // The page is gone, or a newer status or page was asked for meanwhile.
            if (status.try_get_untracked(), page.try_get_untracked()) != (Some(st), Some(pg)) {
                return;
            }
            match r {
                Ok(v) => {
                    msg.clear_error();
                    more.set(v["more"] == true);
                    rows.set(v["rows"].as_array().cloned().unwrap_or_default())
                }
                // A failed load is no empty list: only the error shows.
                Err(e) => return msg.err(e),
            }
            loaded.set(true);
        });
    };
    load();
    if let Some(open) = open {
        Effect::new(move |prev: Option<bool>| {
            let o = open.get();
            if prev == Some(false) && o {
                load()
            }
            o
        });
    }
    let pick = move |k: &'static str| {
        status.set(k);
        page.set(0);
        load()
    };
    view! { <div class="card">
        <h2>"Tickets"</h2>
        <div class="chips">
            <button class="ghost" class:on=move || status.get() == "open" on:click=move |_| pick("open")>"Open"</button>
            <button class="ghost" class:on=move || status.get() == "closed" on:click=move |_| pick("closed")>"Closed"</button>
        </div>
        <Show when=move || loaded.get() && rows.with(Vec::is_empty) fallback=move || view! {
            <table class="data">
                <thead><tr><th>"#"</th><th>"Member"</th><th>"Panel"</th><th>"Claimed by"</th><th>"Priority"</th><th>"Last activity"</th>{move || (status.get() == "closed").then(|| view! { <th>"Transcript"</th> })}</tr></thead>
                <tbody>{move || rows.get().into_iter().map(|r| {
                    let (chip, prio) = match r["priority"].as_i64() { Some(0) => ("", "low"), Some(2) => ("chip orange", "high"), Some(3) => ("chip bad", "urgent"), _ => ("", "normal") };
                    let claimed = r["claimed_by"].as_str().map_or_else(|| "-".into_any(), |c| who(names, c.to_string()).into_any());
                    let log = (status.get_untracked() == "closed").then(|| {
                        let t = &r["transcript"];
                        view! { <td data-label="Transcript">{t.is_object().then(|| view! { <a href=format!("#/{}/tickets/log/{}/{}", g.get_value(), s(&t["channel"]), s(&t["message"]))>"View"</a> })}</td> }
                    });
                    view! { <tr>
                        <td>{r["number"].as_i64().unwrap_or(0)}</td>
                        <td data-label="Member">{who(names, s(&r["user"]))}</td>
                        <td data-label="Panel">{r["panel"].as_str().map_or_else(|| "DM".to_string(), String::from)}</td>
                        <td data-label="Claimed by">{claimed}</td>
                        <td data-label="Priority"><span class=chip>{prio}</span></td>
                        <td data-label="Last activity" class="muted">{r["last_activity_at"].as_i64().map(ago)}</td>
                        {log}
                    </tr> }
                }).collect_view()}</tbody>
            </table>
        }><p class="muted">{move || format!("No {} tickets.", status.get())}</p></Show>
        // The pager reads 50 rows as "a next page exists"; this API says so with `more`.
        {pager(page, move || if more.get() { 50 } else { 0 }, load)}
        <Toast msg />
    </div> }
}

/// Tickets of the last 30 days: counts, the median first staff answer and opens per panel.
#[component]
pub fn Stats(
    guild: String,
    /// Loads again each time the tab opens; the last numbers stay until the new ones come.
    #[prop(optional, into)]
    open: Option<Signal<bool>>,
) -> impl IntoView {
    let (data, msg) = (RwSignal::new(Value::Null), Msg::default());
    let path = format!("/api/guilds/{guild}/tickets/stats");
    let load = move || {
        let path = path.clone();
        spawn_local(async move {
            let r = api("GET", &path, None).await;
            if data.is_disposed() {
                return;
            }
            match r {
                Ok(v) => data.set(v),
                Err(e) => msg.err(e),
            }
        })
    };
    load();
    if let Some(open) = open {
        Effect::new(move |prev: Option<bool>| {
            let o = open.get();
            if prev == Some(false) && o {
                load()
            }
            o
        });
    }
    let num = move |k: &str| data.with(|d| d[k].as_i64().unwrap_or(0).to_string());
    view! { <div class="card">
        <h2>"Last 30 days"</h2>
        <Show when=move || !data.with(Value::is_null)>
            <div class="facts">
                <crate::pages::Stat label="Opened" value=num("opened") copy=false />
                <crate::pages::Stat label="Closed" value=num("closed") copy=false />
                <crate::pages::Stat label="Open now" value=num("open") copy=false />
                <crate::pages::Stat label="Median first staff answer" value=data.with(|d| d["median_first_response"].as_i64().map_or_else(|| "-".into(), span)) copy=false />
            </div>
            <table class="data">
                <thead><tr><th>"Panel"</th><th>"Opened"</th></tr></thead>
                <tbody>{data.with(|d| d["panels"].as_array().cloned().unwrap_or_default()).into_iter().map(|p| view! { <tr>
                    <td>{p["panel"].as_str().map_or_else(|| "DM".to_string(), String::from)}</td>
                    <td data-label="Opened">{p["opened"].as_i64().unwrap_or(0)}</td>
                </tr> }).collect_view()}</tbody>
            </table>
        </Show>
        <Toast msg />
    </div> }
}

#[cfg(test)]
mod tests {
    #[test]
    fn spans_use_the_largest_unit() {
        use super::span;
        assert_eq!(span(-5), "0 s");
        assert_eq!(span(59), "59 s");
        assert_eq!(span(60), "1 min");
        assert_eq!(span(7300), "2 h");
        assert_eq!(span(86400 * 3), "3 days");
    }
}
