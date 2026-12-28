use crate::common::*;
use crate::form::Section;
use crate::modules;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

fn s(v: &Value) -> String {
    v.as_str()
        .map(String::from)
        .unwrap_or_else(|| v.to_string())
}

/// Log channels that can be added to the essential ones: (channel name, label).
pub(crate) const OPTIONAL_LOGS: [(&str, &str); 10] = [
    ("reports", "Reports"),
    ("appeals", "Appeals"),
    ("automod-logs", "Auto Mod"),
    ("antinuke-logs", "Anti Nuke"),
    ("verification-logs", "Verification"),
    ("joingate-logs", "Join Gate"),
    ("joinraid-logs", "Join Raid"),
    ("panic-logs", "Panic mode"),
    ("server-logs", "Server"),
    ("discord-logs", "Discord events"),
];

/// The score ring, shared by the wizard and Overview (owner decision 2026-11-16, "sharing is caring"):
/// a flat middle in a sunken track, the arc fills to `pct` and the number counts to it each time it
/// changes, then pops once when it lands (owner decision 2026-11-18, option A). Percent only. At 100 the
/// ring lights up, so reaching it feels like a reward.
#[component]
pub fn Ring(
    pct: Signal<usize>,
    #[prop(default = None)] color: Option<&'static str>,
    #[prop(default = false)] small: bool,
    /// What the screen reader says before the percent.
    #[prop(default = "Security score")]
    label: &'static str,
) -> impl IntoView {
    // Without a fixed colour the ring is red under 50, orange under 80 and green above.
    let c = move || {
        color.unwrap_or(match pct.get() {
            0..50 => "var(--bad)",
            50..80 => "var(--warn)",
            _ => "var(--ok)",
        })
    };
    let shown = Memo::new(move |_| pct.get());
    let first = StoredValue::new(true);
    // The arc's length is 100 (pathLength), so the dash offset is what is still missing.
    view! {
        <div class="ring" class:small=small class:full=move || 100 <= pct.get() class:zero=move || pct.get() == 0 role="img" aria-label=move || format!("{label} {}%", pct.get()) style=move || format!("--p:{};--c:{}", pct.get().min(100), c())>
            <svg viewBox="0 0 120 120" aria-hidden="true">
                <defs>
                    <linearGradient id="ring-brand" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#FFA36C"/><stop offset=".35" stop-color="#FF6F91"/><stop offset=".7" stop-color="#9B7BFF"/><stop offset="1" stop-color="#4FC3F7"/></linearGradient>
                </defs>
                <circle class="track" cx="60" cy="60" r="50"/>
                <circle class="arc" cx="60" cy="60" r="50" pathLength="100"/>
            </svg>
            // A new element per new score, so the landing pop plays on every change. Not on the
            // first one: nothing counted up to it. The memo skips sets that keep the same score.
            {move || {
                let pop = !first.get_value();
                first.set_value(false);
                // Reaching 100 bursts a little confetti from the number as it lands (owner decision 2026-11-18).
                let confetti = (pop && shown.get() >= 100).then(|| view! {
                    <span class="confetti" aria-hidden="true">
                        {(0..16).map(|_| {
                            let r = js_sys::Math::random;
                            // Random direction, distance, colour and spin on every burst (owner decision 2026-11-18).
                            let style = format!("--a:{}deg;--d:{}px;--k:{};--r:{}deg", (r() * 360.0) as u32, 40 + (r() * 36.0) as u32, (r() * 4.0) as u32 % 4, (r() * 720.0) as i32 - 360);
                            view! { <i style=style /> }
                        }).collect_view()}
                    </span>
                });
                view! { <b class="num" class:landed=pop></b>{confetti} }
            }}
        </div>
    }
}

/// (section, title, description, has a master switch). A missing switch reads as off, like the bot.
pub(crate) const SYSTEMS: [(&str, &str, &str, bool); 5] = [
    ("automod", "Auto Mod", "Anti Spam, Anti Advertising, Anti Phishing and all the message filters.", true),
    ("antinuke", "Anti Nuke", "The system that monitors your staff members and guards your server away from getting nuked.", true),
    ("joingate", "Join Gate", "All of the instant filters that scan new members and bots joining your server.", true),
    ("joinraid", "Join Raid", "The advanced system that monitors your server joins and reacts if a raid is targeting your server.", true),
    ("verification", "Verification", "Brim's verification gate that your new members need to pass in order to get access to your server.", true),
];

/// (module, description) of the modules shown after the systems. Their switches are the sidebar's (`modules::switch_of`).
const MODULE_CARDS: [(&str, &str); 6] = [
    (
        "Protection",
        "Lockdown, Panic Mode, the golden channel and who is quarantined now.",
    ),
    (
        "Moderation",
        "Cases, appeals, reports, notes, statistics and moderation settings.",
    ),
    (
        "Tickets",
        "Members DM Brim, and staff answer in a private ticket channel.",
    ),
    (
        "Messages",
        "Your own messages, the messages Brim sends by itself, and webhooks.",
    ),
    ("Logging", "Choose where Brim logs what happens."),
    (
        "Community",
        "Greetings, giveaways, forms, reaction roles, sticky roles and temporary channels.",
    ),
];

/// (page, title, button) of the shortcuts under the modules; one the viewer may not open is left out.
const SHORTCUTS: [(&str, &str, &str); 6] = [
    ("wizard", "Setup wizard", "Open Setup wizard"),
    ("cases", "Cases", "View cases"),
    ("embeds", "Custom messages", "Build a message"),
    ("backups", "Backups", "Open backups"),
    ("report_list", "Reports", "Open reports"),
    ("permits", "Permits", "Open permits"),
];

/// Master switch of a system: reads and writes its `enabled` key.
/// `all` is the guild's config with its version, loaded once and shared by every switch: with a
/// version each, the second switch flipped was refused with "config changed, reload".
#[component]
fn SystemToggle(
    guild: String,
    section: &'static str,
    title: &'static str,
    all: RwSignal<Option<Value>>,
    /// True while an Overview fix runs: it may save a version this switch would build on (pitfall 9).
    #[prop(into, optional)]
    locked: Signal<bool>,
) -> impl IntoView {
    // Greyed like the section's own page: a viewer could flip it, and only the server refused.
    let access = expect_context::<Access>();
    let side = expect_context::<crate::modules::Cfg>();
    let may = modules::may_flip(access, side.0, section);
    let on = RwSignal::new(false);
    let (msg, need) = (Msg::default(), step_up());
    // Locked while the config loads and while a save runs, so the knob never shows a state the server does not have.
    let busy = RwSignal::new(true);
    Effect::new(move |_| {
        if let Some(v) = all.get() {
            // A section the bot cannot read runs on defaults, so it never shows as on.
            let unread = v["unread"]
                .as_array()
                .is_some_and(|u| u.iter().any(|x| x == section));
            // A part of an off module shows off, like the menu shows it.
            on.set(!unread && crate::modules::part_on(&v, section).unwrap_or_else(|| v["config"][section]["enabled"].as_bool().unwrap_or(false)));
            busy.set(false);
        }
    });
    // Turning a protection off asks first, with the same words as the menu's switch.
    let change = move |e: leptos::ev::MouseEvent| {
        e.prevent_default();
        if busy.get_untracked() || locked.get_untracked() {
            return;
        }
        let x = !on.get_untracked();
        let cur = all.get_untracked().unwrap_or_default();
        let (part, key) = match modules::kept_on(&cur, section) {
            Some(m) => ("modules", m),
            None => (section, "enabled"),
        };
        let mut value = if cur["config"][part].is_object() {
            cur["config"][part].clone()
        } else {
            json!({})
        };
        value[key] = json!(x);
        let (g, v, stored) = (
            guild.clone(),
            cur["version"].as_i64().unwrap_or(0),
            value.clone(),
        );
        let go = move |_: String| {
            on.set(x);
            busy.set(true);
            run_act(
                async move {
                    let r = api(
                        "PUT",
                        &format!("/api/guilds/{g}/config/{part}"),
                        Some(json!({"expected_version": v, "value": value})),
                    )
                    .await;
                    if let Err(e) = &r {
                        on.set(!x);
                        // Another save came in between: the next press needs its version.
                        if e != "step_up_required" {
                            crate::modules::Cfg::reload(&g).await;
                        }
                    }
                    busy.set(false);
                    r
                },
                msg,
                need,
                move |r| {
                    msg.ok(format!("{title} turned {}", if x { "on" } else { "off" }));
                    all.update(|a| {
                        if let Some(a) = a {
                            a["version"] = r["version"].clone();
                            a["config"][part] = stored.clone();
                        }
                    });
                    side.saved(r["version"].as_i64().unwrap_or(0), part, &stored);
                },
            );
        };
        if x {
            go(String::new())
        } else {
            ask(
                Ask::new(format!("Turn {title} off?"))
                    .text(modules::off_effect(section))
                    .yes("Turn off")
                    .danger(),
                go,
            )
        }
    };
    view! { <input type="checkbox" class="sw" aria-label=format!("Enable {title}") aria-busy=move || busy.get().to_string() prop:disabled=move || busy.get() || locked.get() || !may() || (on.get() && access.weaker(section).is_some())
        title=move || access.only(section).or_else(|| on.get().then(|| access.weaker(section)).flatten().map(|w| format!("Only {w} can turn this off."))) prop:checked=move || on.get() on:click=change /><Toast msg /> }
}

/// What a fix that answered ok still could not do, in plain words: Discord refused some
/// changes (`failed`, in the channels `where`), or the golden channel kept its access (`catch_stays`). Such a fix is not
/// counted as done (the test server, 2026-11-18).
fn refused(v: &Value) -> Option<String> {
    let mut why = vec![];
    let at = match v["where"].as_str() {
        Some("") | None => String::new(),
        Some(l) => format!(" ({l})"),
    };
    match v["failed"].as_u64() {
        Some(0) | None => {}
        Some(1) => why.push(format!("Discord refused or limited 1 change{at}. Wait a minute and try again. If it repeats, check Brim's permissions")),
        Some(n) => why.push(format!("Discord refused or limited {n} changes{at}. Wait a minute and try again. If it repeats, check Brim's permissions")),
    }
    if let Some(c) = v["catch_stays"].as_str() {
        why.push(format!("the golden channel kept its access: {c}"));
    }
    (!why.is_empty()).then(|| why.join("; "))
}

/// A Fix's own words come from the server (`rowmodel.rs`): its confirm (`does`), its line in Fix
/// all (`line`), what is true after it (`done`), the level it needs (`need`) and whether Fix all
/// runs it (`all`).
/// The row with this id as the server sent it last: a row keyed by its id shows its new text,
/// lines and buttons after a reload, without easing out and in.
pub(crate) fn now(rows: impl Get<Value = Vec<Value>> + Copy + Send + Sync + 'static, r: Value) -> Memo<Value> {
    let id = r["id"].clone();
    Memo::new(move |_| {
        rows.get()
            .into_iter()
            .find(|x| x["id"] == id)
            .unwrap_or_else(|| r.clone())
    })
}

fn said(f: &Value, k: &str) -> String {
    s(&f[k])
}

#[component]
pub fn Score(guild: String) -> impl IntoView {
    let raw = RwSignal::new(Vec::<Value>::new());
    // The first score has come: until then the ring shows the loading mark, never an empty 0%.
    let loaded = RwSignal::new(false);
    // Ask again after so many seconds (0: no): the score came from Brim's last read, because Discord
    // held a new one back, or a setup goes on.
    let stale = RwSignal::new(0u64);
    let asked_again = StoredValue::new(0u8);
    let (msg, need) = (Msg::default(), step_up());
    let guilds = expect_context::<ReadSignal<Vec<Value>>>();
    let access = expect_context::<Access>();
    // The server's channels and roles, and the members the lock check rows name.
    let dc = RwSignal::new(Value::Null);
    let all = RwSignal::new(None::<Value>);
    let g = guild.clone();
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{g}/discord"), None).await {
            Ok(d) => dc.update(|v| {
                let found = v["members"].take();
                *v = d;
                v["found"] = found;
            }),
            Err(e) => msg.err(format!("{}: {e}", crate::form::NAMES_FAILED)),
        }
    });
    // The lock check rows mention roles and members as the Lockdown page shows them: by name.
    let rows = Memo::new(move |_| {
        let mut d = dc.get();
        d["members"] = d["found"].take();
        raw.get()
            .into_iter()
            .map(|mut r| {
                for k in ["title", "detail"] {
                    r[k] = json!(crate::lockdown::named(&s(&r[k]), &d));
                }
                for k in ["does", "done", "line"] {
                    if r["fix"][k].is_string() {
                        r["fix"][k] = json!(crate::lockdown::named(&s(&r["fix"][k]), &d));
                    }
                }
                r
            })
            .collect::<Vec<Value>>()
    });
    let setup_done = RwSignal::new(true);
    // A setup of this server goes on: the server refuses every Fix until it is done.
    let setup_runs = RwSignal::new(false);
    // The row whose fix runs ("*" for Fix all); every fix button waits for it.
    let busy = RwSignal::new(None::<String>);
    let sw_busy = RwSignal::new(false);
    let g = guild.clone();
    // Also reloads the config, as a fix can save a version the system switches build on.
    let score = move |g: String| {
        // Asked at the call, so that it runs beside the reads the caller awaits first.
        let url = format!("/api/guilds/{g}/score");
        let got = crate::common::start(async move { api("GET", &url, None).await });
        async move {
            match got.await {
                Ok(v) => {
                    let list = v["rows"].as_array().cloned().unwrap_or_default();
                    // The members the rows name come with the rows: a row never shows an ID that turns into a name.
                    let ids = crate::lockdown::members_in(&json!(list));
                    let found = crate::records::find_members(&g, &ids).await;
                    if dc.is_disposed() {
                        return;
                    }
                    if !found.is_empty() {
                        dc.update(|d| d["found"] = json!(found));
                    }
                    // With the rows, not before: the note showed while the score still loaded and moved the page down.
                    setup_done.set(v["setup_done"] != false);
                    setup_runs.set(v["setup_running"] == true);
                    raw.set(list);
                    loaded.set(true);
                    // From Brim's last read: asked again, a few times, until Discord answers.
                    if v["fresh"] == false && asked_again.get_value() < 6 {
                        asked_again.update_value(|n| *n += 1);
                        stale.set(5);
                    } else {
                        if v["fresh"] != false {
                            asked_again.set_value(0);
                        }
                        if setup_runs.get_untracked() {
                            stale.set(20);
                        }
                    }
                }
                Err(e) => {
                    msg.err(e);
                    // Else the Fix buttons stay off after the setup is done.
                    if !setup_runs.is_disposed() && setup_runs.get_untracked() {
                        stale.set(20);
                    }
                }
            }
        }
    };
    // The one config signal of the menu, the module cards and the system switches.
    let cfg = expect_context::<modules::Cfg>();
    // The version that `load` read with its own score: the effect on a new version reads no second one.
    let scored_at = StoredValue::new(None::<i64>);
    let load = move || {
        let g = g.clone();
        let scored = score(g.clone());
        spawn_local(async move {
            // An unread config is not shown as every system off.
            let r = api("GET", &format!("/api/guilds/{g}/config"), None).await;
            // Left the page while the request ran: the Err arm below reads `all`.
            if all.is_disposed() {
                return;
            }
            match r {
                Ok(v) => {
                    // A Fix can save a version: the menu's switches must not stay on the one before it.
                    scored_at.set_value(v["version"].as_i64());
                    cfg.take(&v);
                    all.set(Some(v))
                }
                // First load: the switches stay locked. A reload keeps the last loaded settings.
                Err(e) if all.get_untracked().is_none() => msg.err(format!("The settings could not be loaded, so the system switches stay locked. Reload the page to try again: {e}")),
                Err(e) => msg.err(format!("The settings could not be loaded again, so the system switches still show the settings from before and a switch can be refused as a conflict. Reload the page: {e}")),
            }
            scored.await
        })
    };
    load();
    // Fixes that take something away get the red confirm button.
    let danger = |label: &str| {
        label.starts_with("Strip") || label.starts_with("Remove") || label == "Move to main roles"
    };
    // What Fix all runs: the security rows the server marks (`all`) that this user's level may
    // run. The quarantine and Member roles go first, as other fixes build on them.
    let todo = move || {
        let rank = access.rank() as u64;
        let mut v: Vec<Value> = rows
            .get()
            .into_iter()
            .filter(|x| x["fix"]["all"] == true && x["fix"]["need"].as_u64().unwrap_or(3) <= rank)
            .collect();
        v.sort_by_key(|x| match x["id"].as_str() {
            Some("quarantine_unset" | "quarantine_missing") => 0,
            Some("main_roles") => 1,
            _ => 2,
        });
        v
    };
    let (g, reload) = (guild.clone(), load.clone());
    let fix_all = move |_| {
        let (g, load, list) = (g.clone(), reload.clone(), untrack(todo));
        let steps: Vec<String> = list
            .iter()
            .map(|r| format!("- {}", said(&r["fix"], "line")))
            .collect();
        let a = Ask::new(format!("Fix all ({})?", list.len()))
            .text(format!(
                "Brim does this, one after another:\n{}",
                steps.join("\n")
            ))
            .yes("Fix all");
        let a = if list
            .iter()
            .any(|r| danger(r["fix"]["label"].as_str().unwrap_or_default()))
        {
            a.danger()
        } else {
            a
        };
        ask(a, move |_| {
            // A run stopped by the 2FA prompt goes on with the fixes it had not done yet once the
            // code is verified: it never starts again from a list read before it ran.
            let left =
                std::rc::Rc::new(std::cell::RefCell::new((list, 0u64, Vec::<String>::new())));
            // One backup for the whole run: every fix names the run, also after the 2FA prompt.
            let run = js_sys::Date::now().to_string();
            let make = move || {
                let run = run.clone();
                let (g, left) = (g.clone(), left.clone());
                async move {
                    busy.set(Some("*".into()));
                    loop {
                        let Some(r) = left.borrow().0.first().cloned() else {
                            break;
                        };
                        let mut body = r["fix"].clone();
                        body["run"] = json!(run);
                        let res =
                            api("POST", &format!("/api/guilds/{g}/score/fix"), Some(body)).await;
                        let mut l = left.borrow_mut();
                        match res {
                            Ok(v) => match refused(&v) {
                                None => l.1 += 1,
                                Some(why) => l.2.push(format!("{} ({why})", s(&r["title"]))),
                            },
                            Err(e) if e == "step_up_required" => {
                                busy.set(None);
                                return Err(e);
                            }
                            Err(e) => l.2.push(format!("{} ({e})", s(&r["title"]))),
                        }
                        l.0.remove(0);
                    }
                    busy.set(None);
                    let l = left.borrow();
                    Ok(json!({"n": l.1, "failed": l.2}))
                }
            };
            run_resumable(make, msg, need, move |v| {
                let n = v["n"].as_u64().unwrap_or(0);
                let failed: Vec<&str> = v["failed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let done = if n == 1 {
                    "Done. 1 issue has been fixed.".to_string()
                } else {
                    format!("Done. {n} issues have been fixed.")
                };
                if failed.is_empty() {
                    msg.done(done)
                } else {
                    msg.err(format!("{done} These failed: {}.", failed.join("; ")))
                }
                load()
            })
        })
    };
    let pct = Signal::derive(move || {
        // A note (id "note_...") is shown but not counted, as the server's score does.
        let r: Vec<Value> = rows
            .get()
            .into_iter()
            .filter(|x| !x["id"].as_str().unwrap_or("").starts_with("note_"))
            .collect();
        if r.is_empty() {
            0
        } else {
            r.iter().filter(|x| x["severity"] == "ok").count() * 100 / r.len()
        }
    });
    // Problems first, the serious ones (bad) before the minor ones; the server's order within each.
    let problems = move || {
        let mut v: Vec<Value> = rows
            .get()
            .into_iter()
            .filter(|r| r["severity"] != "ok")
            .collect();
        v.sort_by_key(|r| r["severity"] != "bad");
        v
    };
    let passed = Memo::new(move |_| {
        rows.get()
            .into_iter()
            .filter(|r| r["severity"] == "ok")
            .collect::<Vec<_>>()
    });
    // Only the score: the switch already stored the config it saved, and a config read here could
    // land after another switch's save and show that switch in its old state.
    let gs = guild.clone();
    let refresh = Callback::new(move |_| spawn_local(score(gs.clone())));
    Effect::new(move |_| {
        let wait = stale.get();
        if wait > 0 {
            // replay: the score of the Overview
            set_timeout(
                move || {
                    if !stale.is_disposed() && stale.get_untracked() > 0 {
                        stale.set(0);
                        refresh.run(());
                    }
                },
                std::time::Duration::from_secs(wait),
            );
        }
    });
    // The module cards use the sidebar's config, so the checks follow their switches too.
    let side = cfg.0;
    // Once for each new saved version: the router sets the config again with the same one.
    let version = Memo::new(move |_| side.with(|c| c["version"].as_i64()));
    Effect::new(move |seen: Option<Option<i64>>| {
        let v = version.get();
        if seen.flatten().is_some() && v != scored_at.get_value() {
            refresh.run(());
        }
        v
    });
    // The system switches read the one config signal, so a switch saved in the menu or on a page shows here at once.
    Effect::new(move |_| {
        let c = side.get();
        if c["config"].is_object() && all.with_untracked(|a| a.as_ref().is_none_or(|a| a["version"] != c["version"])) {
            all.set(Some(c));
        }
    });
    let g = guild.clone();
    // The rows whose long list is open: kept while the row is drawn again after a Keep, so the
    // list does not shut under the pointer.
    let opened = RwSignal::new(std::collections::HashSet::<String>::new());
    let row = move |r: Value| {
        let (g, load) = (g.clone(), load.clone());
        let class = match r["severity"].as_str() {
            Some("ok") => "ok",
            Some("warn") => "warn",
            _ => "err",
        };
        let (id, title, detail) = (s(&r["id"]), s(&r["title"]), s(&r["detail"]));
        // A row can offer a second choice (`keep`): the same button, sent to the same Fix route.
        let button = |r: &Value| {
            r["fix"]["label"].as_str().map(|l| {
            let load = load.clone();
            let (body, g) = (r["fix"].clone(), g.clone());
            let (l, id, title) = (l.to_string(), id.clone(), title.clone());
            let label = l.clone();
            // A Keep of one line of a row waits on its own.
            let me = if body["setting"] == "keep_row" { s(&body["role_id"]) } else { id.clone() };
            let id = me.clone();
            // The level the server says this Fix needs; the route checks the same.
            let bar = body["need"].as_u64().unwrap_or(3) as u8;
            let why = format!("Only {} can do this.", level_name(&bar.to_string()));
            view! { <button disabled=move || access.rank() < bar || busy.get().is_some() || setup_runs.get() title=move || (access.rank() < bar).then(|| why.clone()) on:click=move |_| {
                let (g, body, load, l, id, title) = (g.clone(), body.clone(), load.clone(), l.clone(), id.clone(), title.clone());
                let enforce = (body["setting"] == "enforce_permits").then(|| (g.clone(), id.clone()));
                let done = format!("Done. {}", said(&body, "done"));
                let does = said(&body, "does");
                let lose = body["lose"].as_str().map(|t| (t.to_string(), said(&body, "lose_unknown")));
                let danger = danger(&l);
                // A Keep names what it keeps, so its confirm is never a guess.
                let head = match body["what"].as_str() { Some(w) => format!("{l} {w}?"), None => format!("{l}?") };
                let (gl, me2) = (g.clone(), id.clone());
                let go = move || {
                    // Resumed after a 2FA code with this row's own fix, also if the row was drawn again meanwhile.
                    let read = load.clone();
                    let make = move || {
                        let (g, body, id, read) = (g.clone(), body.clone(), id.clone(), read.clone());
                        async move {
                            busy.set(Some(id));
                            // Refused: the finding can be another one now, or a part was fixed.
                            let r = or_read(api("POST", &format!("/api/guilds/{g}/score/fix"), Some(body)), msg, read).await;
                            busy.set(None);
                            r
                        }
                    };
                    run_resumable(make, msg, need, move |v| { match refused(&v) { None => msg.done(done.clone()), Some(why) => msg.err(format!("{title} was only partly fixed: {why}.")) } load() })
                };
                if let Some((g, me)) = enforce {
                    // Its confirm lists who loses which roles, read live when clicked.
                    crate::form::ask_enforce(g, "Turn on", move |b| { busy.try_set(b.then(|| me.clone())); }, go)
                } else {
                    let confirm = move |text: String| {
                        let a = Ask::new(head.clone()).text(text).yes(l.clone());
                        ask(if danger { a.danger() } else { a }, move |_| go())
                    };
                    match lose {
                        // Who loses access is counted when pressed, so the Overview loads at once.
                        Some((lose, unknown)) => {
                            busy.set(Some(me2));
                            spawn_local(async move {
                                let n = api("GET", &format!("/api/guilds/{gl}/score/lose"), None).await.ok();
                                busy.try_set(None);
                                let text = match n.as_ref().and_then(|v| v["count"].as_u64().map(|c| (c, v["more"] == true))) {
                                    Some((0, false)) => does,
                                    Some((c, more)) => format!("{does} {}{}", if more { "At least " } else { "" }, lose.replace("{n}", &c.to_string())),
                                    None => format!("{does} {unknown}"),
                                };
                                confirm(text)
                            });
                        }
                        None => confirm(does),
                    }
                } }>{move || if busy.get().as_deref() == Some(me.as_str()) { view! { <Working /> }.into_any() } else { label.clone().into_any() }}</button> }
        })
        };
        let fix = button(&r);
        // The recommended setup lists each setting that differs, each with its own Keep.
        let lines = r["changes"].as_array().filter(|c| !c.is_empty()).map(|c| {
            let items = c
                .iter()
                .map(|c| {
                    let keep = button(&json!({"fix": c["keep"]}));
                    view! { <li><span>{s(&c["text"])}</span>{keep}</li> }
                })
                .collect_view();
            fold(
                opened,
                format!("{id}/lines"),
                c.len(),
                "setting",
                view! { <ul class="lines">{items}</ul> }.into_any(),
            )
        });
        let keep = r["keep"]
            .is_object()
            .then(|| {
                let mut k = r.clone();
                k["fix"] = r["keep"].clone();
                if k["fix"]["what"].is_null() {
                    k["fix"]["what"] = json!(format!("\u{201c}{title}\u{201d}"));
                }
                k
            })
            .and_then(|k| button(&k));
        let steps: Vec<String> = r["steps"].as_array().into_iter().flatten().map(s).collect();
        let steps_empty = steps.is_empty();
        // Rows fixed on another dashboard page get one button to it; the rest are done in Discord.
        // Update is for the bot owner only, so that row gets no link (steps only).
        let to = |key: &str, label: &str| Some(Some((format!("#/{g}/{key}"), label.to_string())));
        let page = match id.as_str() {
            _ if r["page"].is_string() => to(
                &s(&r["page"]),
                r["page_label"].as_str().unwrap_or("Open page"),
            ),
            "whitelist" => to("permits", "Open Permits"),
            "channel_setup_draft" => to("channel_setup", "Open Channel Setup"),
            i if i.starts_with("message_webhook_gone_") => to(
                &format!("embeds/{}", &i["message_webhook_gone_".len()..]),
                "Open message",
            ),
            i if i.starts_with("message_dead_button_") => to(
                &format!("embeds/{}", &i["message_dead_button_".len()..]),
                "Open message",
            ),
            i if i.starts_with("feed_broken_") => to("feeds", "Open Webhooks"),
            "sections_unread" => Some(None),
            i if i.starts_with("automod_paused") => to("discord_automod", "Open Discord AutoMod"),
            i if i.starts_with("voice_") => to("voice", "Open Voice"),
            _ => None,
        };
        // One step reads as a sentence of the row; more are a numbered list.
        let (one, manual) = match steps.len() {
            0 => (None, None),
            1 => (steps.first().cloned(), None),
            _ => (
                None,
                Some({
                    let n = steps.len();
                    fold(opened, format!("{id}/steps"), n, "step", view! { <ol class="manual muted">{steps.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}</ol> }.into_any())
                }),
            ),
        };
        let detail = match one {
            Some(t) => format!("{detail} {t}"),
            None => detail,
        };
        // The channel is picked in the row by whoever may save it; the others get the page's button.
        let may_pick = r["pick"].is_object()
            && crate::setup::may(&side.get_untracked()["bars"], access.rank(), &s(&r["pick"]["section"]));
        let pick = may_pick.then(|| {
            let load = load.clone();
            view! { <crate::pick_here::ChannelHere guild=g.clone() section=s(&r["pick"]["section"]) path=s(&r["pick"]["path"]) msg need saved=Callback::new(move |_| load()) /> }
        });
        let chip = match page {
            _ if may_pick => None,
            Some(Some((h, label))) => Some(view! { <button on:click=move |_| { let _ = window().location().set_hash(&h); }>{label}</button> }.into_any()),
            Some(None) => Some(view! { <span class="chip warn">"On another page"</span> }.into_any()),
            None if !steps_empty => Some(view! { <span class="chip warn">"In Discord"</span> }.into_any()),
            None => None,
        };
        let icon = match class {
            "ok" => "success",
            "warn" => "warning",
            _ => "error",
        };
        view! { <div class="row note chk" class:bad={class == "err"}><div><b class=class>{crate::icons::icon(icon)}" "{title}</b>" "<span class="muted">{detail}</span>{manual}</div>{(chip.is_some() || fix.is_some() || keep.is_some()).then(|| view! { <span class="acts">{chip}{fix}{keep}</span> })}{pick}{lines}</div> }
    };
    let (id, g2, g3, g4) = (guild.clone(), guild.clone(), guild.clone(), guild.clone());
    // A memo: the access is fetched again now and then, and an unchanged answer must not build the cards again.
    let shortcuts = Memo::new(move |_| SHORTCUTS.into_iter().filter(|(p, ..)| access.of(p) != "hidden").collect::<Vec<_>>());
    let shown = crate::common::eased(problems, |r: &Value| s(&r["id"]));
    view! {
        <div class="card facts"><h2>"Details"</h2>
            {move || guilds.get().into_iter().find(|x| x["id"] == id.as_str()).map(|x| view! {
                <Stat label="Server Name" value=s(&x["name"]) />
                <Stat label="Server ID" value=s(&x["id"]) />
                })}
            {move || dc.with(|d| d["members"].clone()).as_u64().map(|n| view! { <Stat label="Members" value=n.to_string() copy=false /> })}
        </div>
        <div class="card"><div class="row"><h2>"Security score"</h2>{move || if loaded.get() { view! { <Ring pct small=true /> }.into_any() } else { view! { <span class="loading ring-wait wait-below"><Working /></span> }.into_any() }}</div>
        {move || if setup_runs.get() {
            view! { <div class="note setup-first"><b>"Setup is running"</b><span class="muted">"The fixes here open again when it is done."</span><a class="btn go" href=format!("#/{g3}/wizard")>"Open setup"</a></div> }.into_any()
        } else if !setup_done.get() {
            view! { <div class="note setup-first"><b>"Run the Setup wizard first"</b><span class="muted">"Most fixes here build on the roles and log channels the wizard sets up."</span><a class="btn go" href=format!("#/{g3}/wizard")>"Open Setup wizard"</a></div> }.into_any()
        } else {
            let n = todo().len();
            let fix_all = fix_all.clone();
            (n > 0).then(|| view! { <div class="fixall"><button class="go" disabled=move || access.rank() < 3 || busy.get().is_some() title=move || (access.rank() < 3).then(|| format!("Only {} can do this.", level_name("admin"))) on:click=fix_all>{move || if busy.get().as_deref() == Some("*") { view! { <Working /> }.into_any() } else { format!("Fix all ({n})").into_any() }}</button><span class="muted">"Runs every fix below that needs no choice from you, one by one."</span></div> }).into_any()
        }}
        // A fixed check eases out and a new one eases in, so the cards below do not jump.
        <For each=move || shown.get() key=|(r, ..)| s(&r["id"]) children={ let row = row.clone(); move |(r, open, appear)| { let row = row.clone(); let cur = now(rows, r); view! { <Grow when=open appear>{ let row = row.clone(); move || row(cur.get()) }</Grow> } } } />
        <Grow when=Signal::derive(move || passed.with(|p| !p.is_empty()))>
            <details class="passed"><summary>{move || match passed.with(Vec::len) { 1 => "1 check passed".to_string(), n => format!("{n} checks passed") }}<crate::common::FoldArrow /></summary>
            <For each=move || passed.get() key=|r| s(&r["id"]) children={ let row = row.clone(); move |r| { let row = row.clone(); let cur = now(rows, r); move || (row.clone())(cur.get()) } } /></details>
        </Grow></div>
        <h2 class="center">"Quick Systems Overview"</h2>
        <div class="tiles">
            {SYSTEMS.iter().map(|(k, t, d, sw)| view! { <div class="card sys"><h3>{*t}</h3><p>{*d}</p><div class="foot"><a class="btn" href=format!("#/{g2}/{k}")>"Settings"</a>{sw.then(|| view! { <SystemToggle guild=g2.clone() section=*k title=*t all locked=Signal::derive(move || busy.get().is_some()) /> })}</div></div> }).collect_view()}
            {MODULE_CARDS.iter().map(|(m, d)| {
                let (g, cfg) = (g2.clone(), expect_context::<modules::Cfg>().0);
                let sw = move || modules::module_on(&cfg.get(), m).zip(modules::switch_of(m)).map(|(on, (sec, key))| view! { <modules::ModuleSwitch guild=g.clone() section=sec key group=m.to_string() on msg need busy=sw_busy /> });
                view! { <div class="card sys"><h3>{*m}</h3><p>{*d}</p><div class="foot"><a class="btn" href=modules::home(&g2, m)>"Settings"</a>{sw}</div></div> }
            }).collect_view()}
        </div>
        <h2 class="center">"Shortcuts"</h2>
        <div class="tiles">
            {move || shortcuts.get().into_iter().map(|(p, t, b)| view! { <div class="card sys"><h3>{t}</h3><p>{modules::blurb(p)}</p><div class="foot"><a class="btn" href=format!("#/{g4}/{p}")>{b}</a></div></div> }).collect_view()}
        </div>
        <Toast msg />
    }
}

#[component]
pub(crate) fn Stat(
    label: &'static str,
    value: String,
    #[prop(default = true)] copy: bool,
) -> impl IntoView {
    let copied = RwSignal::new(None::<bool>);
    let (v, show) = (value.clone(), copy);
    let copy = move |_| {
        let v = v.clone();
        spawn_local(async move { copied.set(Some(copy_text(&v).await)) });
    };
    view! { <span class="stat"><span>{label}</span><b>{value}</b>{show.then(|| view! { <button class="ghost copy" on:click=copy>{move || copy_label(copied.get())}</button> })}</span> }
}

#[component]
pub fn Revert(guild: String) -> impl IntoView {
    let links_guild = guild.clone();
    let (actor, hours) = (
        RwSignal::new(String::new()),
        RwSignal::new("24".to_string()),
    );
    let rows = RwSignal::new(Vec::<Value>::new());
    let loaded = RwSignal::new(false);
    let picked = RwSignal::new(Vec::<i64>::new());
    let report = RwSignal::new(String::new());
    let (msg, need) = (Msg::default(), step_up());
    // Role and channel names for the targets; a deleted one keeps its ID.
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    // A target that is no role or channel is a member: name (ID) by the shared lookup.
    let members = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let g = guild.clone();
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{g}/discord"), None).await {
            Ok(dc) => {
                let all = ["roles", "channels", "categories", "voices"]
                    .iter()
                    .flat_map(|k| crate::form::items(&dc, k));
                names.set(all.collect());
            }
            Err(e) => msg.err(format!("{}: {e}", crate::form::NAMES_FAILED)),
        }
    });
    // Actions by an Owner, Extra Owner or TA that the server held back; owners may confirm them.
    let held = RwSignal::new(Vec::<Value>::new());
    let can_include = RwSignal::new(false);
    let g = guild.clone();
    let newest = crate::common::Newest::new();
    let load = move |_| {
        let g = g.clone();
        spawn_local(async move {
            let q = format!(
                "/api/guilds/{g}/actions?actor={}&hours={}",
                actor.get_untracked().trim(),
                hours.get_untracked().trim()
            );
            let mine = newest.start();
            let r = api("GET", &q, None).await;
            // An answer to an older choice of person or hours is dropped.
            if !mine() {
                return;
            }
            match r {
                Ok(v) => {
                    msg.clear_error();
                    picked.set(vec![]);
                    // What was held back belongs to the list before this one.
                    held.set(vec![]);
                    report.set(String::new());
                    rows.set(v.as_array().cloned().unwrap_or_default());
                    loaded.set(true)
                }
                Err(e) => msg.err(e),
            }
        })
    };
    let gs = StoredValue::new(guild.clone());
    let rows = crate::records::named(gs, rows, members, move |rows: &Vec<Value>| {
        rows.iter().map(|r| s(&r["target_id"])).filter(|t| names.with(|n| !n.contains_key(t))).collect()
    });
    let (busy, busy_owners) = (RwSignal::new(false), RwSignal::new(false));
    let send = move |ids: Vec<i64>, owners: bool| {
        let g = gs.get_value();
        run_act(
            guard(if owners { busy_owners } else { busy }, async move {
                api(
                    "POST",
                    &format!("/api/guilds/{g}/revert"),
                    Some(json!({"ids": ids, "owners": owners})),
                )
                .await
            }),
            msg,
            need,
            move |v| {
                let kept = v["protected"].as_array().cloned().unwrap_or_default();
                let n = v["queued"].as_u64().unwrap_or(0);
                let started = if n > 0 {
                    format!("Brim is reverting {n} {} now. The result shows in History and in the server log, also when you leave this page.", if n == 1 { "action" } else { "actions" })
                } else {
                    "Nothing to revert.".to_string()
                };
                report.set(if kept.is_empty() {
                    started
                } else {
                    format!(
                        "{started}\nNot reverted, done by an Owner, Extra Owner or Trusted Admin: {}",
                        kept.len()
                    )
                });
                can_include.set(v["can_include"].as_bool().unwrap_or(false));
                held.set(kept);
                msg.clear();
            },
        );
    };
    let revert = move |_| {
        let ids = picked.get_untracked();
        if ids.is_empty() {
            return msg.err("Select at least one action");
        }
        send(ids, false)
    };
    let include = move |_| {
        let ids: Vec<i64> = held
            .get_untracked()
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        ask(
            Ask::new(format!(
                "Also revert {} action(s) done by an Owner, Extra Owner or Trusted Admin?",
                ids.len()
            ))
            .yes("Revert"),
            move |_| send(ids, true),
        )
    };
    view! {
        <p class="muted">"Undo what one member did to the server in the last hours: deleted channels and roles, changed permissions, bans and kicks. Pick the member, load their actions, select the ones to undo."</p>
        <crate::recovery::RecoveryLinks guild=links_guild here="revert" />
        <div class="row">
            {crate::form::one_member(actor)}
            <input placeholder="Hours" aria-label="hours back" prop:value=hours on:input=move |e| hours.set(event_target_value(&e)) />
            <button on:click=load>"Load"</button>
        </div>
        <Toast msg />
        <Show when=move || loaded.get() && rows.with(Vec::is_empty)>
            <p class="muted">"No actions by this member in this time."</p>
        </Show>
        // The reverted flag is in the key: a row that stays in the list is drawn once, so it would keep its old state.
        <For each=move || rows.get() key=|r| (s(&r["id"]), r["reverted"] == true) let:r>
            {
                let id = r["id"].as_i64().unwrap_or(0);
                view! { <div class="card row">
                    <input type="checkbox" aria-label=format!("select action {id}") disabled=r["reverted"].as_bool().unwrap_or(false) prop:checked=move || picked.with(|p| p.contains(&id)) on:change=move |e| picked.update(|p| { p.retain(|x| *x != id); if event_target_checked(&e) { p.push(id) } }) />
                    <b>{match s(&r["action"]).as_str() { "bot_role_cleared" => "Restore bot role permissions".into(), a => crate::common::sentence(a) }}</b>
                    <span class="muted">{
                        let tid = s(&r["target_id"]);
                        let has = !tid.is_empty();
                        let target = move || match names.with(|n| n.get(&tid).cloned()) { Some(n) => n.into_any(), None => crate::records::who(members, tid.clone()).into_any() };
                        view! { {has.then_some("Target ")}{has.then(target)}{format!("{}at {}{}", if has { " " } else { "" }, crate::datareq::when(&r["at"]), if r["reverted"].as_bool().unwrap_or(false) { " (reverted)" } else { "" })} }
                    }</span>
                </div> }
            }
        </For>
        <button disabled=move || busy.get() || busy_owners.get() on:click=revert>{busy_label(move || busy.get(), "Revert selected")}</button>
        <Show when=move || can_include.get() && !held.get().is_empty()>
            <button class="ghost" disabled=move || busy.get() || busy_owners.get() on:click=include>{busy_label(move || busy_owners.get(), "Also revert the Owner / Extra Owner / TA actions")}</button>
        </Show>
        {move || report.get().lines().map(|l| view! { <p class="info">{l.to_string()}</p> }).collect_view()}
    }
}

#[component]
pub fn Rescue(
    guild: String,
    /// The setup wizard's short form: only what the owner must know now.
    #[prop(optional)]
    brief: bool,
    /// Set once this server has a rescue key.
    #[prop(optional)]
    keyed: Option<RwSignal<bool>>,
) -> impl IntoView {
    // None until the first good read: a new key must not take the place of one the page does not know of.
    let has_key = RwSignal::new(None::<bool>);
    let failed = RwSignal::new(None::<String>);
    if let Some(k) = keyed {
        Effect::new(move |_| k.set(has_key.get() == Some(true)));
    }
    // After an ownership change: the old key expired, or when a new key can be made (its 7 days).
    let (expired, opens) = (RwSignal::new(false), RwSignal::new(None::<String>));
    let no_code = RwSignal::new(false);
    // The server owner account this user took Brim's Owner level from by a rescue claim.
    let paused = RwSignal::new(None::<String>);
    let access_tick = use_context::<Access>().map(|a| a.tick);
    let key = RwSignal::new(String::new());
    let qr = RwSignal::new(String::new());
    let shown = RwSignal::new(false);
    let qr_shown = RwSignal::new(false);
    let key_copied = RwSignal::new(None::<bool>);
    let (msg, need) = (Msg::default(), step_up());
    let (busy, back_busy) = (RwSignal::new(false), RwSignal::new(false));
    let gs = StoredValue::new(guild.clone());
    let read = move || {
        if gs.is_disposed() {
            return;
        }
        spawn_local(async move {
            match api("GET", &format!("/api/guilds/{}/rescue", gs.get_value()), None).await {
                Ok(v) => {
                    has_key.set(Some(v["has_key"] == true));
                    expired.set(v["expired"] == true);
                    no_code.set(v["no_code"] == true);
                    opens.set(v["opens_at"].as_str().map(String::from));
                    paused.set(v["paused_owner"].as_str().map(String::from));
                }
                Err(e) => read_failed(e, has_key, failed, msg),
            }
        })
    };
    read();
    let g = guild.clone();
    let regen = move |_| {
        let g = g.clone();
        let make = move |_: String| {
            let call = guard(busy, async move {
                api("POST", &format!("/api/guilds/{g}/rescue/regenerate"), None).await
            });
            run_act(
                or_read(call, msg, read),
                msg,
                need,
                move |v| {
                    key.set(s(&v["key"]));
                    has_key.set(Some(true));
                    expired.set(false);
                    no_code.set(false);
                    // Fetch the page access again, so the new-key prompt does not come back from it.
                    if let Some(t) = access_tick {
                        t.update(|t| *t += 1);
                    }
                    shown.set(false);
                    qr_shown.set(false);
                    qr.set(
                        qrcode::QrCode::new(v["uri"].as_str().unwrap_or(""))
                            .map(|q| {
                                q.render::<qrcode::render::svg::Color>()
                                    .min_dimensions(200, 200)
                                    .build()
                            })
                            .unwrap_or_default(),
                    );
                },
            );
        };
        if has_key.get_untracked() == Some(true) {
            ask(
                Ask::new("Make a new rescue key?")
                    .text("The old key and its authenticator code stop working.")
                    .yes("Make new key")
                    .danger(),
                make,
            )
        } else {
            make(String::new())
        }
    };
    let g = guild.clone();
    let give_back = move |_| {
        let g = g.clone();
        ask(
            Ask::new("Give Brim's Owner level back?")
                .text("The server owner account gets Brim's Owner level back and you lose it. Your rescue key stops working.")
                .yes("Give it back")
                .danger(),
            move |_| {
                let g = g.clone();
                let call = guard(back_busy, async move { api("POST", &format!("/api/guilds/{g}/rescue/give-back"), None).await });
                run_act(
                    or_read(call, msg, read),
                    msg,
                    need,
                    move |_| {
                        web_sys::window().unwrap().location().reload().ok();
                    },
                );
            },
        )
    };
    view! {
        <Show when=move || paused.get().is_some()>
            <div class="card">
                <h2>"Owner level from a rescue"</h2>
                <p class="muted">{move || format!("You hold Brim's Owner level in this server because you used its rescue key. The server owner account (ID {}) has no Brim control here until you give it back. This stays when Discord ownership moves to another account. It ends when you give it back, or when Discord ownership moves to this account.", paused.get().unwrap_or_default())}</p>
                <button class="danger" disabled=move || back_busy.get() on:click=give_back.clone()>{busy_label(move || back_busy.get(), "Give it back")}</button>
            </div>
        </Show>
        <div class="card">
            <p class="muted" class:hide=move || brief && (!key.get().is_empty() || has_key.get() == Some(false) && opens.get().is_none() && !no_code.get() && !expired.get())>{move || if let Some(e) = failed.get() { format!("The state of the rescue key could not be loaded. Reload the page to try again: {e}") } else if has_key.get().is_none() { String::new() } else if let Some(at) = opens.get() { format!("This server changed owner. The rescue key made before that keeps working until {at}, then it stops working. Nobody can make a new key before then.") } else if no_code.get() { "The rescue key stopped working: it was made before rescue keys needed an authenticator code. Make a new one.".into() } else if expired.get() { "The rescue key stopped working: it was made before this server changed owner, more than 7 days ago. Make a new one.".into() } else if has_key.get() == Some(true) && brief { "You already have a rescue key. A new one stops the old one.".into() } else if has_key.get() == Some(true) { "A rescue key exists. Regenerating invalidates the old one.".into() } else { "No rescue key yet.".into() }}</p>
            {(!brief).then(|| view! {
                <p class="muted">"Use the key on the "<a href="#/">"Servers page"</a>", under \"Lost control over Brim in a server?\""</p>
                <p class="warn">"If this server changes owner, this rescue key keeps working for 7 days after the change, so whoever holds it can still take Brim's Owner level in that time. Then it stops working, and the new owner makes a new key."</p>
            })}
            <button class:warn=!brief class:ghost=move || brief && has_key.get() == Some(true) class:hide=move || brief && !key.get().is_empty() disabled=move || busy.get() || has_key.get().is_none() on:click=regen>{move || busy_label(move || busy.get(), match (has_key.get() == Some(true), brief) { (false, _) => "Make rescue key", (true, true) => "Make new key", (true, false) => "Regenerate" })}</button>
            <Show when=move || !key.get().is_empty()>
                <p><b>"Rescue Key (shown once, store it somewhere safe):"</b></p>
                <div class="row"><pre class:blur=move || !shown.get()>{move || key.get()}</pre>
                    <button class="ghost" on:click=move |_| shown.update(|v| *v = !*v)>{move || if shown.get() { "Hide" } else { "Show" }}</button>
                    <button class="ghost" on:click=move |_| { let k = key.get_untracked(); spawn_local(async move { key_copied.set(Some(copy_text(&k).await)) }) }>{move || copy_label(key_copied.get())}</button></div>
                <p><b>{if brief { "Scan this with your authenticator app too. A rescue needs the key and its 6-digit code." } else { "Scan this with Google Authenticator or Authy too: a rescue needs the key and its 6-digit code. The app shows it as \"Brim Rescue\": never use that code to sign in." }}</b></p>
                <div class="row"><crate::common::QrReveal svg=qr.into() shown=qr_shown /></div>
                {brief.then(|| view! { <p class="warn">"Never share the key or the QR code."</p> })}
                <ul class="checks warn" class:hide=brief><li>"View this rescue key alone!"</li><li>"Never share a screenshot of this QR code."</li><li>"Anyone with this rescue key can get dangerous Brim permissions."</li><li>"This rescue key is used ONLY when you lose physical owner account access."</li><li>"It grants Brim owner permissions, not Discord ownership."</li></ul>
            </Show>
        </div>
        <Toast msg />
    }
}

/// The old rescue key expired after an ownership change: asks the physical owner for a new one on
/// every page of that server, in the 2FA prompt's style (owner decision 11-17). "Later" hides it until the
/// next load.
#[component]
pub fn RescuePrompt(guild: Signal<Option<String>>, page: Signal<Option<String>>) -> impl IntoView {
    let access = expect_context::<Access>();
    let later = RwSignal::new(Vec::<String>::new());
    let open = Signal::derive(move || {
        let Some(g) = guild.get() else { return false };
        page.get().as_deref() != Some("rescue")
            && !later.with(|l| l.contains(&g))
            && access
                .pages
                .with(|a| a["guild"].as_str() == Some(g.as_str()) && a["rescue_prompt"] == true)
    });
    let close = move || {
        if let Some(g) = guild.get_untracked() {
            later.update(|l| l.push(g))
        }
    };
    view! {
        <Fade when=open>
            {move || { let r = NodeRef::new(); focus_on_open(r); let g = guild.get_untracked().unwrap_or_default(); view! {
            <crate::common::Modal label="Make a new rescue key" close=Callback::new(move |_| close())>
                <div class="card ask">
                    {crate::icons::icon("rescue_key")}
                    <h2>"Make a new rescue key"</h2>
                    <p class="muted">"This server changed owner more than 7 days ago, so the rescue key made before that stopped working. Make a new one. It needs the code from the Brim entry in your authenticator app."</p>
                    <div class="acts">
                        <button class="ghost" on:click=move |_| close()>"Later"</button>
                        <a class="btn" href=format!("#/{g}/rescue")>"Make a new rescue key"</a>
                    </div>
                </div>
            </crate::common::Modal> } }}
        </Fade>
    }
}

/// Anti Nuke "Rule coverage": per action, whether the bot watches it, at which limit, and who is exempt.
#[component]
pub fn NukeCoverage(guild: String) -> impl IntoView {
    let (data, msg) = (RwSignal::new(Value::Null), Msg::default());
    spawn_local(async move {
        let r = api(
            "GET",
            &format!("/api/guilds/{guild}/antinuke/coverage"),
            None,
        )
        .await;
        if data.is_disposed() {
            return;
        }
        match r {
            Ok(v) => data.set(v),
            Err(e) => msg.err(e),
        }
    });
    let rows = move || {
        data.with(|d| d["rows"].as_array().cloned().unwrap_or_default()).into_iter().map(|r| {
            let (cls, state, sub) = match r["state"].as_str() {
                Some("on") => ("chip green", "On", ""),
                Some("opt_in") => ("chip orange", "Opt-in", "not set up"),
                _ => ("chip", "Off", ""),
            };
            let limit = match (r["per_minute"].as_u64(), r["per_hour"].as_u64()) {
                (Some(m), Some(h)) => format!("{m}/min, {h}/hour"),
                _ => "-".into(),
            };
            let heat = r["heat"].as_u64().map(|h| view! { <br /><small class="muted">{format!("{h}% heat")}</small> });
            let permits: Vec<String> = r["permits"].as_array().into_iter().flatten().map(s).collect();
            let note = s(&r["note"]);
            view! { <tr>
                <td><b>{s(&r["label"])}</b>{(!note.is_empty()).then(|| view! { <br /><small class="muted">{note}</small> })}</td>
                <td data-label="State"><span class=cls>{state}</span>{(!sub.is_empty()).then(|| view! { <br /><small class="muted">{sub}</small> })}</td><td data-label="Limit">{limit}{heat}</td>
                <td data-label="Undone">{match r["undo"].as_str() { Some("yes") => "Yes", Some("backup") => "From backup", _ => "No" }}</td>
                <td data-label="Exempt permits">{if permits.is_empty() { "None".to_string() } else { permits.join(", ") }}</td>
            </tr> }
        }).collect_view()
    };
    view! {
        <div class="card scroll">
            <h3>"Rule coverage"</h3>
            <p class="muted">"The limits anti-nuke counts with the saved settings. The Owner, Extra Owners and Trusted Admins are always exempt; the permits listed are exempt from the count too. A member counts only their highest permit."</p>
            <p class="muted">"Dangerous permissions (a role, a member's role, a channel permission or an added bot) are always guarded, also with Anti Nuke off: only the Owner, Extra Owners and Trusted Admins may give them. No permit or bot is exempt."</p>
            <table class="data">
                <thead><tr><th>"Action"</th><th>"State"</th><th>"Limit"</th><th>"Undone"</th><th>"Exempt permits"</th></tr></thead>
                <tbody>{rows}</tbody>
            </table>
            <Toast msg />
        </div>
    }
}

/// Owner-only "delete all stored data" for the server, confirmed by typing the server's name.
#[component]
pub fn PurgeData(guild: String) -> impl IntoView {
    let guilds = expect_context::<ReadSignal<Vec<Value>>>();
    let gid = StoredValue::new(guild);
    let name = Memo::new(move |_| {
        guilds
            .get()
            .iter()
            .find(|x| x["id"] == gid.get_value().as_str())
            .map(|x| s(&x["name"]))
            .unwrap_or_default()
    });
    let (open, typed) = (RwSignal::new(false), RwSignal::new(String::new()));
    let (msg, need) = (Msg::default(), step_up());
    let busy = RwSignal::new(false);
    let matches = move || !typed.get().trim().is_empty() && typed.get().trim() == name.get().trim();
    let purge = move |_| {
        let (g, n) = (gid.get_value(), typed.get_untracked());
        open.set(false);
        // The dialog's button is gone once it closes, so a 2FA code resumes this delete itself.
        run_resumable(
            move || {
                let (g, n) = (g.clone(), n.clone());
                guard(busy, async move {
                    api(
                        "POST",
                        &format!("/api/guilds/{g}/purge"),
                        Some(json!({ "name": n })),
                    )
                    .await
                })
            },
            msg,
            need,
            move |_| {
                typed.set(String::new());
                busy.set(true);
                msg.ok("All stored data for this server was deleted. Brim now runs on default settings.");
                // The page and the menu still hold the deleted settings.
                // replay: none, it loads the app again after a delete
                set_timeout(
                    || {
                        let _ = web_sys::window().map(|w| w.location().reload());
                    },
                    std::time::Duration::from_secs(5),
                );
            },
        );
    };
    view! {
        <div class="card">
            <h3>"Delete server data"</h3>
            <p class="muted">"Deletes everything Brim stores for this server: settings, cases, logs, backups, tickets and permits. This cannot be undone. It waits while a lock, panic mode or a quarantine runs, because their saved roles and overwrites are deleted too. Data is also deleted automatically 30 days after Brim is removed."</p>
            <button class="danger" disabled=move || busy.get() on:click=move |_| open.set(true)>{busy_label(move || busy.get(), "Delete all data")}</button>
        </div>
        <Fade when=open>
            <crate::common::Modal label="Delete server data" close=Callback::new(move |_| { open.set(false) })><div class="card">
                <p>"Type the server name "<b>{name}</b>" to delete all of its stored data."</p>
                <input aria-label="server name" autocomplete="off" prop:value=typed on:input=move |e| typed.set(event_target_value(&e)) />
                <div class="row"><button class="ghost" on:click=move |_| open.set(false)>"Cancel"</button><button class="danger" disabled=move || !matches() || busy.get() on:click=purge>{busy_label(move || busy.get(), "Delete")}</button></div>
            </div></crate::common::Modal>
        </Fade>
        <Toast msg />
    }
}

/// "Lost control over Brim in a server?": takes Brim's Owner level with the rescue key and
/// its authenticator's 6-digit code. Works from the Servers page, from any account, also one that
/// is not in the server: the answer then holds a one-use invite.
#[component]
pub fn LostControl() -> impl IntoView {
    let (open, guild, secret, code) = (
        RwSignal::new(false),
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
    );
    let (msg, need) = (Msg::default(), step_up());
    let invite = RwSignal::new(None::<(String, String)>);
    let busy = RwSignal::new(false);
    let claim = move |_| {
        let g = guild.get_untracked().trim().to_string();
        let body = json!({"guild_id": g, "key": secret.get_untracked().trim(), "code": code.get_untracked().trim()});
        run_act(
            guard(busy, async move {
                api("POST", "/api/rescue/claim", Some(body)).await
            }),
            msg,
            need,
            // Opens the server at once (owner decision 11-18); the reload loads the server list with it.
            // Not a member yet: the invite first, the server one click later.
            move |v| {
                let id = g.parse::<i64>().map_or(g.clone(), |n| n.to_string());
                if let Some(link) = v["invite"].as_str() {
                    return invite.set(Some((link.to_string(), id)));
                }
                let l = web_sys::window().unwrap().location();
                let _ = l.set_hash(&format!("/{id}"));
                l.reload().ok();
            },
        );
    };
    view! {
        <button class="link" class:on=open aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|o| *o = !*o)>"Lost control over Brim in a server?"</button>
        <Show when=move || open.get()>
            <div class="card">
                <h2>"Rescue process"</h2>
                <p class="muted">"You have lost access to your owner account. Sign in with any account, also a new one, and enter the server ID, its rescue key and the 6-digit code from the authenticator you scanned with it. That account then holds Brim's Owner level in the server; Discord ownership does not change."</p>
                <div class="row"><input placeholder="Server ID" aria-label="server ID" spellcheck="false" autocapitalize="none" prop:value=guild on:input=move |e| guild.set(event_target_value(&e)) /><input placeholder="Rescue key" aria-label="rescue key" autocomplete="off" spellcheck="false" autocapitalize="none" prop:value=secret on:input=move |e| secret.set(event_target_value(&e)) /><input placeholder="6-digit code" aria-label="6-digit code" autocomplete="one-time-code" inputmode="numeric" prop:value=code on:input=move |e| code.set(event_target_value(&e)) /><button disabled=move || busy.get() on:click=claim>{busy_label(move || busy.get(), "Confirm")}</button></div>
                <Toast msg />
                {move || invite.get().map(|(link, id)| view! {
                    <p>"Done. This account is not in the server yet: join it with this one-use invite (valid 24 hours), then open the server."</p>
                    <div class="row"><a class="btn" href=link target="_blank" rel="noopener">"Join the server"</a>
                        <button class="ghost" on:click=move |_| { let l = web_sys::window().unwrap().location(); let _ = l.set_hash(&format!("/{id}")); l.reload().ok(); }>"Open the server"</button></div>
                })}
            </div>
        </Show>
    }
}

/// Logging page: Brim and Discord tabs, each with essential and customize sub-tabs.
#[component]
pub fn Logging(
    guild: String,
    #[prop(into)] tab: Signal<String>,
    #[prop(into)] sub: Signal<String>,
) -> impl IntoView {
    // The address picks the tabs; the page stays while they switch (a new page lost the setup button until it loaded again).
    // Any other tab, also the old `logging/tommybot/...` links from before the rename, opens Brim's.
    let tab = Memo::new(move |_| {
        if tab.get() == "discord" {
            "discord"
        } else {
            "brim"
        }
    });
    let sub = Memo::new(move |_| {
        if sub.get() == "customize" {
            "customize"
        } else {
            "essential"
        }
    });
    let (msg, need) = (Msg::default(), step_up());
    // Bumped after a setup so the form below reloads the config the setup changed.
    // A setup rebuilds the form from the server: edits not saved yet would be lost.
    let dirty = RwSignal::new(false);
    let fresh = RwSignal::new(0u32);
    let g = guild.clone();
    let busy = RwSignal::new(false);
    // Optional: private "Logs" and "Staff" categories with a channel per log type that has none yet.
    let setup = move |_| {
        let g = g.clone();
        let call = guard(busy, async move {
            let all: Vec<&str> = OPTIONAL_LOGS.iter().map(|(n, _)| *n).collect();
            crate::common::post_fresh(
                &g,
                &format!("/api/guilds/{g}/logging/setup"),
                json!({"logs": all}),
            )
            .await
        });
        run_act(
            or_read(call, msg, move || {
                // Not over edits typed while it ran.
                if dirty.try_get_untracked() == Some(false) {
                    fresh.update(|n| *n += 1)
                }
            }),
            msg,
            need,
            move |_| {
                msg.ok("Done");
                fresh.update(|n| *n += 1)
            },
        );
    };
    // The button hides while every log type already has a channel: the setup would make nothing.
    // None: not known yet, and the page waits: the button came after the page showed and moved it down.
    let todo = RwSignal::new(None::<bool>);
    // Bumped after a save, which can give the last log type its channel.
    let saved = RwSignal::new(0u32);
    let g3 = guild.clone();
    Effect::new(move |_| {
        fresh.track();
        saved.track();
        let g = g3.clone();
        spawn_local(async move {
            let t = api("GET", &format!("/api/guilds/{g}/logging/setup"), None).await;
            todo.try_set(Some(t.is_ok_and(|t| t["todo"] == true)));
        });
    });
    view! {
        {move || todo.with(Option::is_none).then(|| view! { <p class="loading wait-below"><Working /></p> })}
        <div class="row"><Show when=move || todo.get() == Some(true)><button disabled=move || dirty.get() || busy.get() on:click=setup.clone()>{busy_label(move || busy.get(), "Create a channel per log type")}</button><Show when=move || dirty.get()><span class="chip orange">"Save your changes first"</span></Show></Show><Toast msg /></div>
        // Each row's links keep the other row's tab, so a row is built again only when the other row switches.
        {let g = guild.clone(); move || { let sub = sub.get(); view! { <PageTabs tabs=vec![Tab::link("brim", "brim", format!("#/{g}/logging/brim/{sub}")), Tab::link("discord", "discord", format!("#/{g}/logging/discord/{sub}"))] active=Signal::derive(move || tab.get().to_string()) /> } }}
        {let g = guild.clone(); move || { let tab = tab.get(); view! { <PageTabs tabs=vec![Tab::link("essential", "essential", format!("#/{g}/logging/{tab}/essential")), Tab::link("customize", "customize", format!("#/{g}/logging/{tab}/customize"))] active=Signal::derive(move || sub.get().to_string()) /> } }}
        {move || { fresh.track(); let (g, tab, sub) = (guild.clone(), tab.get(), sub.get()); view! {
            {(tab == "brim" && sub != "customize").then(|| view! { <RouteNote guild=g.clone() /> })}
            <Section guild=g name="logging".to_string() part=format!("{tab}_{sub}") dirty on_save=Callback::new(move |_| saved.update(|n| *n += 1)) />
        } }}
    }
}

/// Note under Brim logs listing the types that have their own channel.
#[component]
fn RouteNote(guild: String) -> impl IntoView {
    let (moved, failed) = (RwSignal::new(None::<Vec<String>>), RwSignal::new(None::<String>));
    spawn_local(async move {
        let v = match api("GET", &format!("/api/guilds/{guild}/config"), None).await {
            Ok(v) => v,
            Err(e) => return failed.set(Some(e)),
        };
        let routes = v["config"]["logging"]["routes"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            let mut names: Vec<String> = routes
                .iter()
                .filter(|(k, r)| *k != "mod_command" && !r.is_null())
                .map(|(k, _)| k.replace('_', " "))
                .collect();
        names.sort();
        moved.set(Some(names));
    });
    view! {
        {move || failed.get().map(|e| view! { <p class="err">{format!("Brim could not read which log types have their own channel. Reload the page: {e}")}</p> })}
        {move || moved.get().filter(|n| !n.is_empty()).map(|n| view! { <details class="card" open=true><summary class="info">"Note"<crate::common::FoldArrow /></summary>
            <p>"These log types have their own channel, so they skip the Brim logs channel:"</p>
            <div class="chips">{n.into_iter().map(|t| view! { <span class="chip blue">{t}</span> }).collect_view()}</div>
            <p class="muted">"Everything else, except mod logs, still lands in the Brim logs channel."</p></details> })}
    }
}

/// Golden channel: one click makes the honeypot channel and turns it on, then the settings form.
#[component]
pub fn Catch(guild: String) -> impl IntoView {
    let (msg, need) = (Msg::default(), step_up());
    // Bumped after a setup so the form below reloads the config the setup changed.
    // A setup rebuilds the form from the server: edits not saved yet would be lost.
    let dirty = RwSignal::new(false);
    let fresh = RwSignal::new(0u32);
    let g = guild.clone();
    let busy = RwSignal::new(false);
    let setup = move |_| {
        let sure = "This creates #golden-channel at the top of the server and turns the golden channel on: anyone who writes there gets the action below, except the Owner, Extra Owners, Trusted Admins, whitelisted members and bots. Continue?";
        if !web_sys::window()
            .unwrap()
            .confirm_with_message(sure)
            .unwrap_or(false)
        {
            return;
        }
        let g = g.clone();
        let call = guard(busy, async move {
            crate::common::post_fresh(&g, &format!("/api/guilds/{g}/catch/setup"), json!({}))
                .await
        });
        run_act(
            or_read(call, msg, move || {
                // Not over edits typed while it ran.
                if dirty.try_get_untracked() == Some(false) {
                    fresh.update(|n| *n += 1)
                }
            }),
            msg,
            need,
            move |_| {
                msg.ok("Done");
                fresh.update(|n| *n += 1)
            },
        );
    };
    // The setup button hides once the golden channel is set and still exists in Discord. None: not
    // known yet, and the page waits: the button came after the page showed and moved it down.
    let set_up = RwSignal::new(None::<bool>);
    // Bumped after a save, which can pick the channel by hand.
    let saved = RwSignal::new(0u32);
    let g3 = guild.clone();
    Effect::new(move |_| {
        fresh.track();
        saved.track();
        let g = g3.clone();
        spawn_local(async move {
            let (c, d) = config_and_discord(&g).await;
            let done = match (c, d) {
                (Ok(c), Ok(d)) => c["config"]["catch"]["channel"].as_str().is_some_and(|id| {
                    crate::form::items(&d, "channels")
                        .iter()
                        .any(|(i, _)| i == id)
                }),
                // Not known: no setup is offered for what may be there already.
                _ => true,
            };
            set_up.try_set(Some(done));
        });
    });
    // Members caught in this server; a dash until it loads, so the row keeps its size.
    let caught = RwSignal::new("-".to_string());
    let g4 = guild.clone();
    spawn_local(async move {
        if let Ok(v) = api("GET", &format!("/api/guilds/{g4}/catch/count"), None).await {
            caught.try_set(v["count"].to_string());
        }
    });
    view! {
        {move || set_up.with(Option::is_none).then(|| view! { <p class="loading wait-below"><Working /></p> })}
        <div class="row">{move || view! { <Stat label="Caught" value=caught.get() copy=false /> }}<Show when=move || set_up.get() == Some(false)><button disabled=move || dirty.get() || busy.get() on:click=setup.clone()>{busy_label(move || busy.get(), "Set up channel")}</button><Show when=move || dirty.get()><span class="chip orange">"Save your changes first"</span></Show></Show><Toast msg /></div>
        {move || { fresh.track(); view! { <Section guild=guild.clone() name="catch".to_string() dirty on_save=Callback::new(move |_| saved.update(|n| *n += 1)) /> } }}
    }
}

/// The config and the channels and roles of a server, read at the same time.
async fn config_and_discord(g: &str) -> (Result<Value, String>, Result<Value, String>) {
    let (config, discord) = (format!("/api/guilds/{g}/config"), format!("/api/guilds/{g}/discord"));
    let discord = crate::common::start(async move { api("GET", &discord, None).await });
    (api("GET", &config, None).await, discord.await)
}

/// Tickets settings with a one-click setup that creates the category and the ticket log.
#[component]
pub fn Tickets(guild: String, #[prop(into)] tab: Signal<String>) -> impl IntoView {
    let (msg, need) = (Msg::default(), step_up());
    // Bumped after a setup so the form below reloads the config the setup changed.
    // A setup rebuilds the form from the server: edits not saved yet would be lost.
    let dirty = RwSignal::new(false);
    let fresh = RwSignal::new(0u32);
    // Bumped after a save, so Panels lists the saved panels.
    let saved = RwSignal::new(0u32);
    let (g, g2) = (guild.clone(), guild.clone());
    let busy = RwSignal::new(false);
    let setup = move |_| {
        let g = g.clone();
        let call = guard(busy, async move {
            crate::common::post_fresh(&g, &format!("/api/guilds/{g}/tickets/setup"), json!({}))
                .await
        });
        run_act(
            or_read(call, msg, move || {
                // Not over edits typed while it ran.
                if dirty.try_get_untracked() == Some(false) {
                    fresh.update(|n| *n += 1)
                }
            }),
            msg,
            need,
            move |_| {
                msg.ok("Done");
                fresh.update(|n| *n += 1)
            },
        );
    };
    // The setup button hides once the ticket category and log channel are set and still exist in Discord.
    // None: not known yet, and the page waits: the button came after the page showed and moved it down.
    let set_up = RwSignal::new(None::<bool>);
    let g3 = guild.clone();
    Effect::new(move |_| {
        fresh.track();
        saved.track();
        let g = g3.clone();
        spawn_local(async move {
            let (c, d) = config_and_discord(&g).await;
            let done = match (c, d) {
                (Ok(c), Ok(d)) => ["category", "log_channel"].iter().all(|k| {
                    let key = if *k == "category" {
                        "categories"
                    } else {
                        "channels"
                    };
                    c["config"]["tickets"][k]
                        .as_str()
                        .is_some_and(|id| crate::form::items(&d, key).iter().any(|(i, _)| i == id))
                }),
                // Not known: no setup is offered for what may be there already.
                _ => true,
            };
            set_up.try_set(Some(done));
        });
    });
    // The parts stay mounted and are only hidden; the address picks the open one (the hub's cards link to them).
    let tab = Memo::new(move |_| {
        tab.with(|t| {
            if ["publish", "cases", "stats"].contains(&t.as_str()) {
                t.clone()
            } else {
                "settings".into()
            }
        })
    });
    let tabs: [(&str, &str); 4] = [
        ("settings", "Settings"),
        ("publish", "Panels"),
        ("cases", "All tickets"),
        ("stats", "Stats"),
    ];
    let g4 = guild.clone();
    let not = move |k: &'static str| move || tab.with(|t| t != k);
    view! {
        <PageTabs tabs=tabs.map(|(k, t)| Tab::link(k, t, if k == "settings" { format!("#/{g4}/tickets") } else { format!("#/{g4}/tickets/{k}") })).to_vec() active=tab />
        <div class:hide=not("settings")>
        {move || set_up.with(Option::is_none).then(|| view! { <p class="loading wait-below"><Working /></p> })}
        <div class="row"><Show when=move || set_up.get() == Some(false)><button disabled=move || dirty.get() || busy.get() on:click=setup.clone()>{busy_label(move || busy.get(), "Set up the ticket category and log")}</button><Show when=move || dirty.get()><span class="chip orange">"Save your changes first"</span></Show></Show><Toast msg /></div>
        {move || { fresh.track(); view! { <Section guild=guild.clone() name="tickets".to_string() dirty on_save=Callback::new(move |_| saved.update(|n| *n += 1)) /> } }}
        </div>
        <div class:hide=not("publish")>
        <crate::tickets::Publish guild=g2.clone() saved />
        </div>
        <div class:hide=not("cases")>
        <crate::tickets::Cases guild=g2.clone() open=Signal::derive(move || tab.get() == "cases") />
        </div>
        <div class:hide=not("stats")>
        <crate::tickets::Stats guild=g2 open=Signal::derive(move || tab.get() == "stats") />
        </div>
    }
}

/// Above this many lines, an Overview row folds its list.
const FOLD: usize = 5;

/// A row's list of `n` lines of one kind: shown as it is up to [`FOLD`] lines, else in the folded
/// part, closed by default. `opened` keeps it open while the row is drawn again.
fn fold(
    opened: RwSignal<std::collections::HashSet<String>>,
    key: String,
    n: usize,
    kind: &'static str,
    list: AnyView,
) -> AnyView {
    if n <= FOLD {
        return list;
    }
    let k = key.clone();
    let open = Memo::new(move |_| opened.with(|o| o.contains(&k)));
    view! {
        <details class="more lines" prop:open=open on:toggle=move |e| {
            let now = event_target::<web_sys::HtmlElement>(&e).has_attribute("open");
            opened.update(|o| { if now { o.insert(key.clone()); } else { o.remove(&key); } });
        }>
            <summary>{move || format!("{} {n} {kind}s", if open.get() { "Hide" } else { "Show" })}<crate::common::FoldArrow /></summary>
            {list}
        </details>
    }
    .into_any()
}
