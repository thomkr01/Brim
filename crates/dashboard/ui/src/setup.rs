//! The setup wizard: a first screen that offers a 1-click setup or four short steps, what stands in
//! the way of a setup, the run, its result and the rescue key. It shows one thing on each screen,
//! without the side menu. The choices are a draft until the setup starts: the start sends the whole
//! draft in one request and the server does the rest, so a closed page loses nothing. Members below
//! Trusted Admin start no run: for them the page saves each changed section.
use crate::common::*;
use crate::form::{get_path, set_path, Field, Saved};
use crate::modules;
use crate::pages::OPTIONAL_LOGS;
use crate::security_step::{is_on, list, off_module, turn_off, turn_on, unset, what, ROWS};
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
/// What stands in the way of a setup. The browser keeps the screen it came from.
const BLOCKED: usize = 8;

/// The place of a screen, for the side a new one comes in from: the block stands before the run.
fn place(screen: usize) -> usize {
    match screen {
        BLOCKED => RUN * 2 - 1,
        n => n * 2,
    }
}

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
fn also_starts(saved: &Value, draft: &Value) -> Option<String> {
    let off = |c: &Value| c["modules"]["community"] == json!(false);
    if !off(saved) || off(draft) {
        return None;
    }
    let on = |sec: &str| draft[sec]["enabled"] == json!(true);
    let more = match (on("giveaways"), on("reaction_roles")) {
        (true, true) => "Forms, Giveaways and Reaction Roles start",
        (true, false) => "Forms and Giveaways start",
        (false, true) => "Forms and Reaction Roles start",
        (false, false) => "Forms start",
    };
    Some(format!(
        "{more} too, because the Community module is turned on again."
    ))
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

/// The level a person of `rank` lacks to turn the part `sec` on, or none.
fn lacks(c: &Value, dc: &Value, bars: &Value, rank: u8, sec: &str) -> Option<String> {
    // Turning a part of an off module on turns the module on, which has its own bar.
    let shut = [Some(sec), off_module(c, sec).map(|_| "modules")]
        .into_iter()
        .flatten()
        .find(|s| !may(bars, rank, s));
    if let Some(s) = shut {
        return Some(bars[s]["level"].as_str().unwrap_or("editor").to_string());
    }
    // Without a role to give, nobody could verify. Only a run makes one.
    (sec == "verification" && rank < 3 && !is_on(c, sec) && !role_to_give(c, dc))
        .then(|| "admin".into())
}

/// Whether verification has a role that Brim can give, as far as the names of the server (`dc`) tell.
fn role_to_give(c: &Value, dc: &Value) -> bool {
    let of = |v: &Value| v.as_array().filter(|l| !l.is_empty()).cloned();
    let picked = of(&c["verification"]["roles"]).or_else(|| of(&c["lockdown"]["main_roles"]));
    let place = |r: &Value| r["position"].as_i64().unwrap_or(0);
    let roles = || dc["roles"].as_array().into_iter().flatten();
    let own = dc["bot_roles"].as_array().into_iter().flatten();
    let top = own
        .filter_map(|id| roles().find(|r| r["id"] == *id).map(place))
        .max();
    picked.unwrap_or_default().iter().any(|id| {
        roles().any(|r| r["id"] == *id && r["managed"] != true && top.is_none_or(|t| place(r) < t))
    })
}

/// The changes the server takes from a person who may only turn a part on (`weaker`): the switches
/// that go on. One other value would make it refuse the whole part.
fn may_send(set: Vec<(String, Value)>, weaker: impl Fn(&str) -> bool) -> Vec<(String, Value)> {
    let on = |p: &str, v: &Value| p.ends_with(".enabled") && *v == json!(true);
    set.into_iter()
        .filter(|(p, v)| on(p, v) || !p.split('.').next().is_some_and(&weaker))
        .collect()
}

/// The protections that are off and need a higher level to go on, by that level.
fn out_of_reach(
    c: &Value,
    needs: impl Fn(&str) -> Option<String>,
) -> Vec<(String, Vec<&'static str>)> {
    let mut out: Vec<(String, Vec<&'static str>)> = vec![];
    for (sec, name, _) in protections().filter(|p| !is_on(c, p.0)) {
        if let Some(level) = needs(sec) {
            match out.iter_mut().find(|(l, _)| *l == level) {
                Some((_, names)) => names.push(name),
                None => out.push((level, vec![name])),
            }
        }
    }
    out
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

/// The run came to an end, good or bad.
fn ended(run: &Value) -> bool {
    matches!(
        run["state"].as_str(),
        Some("done" | "failed" | "stopped" | "cut")
    )
}

/// The draft of a page: the recommended one for `saved`, with each choice `[path, value, was]` whose
/// setting is still what it was when the choice was made.
fn with_choices(saved: &Value, set: &[Value], can: impl Fn(&str) -> bool) -> Value {
    let mut draft = recommended(saved, &can);
    for e in set {
        // A part the person may not change (any more) would make the server refuse the whole setup.
        let mine = |p: &str| p.split('.').next().is_some_and(&can);
        if let Some(p) = e[0]
            .as_str()
            .filter(|p| mine(p) && get_path(saved, p) == e[2])
        {
            set_path(&mut draft, p, e[1].clone());
        }
    }
    draft
}

/// The choices of `set` for a newer config: what the person chose goes on top of what another save
/// changed meanwhile.
fn on_top_of(config: &Value, mut set: Vec<Value>) -> Vec<Value> {
    for e in &mut set {
        e[2] = e[0].as_str().map_or(Value::Null, |p| get_path(config, p));
    }
    set
}

/// What was chosen in `draft`: each place that differs from the recommended one, as
/// `[path, value, saved value]`.
fn choices(saved: &Value, draft: &Value, can: impl Fn(&str) -> bool) -> Vec<Value> {
    changes(&recommended(saved, can), draft)
        .into_iter()
        .map(|(p, x)| {
            let was = get_path(saved, &p);
            json!([p, x, was])
        })
        .collect()
}

/// What the page tells while a run goes on. `now`: the time of this computer in seconds.
fn progress(run: &Value, now: f64) -> String {
    if run["stopping"] == true {
        return "Setup stops after this step.".into();
    }
    if let Some(until) = run["wait_until"].as_f64() {
        // The clock of this computer can be wrong, so only a likely number is shown.
        return match (until - now).ceil() as i64 {
            1 => "Discord asked Brim to wait. Setup goes on by itself in 1 second.".into(),
            n @ 2..=3600 => {
                format!("Discord asked Brim to wait. Setup goes on by itself in {n} seconds.")
            }
            _ => "Discord asked Brim to wait. Setup goes on by itself in a moment.".into(),
        };
    }
    match (run["state"].as_str(), run["note"].as_str()) {
        (Some("waiting"), Some(n)) => return n.into(),
        (Some("waiting"), None) => return "Setup waits. It goes on by itself.".into(),
        _ => {}
    }
    // The bot gives everyone here the role before a channel is hidden.
    let g = &run["giving"];
    match (g["done"].as_u64(), g["total"].as_u64()) {
        (Some(done), Some(all)) if all > 0 => format!(
            "Giving the Member role: {} of {}. You can close this page.",
            thousands(done.min(all)),
            thousands(all)
        ),
        (Some(_), _) => "Giving the members here the Member role. You can close this page.".into(),
        _ => "This takes about a minute. You can close this page.".into(),
    }
}

/// `3000` as "3,000".
fn thousands(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        _ => format!("{},{:03}", thousands(n / 1000), n % 1000),
    }
}

/// What the question before the start tells, one fact on each line and only what applies. `says`:
/// what the check says that people lose. `raises`: Discord's own settings that the setup changes.
fn facts(
    saved: &Value,
    draft: &Value,
    dc: &Value,
    says: Vec<String>,
    raises: &[String],
) -> Vec<String> {
    let golden = is_on(draft, "catch");
    let mut l = vec![format!(
        "Brim makes the staff roles, the log channels, {}.",
        if golden {
            "#announcements, #rules and the golden channel"
        } else {
            "#announcements and #rules"
        }
    )];
    l.extend(says);
    if greets_in_system(draft, dc) {
        l.push(
            "Discord’s own join line is turned off, because Brim greets in that channel.".into(),
        );
    }
    let raises: Vec<&str> = raises
        .iter()
        .filter_map(|k| match k.as_str() {
            "verification_level" => Some("the verification level goes to Medium"),
            "explicit_content_filter" => Some("images from all members are scanned"),
            "default_message_notifications" => Some("members get notifications for mentions only"),
            _ => None,
        })
        .collect();
    if !raises.is_empty() {
        l.push(format!("Discord’s own settings change: {}.", list(&raises)));
    }
    if saved["modules"]["logging"] == json!(false) {
        l.push("Logging is turned on again.".into());
    }
    l.extend(also_starts(saved, draft));
    l
}

/// Each protection of the setup: (config section, name, icon).
fn protections() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    let golden = ("catch", "Golden channel", "target");
    ROWS.iter().map(|r| (r.0, r.1, r.2)).chain([golden])
}

/// The name of a config section as the setup's steps say it.
fn step_name(sec: &str) -> String {
    protections()
        .map(|r| (r.0, r.1))
        .chain(EXTRAS.iter().map(|r| (r.0, r.1)))
        .find(|r| r.0 == sec)
        .map_or_else(|| sentence(sec), |r| r.1.to_string())
}

/// What a setup left to do: the texts that share one button, and that button. An end that says
/// nothing (cut off by a restart) still gets one.
fn left_of(report: &Value) -> Vec<(Vec<String>, Value)> {
    let mut out: Vec<(Vec<String>, Value)> = vec![];
    for l in report["left"].as_array().into_iter().flatten() {
        let text = l["text"].as_str().unwrap_or_default().to_string();
        match out.iter_mut().find(|(_, a)| *a == l["action"]) {
            Some((t, _)) if t.contains(&text) => {}
            Some((t, _)) => t.push(text),
            None => out.push((vec![text], l["action"].clone())),
        }
    }
    if out.is_empty() && report["state"] != "done" {
        let text = "Setup ended before it was done. What Brim made so far stays.".to_string();
        out.push((
            vec![text],
            json!({"kind": "again", "label": "Go on with setup"}),
        ));
    }
    out
}

/// The parts of `c` that are on and that the server does not count as working (`on`), as things left
/// to do.
fn not_working(c: &Value, on: &Value) -> Vec<Value> {
    let extras = EXTRAS.iter().map(|r| (r.0, r.1));
    protections()
        .map(|p| (p.0, p.1))
        .chain(extras)
        .filter(|(sec, _)| is_on(c, sec) && !on.as_array().is_some_and(|l| l.iter().any(|x| x == sec)))
        .map(|(_, name)| json!({"step": name, "text": format!("{name} is on, but it does not work yet."), "action": {"kind": "overview", "label": "See it in the Overview"}}))
        .collect()
}

/// Website has no Action: what the Action of the draft `c` must become now, or none. `was` is the
/// Action that Website took away: null before anything is known, and false with another way.
fn web_action(c: &Value, was: &mut Value) -> Option<Value> {
    let (action, nothing) = (c["verification"]["on_fail"].clone(), json!("Nothing"));
    if c["verification"]["mode"] == "Web" {
        if crate::wizard::website(&mut json!({"verification": c["verification"]})) {
            *was = action;
            return Some(nothing);
        }
        match was {
            // Saved with Website before: the Action from then is not known.
            Value::Null => *was = crate::wizard::profile()["verification.on_fail"].clone(),
            Value::Bool(_) => *was = nothing,
            _ => {}
        }
        return None;
    }
    let old = std::mem::replace(was, json!(false));
    (old.is_string() && action == nothing && old != nothing).then_some(old)
}

/// The settings as they are stored after `set` is saved on `saved`.
fn after(saved: &Value, set: &[(String, Value)]) -> Value {
    let mut c = saved.clone();
    for (p, v) in set {
        set_path(&mut c, p, v.clone());
    }
    c
}

/// What the person changed in `draft`, and nothing that the page filled in by itself.
fn own_set(saved: &Value, draft: &Value, can: impl Fn(&str) -> bool) -> Vec<(String, Value)> {
    let set = choices(saved, draft, can)
        .into_iter()
        .filter_map(|e| Some((e[0].as_str()?.to_string(), e[1].clone())));
    let set: Vec<_> = set.collect();
    // Website has no Action: the page sets Nothing itself.
    let web = draft["verification"]["mode"] == "Web";
    let picked = set.iter().any(|(p, _)| p != "verification.on_fail");
    set.into_iter()
        .filter(|(p, v)| !(web && !picked && p == "verification.on_fail" && *v == "Nothing"))
        .collect()
}

/// What goes on and off when `set` is saved, one line for each part.
fn said(saved: &Value, set: &[(String, Value)]) -> Vec<String> {
    let next = after(saved, set);
    let of = |p: &str| p.split('.').next().unwrap_or_default().to_string();
    let protects = protections().map(|p| (p.0, p.1, true));
    let extras = EXTRAS.iter().map(|r| (r.0, r.1, false));
    let mut lines = vec![];
    let mut named = vec!["modules"];
    for (sec, name, protects) in protects.chain(extras) {
        named.push(sec);
        let touched = set.iter().any(|(p, _)| of(p) == sec);
        lines.push(match (is_on(saved, sec), is_on(&next, sec)) {
            (true, false) if protects => {
                format!("{name} goes off. Your server loses this protection.")
            }
            (true, false) => format!("{name} goes off."),
            (false, true) => format!("{name} goes on."),
            (true, true) if touched => format!("{name}: its settings change."),
            (false, false) if touched => format!("{name} stays off."),
            _ => continue,
        });
    }
    if set.iter().any(|(p, _)| !named.contains(&of(p).as_str())) {
        lines.push("Other settings change.".into());
    }
    lines.extend(also_starts(saved, &next));
    lines
}

/// Why `set` cannot be saved without a setup run: Verification goes on only with its channel and
/// its button, which a run makes. `dc`: the server as Discord has it.
fn needs_run(saved: &Value, set: &[(String, Value)], dc: &Value) -> Option<String> {
    let next = after(saved, set);
    if !is_on(&next, "verification") || is_on(saved, "verification") {
        return None;
    }
    let channel = next["verification"]["channel"].as_str();
    let there = dc["channels"].as_array().is_some_and(|l| {
        l.iter()
            .any(|c| c["id"].as_str() == channel && channel.is_some())
    });
    (!there || !role_to_give(&next, dc)).then(|| {
        "Verification needs its channel and button first, and only the setup makes them.".into()
    })
}

/// The headline of a result. It says "protected" only when nothing is left, a protection works and
/// none waits for a person of a higher level (`waits`).
fn headline(report: &Value, protections: usize, waits: bool, server: &str) -> String {
    match (left_of(report).is_empty(), protections) {
        (true, n) if n == 0 || waits => format!("{server} is set up"),
        (true, _) => format!("{server} is protected"),
        _ if report["state"] == "stopped" => "Setup was stopped".into(),
        _ => "Setup is not finished yet".into(),
    }
}

/// The block shown now: the first one that must be solved, else the first. One at a time.
fn first_block(blocks: &[Value]) -> Option<&Value> {
    blocks
        .iter()
        .find(|b| b["may_skip"] != true)
        .or(blocks.first())
}

fn stars() -> impl IntoView {
    view! {
        <span class="sky-star s1" aria-hidden="true">{crate::icons::icon("star_four")}</span>
        <span class="sky-star s2" aria-hidden="true">{crate::icons::icon("star_four_hollow")}</span>
        <span class="sky-star s3" aria-hidden="true">{crate::icons::icon("star_four_hollow")}</span>
        <span class="sky-star s4" aria-hidden="true">{crate::icons::icon("star_four")}</span>
    }
}

fn hero(pose: impl Into<Signal<Brim>>) -> impl IntoView {
    let pose: Signal<Brim> = pose.into();
    view! { <div class="setup-sky">{stars()}<Pose pose=pose class="pose-setup" /></div> }
}

/// Where a link of the setup opens: a page of the dashboard in this tab, where the draft and the run
/// are, and Discord in a new one.
fn tab(url: &str) -> &'static str {
    match url.starts_with('/') {
        true => "_self",
        false => "_blank",
    }
}

/// The texts of a list from the server.
fn texts(v: &Value) -> Vec<String> {
    let l = v.as_array().into_iter().flatten();
    l.filter_map(|x| x.as_str().map(String::from)).collect()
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
    /// The person changed it, and it is not saved.
    #[prop(into, optional)]
    unsaved: Signal<bool>,
) -> impl IntoView {
    view! {
        <button type="button" class="pickcard" aria-pressed=move || picked.get().to_string() disabled=move || locked.get().is_some()
            on:click=move |_| flip.run(!picked.get_untracked())>
            <span class="pickmark" aria-hidden="true"></span>
            {move || unsaved.get().then(|| view! { <span class="chip pickunsaved">"Not saved"</span> })}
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
    // A draft of an older page: its run saved the settings from the page, so its end is no result
    // here. A run that this page saw go on is one.
    let mine_to_show = StoredValue::new(kept["started"].is_null());
    let (val, orig) = (RwSignal::new(json!({})), RwSignal::new(json!({})));
    // The version of `orig`: the start names it, so the server refuses changes made against an older one.
    let version = StoredValue::new(Value::Null);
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
    // The setup asked for last is the 1-click one: the choices of the steps stay, but are not sent.
    let quick = RwSignal::new(kept["quick"] == true);
    // The run on the server, and the result of a save section by section (no run); null otherwise.
    let (run, own) = (RwSignal::new(Value::Null), RwSignal::new(Value::Null));
    // What stands in the way of the setup, the screen that asked, and whether roles above Brim stay.
    let blocks = RwSignal::new(Vec::<Value>::new());
    let (from, skip_above) = (RwSignal::new(CHOICE), RwSignal::new(false));
    // The questions before a start are answered. The answer about loose channels, for the next try.
    // `answered`: the run whose questions were answered here, by the time it began.
    let (agreed, loose) = (RwSignal::new(false), RwSignal::new(None::<bool>));
    let answered = RwSignal::new(kept["answered"].clone());
    // The setup is being checked, started or saved: the buttons wait, so a second press starts nothing.
    let starting = RwSignal::new(false);
    let pending = move || starting.get();
    let (msg, need) = (Msg::default(), step_up());
    let side = use_context::<modules::Cfg>();
    let access = expect_context::<Access>();
    provide_context(Saved(orig));
    // Reads what it needs to know which part this person may change.
    let lacks_now = move |sec: &str| {
        let rank = mine.get();
        orig.with(|c| dc.with(|d| bars.with(|b| lacks(c, d, b, rank, sec))))
    };
    let can = move |sec: &str| untrack(|| lacks_now(sec)).is_none();
    provide_context(crate::form::Start(Signal::derive(move || {
        orig.with(|o| recommended(o, can))
    })));
    // The settings as stored and the draft on them, from a config answer.
    let take = move |v: &Value, set: &[Value]| {
        let c = config_of(v);
        version.set_value(v["version"].clone());
        orig.set(c.clone());
        val.set(with_choices(&c, set, can));
    };
    let chose = move || val.with_untracked(|v| orig.with_untracked(|o| choices(o, v, can)));
    // Brim's rescue key is for the account that owns the server in Discord.
    let own_key = move || mine.get() >= 4 && access.of("rescue") == "full";
    // The person left the rescue key's screen: the setup is over. A reload does not come here.
    let gone = key.clone();
    on_cleanup(move || {
        if screen.try_get_untracked() == Some(RESCUE) {
            if let Some(st) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
                let _ = st.remove_item(&gone);
            }
        }
    });

    let g = guild.clone();
    let restore = kept["set"].as_array().cloned().unwrap_or_default();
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
                take(&v, &restore);
                if screen.get_untracked() == RESCUE && !untrack(own_key) {
                    screen.set(CHOICE);
                }
                // A run and its result need no names, and Discord can be slow while a run goes on.
                if screen.get_untracked() == RUN {
                    loaded.set(true);
                }
                // The names first, so a set role or channel never shows as not found, and the
                // first screen knows which way to suggest.
                match api("GET", &format!("/api/guilds/{g}/discord"), None).await {
                    Ok(d) if !dc.is_disposed() => {
                        dc.set(d);
                        // The roles of the server say whether verification can go on.
                        if !loaded.get_untracked() {
                            take(&v, &restore);
                        }
                    }
                    Ok(_) => return,
                    Err(e) if !msg.text_disposed() => {
                        msg.err(format!("The channels and roles could not be loaded. Reload the page to see them: {e}"))
                    }
                    Err(_) => {}
                }
                loaded.try_set(true);
            }
            Ok(_) => return,
            Err(e) => {
                if !failed.is_disposed() {
                    failed.set(true);
                    msg.err(format!("The settings could not be loaded: {e}"));
                }
                return;
            }
        }
        match api("GET", &format!("/api/guilds/{g}/schema"), None).await {
            Ok(s) => _ = fields.try_set(s),
            Err(e) => msg.err(format!("The optional settings of the steps could not be loaded. Reload the page: {e}")),
        }
        // A failed read leaves it unknown; the check before a start says it again.
        let url = format!("/api/guilds/{g}/wizard/discord-settings");
        if let Ok(v) = api("GET", &url, None).await {
            weaker.try_set(Some(texts(&v["weaker"])));
        }
    });

    // Website has no Action: the draft says so at once, and the Action from before comes back with
    // another way to verify.
    let before_web = RwSignal::new(kept["action"].clone());
    Effect::new(move |_| {
        if !loaded.get() {
            return;
        }
        let mut was = before_web.get_untracked();
        let now = val.with(|c| web_action(c, &mut was));
        if before_web.with_untracked(|b| *b != was) {
            before_web.set(was);
        }
        if let Some(a) = now {
            val.update(|c| set_path(c, "verification.on_fail", a));
        }
    });

    // What is shown at the end: the save of this page, else the run.
    let report = Memo::new(move |_| own.with(|o| if o.is_null() { run.get() } else { o.clone() }));

    // Set by Discard changes: nothing writes the draft again.
    let dropped = StoredValue::new(false);
    // The browser keeps the choices until a setup is done with nothing left.
    let kept_at = key.clone();
    Effect::new(move |_| {
        let at = screen.get();
        let set = val.with(|v| orig.with(|o| choices(o, v, can)));
        // A block belongs to the screen that asked; an unfinished result shows again on the next visit.
        let keep = match at {
            BLOCKED => Some(from.get()),
            DONE if !left_of(&report.get()).is_empty() && own.with(Value::is_null) => Some(RUN),
            DONE => None,
            at => Some(at),
        };
        let v = json!({"screen": keep, "set": set, "quick": quick.get(), "discord": set_discord.get(), "admin": admin_chat.get(), "owner": owner_chat.get(), "staff": staff_chat.get(), "picks": picks.get(), "name": member_name.get(), "answered": answered.get(), "action": before_web.get()});
        if !loaded.get() || dropped.get_value() {
            return;
        }
        if let Some(st) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = match keep {
                None => st.remove_item(&key),
                Some(_) => st.set_item(&key, &v.to_string()),
            };
        }
    });

    // The run on the server: every second while it goes on, else every 5 seconds, so a run that
    // another tab or person started shows too. An answer to a question asked before a start is old.
    let (turn, reading) = (StoredValue::new(0u32), StoredValue::new(false));
    let g = guild.clone();
    let load_run = move || {
        if reading.try_get_value() != Some(false) {
            return;
        }
        reading.set_value(true);
        let (g, asked) = (g.clone(), turn.get_value());
        spawn_local(async move {
            let r = api("GET", &format!("/api/guilds/{g}/wizard/auto-setup"), None).await;
            if turn.try_get_value() != Some(asked) {
                return;
            }
            reading.set_value(false);
            if let Ok(v) = r {
                if run.with_untracked(|was| *was != v) {
                    run.set(v)
                }
            }
        })
    };
    load_run();
    let now = RwSignal::new(js_sys::Date::now() / 1000.0);
    let tick = {
        let (load_run, n) = (load_run.clone(), StoredValue::new(0u32));
        // replay: the run of the setup
        set_interval_with_handle(
            move || {
                n.update_value(|n| *n += 1);
                now.set(js_sys::Date::now() / 1000.0);
                if screen.get_untracked() == RUN || n.get_value() % 5 == 0 {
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

    // The state on the server decides: a run that goes on shows on every page of the setup, and its
    // end shows its result where the run was in view.
    let g = guild.clone();
    Effect::new(move |_| {
        let (busy, end, known) = run.with(|v| (busy_state(v), ended(v), !v.is_null()));
        let at = screen.get();
        // The access of the person comes with the settings; the names of the server can come later.
        if bars.with(Value::is_null) || !loaded.get() && !busy {
            return;
        }
        // A key that is shown stays until the person leaves its screen.
        if at == RESCUE {
            return;
        }
        if busy {
            mine_to_show.set_value(true);
            own.set(Value::Null);
            if !loaded.get_untracked() {
                loaded.set(true);
            }
            if at != RUN {
                screen.set(RUN);
            }
        } else if at == RUN && end && mine_to_show.get_value() {
            screen.set(DONE);
            // What the run saved, for the next try and for the rest of the dashboard.
            let g = g.clone();
            spawn_local(async move {
                modules::Cfg::reload(&g).await;
                let r = api("GET", &format!("/api/guilds/{g}/config"), None).await;
                if let (Ok(v), false) = (r, val.is_disposed()) {
                    take(&v, &chose());
                }
                // The names of what the run made. The settings can be newer by now, so only the draft is built again.
                let r = api("GET", &format!("/api/guilds/{g}/discord"), None).await;
                if let (Ok(d), false) = (r, val.is_disposed()) {
                    let set = chose();
                    dc.set(d);
                    val.set(orig.with_untracked(|o| with_choices(o, &set, can)));
                }
            });
        } else if at == RUN && known {
            screen.set(CHOICE);
        }
    });

    // The settings of the setup asked for: Brim's own for 1-click, else those of the steps.
    let wanted = move || {
        let mut c = match quick.get_untracked() {
            true => orig.with_untracked(|o| recommended(o, can)),
            false => val.get_untracked(),
        };
        end_test_mode(&mut c, can);
        c
    };

    // Saves each section of `set` on top of what is stored now, without a run.
    type Sent = Box<dyn FnOnce(Value)>;
    let send = {
        let g = guild.clone();
        move |set: std::rc::Rc<dyn Fn() -> Vec<(String, Value)>>, ok: Sent| {
            let g = g.clone();
            let make = move || {
                let (g, set) = (g.clone(), set.clone());
                let only_on = move |sec: &str| untrack(|| access.weaker(sec)).is_some();
                guard(starting, async move {
                    let set = may_send(set(), only_on);
                    let now = api("GET", &format!("/api/guilds/{g}/config"), None).await?;
                    let base = config_of(&now);
                    let mut next = base.clone();
                    for (p, v) in &set {
                        set_path(&mut next, p, v.clone());
                    }
                    let mut last = json!({"version": now["version"]});
                    let (mut refused, mut saved) = (vec![], base.clone());
                    for (sec, value) in next.as_object().into_iter().flatten() {
                        if *value == base[sec.as_str()] {
                            continue;
                        }
                        let body = json!({"expected_version": last["version"], "value": value});
                        let url = format!("/api/guilds/{g}/config/{sec}");
                        match api("PUT", &url, Some(body)).await {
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
                                let name = step_name(sec);
                                refused.push(json!({"step": name, "text": format!("{name} was not saved. {e}"), "action": {"kind": "again", "label": "Try again"}}));
                                // Someone else may have saved in between: go on from their version.
                                let url = format!("/api/guilds/{g}/config");
                                last = json!({"version": api("GET", &url, None).await?["version"]});
                            }
                        }
                    }
                    // Which parts work now is the server's to say.
                    let on = api("GET", &format!("/api/guilds/{g}/wizard/on"), None).await?;
                    refused.extend(not_working(&saved, &on));
                    Ok(
                        json!({"left": refused, "config": saved, "version": last["version"], "on": on}),
                    )
                })
            };
            run_change_resumable(make, msg, need, ok);
        }
    };
    // Below Trusted Admin, where no run starts: saves each changed section.
    let apply = {
        let send = send.clone();
        move || {
            let set = move || orig.with_untracked(|o| changes(o, &wanted()));
            send(
                std::rc::Rc::new(set),
                Box::new(move |v| {
                    // What is stored now; what was refused stays a change in the draft.
                    own.set(json!({"state": "done", "on": v["on"], "left": v["left"]}));
                    take(&v, &chose());
                    screen.set(DONE);
                }),
            );
        }
    };

    // Leaving with changes asks. The setup has no save of its own, so they are asked about here.
    let mine_set = move || val.with_untracked(|v| orig.with_untracked(|o| own_set(o, v, can)));
    // What only a run does: the choices under Advanced that are no setting.
    let run_only = move || {
        let mut l: Vec<&str> = vec![];
        if mine.get_untracked() >= 3 {
            let unticked = !set_discord.get_untracked()
                && weaker.with_untracked(|w| w.as_ref().is_some_and(|w| !w.is_empty()));
            for (on, what) in [
                (!staff_chat.get_untracked(), "no staff chat"),
                (admin_chat.get_untracked(), "the Admin-only chat"),
                (owner_chat.get_untracked(), "the Owner-only chat"),
                (
                    picks.with_untracked(|p| !p.is_empty()),
                    "the extra log channels",
                ),
                (
                    member_name.with_untracked(|n| !n.trim().is_empty()),
                    "the name of the member role",
                ),
                (unticked, "Discord’s own settings as they are"),
            ] {
                if on {
                    l.push(what);
                }
            }
        }
        l
    };
    let unsaved = move || {
        loaded.get_untracked()
            && matches!(screen.get_untracked(), CHOICE..=LAST_STEP | BLOCKED)
            && mine.get_untracked() >= 2
            && (!mine_set().is_empty() || !run_only().is_empty())
    };
    // The same, for what the page shows: read again after each change.
    let not_saved = Memo::new(move |_| {
        val.track();
        orig.track();
        screen.track();
        loaded.track();
        staff_chat.track();
        admin_chat.track();
        owner_chat.track();
        picks.track();
        member_name.track();
        set_discord.track();
        mine.track();
        weaker.track();
        unsaved()
    });
    let forget_run_only = move || {
        set_discord.set(true);
        admin_chat.set(false);
        owner_chat.set(false);
        staff_chat.set(true);
        picks.set(vec![]);
        member_name.set(String::new());
    };
    // Discard: the next visit shows what is really on.
    let discard = move || {
        dropped.set_value(true);
        if let Some(st) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = st.remove_item(&kept_at);
        }
    };
    let stuck = move || {
        let dc = dc.get_untracked();
        let why = orig.with_untracked(|o| needs_run(o, &mine_set(), &dc));
        why.or_else(|| {
            let only = run_only();
            (mine_set().is_empty() && !only.is_empty())
                .then(|| format!("Only the setup can do this: {}.", list(&only)))
        })
    };
    let kept_toast = use_context::<Kept>().map(|k| k.0);
    let save_own = {
        let send = send.clone();
        move || {
            send(
                std::rc::Rc::new(mine_set),
                Box::new(move |v| {
                    let refused: Vec<String> = v["left"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|l| l["action"]["kind"] == "again")
                        .filter_map(|l| l["text"].as_str().map(String::from))
                        .collect();
                    take(&v, &chose());
                    forget_run_only();
                    match refused.is_empty() {
                        true => kept_toast.unwrap_or(msg).done("Saved!"),
                        false => msg.err(refused.join(" ")),
                    }
                }),
            )
        }
    };
    crate::guard::guard(
        unsaved,
        move || starting.try_get_untracked() == Some(true),
        stuck,
        save_own,
    )
    .lines(move || {
        let set = mine_set();
        let mut l = orig.with_untracked(|o| said(o, &set));
        let only = run_only();
        if !only.is_empty() && !set.is_empty() {
            l.push(format!(
                "Only the setup does this, so Save changes leaves it out: {}.",
                list(&only)
            ));
        }
        l
    })
    .discard(discard)
    .fix("Go on with setup", move || {
        if screen.get_untracked() == CHOICE {
            screen.set(FIRST)
        }
    });

    // Discord's own settings that the setup asked for changes. What could not be read is not chosen.
    let raises = move || {
        let on = quick.get_untracked() || set_discord.get_untracked();
        let read = weaker.get_untracked().filter(|_| on);
        read.unwrap_or_default()
    };
    // The whole draft, as the check and the start both send it.
    let asked = move || {
        let draft = wanted();
        let one = quick.get_untracked();
        let logs = picks.get_untracked();
        let name = Some(member_name.get_untracked()).filter(|n| !one && !n.trim().is_empty());
        let (admin, owner, staff) = (
            !one && admin_chat.get_untracked(),
            !one && owner_chat.get_untracked(),
            one || staff_chat.get_untracked(),
        );
        let custom = !one && (name.is_some() || !logs.is_empty() || admin || owner || !staff);
        json!({
            "expected_version": version.get_value(),
            "logs": custom.then_some(logs),
            "member_name": name,
            "admin_chat": admin,
            "owner_chat": owner,
            "staff_chat": staff,
            "move_loose": loose.get_untracked(),
            "golden": is_on(&draft, "catch"),
            "set": orig.with_untracked(|o| changes(o, &draft)),
            "discord": !raises().is_empty(),
            "chosen": orig.with_untracked(|o| chosen(o, &draft)),
            "skip_above": skip_above.get_untracked(),
        })
    };

    // Starts the run with the whole draft in one request. The server answers with a question about
    // loose channels, with what stands in the way, or that the run started.
    type Start = std::rc::Rc<dyn Fn()>;
    let again = StoredValue::new_local(None::<Start>);
    let block = move |list: Vec<Value>| {
        if screen.get_untracked() != BLOCKED {
            from.set(screen.get_untracked());
        }
        blocks.set(list);
        screen.set(BLOCKED);
    };
    let g = guild.clone();
    let start = {
        let load_run = load_run.clone();
        move || {
            let (g, load_run) = (g.clone(), load_run.clone());
            let read = load_run.clone();
            let make = move || {
                let (g, read) = (g.clone(), read.clone());
                guard(starting, async move {
                    let url = format!("/api/guilds/{g}/wizard/auto-setup");
                    let mut tries = 0;
                    loop {
                        let r = api("POST", &url, Some(asked())).await;
                        let Err(e) = &r else { return r };
                        if val.is_disposed() {
                            return r;
                        }
                        if e != "config changed, reload" || tries == 3 {
                            // Refused because another tab or person started one: that one shows.
                            read();
                            return r;
                        }
                        // Another save came in between: the person's own choices go on top of it.
                        tries += 1;
                        let v = api("GET", &format!("/api/guilds/{g}/config"), None).await?;
                        if val.is_disposed() {
                            return r;
                        }
                        take(&v, &on_top_of(&config_of(&v), chose()));
                    }
                })
            };
            run_resumable(make, msg, need, move |v| {
                if let Some(n) = v["ask_loose"].as_u64() {
                    let a = Ask::new("Move your loose channels?")
                        .text(format!("{n} {} outside a category. Brim can move {} into Text Channels and Voice Channels.", if n == 1 { "channel is" } else { "channels are" }, if n == 1 { "it" } else { "them" }))
                        .yes("Move them")
                        .alt("Leave them");
                    return ask(a, move |answer| {
                        loose.set(Some(answer != ALT));
                        if let Some(f) = again.with_value(Clone::clone) {
                            f()
                        }
                    });
                }
                if let Some(b) = v["blocks"].as_array().filter(|b| !b.is_empty()) {
                    return block(b.clone());
                }
                answered.set(v["began"].clone());
                // The names of the steps are there at once; an answer that is on its way is from before.
                turn.update_value(|t| *t += 1);
                reading.set_value(false);
                run.update(|r| {
                    if !r.is_object() {
                        *r = json!({});
                    }
                    for (k, v) in [
                        ("state", json!("running")),
                        ("began", v["began"].clone()),
                        ("step", json!(0)),
                        ("steps", json!([])),
                        ("note", Value::Null),
                        ("stopping", json!(false)),
                        ("wait_until", Value::Null),
                        ("giving", Value::Null),
                        ("on", json!([])),
                        ("left", json!([])),
                    ] {
                        r[k] = v;
                    }
                });
                load_run();
            });
        }
    };
    again.set_value(Some(std::rc::Rc::new(start.clone())));

    // What the setup takes from people, from the last check.
    let says = RwSignal::new(Vec::<String>::new());
    // The questions before anything changes: who loses roles, then the channels.
    let questions = {
        let g = guild.clone();
        move || {
            if agreed.get_untracked() {
                return start();
            }
            let start = start.clone();
            let draft = wanted();
            let enforce = |v: &Value| v["misc"]["enforce_permits"] == json!(true);
            let asks_first = enforce(&draft) && !orig.with_untracked(enforce);
            let create = move || {
                let l = orig.with_untracked(|o| {
                    dc.with_untracked(|d| facts(o, &draft, d, says.get_untracked(), &raises()))
                });
                let a = Ask::new("Create channels?").lines(l).yes("Create Channels");
                ask(a, move |_| {
                    agreed.set(true);
                    start()
                })
            };
            if asks_first {
                let busy = move |b: bool| starting.set(b);
                crate::form::ask_enforce(g.clone(), "Turn on and continue", busy, create);
            } else {
                create()
            }
        }
    };

    // Asks what stands in the way: something does, so the block screen shows it; nothing does, so the
    // setup goes on. `quiet`: the page asks by itself, so a failed answer says nothing, and a press
    // does not wait for it: the answer to an older question (`look`) counts for nothing.
    let (checking, look) = (StoredValue::new(false), crate::common::Newest::new());
    let g = guild.clone();
    let check = move |quiet: bool| {
        if quiet && checking.get_value() {
            return;
        }
        checking.set_value(true);
        let this = look.start();
        if !quiet {
            starting.set(true);
        }
        let (g, questions, was) = (g.clone(), questions.clone(), screen.get_untracked());
        spawn_local(async move {
            let url = format!("/api/guilds/{g}/wizard/auto-setup/check");
            let r = api("POST", &url, Some(asked())).await;
            if !this() {
                return;
            }
            checking.set_value(false);
            if !quiet {
                starting.set(false);
            }
            // The person went to another screen meanwhile.
            if screen.get_untracked() != was {
                return;
            }
            let skip = skip_above.get_untracked();
            if let Ok(v) = &r {
                says.set(texts(&v["says"]));
                weaker.set(Some(texts(&v["weaker"])));
            }
            let list: Vec<Value> = match &r {
                Ok(v) => v["blocks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| !(skip && b["may_skip"] == true))
                    .cloned()
                    .collect(),
                // Nobody is asked with an old list, or with none.
                Err(e) if was == BLOCKED || !agreed.get_untracked() => {
                    if !quiet {
                        msg.err(e.clone());
                    }
                    return;
                }
                // Asked and answered: the start checks the same again.
                Err(_) => vec![],
            };
            if !list.is_empty() {
                return block(list);
            }
            if was == BLOCKED {
                screen.set(from.get_untracked());
            }
            questions()
        })
    };
    let poll = {
        let check = check.clone();
        // replay: the check before the setup
        set_interval_with_handle(
            move || {
                if screen.get_untracked() == BLOCKED && !starting.get_untracked() {
                    check(true)
                }
            },
            // Each look costs Brim four reads of Discord.
            std::time::Duration::from_secs(10),
        )
    };
    on_cleanup(move || {
        if let Ok(h) = poll {
            h.clear()
        }
    });

    // The one way a setup starts: a new one asks its questions, "try again" keeps the answers.
    let begin = {
        let (check, apply) = (check.clone(), apply.clone());
        move |fresh: bool| {
            // Auto Setup is for Trusted Admins and up; others save what they may change.
            if mine.get_untracked() < 3 {
                return apply();
            }
            // The result can be of a run that another person started: then nobody answered here.
            let fresh = fresh
                || answered
                    .with_untracked(|a| a.is_null() || run.with_untracked(|r| r["began"] != *a));
            agreed.set(!fresh);
            if fresh {
                loose.set(None);
                skip_above.set(false);
            }
            check(false)
        }
    };

    // A new screen starts at its top and moves in: from below going on, from above going back. The run
    // turns into its result in place, so the page is never empty between the two.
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
            // The pressed button is gone: the keyboard goes on from the new headline, not from the page's top.
            let el = el.clone();
            request_animation_frame(move || {
                use wasm_bindgen::JsCast;
                let h = el.query_selector("h1").ok().flatten();
                if let Some(h) = h.and_then(|h| h.dyn_into::<web_sys::HtmlElement>().ok()) {
                    let _ = h.set_attribute("tabindex", "-1");
                    let _ = h.focus();
                }
            });
        }
        let side = match was {
            Some(RUN) if at == DONE => return Some(at),
            Some(w) if place(at) > place(w) => crate::motion::From::Below,
            Some(_) => crate::motion::From::Above,
            None => crate::motion::From::Here,
        };
        crate::motion::enter(&el, side);
        Some(at)
    });

    let locked = move |sec: &'static str| {
        Signal::derive(move || {
            if let Some(need) = lacks_now(sec) {
                return Some(format!("Only {} can change this.", level_name(&need)));
            }
            // It is on, and this person may only turn it on.
            let who = access
                .weaker(sec)
                .filter(|_| orig.with(|c| is_on(c, sec)))?;
            Some(format!("Only {who} can turn this off."))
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
            let unsaved = Signal::derive(move || {
                let set = val.with(|v| orig.with(|o| own_set(o, v, can)));
                set.iter().any(|(p, _)| p.split('.').next() == Some(sec))
            });
            view! { <PickCard name icon text picked locked=locked(sec) flip unsaved /> }
        };

    let dots = move |at: usize| {
        view! { <div class="setup-progress">
            <div class="setup-dots" aria-hidden="true">{(0..4).map(|i| view! { <i class:on=i == at class:done=i < at></i> }).collect_view()}</div>
            <span class="muted" role="status">{move || format!("Step {} of 4{}", at + 1, if not_saved.get() { " · Not saved yet" } else { "" })}</span>
        </div> }
    };

    let g = guild.clone();
    // Only what the person may change: a value of another level would make the server refuse the setup.
    let open_to = move |sec: &str| {
        // The Lockdown page itself is open to more people than its settings.
        let page = match sec {
            "lockdown" => "lockdown_settings",
            sec => sec,
        };
        access.of(page) == "full"
            && access.weaker(sec).is_none()
            && may(&bars.get(), mine.get(), sec)
    };
    let advanced = move |at: usize| {
        let g = g.clone();
        // The channels and names of the run are for whoever may start one.
        let runs = mine.get_untracked() >= 3;
        if !(runs && at < 3)
            && !ADVANCED[at]
                .iter()
                .flat_map(|(_, f)| f.iter())
                .any(|(sec, _)| open_to(sec))
        {
            return ().into_any();
        }
        view! { <details class="adv setup-adv">
            <summary>"Advanced"<crate::common::FoldArrow /></summary>
            <div class="card setup-fields">
                {move || {
                    let schema = fields.get();
                    ADVANCED[at].iter().map(|(card, list)| {
                        // A field sits in the schema section of its page, which may not be the section it is saved in.
                        let found: Vec<Value> = list.iter().filter(|(sec, _)| open_to(sec)).filter_map(|(sec, path)| {
                            let mut f = schema.as_array()?.iter().find_map(|s| s["fields"].as_array()?.iter()
                                .find(|f| f["path"] == *path && f["section"].as_str().or(s["name"].as_str()) == Some(*sec)))?.clone();
                            f["path"] = json!(format!("{sec}.{path}"));
                            Some(f)
                        }).collect();
                        (!found.is_empty()).then(|| view! {
                            <h3>{*card}</h3>
                            {(*card == "Verification" && runs).then(|| view! { <div class="row"><label>"Name for a new member role"</label><input type="text" maxlength="100" aria-label="Name for a new member role" placeholder="Member" prop:value=move || member_name.get() on:input=move |e| member_name.set(event_target_value(&e)) /></div> })}
                            {found.into_iter().map(|f| view! { <Field f val dc /> }).collect_view()}
                        })
                    }).collect_view()
                }}
                {(at == 1 && runs).then(|| view! { <h3>"Staff chats"</h3><div class="custom">
                    <label><input type="checkbox" prop:checked=move || staff_chat.get() on:change=move |e| staff_chat.set(event_target_checked(&e)) />" Staff chat and voice"</label>
                    <label><input type="checkbox" prop:checked=move || admin_chat.get() on:change=move |e| admin_chat.set(event_target_checked(&e)) />" Admin-only chat"</label>
                    <label><input type="checkbox" prop:checked=move || owner_chat.get() on:change=move |e| owner_chat.set(event_target_checked(&e)) />" Owner-only chat"</label>
                </div> })}
                {(at == 2 && runs).then(|| view! { <div class="custom"><fieldset><legend>"Extra log channels"</legend>
                    <div class="cols">{OPTIONAL_LOGS.iter().map(|(name, label)| view! { <label><input type="checkbox" prop:checked=move || picks.get().iter().any(|p| p == name) on:change=move |e| picks.update(|l| if event_target_checked(&e) { l.push(name.to_string()) } else { l.retain(|p| p != name) }) />" "{*label}</label> }).collect_view()}</div>
                </fieldset></div> })}
            </div>
            {(at == 1).then(|| view! { <crate::permits::StaffRole guild=g.clone() /> })}
        </details> }.into_any()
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

    // A person who may change nothing.
    let looks = move || mine.get() < 2;
    let keyed = RwSignal::new(false);
    let g = guild.clone();
    // The run and its result are one view, so the page is not built anew between them.
    let shown = Memo::new(move |_| match screen.get() {
        DONE => RUN,
        n => n,
    });
    let body = move || {
        let g = g.clone();
        let at = shown.get();
        if failed.get() {
            return view! {
                <Pose pose=Brim::Shrug class="pose-setup" /><h1>"Setup could not load"</h1>
                <div class="setup-acts"><button type="button" on:click=|_| { let _ = window().location().reload(); }>"Try again"</button></div>
            }.into_any();
        }
        if !loaded.get() {
            return view! { <p class="wait-below"><Working /></p> }.into_any();
        }
        match at {
            CHOICE => {
                let begin = begin.clone();
                view! {
                    {hero(Brim::Waving)}
                    <h1>{move || format!("Let’s protect {}", server.get())}</h1>
                    <div class="setup-choice">
                        <button type="button" class="setup-way" class:main=move || !used() disabled=move || pending() || looks() on:click=move |_| { quick.set(true); begin(true) }><b>"1-click setup"</b><span>{busy_label(pending, "Brim’s recommended settings")}</span></button>
                        <button type="button" class="setup-way" class:main=used disabled=pending on:click=move |_| screen.set(FIRST)><b>"Choose myself"</b><span>"4 short steps"</span></button>
                    </div>
                    <Show when=used><p class="setup-why">"Your server already has channels, so we suggest you choose yourself."</p></Show>
                    <p class="muted" role="status">{move || if looks() { "You can look at this server, but not set it up." } else if not_saved.get() { "Your changes are not saved yet." } else { "Your channels and roles are kept." }}</p>
                    <a class="btn discord" href=move || support("support_url") target="_blank" rel="noopener">{crate::icons::discord_logo()}{move || support("support_name")}</a>
                }.into_any()
            }
            FIRST..=LAST_STEP => {
                let step = at - FIRST;
                let begin = begin.clone();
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
                        <button type="button" disabled=move || pending() || (at == LAST_STEP && (no_channel() || looks())) on:click=move |_| if at < LAST_STEP { screen.set(at + 1) } else { quick.set(false); begin(true) }>{busy_label(pending, if at < LAST_STEP { "Next" } else { "Set up" })}</button>
                    </div>
                    {advanced.clone()(step)}
                }.into_any()
            }
            BLOCKED => {
                let (again, anyway) = (check.clone(), check.clone());
                let now = Memo::new(move |_| blocks.with(|b| first_block(b).cloned()).unwrap_or_default());
                let all_skip = move || blocks.with(|b| !b.is_empty() && b.iter().all(|b| b["may_skip"] == true));
                let part = move |k: &'static str| now.with(|b| b[k].as_str().unwrap_or_default().to_string());
                view! {
                    {hero(Brim::PointingLeft)}
                    <h1>"One thing to do first"</h1>
                    <p class="setup-block">{move || part("text")}</p>
                    <p class="setup-fix"><b>{move || part("fix")}</b></p>
                    <div class="setup-acts">
                        <Show when=move || !part("url").is_empty()><a class="btn" href=move || part("url") target=move || tab(&part("url")) rel="noopener">{move || if part("kind") == "permissions" { "Give the permissions" } else { "Open Discord" }}</a></Show>
                        <button type="button" class:ghost=move || !part("url").is_empty() disabled=pending on:click=move |_| again(false)>{busy_label(pending, "Check again")}</button>
                    </div>
                    <p class="muted" role="status">"Setup goes on by itself when this is done."</p>
                    <div class="setup-acts">
                        <button type="button" class="ghost" disabled=pending on:click=move |_| screen.set(from.get_untracked())>"Back"</button>
                        <Show when=all_skip><button type="button" class="ghost" disabled=pending on:click={ let f = anyway.clone(); move |_| { skip_above.set(true); f(false) } }>"Set up anyway"</button></Show>
                    </div>
                }.into_any()
            }
            RUN => {
                let g2 = g.clone();
                let going = move || screen.get() == RUN;
                let halting = RwSignal::new(false);
                let stop = move |_| {
                    let g = g2.clone();
                    run_act(guard(halting, async move { api("POST", &format!("/api/guilds/{g}/wizard/auto-setup/stop"), None).await }), msg, need, move |_| run.update(|r| r["stopping"] = json!(true)));
                };
                // The rows stay on the page and only change their colour: a row made anew each second started over.
                let names = Memo::new(move |_| run.with(|v| v["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect::<Vec<_>>()));
                let row = move |i: usize, name: String| {
                    let state = Memo::new(move |_| run.with(|v| {
                        let done = v["steps"].as_array().into_iter().flatten().find(|r| r["step"] == name.as_str());
                        match done {
                            Some(r) if r["failed"] == true => "err",
                            Some(r) if r["note"].is_string() => "warn",
                            Some(_) => "ok",
                            None if busy_state(v) && v["step"].as_u64() == Some(i as u64) => "run",
                            None => "",
                        }
                    }));
                    move || state.get()
                };
                let on = Memo::new(move |_| report.with(|r| protections().filter(|p| r["on"].as_array().is_some_and(|l| l.iter().any(|x| x == p.0))).map(|p| (p.1, p.2)).collect::<Vec<_>>()));
                let left = Memo::new(move |_| report.with(left_of));
                // The parts that wait for someone else. The names of the levels are the same as on the cards.
                let waits = Memo::new(move |_| orig.with(|c| out_of_reach(c, lacks_now)));
                // Why it ended early, in whole.
                let why = Memo::new(move |_| report.with(|r| r["note"].as_str().map(String::from)));
                let (begin, g3) = (begin.clone(), g.clone());
                let todo = move || left.get().into_iter().enumerate().map(|(i, (texts, act))| {
                    let label = act["label"].as_str().unwrap_or_default().to_string();
                    let begin = begin.clone();
                    let button = match act["kind"].as_str() {
                        // Only Trusted Admins and up start a run; a save of this page is everyone's own.
                        Some("again") if own.with(Value::is_null) && mine.get() < 3 => ().into_any(),
                        Some("again") => view! { <button type="button" class:ghost=i != 0 disabled=pending on:click=move |_| begin(false)>{move || if pending() { view! { <Working /> }.into_any() } else { label.clone().into_any() }}</button> }.into_any(),
                        Some("url") => view! { <a class="btn" class:ghost=i != 0 href=act["url"].as_str().unwrap_or_default().to_string() target=tab(act["url"].as_str().unwrap_or_default()) rel="noopener">{label}</a> }.into_any(),
                        _ => view! { <a class="btn" class:ghost=i != 0 href=format!("#/{g3}/overview")>{if label.is_empty() { "Go to Overview".to_string() } else { label }}</a> }.into_any(),
                    };
                    view! { <div class="card row"><ul class="checks warn">{texts.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}</ul>{button}</div> }
                }).collect_view();
                view! {
                    {hero(Signal::derive(move || if going() { Brim::LookingCloser } else if left.with(Vec::is_empty) { Brim::OnGuard } else { Brim::PointingLeft }))}
                    <h1>{move || if going() { format!("Setting up {}", server.get()) } else { report.with(|r| headline(r, on.with(Vec::len), !waits.with(Vec::is_empty), &server.get())) }}</h1>
                    <Show when=going>
                        <ul class="checks card setup-run">{move || names.get().into_iter().enumerate().map(|(i, t)| view! { <li style=format!("--i:{i}") class=row(i, t.clone())>{t.clone()}</li> }).collect_view()}</ul>
                        <p class="setup-now" role="status"><Working /><span>{move || run.with(|v| progress(v, now.get()))}</span></p>
                    </Show>
                    <Show when=move || !going()>
                        {move || why.get().map(|w| view! { <p class="setup-block">{w}</p> })}
                        <p class="muted" role="status">{move || match on.with(Vec::len) { 0 => "No protection is on yet.".to_string(), 1 => "1 protection is on.".to_string(), n => format!("{n} protections are on.") }}</p>
                        <Show when=move || !on.with(Vec::is_empty)><div class="chips setup-chips">{move || on.get().into_iter().map(|(name, icon)| view! { <span class="chip">{crate::icons::icon(icon)}{name}</span> }).collect_view()}</div></Show>
                    </Show>
                    <Show when=move || !going()>{move || waits.get().into_iter().map(|(who, names)| view! { <p class="muted">{format!("Only {} can turn on {}.", level_name(&who), list(&names))}</p> }).collect_view()}</Show>
                    <Show when=move || !going() && !left.with(Vec::is_empty)><div class="setup-left">{todo.clone()}</div></Show>
                    <div class="setup-acts">
                        <Show when=move || going() && { mine.get() >= 3 }><button type="button" class="ghost" disabled=move || halting.get() || run.with(|v| v["stopping"] == true) on:click=stop.clone()>{busy_label(move || halting.get(), "Stop")}</button></Show>
                        <Show when=move || !going()>
                            <Show when=move || !left.with(Vec::is_empty)><button type="button" class="ghost" disabled=pending on:click=move |_| { own.set(Value::Null); screen.set(CHOICE) }>"Back"</button></Show>
                            {let g = g.clone(); move || match own_key() {
                                true => view! { <button type="button" class:ghost=move || !left.with(Vec::is_empty) disabled=pending on:click=move |_| screen.set(RESCUE)>"Next: rescue key"</button> }.into_any(),
                                false => view! { <a class="btn" class:ghost=move || !left.with(Vec::is_empty) href=format!("#/{g}/overview")>"Go to Overview"</a> }.into_any(),
                            }}
                        </Show>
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

    /// A refused save names the step, not the section.
    #[test]
    fn the_golden_channel_keeps_its_name_when_refused() {
        assert_eq!(step_name("catch"), "Golden channel");
    }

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
    fn a_leave_names_and_saves_only_what_the_person_changed() {
        let saved = json!({"joinraid": {"enabled": true, "voice": {"enabled": true}}});
        let mut draft = recommended(&saved, |_| true);
        assert!(own_set(&saved, &draft, |_| true).is_empty());
        turn_off(&mut draft, "joinraid");
        let set = own_set(&saved, &draft, |_| true);
        assert!(
            set.iter().all(|(p, _)| p.starts_with("joinraid.")),
            "{set:?}"
        );
        assert_eq!(
            said(&saved, &set),
            ["Join Raid goes off. Your server loses this protection."]
        );
    }

    #[test]
    fn a_new_server_with_no_click_has_nothing_to_save() {
        let saved = json!({});
        let draft = recommended(&saved, |_| true);
        assert!(own_set(&saved, &draft, |_| true).is_empty());
    }

    #[test]
    fn verification_goes_on_only_with_its_channel_and_role() {
        let on = [("verification.enabled".to_string(), json!(true))];
        let saved = json!({"verification": {"enabled": false}});
        let dc = json!({"channels": [{"id": "5"}], "roles": [{"id": "7", "position": 1}]});
        assert!(needs_run(&saved, &on, &dc).is_some());
        let ready = json!({"verification": {"enabled": false, "channel": "5", "roles": ["7"]}});
        assert!(needs_run(&ready, &on, &dc).is_none());
        assert!(needs_run(&ready, &[], &dc).is_none());
    }

    #[test]
    fn nothing_starts_unseen_with_a_module() {
        let saved = json!({"modules": {"community": false, "server_joins": false},
            "reaction_roles": {"enabled": true}, "sticky_roles": {"enabled": true},
            "joingate": {"enabled": true}});
        let mut d = saved.clone();
        assert_eq!(also_starts(&saved, &d), None);
        turn_on(&mut d, "greetings");
        assert!(is_on(&d, "sticky_roles"), "its card shows on");
        assert_eq!(
            also_starts(&saved, &d).as_deref(),
            Some("Forms and Reaction Roles start too, because the Community module is turned on again.")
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

    #[test]
    fn a_kept_choice_counts_only_where_nothing_changed_since() {
        let saved = json!({"raider_list": {"enabled": true}, "automod": {"enabled": true}});
        let set = [
            json!(["raider_list.enabled", false, true]),
            // Changed elsewhere since the choice.
            json!(["automod.enabled", false, null]),
            // Made by a person of a higher level.
            json!(["antinuke.enabled", false, null]),
        ];
        let d = with_choices(&saved, &set, |sec| sec != "antinuke");
        assert_eq!(d["raider_list"]["enabled"], json!(false));
        assert_eq!(d["automod"]["enabled"], json!(true));
        assert!(d["antinuke"].is_null());
        // The browser keeps the choice and nothing of the recommended values.
        let mut kept = choices(&saved, &d, |sec| sec != "antinuke");
        assert_eq!(kept.pop(), Some(set[0].clone()));
        assert!(kept.is_empty());
    }

    /// Another save came in between: the choices of the person win, and the rest of it stays.
    #[test]
    fn own_choices_go_on_top_of_a_newer_config() {
        let saved = json!({"automod": {"enabled": true}, "raider_list": {"enabled": true}});
        let set = vec![json!(["automod.enabled", false, true])];
        let newer = json!({"automod": {"enabled": null}, "raider_list": {"enabled": false}});
        let d = with_choices(&newer, &on_top_of(&newer, set.clone()), |_| true);
        assert_eq!(d["automod"]["enabled"], json!(false));
        assert_eq!(d["raider_list"]["enabled"], json!(false));
        assert_eq!(on_top_of(&saved, set.clone()), set);
    }

    /// The server refuses a whole part for one value the person may not set.
    #[test]
    fn only_switches_that_go_on_are_sent_for_a_part_that_can_only_go_on() {
        let v = |p: &str, v: Value| (p.to_string(), v);
        let on = v("automod.filters.invites.enabled", json!(true));
        let free = v("tickets.ping_roles", json!([]));
        let set = vec![
            on.clone(),
            v("automod.heat.max", json!(9)),
            v("joingate.enabled", json!(false)),
            v("joingate.require_all", json!(true)),
            free.clone(),
        ];
        assert_eq!(may_send(set, |s| s != "tickets"), vec![on, free]);
    }

    #[test]
    fn a_part_waits_for_the_level_that_can_turn_it_on() {
        let bars = json!({"antinuke": {"level": "owner"}, "panic": {"level": "owner"}, "catch": {"level": "admin"}, "modules": {"level": "admin"}});
        let dc = json!({"roles": [{"id": "7", "position": 1}, {"id": "9", "position": 5}], "bot_roles": ["9"]});
        let of = |c: &Value, rank| out_of_reach(c, |sec| lacks(c, &dc, &bars, rank, sec));
        let off = json!({});
        assert!(of(&off, 4).is_empty());
        let owner = ("owner".to_string(), vec!["Anti Nuke", "Panic mode"]);
        assert_eq!(of(&off, 3), vec![owner.clone()]);
        // Below Trusted Admin nothing makes the role that verification gives.
        let admin = ("admin".to_string(), vec!["Verification", "Golden channel"]);
        assert_eq!(of(&off, 2), vec![admin, owner]);
        for (role, ok) in [("7", true), ("9", false), ("8", false)] {
            let c = json!({"lockdown": {"main_roles": [role]}});
            assert_eq!(
                lacks(&c, &dc, &bars, 2, "verification").is_none(),
                ok,
                "{role}"
            );
        }
        let c = json!({"modules": {"server_joins": false}});
        assert_eq!(
            lacks(&c, &dc, &bars, 2, "joingate").as_deref(),
            Some("admin")
        );
    }

    #[test]
    fn the_headline_never_claims_more_than_the_run_did() {
        let left = json!([{"step": "Roles", "text": "x", "action": {"kind": "again", "label": "Try again"}}]);
        let say = |r: Value, n| headline(&r, n, false, "Home");
        assert_eq!(
            say(json!({"state": "done", "left": []}), 3),
            "Home is protected"
        );
        assert_eq!(
            say(json!({"state": "done", "left": []}), 0),
            "Home is set up"
        );
        assert_eq!(
            say(json!({"state": "stopped", "left": []}), 3),
            "Setup was stopped"
        );
        for state in ["done", "failed", "cut"] {
            let t = say(json!({"state": state, "left": left}), 3);
            assert!(!t.contains("protected"), "{state}: {t}");
        }
        let done = json!({"state": "done", "left": []});
        assert_eq!(headline(&done, 3, true, "Home"), "Home is set up");
        // An end that names nothing still has a way on.
        assert_eq!(left_of(&json!({"state": "cut"}))[0].1["kind"], "again");
    }

    /// A save without a run can turn on a part that lacks its channel or role: the result names it.
    #[test]
    fn a_part_that_is_on_and_does_not_work_is_named() {
        let c = json!({"verification": {"enabled": true}, "automod": {"enabled": true}, "joingate": {"enabled": false}});
        let idle = not_working(&c, &json!(["automod"]));
        assert_eq!(idle.len(), 1, "{idle:?}");
        assert_eq!(
            idle[0]["text"],
            "Verification is on, but it does not work yet."
        );
        assert_eq!(idle[0]["action"]["kind"], "overview");
        assert!(not_working(&c, &json!(["automod", "verification"])).is_empty());
    }

    /// The Action that Website took away: what the person had, else what Brim recommends.
    #[test]
    fn the_action_comes_back_after_website() {
        let c = |mode: &str, act: &str| json!({"verification": {"mode": mode, "on_fail": act}});
        let mut was = Value::Null;
        // Website picked over Ban, and another way after it.
        assert_eq!(web_action(&c("Captcha", "Ban"), &mut was), None);
        assert_eq!(
            web_action(&c("Web", "Ban"), &mut was),
            Some(json!("Nothing"))
        );
        assert_eq!(web_action(&c("Web", "Nothing"), &mut was), None);
        // The browser kept it over a reload.
        let mut kept = was.clone();
        assert_eq!(
            web_action(&c("Captcha", "Nothing"), &mut kept),
            Some(json!("Ban"))
        );
        // Nothing that the person picked stays.
        let mut was = Value::Null;
        web_action(&c("Captcha", "Nothing"), &mut was);
        web_action(&c("Web", "Nothing"), &mut was);
        assert_eq!(web_action(&c("Captcha", "Nothing"), &mut was), None);
        // Website saved before: nobody knows the Action from then.
        let mut was = Value::Null;
        assert_eq!(web_action(&c("Web", "Nothing"), &mut was), None);
        assert_eq!(
            web_action(&c("Captcha", "Nothing"), &mut was),
            Some(json!("Kick"))
        );
        assert_eq!(
            web_action(&c("Captcha", "Nothing"), &mut was),
            None,
            "picked after it"
        );
    }

    #[test]
    fn what_shares_a_button_stands_together() {
        let again = json!({"kind": "again", "label": "Try again"});
        let see = json!({"kind": "overview", "label": "See it"});
        let l = |t: &str, a: &Value| json!({"step": t, "text": t, "action": a});
        let r = json!({"state": "done", "left": [l("a", &again), l("b", &see), l("c", &again), l("a", &again)]});
        let got = left_of(&r);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], (vec!["a".to_string(), "c".to_string()], again));
    }

    #[test]
    fn a_wait_is_said_in_plain_words() {
        let r = json!({"state": "running", "wait_until": 130});
        assert_eq!(
            progress(&r, 100.0),
            "Discord asked Brim to wait. Setup goes on by itself in 30 seconds."
        );
        // The clock of this computer is an hour and more behind, or ahead.
        assert!(progress(&r, -9000.0).ends_with("in a moment."));
        assert!(progress(&r, 9000.0).ends_with("in a moment."));
        // The server's sentence stands there whole.
        let note =
            "Brim is protecting the server now (a raid). Setup goes on by itself when that ends.";
        let run = json!({"state": "waiting", "note": note});
        assert_eq!(progress(&run, 0.0), note);
    }

    #[test]
    fn the_page_tells_how_many_members_have_the_role() {
        let at = |done: u64, total: u64| json!({"state": "running", "giving": {"done": done, "total": total}});
        let say = progress(&at(120, 3000), 0.0);
        assert!(
            say.starts_with("Giving the Member role: 120 of 3,000."),
            "{say}"
        );
        assert!(!progress(&at(0, 0), 0.0).contains(" of "), "not begun yet");
        assert_eq!(thousands(1_234_007), "1,234,007");
        // The question: one fact a line, and only what applies.
        let few = facts(&json!({}), &json!({}), &json!({"members": 2}), vec![], &[]);
        assert_eq!(few.len(), 1, "{few:?}");
        let lost = vec!["Members lose: Mention @everyone.".to_string()];
        let raises = ["verification_level", "default_message_notifications"].map(String::from);
        let on = json!({"verification": {"enabled": true}});
        let all = facts(&json!({}), &on, &json!({"members": 3000}), lost, &raises);
        assert_eq!(all.len(), 3, "{all:?}");
        assert_eq!(all[2], "Discord’s own settings change: the verification level goes to Medium and members get notifications for mentions only.");
    }

    #[test]
    fn what_must_be_solved_comes_before_what_can_be_skipped() {
        let b = [
            json!({"kind": "place", "may_skip": true}),
            json!({"kind": "permissions", "may_skip": false}),
        ];
        assert_eq!(first_block(&b).unwrap()["kind"], "permissions");
        assert_eq!(first_block(&b[..1]).unwrap()["kind"], "place");
    }

    /// Every part of the steps has a place: each protection sits in one of the four.
    #[test]
    fn every_protection_has_a_step() {
        assert!(ROWS.iter().all(|r| r.3 < QUESTIONS.len()));
        assert_eq!(ADVANCED.len(), QUESTIONS.len());
    }
}
