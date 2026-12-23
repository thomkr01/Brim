//! The setup wizard: a first screen that offers a 1-click setup or four short steps, the Auto
//! Setup run, the result and the rescue key. It shows one thing on each screen, without the side
//! menu. The choices are a draft until the setup runs: Auto Setup runs first (it uses the member
//! role and the log channels, so those are saved before it), then every changed setting is saved.
use crate::common::*;
use crate::form::{get_path, set_path, Field, Saved};
use crate::modules;
use crate::pages::OPTIONAL_LOGS;
use crate::security_step::{is_on, off_module, turn_off, turn_on, unset, what, ROWS};
use crate::wizard::fill;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Map, Value};

/// The screens in their order; the number is what the browser keeps to resume.
const CHOICE: usize = 0;
const FIRST: usize = 1;
const LAST_STEP: usize = 4;
const RUN: usize = 5;
const DONE: usize = 6;
const RESCUE: usize = 7;

const QUESTIONS: [&str; 4] = [
    "Who can join?",
    "What if staff go rogue?",
    "What gets posted?",
    "Anything else?",
];

/// The parts of the last step, off until picked: (section, name, icon, sentence).
const EXTRAS: [(&str, &str, &str, &str); 4] = [
    (
        "tickets",
        "Tickets",
        "ticket",
        "Members message Brim. Staff answer.",
    ),
    (
        "voice",
        "Temporary voice",
        "channel_voice",
        "Members get their own voice channel.",
    ),
    (
        "greetings",
        "Greetings",
        "welcome",
        "Brim welcomes new members.",
    ),
    (
        "sticky_roles",
        "Sticky roles",
        "role",
        "Returning members keep their roles.",
    ),
];

/// The optional settings of each step, under the card they belong to: (card, fields as
/// (section, field of the schema)).
type Group = (&'static str, &'static [(&'static str, &'static str)]);
const ADVANCED: [&[Group]; 4] = [
    &[
        (
            "Verification",
            &[
                ("lockdown", "main_roles"),
                ("verification", "mode"),
                ("verification", "time_limit_ms"),
                ("verification", "on_fail"),
            ],
        ),
        ("Join Gate", &[("joingate", "min_age_override_ms")]),
        ("Join Raid", &[("joinraid", "count")]),
    ],
    &[
        ("Anti Nuke", &[("misc", "enforce_permits")]),
        (
            "Panic mode",
            &[("panic", "executors"), ("panic", "duration_secs")],
        ),
        ("Backups", &[("backups", "interval_hours")]),
    ],
    &[(
        "Logs",
        &[("logging", "fallback"), ("logging", "routes.mod_command")],
    )],
    &[("Tickets", &[("tickets", "ping_roles")])],
];

/// Saved before Auto Setup runs, because it reads them: verification must be on for it to open the
/// channels to verified members only.
const BEFORE_RUN: [&str; 3] = ["lockdown", "logging", "verification"];

/// Puts verification's switch back to `before` (the section as saved, before the setup turned it
/// on) after a run that did not start or did not finish: without its channel new members could not
/// pass it.
async fn verification_back(guild: String, before: Value) -> Result<Value, String> {
    let now = api("GET", &format!("/api/guilds/{guild}/config"), None).await?;
    let mut value = config_of(&now)["verification"].clone();
    if !value.is_object() || value["enabled"] == before["enabled"] {
        return Ok(now);
    }
    match (before.get("enabled"), value.as_object_mut()) {
        (Some(was), _) => value["enabled"] = was.clone(),
        (None, Some(o)) => {
            o.remove("enabled");
        }
        _ => {}
    }
    let body = json!({"expected_version": now["version"], "value": value});
    let path = format!("/api/guilds/{guild}/config/verification");
    api("PUT", &path, Some(body)).await
}

/// How long after its start a run is still this visit's: its settings are saved when it ends.
const RUN_AGE_MS: f64 = 3_600_000.0;

/// Every place where `b` differs from `a`, as (dot path, value of `b`). Objects are compared key
/// by key, everything else as a whole.
fn changes(a: &Value, b: &Value) -> Vec<(String, Value)> {
    fn walk(at: &str, a: &Value, b: &Value, out: &mut Vec<(String, Value)>) {
        if a == b {
            return;
        }
        let empty = Map::new();
        match b.as_object() {
            Some(b) if a.is_object() || a.is_null() => {
                for (k, v) in b {
                    let p = if at.is_empty() {
                        k.clone()
                    } else {
                        format!("{at}.{k}")
                    };
                    walk(&p, a.get(k).unwrap_or(&Value::Null), v, out);
                }
                for k in a.as_object().unwrap_or(&empty).keys() {
                    if !b.contains_key(k) {
                        out.push((format!("{at}.{k}"), Value::Null));
                    }
                }
            }
            _ => out.push((at.to_string(), b.clone())),
        }
    }
    let mut out = vec![];
    walk("", a, b, &mut out);
    out
}

/// Brim greets in Discord's System Messages channel (`dc`, the server as Discord has it), where
/// Discord's own join line would greet too.
fn greets_in_system(c: &Value, dc: &Value) -> bool {
    let system = dc["system_channel"].as_str();
    let picked = c["greetings"]["channel"].as_str().filter(|x| !x.is_empty());
    is_on(c, "greetings") && system.is_some() && picked.is_none_or(|x| Some(x) == system)
}

/// What starts with the Community module when the setup turns it on (`saved` to `draft`) and has no
/// card here, as one sentence. The parts with a card show it on the card.
fn also_starts(saved: &Value, draft: &Value) -> String {
    let off = |c: &Value| c["modules"]["community"] == json!(false);
    if !off(saved) || off(draft) {
        return String::new();
    }
    let on = |sec: &str| draft[sec]["enabled"] == json!(true);
    let more = match (on("giveaways"), on("reaction_roles")) {
        (true, true) => "Forms, Giveaways and Reaction Roles start",
        (true, false) => "Forms and Giveaways start",
        (false, true) => "Forms and Reaction Roles start",
        (false, false) => "Forms start",
    };
    format!(" {more} too, because the Community module is turned on again.")
}

/// The Advanced settings the person changed, with the picked value, for a part that ends up on. The
/// Overview then counts each one as kept.
fn chosen(saved: &Value, draft: &Value) -> Map<String, Value> {
    let set = changes(saved, draft);
    ADVANCED
        .iter()
        .flat_map(|step| step.iter())
        .flat_map(|(_, fields)| fields.iter())
        .filter(|(sec, _)| off_module(draft, sec).is_none() && is_on(draft, sec))
        .filter_map(|(sec, path)| {
            let key = format!("{sec}.{path}");
            let at = set.iter().find(|(p, _)| *p == key)?;
            Some((key, at.1.clone()))
        })
        .collect()
}

/// The draft a new visit starts with, and what 1-click saves: every protection and every
/// recommended value that has no saved value.
fn recommended(saved: &Value, can: impl Fn(&str) -> bool) -> Value {
    let mut c = saved.clone();
    // Auto Setup turns the Protection module on (and Logging, once it made the log channels); another module turned off stays off, with its parts.
    if can("modules") && c["modules"]["protection"] == json!(false) {
        c["modules"]["protection"] = json!(true);
    }
    for (sec, ..) in ROWS {
        // Never saved, or on: a part turned off stays as it is.
        if can(sec) && off_module(&c, sec).is_none() && (unset(&c, sec) || is_on(&c, sec)) {
            fill(&mut c, sec);
        }
    }
    if can("catch") && get_path(&c, "catch.enabled").is_null() {
        set_path(&mut c, "catch.enabled", json!(true));
    }
    if can("misc") {
        fill(&mut c, "misc");
    }
    c
}

/// A finished setup acts: a part that ends up on leaves its test mode, so "is protected" is true.
/// The test mode of the Golden channel and Join Raid is their action Log; it goes back to the default.
fn end_test_mode(c: &mut Value, can: impl Fn(&str) -> bool) {
    for sec in ["automod", "joingate"] {
        if can(sec) && is_on(c, sec) && c[sec]["test_mode"] == json!(true) {
            c[sec]["test_mode"] = json!(false);
        }
    }
    for (sec, default) in [("catch", "Softban"), ("joinraid", "Ban")] {
        if can(sec) && is_on(c, sec) && c[sec]["action"] == "Log" {
            c[sec]["action"] = json!(default);
        }
    }
}

/// The level a part needs, from the config answer, and whether `rank` has it.
pub(crate) fn may(bars: &Value, rank: u8, sec: &str) -> bool {
    let need = match bars[sec]["level"].as_str().unwrap_or("editor") {
        "owner" => 4,
        "admin" => 3,
        "viewer" => 1,
        _ => 2,
    };
    rank >= need
}

fn config_of(v: &Value) -> Value {
    match v["config"].is_object() {
        true => v["config"].clone(),
        false => json!({}),
    }
}

fn busy_state(run: &Value) -> bool {
    matches!(run["state"].as_str(), Some("running" | "waiting"))
}

fn stars() -> impl IntoView {
    view! {
        <span class="sky-star s1" aria-hidden="true">{crate::icons::icon("star_four")}</span>
        <span class="sky-star s2" aria-hidden="true">{crate::icons::icon("star_four_hollow")}</span>
        <span class="sky-star s3" aria-hidden="true">{crate::icons::icon("star_four_hollow")}</span>
        <span class="sky-star s4" aria-hidden="true">{crate::icons::icon("star_four")}</span>
    }
}

fn hero(pose: Brim) -> impl IntoView {
    view! { <div class="setup-sky">{stars()}<Pose pose=pose class="pose-setup" /></div> }
}

/// A card that is clicked on and off.
#[component]
fn PickCard(
    name: &'static str,
    icon: &'static str,
    #[prop(into)] text: Signal<String>,
    #[prop(into)] picked: Signal<bool>,
    /// Why it cannot be changed, or nothing.
    #[prop(into)]
    locked: Signal<Option<String>>,
    flip: Callback<bool>,
) -> impl IntoView {
    view! {
        <button type="button" class="pickcard" aria-pressed=move || picked.get().to_string() disabled=move || locked.get().is_some()
            on:click=move |_| flip.run(!picked.get_untracked())>
            <span class="pickmark" aria-hidden="true"></span>
            <span class="pickicon">{crate::icons::icon(icon)}</span>
            <b>{name}</b>
            <span class="muted">{move || locked.get().unwrap_or_else(|| text.get())}</span>
        </button>
    }
}

#[component]
pub fn Wizard(guild: String) -> impl IntoView {
    let key = format!("{SETUP_DRAFT}{guild}");
    let kept: Value = web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(&key).ok().flatten())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let screen = RwSignal::new((kept["screen"].as_u64().unwrap_or(0) as usize).min(RESCUE));
    let (val, orig) = (RwSignal::new(json!({})), RwSignal::new(json!({})));
    let (bars, mine) = (RwSignal::new(Value::Null), RwSignal::new(4u8));
    let (dc, fields) = (RwSignal::new(json!({})), RwSignal::new(Value::Null));
    let (loaded, failed) = (RwSignal::new(false), RwSignal::new(false));
    // Discord's own settings weaker than Brim's (None until read), and whether the setup sets them.
    let (weaker, set_discord) = (
        RwSignal::new(None::<Vec<String>>),
        RwSignal::new(kept["discord"].as_bool().unwrap_or(true)),
    );
    // Auto Setup's extras, from the Advanced parts.
    let (admin_chat, owner_chat) = (
        RwSignal::new(kept["admin"].as_bool().unwrap_or(false)),
        RwSignal::new(kept["owner"].as_bool().unwrap_or(false)),
    );
    let staff_chat = RwSignal::new(kept["staff"].as_bool().unwrap_or(true));
    let picks = RwSignal::new(
        kept["picks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(String::from))
            .collect::<Vec<_>>(),
    );
    // The member role's name, for a role Auto Setup makes or renames.
    let member_name = RwSignal::new(kept["name"].as_str().unwrap_or_default().to_string());
    let run = RwSignal::new(Value::Null);
    // Verification as it was, while a setup that turned it on has not finished; null otherwise.
    let turned = RwSignal::new(kept["turned"].clone());
    // When this browser started a run whose settings are not saved yet (0: none).
    let started = RwSignal::new(kept["started"].as_f64().unwrap_or(0.0));
    let fresh = move || js_sys::Date::now() - started.get_untracked() < RUN_AGE_MS;
    // Discord's own settings have been read (or could not be), so the save knows what to set.
    let weaker_read = RwSignal::new(false);
    // What the save after the run could not do.
    let problems = RwSignal::new(Vec::<String>::new());
    let applying = RwSignal::new(false);
    // Auto Setup is being started: the button waits, so a second press starts nothing.
    let starting = RwSignal::new(false);
    let pending = move || starting.get() || applying.get();
    let (msg, need) = (Msg::default(), step_up());
    let side = use_context::<modules::Cfg>();
    let access = expect_context::<Access>();
    provide_context(Saved(orig));

    let g = guild.clone();
    let restore = kept["set"].clone();
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{g}/config"), None).await {
            Ok(v) if !val.is_disposed() => {
                bars.set(v["bars"].clone());
                mine.set(match v["level"].as_str() {
                    Some("viewer") => 1,
                    Some("editor") => 2,
                    Some("admin") => 3,
                    _ => 4,
                });
                let c = config_of(&v);
                let level = mine.get_untracked();
                let mut draft = recommended(&c, |sec| may(&v["bars"], level, sec));
                // The choices of an unfinished visit: each one only while the setting it was made
                // on is still what it was (a run in progress changes some itself).
                let running = fresh();
                for e in restore.as_array().into_iter().flatten() {
                    if let Some(p) = e[0].as_str() {
                        if running || get_path(&c, p) == e[2] {
                            set_path(&mut draft, p, e[1].clone());
                        }
                    }
                }
                // A run that goes on now (another browser started it) keeps its screen.
                if !running && !run.with_untracked(busy_state) && screen.get_untracked() == RUN {
                    screen.set(CHOICE);
                }
                // The names first, so a set role or channel never shows as not found, and the
                // first screen knows which way to suggest.
                if let Ok(d) = api("GET", &format!("/api/guilds/{g}/discord"), None).await {
                    dc.try_set(d);
                }
                orig.set(c);
                val.set(draft);
                loaded.set(true);
            }
            Ok(_) => return,
            Err(e) => {
                if !failed.is_disposed() {
                    failed.set(true);
                    msg.err(format!(
                        "The settings could not be loaded. Reload the page to try again: {e}"
                    ));
                }
                return;
            }
        }
        if let Ok(s) = api("GET", &format!("/api/guilds/{g}/schema"), None).await {
            fields.try_set(s);
        }
        if let Ok(v) = api(
            "GET",
            &format!("/api/guilds/{g}/wizard/discord-settings"),
            None,
        )
        .await
        {
            weaker.try_set(Some(
                v["weaker"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect(),
            ));
        }
        weaker_read.try_set(true);
    });

    // The browser keeps the choices until the setup has saved them.
    Effect::new(move |_| {
        let now = screen.get();
        // Only what differs from the recommended draft was chosen here; each with the saved value
        // it was chosen over.
        let set: Vec<Value> = val.with(|v| {
            orig.with(|o| {
                let level = mine.get_untracked();
                let start = bars.with_untracked(|b| recommended(o, |sec| may(b, level, sec)));
                changes(&start, v)
                    .into_iter()
                    .map(|(p, x)| {
                        let was = get_path(o, &p);
                        json!([p, x, was])
                    })
                    .collect()
            })
        });
        let v = json!({"screen": now, "set": set, "started": started.get(), "discord": set_discord.get(), "admin": admin_chat.get(), "owner": owner_chat.get(), "staff": staff_chat.get(), "picks": picks.get(), "name": member_name.get(), "turned": turned.get()});
        if !loaded.get() {
            return;
        }
        if let Some(st) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = if now >= DONE {
                st.remove_item(&key)
            } else {
                st.set_item(&key, &v.to_string())
            };
        }
    });

    // Auto Setup's run, read every second while it runs (also one another tab started).
    let g = guild.clone();
    let load_run = move || {
        let g = g.clone();
        spawn_local(async move {
            if let Ok(v) = api("GET", &format!("/api/guilds/{g}/wizard/auto-setup"), None).await {
                if run.try_get_untracked().is_some_and(|was| was != v) {
                    run.set(v)
                }
            }
        })
    };
    load_run();
    let tick = {
        let load_run = load_run.clone();
        // replay: the run of the setup
        set_interval_with_handle(
            move || {
                if run.with_untracked(busy_state) {
                    load_run()
                }
            },
            std::time::Duration::from_secs(1),
        )
    };
    on_cleanup(move || {
        if let Ok(h) = tick {
            h.clear()
        }
    });
    Effect::new(move |_| {
        if run.with(busy_state) && screen.get_untracked() < RUN {
            screen.set(RUN)
        }
    });

    let g = guild.clone();
    Effect::new(move |_| {
        let ended = run.with(|v| matches!(v["state"].as_str(), Some("failed" | "stopped" | "cut")));
        if ended && loaded.get() && !turned.get_untracked().is_null() {
            let g = g.clone();
            run_change_resumable(
                move || verification_back(g.clone(), turned.get_untracked()),
                msg,
                need,
                move |_| turned.set(Value::Null),
            );
        }
    });

    let done = {
        let g = guild.clone();
        move || {
            screen.set(DONE);
            // Only Trusted Admins and up may mark the setup as done.
            if mine.get_untracked() < 3 {
                return;
            }
            let g = g.clone();
            spawn_local(async move {
                if let Err(e) = api("POST", &format!("/api/guilds/{g}/wizard/done"), None).await {
                    msg.err(format!("Setup could not be marked as done: {e}"))
                }
            })
        }
    };

    // Saves the draft's changes on top of what is stored now, so what Auto Setup wrote stays.
    // `only` limits it to the named sections.
    let store = {
        let g = guild.clone();
        move |only: Option<&'static [&'static str]>| {
            let g = g.clone();
            async move {
                let set = val.with_untracked(|v| orig.with_untracked(|o| changes(o, v)));
                let now = api("GET", &format!("/api/guilds/{g}/config"), None).await?;
                let base = config_of(&now);
                let mut next = base.clone();
                for (p, v) in &set {
                    set_path(&mut next, p, v.clone());
                }
                // The save after the run, not the one before it.
                if only.is_none() {
                    let level = mine.get_untracked();
                    bars.with_untracked(|b| end_test_mode(&mut next, |sec| may(b, level, sec)));
                }
                let mut last = json!({"version": now["version"]});
                let mut refused = vec![];
                let mut saved = base.clone();
                for (sec, value) in next.as_object().into_iter().flatten() {
                    if *value == base[sec.as_str()]
                        || only.is_some_and(|o| !o.contains(&sec.as_str()))
                    {
                        continue;
                    }
                    let body = json!({"expected_version": last["version"], "value": value});
                    match api("PUT", &format!("/api/guilds/{g}/config/{sec}"), Some(body)).await {
                        Ok(v) => {
                            if let Some(s) = side {
                                s.saved(v["version"].as_i64().unwrap_or(0), sec, value);
                            }
                            set_path(&mut saved, sec, value.clone());
                            last = v;
                        }
                        // The 2FA prompt: the whole save runs again after it.
                        Err(e) if e == "step_up_required" => return Err(e),
                        Err(e) => {
                            let name = ROWS
                                .iter()
                                .find(|r| r.0 == sec)
                                .map_or(sec.as_str(), |r| r.1);
                            refused.push(format!("{name}: {e}"));
                            // Someone else may have saved in between: go on from their version.
                            let now = api("GET", &format!("/api/guilds/{g}/config"), None).await?;
                            last = json!({"version": now["version"]});
                        }
                    }
                }
                let discord = only.is_none()
                    && set_discord.get_untracked()
                    && mine.get_untracked() >= 3
                    && weaker.get_untracked().is_some_and(|w| !w.is_empty());
                if discord {
                    let body = json!({"expected_version": last["version"]});
                    match api(
                        "POST",
                        &format!("/api/guilds/{g}/wizard/discord-settings"),
                        Some(body),
                    )
                    .await
                    {
                        Ok(_) => {}
                        Err(e) if e == "step_up_required" => return Err(e),
                        Err(e) => refused.push(format!("Discord's own server settings: {e}")),
                    }
                }
                // Always: it also turns Discord's own join line off where Brim greets.
                let picked = val.with_untracked(|v| orig.with_untracked(|o| chosen(o, v)));
                if only.is_none() && mine.get_untracked() >= 3 {
                    let body = json!({"chosen": picked});
                    match api("POST", &format!("/api/guilds/{g}/wizard/after"), Some(body)).await {
                        Ok(_) => {}
                        Err(e) if e == "step_up_required" => return Err(e),
                        Err(e) => refused.push(format!("Discord's own join line: {e}")),
                    }
                }
                Ok(json!({"refused": refused, "saved": saved}))
            }
        }
    };

    // After the run: save everything else, then show the result.
    let apply = {
        let (store, done) = (store.clone(), done.clone());
        move || {
            turned.set(Value::Null);
            if applying.get_untracked() {
                return;
            }
            let (store, done) = (store.clone(), done.clone());
            run_change_resumable(
                move || {
                    applying.try_set(true);
                    let f = store(None);
                    async move {
                        let r = f.await;
                        applying.try_set(false);
                        r
                    }
                },
                msg,
                need,
                move |v| {
                    let refused: Vec<String> = v["refused"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect();
                    // What is stored now; what was refused stays a change in the draft.
                    orig.set(v["saved"].clone());
                    started.set(0.0);
                    let all = refused.is_empty();
                    problems.set(refused);
                    if all {
                        val.set(v["saved"].clone());
                        done();
                    } else {
                        screen.set(RUN);
                    }
                },
            );
        }
    };
    // 4: only the browser that started the run saves when it ends; others watch.
    {
        let apply = apply.clone();
        Effect::new(move |_| {
            if screen.get() == RUN
                && loaded.get()
                && weaker_read.get()
                && run.with(|v| v["state"] == "done")
                && started.get_untracked() > 0.0
                && fresh()
            {
                untrack(&apply)
            }
        });
    }

    // Starts Auto Setup; `loose` is the answer about channels outside a category.
    type Start = std::rc::Rc<dyn Fn(Option<bool>)>;
    let again = StoredValue::new_local(None::<Start>);
    let g = guild.clone();
    let start = {
        let load_run = load_run.clone();
        let store = store.clone();
        move |loose: Option<bool>| {
            let (g, load_run) = (g.clone(), load_run.clone());
            let before = store(Some(&BEFORE_RUN));
            let on = |v: &Value| v["verification"]["enabled"] == json!(true);
            let turns_on = val.with_untracked(on) && !orig.with_untracked(on);
            let logs = picks.get_untracked();
            let name = Some(member_name.get_untracked()).filter(|n| !n.trim().is_empty());
            let custom = name.is_some()
                || !logs.is_empty()
                || admin_chat.get_untracked()
                || owner_chat.get_untracked()
                || !staff_chat.get_untracked();
            let body = json!({
                "logs": custom.then_some(logs),
                "member_name": name,
                "admin_chat": admin_chat.get_untracked(),
                "owner_chat": owner_chat.get_untracked(),
                "staff_chat": staff_chat.get_untracked(),
                "move_loose": loose,
                "golden": val.with_untracked(|v| is_on(v, "catch")),
            });
            let was = orig.with_untracked(|o| match o["verification"].is_object() {
                true => o["verification"].clone(),
                false => json!({}),
            });
            starting.set(true);
            run_act(
                async move {
                    let outcome = async {
                        let r = before.await?;
                        if let Some(e) = r["refused"][0].as_str() {
                            return Err(e.to_string());
                        }
                        let url = format!("/api/guilds/{g}/wizard/auto-setup");
                        crate::common::post_fresh(&g, &url, body).await
                    }
                    .await;
                    // A question first, or a refusal, means no run started.
                    let running = matches!(&outcome, Ok(v) if !v["ask_loose"].is_u64());
                    if running {
                        started.try_set(js_sys::Date::now());
                        if turns_on {
                            turned.try_set(was);
                        }
                    } else if turns_on {
                        if let Err(e) = verification_back(g.clone(), was.clone()).await {
                            turned.try_set(was);
                            msg.err(format!("Verification is on without its channel. Turn it off on the Verification page: {e}"));
                        }
                    }
                    starting.try_set(false);
                    outcome
                },
                msg,
                need,
                move |v| {
                    if let Some(n) = v["ask_loose"].as_u64() {
                        let a = Ask::new("Move your loose channels?")
                            .text(format!("{n} {} outside a category. Brim can move {} into Text Channels and Voice Channels.", if n == 1 { "channel is" } else { "channels are" }, if n == 1 { "it" } else { "them" }))
                            .yes("Move them")
                            .alt("Leave them");
                        let f = again.with_value(Clone::clone);
                        ask(a, move |answer| {
                            if let Some(f) = f {
                                f(Some(answer != ALT))
                            }
                        });
                        return;
                    }
                    run.set(json!({"state": "running"}));
                    screen.set(RUN);
                    load_run();
                },
            );
        }
    };
    again.set_value(Some(std::rc::Rc::new(start.clone())));

    // A new screen starts at its top and moves in: from below going on, from above going back.
    // The page part is reused from step to step, so an opened Advanced fold is closed by hand.
    let page = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |before: Option<Option<usize>>| {
        let at = screen.get();
        // The loading screen is not a screen to move from.
        if !loaded.get() {
            return None;
        }
        let was = before.flatten();
        if was == Some(at) {
            return was;
        }
        let Some(el) = page.get_untracked() else {
            return was;
        };
        if let Ok(Some(open)) = el.query_selector(".setup-adv[open]") {
            let _ = open.remove_attribute("open");
        }
        if was.is_some() {
            if let Some(w) = web_sys::window() {
                w.scroll_to_with_x_and_y(0.0, 0.0);
            }
        }
        let side = match was {
            Some(w) if at > w => crate::motion::From::Below,
            Some(_) => crate::motion::From::Above,
            None => crate::motion::From::Here,
        };
        crate::motion::enter(&el, side);
        Some(at)
    });

    // The questions before anything changes: who loses roles, the channels, then 2FA.
    let finish = {
        let (start, apply) = (start.clone(), apply.clone());
        let g = guild.clone();
        move || {
            // Auto Setup is for Trusted Admins and up; others save what they may change.
            if mine.get_untracked() < 3 {
                return apply();
            }
            let start = start.clone();
            let create = move || {
                let start = start.clone();
                let a = Ask::new("Create channels?")
                    .text(format!("Brim creates roles and channels in your server: the log channels, the Information category with {}, and the staff roles. It changes only what Brim made.{}{}{}", if val.with_untracked(|v| is_on(v, "catch")) { "#announcements, #rules and the golden channel" } else { "#announcements and #rules" }, if val.with_untracked(|v| dc.with_untracked(|d| greets_in_system(v, d))) { " Discord’s own join line is turned off, because Brim greets in that channel." } else { "" }, if val.with_untracked(|v| v["modules"]["logging"] == json!(false)) { " Logging is turned on again." } else { "" }, orig.with_untracked(|o| val.with_untracked(|v| also_starts(o, v)))))
                    .yes("Create Channels");
                ask(a, move |_| {
                    // The buttons wait from the answer on: a second press would start a second run.
                    starting.set(true);
                    spawn_local(async move {
                        let fresh = api("GET", "/api/me", None)
                            .await
                            .is_ok_and(|v| crate::common::stepped_up_here(&v));
                        if msg.text_disposed() {
                            return;
                        }
                        starting.set(false);
                        if fresh {
                            start(None)
                        } else {
                            need_step_up(need, move || {
                                if !msg.text_disposed() {
                                    start(None)
                                }
                            })
                        }
                    })
                })
            };
            let enforce = |v: &Value| v["misc"]["enforce_permits"] == json!(true);
            if val.with_untracked(enforce) && !orig.with_untracked(enforce) {
                crate::form::ask_enforce(g.clone(), "Turn on and continue", |_| {}, create);
            } else {
                create()
            }
        }
    };

    let locked = move |sec: &'static str| {
        Signal::derive(move || {
            // Turning a part of an off module on turns the module on, which has its own bar.
            let module = val.with(|v| off_module(v, sec)).map(|_| "modules");
            let shut = [Some(sec), module]
                .into_iter()
                .flatten()
                .find(|s| !may(&bars.get(), mine.get(), s));
            shut.map(|s| {
                let need = bars.with(|b| b[s]["level"].as_str().unwrap_or("editor").to_string());
                format!("Only {} can change this.", level_name(&need))
            })
        })
    };
    let card =
        move |sec: &'static str, name: &'static str, icon: &'static str, text: Signal<String>| {
            let picked = Signal::derive(move || val.with(|v| is_on(v, sec)));
            let flip = Callback::new(move |on: bool| {
                val.update(|c| {
                    if on {
                        turn_on(c, sec)
                    } else {
                        turn_off(c, sec)
                    }
                })
            });
            view! { <PickCard name icon text picked locked=locked(sec) flip /> }
        };

    let dots = move |at: usize| {
        view! { <div class="setup-progress">
            <div class="setup-dots" aria-hidden="true">{(0..4).map(|i| view! { <i class:on=i == at class:done=i < at></i> }).collect_view()}</div>
            <span class="muted">{format!("Step {} of 4", at + 1)}</span>
        </div> }
    };

    let g = guild.clone();
    let advanced = move |at: usize| {
        let g = g.clone();
        view! { <details class="adv setup-adv">
            <summary>"Advanced"<crate::common::FoldArrow /></summary>
            <div class="card setup-fields">
                {move || {
                    let schema = fields.get();
                    ADVANCED[at].iter().map(|(card, list)| {
                        // A field sits in the schema section of its page, which may not be the section it is saved in.
                        let found: Vec<Value> = list.iter().filter(|(sec, _)| access.of(sec) != "hidden").filter_map(|(sec, path)| {
                            let mut f = schema.as_array()?.iter().find_map(|s| s["fields"].as_array()?.iter()
                                .find(|f| f["path"] == *path && f["section"].as_str().or(s["name"].as_str()) == Some(*sec)))?.clone();
                            f["path"] = json!(format!("{sec}.{path}"));
                            Some(f)
                        }).collect();
                        (!found.is_empty()).then(|| view! {
                            <h3>{*card}</h3>
                            {(*card == "Verification").then(|| view! { <div class="row"><label>"Name for a new member role"</label><input type="text" maxlength="100" aria-label="Name for a new member role" placeholder="Member" prop:value=move || member_name.get() on:input=move |e| member_name.set(event_target_value(&e)) /></div> })}
                            {found.into_iter().map(|f| view! { <Field f val dc /> }).collect_view()}
                        })
                    }).collect_view()
                }}
                {(at == 1).then(|| view! { <h3>"Staff chats"</h3><div class="custom">
                    <label><input type="checkbox" prop:checked=move || staff_chat.get() on:change=move |e| staff_chat.set(event_target_checked(&e)) />" Staff chat and voice"</label>
                    <label><input type="checkbox" prop:checked=move || admin_chat.get() on:change=move |e| admin_chat.set(event_target_checked(&e)) />" Admin-only chat"</label>
                    <label><input type="checkbox" prop:checked=move || owner_chat.get() on:change=move |e| owner_chat.set(event_target_checked(&e)) />" Owner-only chat"</label>
                </div> })}
                {(at == 2).then(|| view! { <div class="custom"><fieldset><legend>"Extra log channels"</legend>
                    <div class="cols">{OPTIONAL_LOGS.iter().map(|(name, label)| view! { <label><input type="checkbox" prop:checked=move || picks.get().iter().any(|p| p == name) on:change=move |e| picks.update(|l| if event_target_checked(&e) { l.push(name.to_string()) } else { l.retain(|p| p != name) }) />" "{*label}</label> }).collect_view()}</div>
                </fieldset></div> })}
            </div>
            {(at == 1).then(|| view! { <crate::permits::StaffRole guild=g.clone() /> })}
        </details> }
    };

    let guilds = expect_context::<ReadSignal<Vec<Value>>>();
    let gid = guild.clone();
    let server = Memo::new(move |_| {
        guilds
            .get()
            .iter()
            .find(|x| x["id"] == gid.as_str())
            .and_then(|x| x["name"].as_str().map(String::from))
            .unwrap_or_else(|| "your server".into())
    });
    // The support server's address and name (`/api/me`).
    let me = expect_context::<ReadSignal<Option<Value>>>();
    let support = move |key: &str| {
        me.get()
            .and_then(|m| m[key].as_str().map(String::from))
            .unwrap_or_default()
    };
    // Greetings posts in its own channel, else in Discord's system messages channel.
    let system = move || dc.with(|d| d["system_channel"].is_string());
    let greets = move || val.with(|c| is_on(c, "greetings"));
    let greet_channel = move || {
        val.with(|c| {
            c["greetings"]["channel"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
    };
    // Only whoever can pick one is asked to.
    let no_channel = move || {
        greets()
            && !system()
            && greet_channel().is_empty()
            && may(&bars.get(), mine.get(), "greetings")
    };
    // A server with channels of its own: the steps show each choice before anything changes.
    let used = move || dc.with(|d| d["fresh"] == json!(false));

    let keyed = RwSignal::new(false);
    let g = guild.clone();
    let body = move || {
        let g = g.clone();
        let at = screen.get();
        if failed.get() {
            return view! { <Pose pose=Brim::Shrug class="pose-setup" /><h1>"Setup could not load"</h1> }.into_any();
        }
        if !loaded.get() {
            return view! { <p class="wait-below"><Working /></p> }.into_any();
        }
        match at {
            CHOICE => {
                let finish = finish.clone();
                view! {
                    {hero(Brim::Waving)}
                    <h1>{move || format!("Let’s protect {}", server.get())}</h1>
                    <div class="setup-choice">
                        <button type="button" class="setup-way" class:main=move || !used() on:click=move |_| { val.set(orig.with_untracked(|o| { let level = mine.get_untracked(); bars.with_untracked(|b| recommended(o, |sec| may(b, level, sec))) })); member_name.set(String::new()); picks.set(vec![]); admin_chat.set(false); owner_chat.set(false); staff_chat.set(true); set_discord.set(true); finish() } disabled=pending><b>"1-click setup"</b><span>{move || if pending() { view! { <Working /> }.into_any() } else { "Brim’s recommended settings".into_any() }}</span></button>
                        <button type="button" class="setup-way" class:main=used on:click=move |_| screen.set(FIRST)><b>"Choose myself"</b><span>"4 short steps"</span></button>
                    </div>
                    <Show when=used><p class="setup-why">"Your server already has channels, so we suggest you choose yourself."</p></Show>
                    <p class="muted">"Your channels and roles are kept."</p>
                    <a class="btn discord" href=move || support("support_url") target="_blank" rel="noopener">{crate::icons::discord_logo()}{move || support("support_name")}</a>
                }.into_any()
            }
            FIRST..=LAST_STEP => {
                let step = at - FIRST;
                let finish = finish.clone();
                let protections = ROWS.iter().filter(|r| r.3 == step).map(|(sec, name, icon, _)| {
                    let sec = *sec;
                    card(sec, name, icon, Signal::derive(move || val.with(|v| what(sec, v))))
                }).collect_view();
                let golden = (step == 2).then(|| card("catch", "Golden channel", "target", Signal::stored("Catches hacked accounts that spam.".to_string())));
                let discord = (step == 2).then(|| view! { <Show when=move || weaker.with(|w| w.as_ref().is_some_and(|w| !w.is_empty()))>
                    <PickCard name="Discord settings" icon="discord" text=Signal::stored("Raises Discord’s own safety settings.".to_string())
                        picked=Signal::derive(move || set_discord.get() && mine.get() >= 3)
                        locked=Signal::derive(move || (mine.get() < 3).then(|| format!("Only {} can change this.", level_name("admin"))))
                        flip=Callback::new(move |on| set_discord.set(on)) />
                </Show> });
                let extras = (step == 3).then(|| EXTRAS.iter().filter(|(sec, ..)| access.of(sec) != "hidden").map(|(sec, name, icon, text)| {
                    card(sec, name, icon, Signal::stored(text.to_string()))
                }).collect_view());
                view! {
                    {dots(step)}
                    <h1>{QUESTIONS[step]}</h1>
                    <p class="muted">{if step == 3 { "Pick what you want." } else { "Click a card to turn it off or on." }}</p>
                    <div class="pickcards">{protections}{golden}{discord}{extras}</div>
                    {(step == 3).then(|| view! { <Show when=move || greets() && locked("greetings").get().is_none()>
                        <div class="row setup-pick"><label>"Greetings channel"</label>
                            <crate::form::ListPick items=Signal::derive(move || crate::form::items(&dc.get(), "channels")) get=Signal::derive(greet_channel)
                                set=Callback::new(move |v: String| val.update(|c| set_path(c, "greetings.channel", if v.is_empty() { Value::Null } else { json!(v) })))
                                none=if system() { "Discord’s system messages channel" } else { "pick a channel" } label="greetings channel" />
                        </div>
                    </Show> })}
                    <div class="setup-acts">
                        <button type="button" class="ghost" disabled=pending on:click=move |_| screen.set(at - 1)>"Back"</button>
                        <button type="button" disabled=move || pending() || (at == LAST_STEP && no_channel()) on:click=move |_| if at < LAST_STEP { screen.set(at + 1) } else { finish() }>{busy_label(pending, if at < LAST_STEP { "Next" } else { "Set up" })}</button>
                    </div>
                    {advanced.clone()(step)}
                }.into_any()
            }
            RUN => {
                let done_anyway = done.clone();
                let g2 = g.clone();
                let apply = apply.clone();
                let retry = finish.clone();
                let stop = move |_| {
                    let g = g2.clone();
                    spawn_local(async move {
                        let _ = api("POST", &format!("/api/guilds/{g}/wizard/auto-setup/stop"), None).await;
                    })
                };
                let ended = move || run.with(|v| matches!(v["state"].as_str(), Some("failed" | "stopped" | "cut")));
                view! {
                    {hero(Brim::LookingCloser)}
                    <h1>{move || format!("Setting up {}", server.get())}</h1>
                    <ul class="checks card setup-run">{move || run.with(|v| {
                        let state = v["state"].as_str().unwrap_or("none").to_string();
                        let now = v["step"].as_u64().unwrap_or(0) as usize;
                        let steps = v["steps"].as_array().cloned().unwrap_or_default();
                        v["names"].as_array().cloned().unwrap_or_default().into_iter().enumerate().map(|(i, t)| {
                            let t = t.as_str().unwrap_or_default().to_string();
                            let r = steps.iter().find(|r| r["step"] == t.as_str()).cloned();
                            let note = r.as_ref().and_then(|r| r["note"].as_str().map(String::from));
                            let failed = r.as_ref().is_some_and(|r| r["failed"] == true);
                            let ok = r.is_some() && note.is_none();
                            let warn = note.is_some() && !failed;
                            let now = matches!(state.as_str(), "running" | "waiting") && i == now && r.is_none();
                            view! { <li style=format!("--i:{i}") class:run=now class:ok=ok class:warn=warn class:err=failed>{t}{note.map(|n| view! { <p class="muted">{n}</p> })}</li> }
                        }).collect_view()
                    })}</ul>
                    <Show when=move || run.with(busy_state) || applying.get()><p role="status"><Working /><span>{move || run.with(|v| match (v["state"].as_str(), v["note"].as_str()) {
                        (Some("waiting"), Some(n)) => format!(" Setup waits: {n}. It goes on by itself."),
                        _ if v["stopping"] == true => " Setup stops after this step.".to_string(),
                        _ => " This takes about a minute.".to_string(),
                    })}</span></p></Show>
                    <Show when=ended><p class="err" role="status">{move || run.with(|v| match v["state"].as_str() {
                        Some("stopped") => "Stopped. What was made so far is saved.".to_string(),
                        Some("cut") => "Setup was cut off by a restart. Run it again: it goes on from what it made.".to_string(),
                        // A failed step says why on its own line.
                        _ if v["steps"].as_array().is_some_and(|s| s.iter().any(|r| r["failed"] == true)) => "Setup stopped. Fix the step marked above, then try again.".to_string(),
                        _ => format!("Setup stopped: {}. Fix that, then try again.", v["note"].as_str().unwrap_or("an error")),
                    })}</p></Show>
                    <Show when=move || !problems.with(Vec::is_empty)><ul class="checks warn" role="status">{move || problems.get().into_iter().map(|p| view! { <li>{format!("Not saved. {p}")}</li> }).collect_view()}</ul></Show>
                    <Show when=move || run.with(|v| v["state"] == "done") && started.get() == 0.0 && problems.with(Vec::is_empty) && !applying.get()><p class="muted">"Another setup just finished."</p></Show>
                    <div class="setup-acts">
                        <Show when=move || run.with(|v| v["state"] == "done") && !applying.get()><button type="button" class="ghost" on:click=move |_| screen.set(CHOICE)>"Back"</button></Show>
                        <Show when=move || run.with(busy_state)><button type="button" class="ghost" disabled=move || run.with(|v| v["stopping"] == true) on:click=stop.clone()>"Stop"</button></Show>
                        <Show when=ended>
                            <button type="button" class="ghost" disabled=pending on:click=move |_| screen.set(CHOICE)>"Back"</button>
                            // Only Trusted Admins and up start a run, so only they start it again.
                            {(mine.get_untracked() >= 3).then(|| view! { <button type="button" disabled=pending on:click={ let finish = retry.clone(); move |_| finish() }>{busy_label(pending, "Try again")}</button> })}
                        </Show>
                        // The save after the run failed or waits for 2FA.
                        <Show when=move || !problems.with(Vec::is_empty) && !applying.get()><button type="button" on:click={ let apply = apply.clone(); move |_| apply() }>"Save the settings"</button></Show>
                        <Show when=move || !problems.with(Vec::is_empty) && !applying.get()><button type="button" class="ghost" on:click={ let done = done_anyway.clone(); move |_| { val.set(orig.get_untracked()); done() } }>"Continue without them"</button></Show>
                    </div>
                }.into_any()
            }
            DONE => {
                let on: Vec<(&str, &str)> = val.with(|v| {
                    ROWS.iter().filter(|r| is_on(v, r.0)).map(|r| (r.1, r.2))
                        .chain(is_on(v, "catch").then_some(("Golden channel", "target")))
                        .collect()
                });
                let n = on.len();
                // The run is Auto Setup's, which only Trusted Admins and up start.
                let mut notes = match mine.get_untracked() >= 3 {
                    true => run.with_untracked(|v| v["steps"].as_array().into_iter().flatten().filter_map(|r| Some(format!("{}: {}", r["step"].as_str()?, r["note"].as_str()?))).collect::<Vec<_>>()),
                    false => vec![],
                };
                notes.extend(problems.get_untracked().into_iter().map(|p| format!("Not saved. {p}")));
                let owner = mine.get() >= 4;
                let g2 = g.clone();
                view! {
                    {hero(Brim::OnGuard)}
                    <h1>{move || format!("{} is {}", server.get(), if n == 0 { "set up" } else { "protected" })}</h1>
                    <p class="muted">{match n { 0 => "No protection is on. You can turn them on in the Overview.".to_string(), 1 => "1 protection is on.".to_string(), _ => format!("{n} protections are on.") }}</p>
                    <div class="chips setup-chips">{on.into_iter().map(|(name, icon)| view! { <span class="chip">{crate::icons::icon(icon)}{name}</span> }).collect_view()}</div>
                    {(!notes.is_empty()).then(|| view! { <ul class="checks warn">{notes.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}</ul> })}
                    <div class="setup-acts">
                        {match owner {
                            true => view! { <button type="button" on:click=move |_| screen.set(RESCUE)>"Next: rescue key"</button> }.into_any(),
                            false => view! { <a class="btn" href=format!("#/{g2}/overview")>"Go to Overview"</a> }.into_any(),
                        }}
                    </div>
                }.into_any()
            }
            _ => view! {
                {hero(Brim::HoldingAKey)}
                <h1>"Save your rescue key"</h1>
                <p class="muted">"If you lose the owner account, it gets you control of Brim again."</p>
                <div class="setup-rescue"><crate::pages::Rescue guild=g.clone() brief=true keyed /></div>
                <div class="setup-acts"><a class="btn" class:ghost=move || !keyed.get() href=format!("#/{g}/overview")>{move || if keyed.get() { "Finish" } else { "Skip for now" }}</a></div>
            }.into_any(),
        }
    };
    view! {
        <div class="setup" node_ref=page>{body}</div>
        <Toast msg />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_holds_only_what_differs() {
        let a = json!({"x": {"y": 1, "z": [1]}, "k": true});
        let b = json!({"x": {"y": 2, "z": [1]}, "k": true, "n": {"m": false}});
        let mut got = changes(&a, &b);
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            vec![
                ("n.m".to_string(), json!(false)),
                ("x.y".to_string(), json!(2))
            ]
        );
    }

    /// A click on a card can turn a module on: every other part of it shows on its card at once, or
    /// is named before the setup.
    #[test]
    fn nothing_starts_unseen_with_a_module() {
        let saved = json!({"modules": {"community": false, "server_joins": false},
            "reaction_roles": {"enabled": true}, "sticky_roles": {"enabled": true},
            "joingate": {"enabled": true}});
        let mut d = saved.clone();
        assert_eq!(also_starts(&saved, &d), "");
        turn_on(&mut d, "greetings");
        assert!(is_on(&d, "sticky_roles"), "its card shows on");
        assert_eq!(
            also_starts(&saved, &d),
            " Forms and Reaction Roles start too, because the Community module is turned on again."
        );
        turn_on(&mut d, "verification");
        assert!(is_on(&d, "joingate"), "its card shows on");
    }

    #[test]
    fn the_join_line_goes_off_only_where_brim_greets() {
        let dc = json!({"system_channel": "5"});
        let on = |c: Value| json!({"greetings": {"enabled": true, "channel": c}});
        assert!(greets_in_system(&on(Value::Null), &dc));
        assert!(greets_in_system(&on(json!("5")), &dc));
        assert!(!greets_in_system(&on(json!("6")), &dc));
        assert!(!greets_in_system(&on(Value::Null), &json!({})));
        assert!(!greets_in_system(&json!({}), &dc));
    }

    #[test]
    fn a_picked_value_is_a_choice_and_a_switch_is_not() {
        let saved = json!({"joinraid": {"enabled": true, "count": 40}});
        let mut d = recommended(&saved, |_| true);
        assert!(
            !chosen(&saved, &d).contains_key("joinraid.count"),
            "nobody touched it"
        );
        set_path(&mut d, "verification.mode", json!("Button"));
        assert_eq!(chosen(&saved, &d)["verification.mode"], json!("Button"));
        // Panic off is its two triggers off, no picked count.
        turn_off(&mut d, "panic");
        assert!(!chosen(&saved, &d).contains_key("panic.executors"));
    }

    /// What was saved stays: a protection the owner turned off is not turned on again.
    #[test]
    fn the_recommended_draft_keeps_saved_choices() {
        let saved = json!({"automod": {"enabled": false}});
        let d = recommended(&saved, |_| true);
        assert_eq!(d["automod"]["enabled"], json!(false));
        assert_eq!(d["antinuke"]["enabled"], json!(true));
        assert_eq!(d["catch"]["enabled"], json!(true));
        assert_eq!(d["misc"]["enforce_permits"], json!(true));
    }

    /// A part already on gets the values nobody saved, so the Overview finds no difference after it.
    #[test]
    fn the_recommended_draft_fills_a_part_that_is_on() {
        let saved = json!({"joingate": {"enabled": true, "spammer": {"enabled": false}},
            "panic": {"executors": 5}, "joinraid": {"enabled": false}});
        let d = recommended(&saved, |_| true);
        assert_eq!(d["joingate"]["account_age"]["enabled"], json!(true));
        assert_eq!(d["joingate"]["spammer"]["enabled"], json!(false));
        assert_eq!(d["panic"]["executors"], json!(5));
        assert_eq!(d["panic"]["heat_algorithm"], json!(true));
        assert_eq!(d["joinraid"], json!({"enabled": false}));
    }

    /// A part the user may not change is left as it is.
    #[test]
    fn the_recommended_draft_leaves_locked_parts() {
        let d = recommended(&json!({}), |sec| sec == "automod");
        assert_eq!(d["automod"]["enabled"], json!(true));
        assert!(d["antinuke"].is_null() && d["catch"].is_null() && d["misc"].is_null());
    }

    /// A module turned off stays off with its parts; Auto Setup turns Protection on.
    #[test]
    fn the_recommended_draft_leaves_an_off_module() {
        let saved = json!({"modules": {"server_joins": false, "protection": false}});
        let d = recommended(&saved, |_| true);
        assert!(d["joingate"].is_null() && !is_on(&d, "verification"));
        assert!(is_on(&d, "panic") && is_on(&d, "catch"));
        let d = recommended(&saved, |sec| sec != "modules");
        assert!(!is_on(&d, "panic") && !is_on(&d, "catch"));
    }

    #[test]
    fn a_finished_setup_ends_auto_mod_test_mode() {
        let mut c = json!({"automod": {"enabled": true, "test_mode": true}});
        end_test_mode(&mut c, |_| true);
        assert_eq!(c["automod"]["test_mode"], json!(false));
        let mut off = json!({"automod": {"enabled": false, "test_mode": true}});
        end_test_mode(&mut off, |_| true);
        assert_eq!(off["automod"]["test_mode"], json!(true));
    }

    #[test]
    fn a_finished_setup_ends_join_gate_test_mode() {
        let mut c = json!({"joingate": {"enabled": true, "test_mode": true}});
        end_test_mode(&mut c, |sec| sec != "joingate");
        assert_eq!(c["joingate"]["test_mode"], json!(true));
        end_test_mode(&mut c, |_| true);
        assert_eq!(c["joingate"]["test_mode"], json!(false));
        // A server without the setting gets none.
        let mut none = json!({"joingate": {"enabled": true}});
        end_test_mode(&mut none, |_| true);
        assert!(none["joingate"].get("test_mode").is_none());
    }

    #[test]
    fn a_finished_setup_ends_join_raid_test_mode() {
        let mut c = json!({"joinraid": {"enabled": true, "action": "Log"}});
        end_test_mode(&mut c, |_| true);
        assert_eq!(c["joinraid"]["action"], json!("Ban"));
        for keep in [
            json!({"joinraid": {"enabled": true, "action": "Kick"}}),
            json!({"joinraid": {"enabled": false, "action": "Log"}}),
        ] {
            let mut c = keep.clone();
            end_test_mode(&mut c, |_| true);
            assert_eq!(c, keep);
        }
    }

    #[test]
    fn a_finished_setup_ends_golden_channel_test_mode() {
        let mut c = json!({"catch": {"enabled": true, "action": "Log"}});
        end_test_mode(&mut c, |_| true);
        assert_eq!(c["catch"]["action"], json!("Softban"));
        let mut kick = json!({"catch": {"enabled": true, "action": "Kick"}});
        end_test_mode(&mut kick, |_| true);
        assert_eq!(kick["catch"]["action"], json!("Kick"));
    }

    /// Every part of the steps has a place: each protection sits in one of the four.
    #[test]
    fn every_protection_has_a_step() {
        assert!(ROWS.iter().all(|r| r.3 < QUESTIONS.len()));
        assert_eq!(ADVANCED.len(), QUESTIONS.len());
    }
}
