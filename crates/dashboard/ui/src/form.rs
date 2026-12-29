use crate::{common::*, same::same};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// A number segment indexes an array (`custom.0.roles`).
pub(crate) fn get_path(v: &Value, p: &str) -> Value {
    p.split('.')
        .fold(v, |c, k| match (c, k.parse::<usize>()) {
            (Value::Array(a), Ok(i)) => a.get(i).unwrap_or(&Value::Null),
            _ => &c[k],
        })
        .clone()
}

/// Writes `x` at the dotted path, creating (or replacing non-object) intermediate objects.
pub(crate) fn set_path(v: &mut Value, p: &str, x: Value) {
    let mut c = v;
    for k in p.split('.') {
        if let (Some(a), Ok(i)) = (c.as_array().map(Vec::len), k.parse::<usize>()) {
            if i < a {
                c = &mut c[i];
                continue;
            }
        }
        if !c.is_object() {
            *c = json!({});
        }
        let Some(o) = c.as_object_mut() else { return };
        c = o.entry(k).or_insert(Value::Null);
    }
    *c = x;
}

/// A field's `only`/`used` condition ({path, in}): absent, or the value at `path` is one of `in`.
fn holds(v: &Value, c: &Value) -> bool {
    c.is_null()
        || c["in"]
            .as_array()
            .is_some_and(|a| a.contains(&get_path(v, c["path"].as_str().unwrap_or(""))))
}

/// An appeal question's type name and chip colour.
fn field_type(f: &Value) -> (&'static str, &'static str) {
    match (
        strs(&f["options"]).is_empty(),
        f["multi"] == true,
        f["long"] == true,
    ) {
        (false, true, _) => ("Multi choice", "orange"),
        (false, false, _) => ("Single choice", "blue"),
        (true, _, true) => ("Textarea", "green"),
        (true, _, false) => ("Text", ""),
    }
}

/// (name, seconds) for the duration unit switcher.
const UNITS: [(&str, f64); 4] = [
    ("second", 1.0),
    ("minute", 60.0),
    ("hour", 3600.0),
    ("day", 86400.0),
];

/// `3 hours`: a duration in its largest whole unit.
fn span(ms: f64) -> String {
    let secs = ms / 1000.0;
    let u = best_unit(secs);
    let n = secs / UNITS[u].1;
    format!("{n} {}{}", UNITS[u].0, if n == 1.0 { "" } else { "s" })
}

/// The schema range of a number field, in stored units; a side without a bound is infinite.
fn range(f: &Value) -> (f64, f64) {
    (
        f["min"].as_f64().unwrap_or(f64::NEG_INFINITY),
        f["max"].as_f64().unwrap_or(f64::INFINITY),
    )
}

/// The note under a number outside its range; `per` (seconds per stored unit) shows it as a duration.
fn range_error((lo, hi): (f64, f64), v: f64, per: Option<f64>) -> Option<String> {
    let show = |x: f64| per.map_or(x.to_string(), |p| span(x * p * 1000.0));
    (v < lo || v > hi).then(|| format!("Must be between {} and {}", show(lo), show(hi)))
}

/// What a heat weight means for one member, in whole numbers.
fn heat_words(w: f64, max: f64, decay: f64, strike_ms: f64, noun: &str, instant: bool) -> String {
    if w <= 0.0 {
        return "This adds no heat.".into();
    }
    let n = (max * (1.0 - decay) / w).max(1.0).ceil();
    let many = if n == 1.0 { "one is enough for".to_string() } else { format!("about {n} {noun} in a row give") };
    let text = format!("{many} a strike and a timeout of {}.", span(strike_ms));
    if instant {
        return format!("Brim acts on each one at once. The heat also counts toward the timeouts: {text}");
    }
    let (first, rest) = text.split_at(1);
    first.to_uppercase() + rest
}

/// What a choice shows for values that match none of its options.
const CUSTOM: &str = "Custom";

/// The choice whose values are `held`, or [`CUSTOM`].
fn preset_name(presets: &[Value], held: &Value) -> String {
    presets
        .iter()
        .find(|p| same(&p["values"], held))
        .map_or_else(|| CUSTOM.to_string(), |p| show(&p["name"]))
}

/// The Join Raid page's one-line reading of its trigger settings; unset values use the bot's defaults.
fn raid_summary(cfg: &Value) -> String {
    let at = |k: &str| get_path(cfg, &format!("joinraid.{k}"));
    let num = |k: &str, d: f64| at(k).as_f64().unwrap_or(d);
    let verb = match at("action").as_str().unwrap_or("Ban") {
        "Log" => "logging",
        "Warn" => "warning",
        "Timeout" => "timing out",
        "Kick" => "kicking",
        _ => "banning",
    };
    format!(
        "If {} flagged accounts join within {}, Brim will start {verb} flagged accounts for {}.",
        num("count", 10.0),
        span(num("span_ms", 3.0 * 3_600_000.0)),
        span(num("active_ms", 1_800_000.0)),
    )
}

fn best_unit(secs: f64) -> usize {
    UNITS
        .iter()
        .rposition(|(_, m)| secs >= *m && secs % *m == 0.0)
        .unwrap_or(0)
}

pub fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn show(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        o => o.to_string(),
    }
}

/// Display name for a channel/role id (falls back to the id).
pub fn name_of(dc: &Value, key: &str, id: &str) -> String {
    items(dc, key)
        .into_iter()
        .find(|(i, _)| i == id)
        .map_or_else(|| id.to_string(), |(_, l)| l)
}

/// Wording for the stored option values; anything else just gets a capital letter.
pub(crate) fn opt_label(v: &str) -> String {
    match v {
        "Nothing" => "Keep Unverified".into(),
        "SuspiciousOnly" => "Suspicious".into(),
        "Dm" => "DMs".into(),
        "Web" => "Website".into(),
        "Button" => "Instant Access".into(),
        "Captcha" => "Brim Captcha (Channel)".into(),
        "SimpleCaptcha" => "Simple Captcha (Channel)".into(),
        // One list of lock names: the Lockdown page, Join Raid, the Discord rules and the bot's logs.
        "Server" => "Server channels".into(),
        "Blind" => "Hidden server channels".into(),
        "Role" => "Server roles".into(),
        "All" => "Everything".into(),
        "JoinKick" => "Kick new members".into(),
        "JoinBan" => "Ban new members".into(),
        _ => v.chars().next().map_or(String::new(), |c| {
            c.to_uppercase().chain(v.chars().skip(1)).collect()
        }),
    }
}

/// What the trigger action does, for the help text under an automod filter's action.
fn action_desc(a: &str) -> &'static str {
    match a {
        "timeout" => "Discord's native timeout feature used to prevent the member from sending messages or joining voice channels",
        "warn" => "issuing a warn to the member triggering this filter, multiple warns lead to an actual punishment",
        "kick" => "Discord's native kick feature",
        "ban" => "Discord's native ban feature",
        "delete" => "deleting the message",
        _ => "left to the strike system",
    }
}

/// (anti-nuke action, verb, things, per-second noun) for the limit sentences.
const NUKE_WORDS: [(&str, &str, &str, &str); 17] = [
    ("Ban", "kick/ban", "members", "removal"),
    ("RoleCreate", "create", "roles", "creation"),
    ("RoleDelete", "delete", "roles", "deletion"),
    ("ChannelCreate", "create", "channels", "creation"),
    ("ChannelDelete", "delete", "channels", "deletion"),
    (
        "ThreadDelete",
        "delete",
        "threads or forum posts",
        "deletion",
    ),
    ("WebhookCreate", "create", "webhooks", "creation"),
    ("WebhookDelete", "delete", "webhooks", "deletion"),
    ("EmojiCreate", "create", "emojis", "creation"),
    ("StickerCreate", "create", "stickers", "creation"),
    (
        "SoundboardDelete",
        "delete",
        "soundboard sounds",
        "deletion",
    ),
    ("ScheduledEventCreate", "create", "events", "creation"),
    ("IntegrationCreate", "add", "apps", "addition"),
    ("IntegrationDelete", "remove", "apps", "removal"),
    (
        "GuildUpdate",
        "change the server name or icon",
        "times",
        "change",
    ),
    (
        "VoiceDisconnect",
        "disconnect",
        "members from voice",
        "disconnect",
    ),
    (
        "VoiceMove",
        "move",
        "members between voice channels",
        "move",
    ),
];

/// Labels of an empty channel field that means a default channel (schema `none_label`).
const NONE_LABELS: [&str; 2] = ["System Messages channel", "Greetings channel"];

/// Pick one of (id, label): a box that opens the whole list on a click, an arrow key or a typed key, and
/// filters it as you type (not a native datalist: Firefox shows none on focus). Focus alone never
/// opens it, so a dialog that puts focus on its first field shows the list closed (ui pitfalls, "Lists
/// open by themselves"). `none` is the label of "nothing" (id "").
/// The one picker for every channel, role and category field (pitfalls/shared-part-made-again.md).
#[component]
pub fn ListPick(
    #[prop(into)] items: Signal<Vec<(String, String)>>,
    #[prop(into)] get: Signal<String>,
    set: Callback<String>,
    none: &'static str,
    label: &'static str,
    #[prop(optional, into)] disabled: Signal<bool>,
    #[prop(optional, into)] need: Signal<bool>,
    /// The empty label is an action, not "nothing chosen": it stays in the normal colour.
    #[prop(optional)] plain: bool,
) -> impl IntoView {
    let (open, q, hi) = (
        RwSignal::new(false),
        RwSignal::new(String::new()),
        RwSignal::new(0usize),
    );
    let (field, place) = (
        NodeRef::<leptos::html::Input>::new(),
        RwSignal::new(String::new()),
    );
    // The list is `position:fixed`, so no dialog or scrolling card clips it. It is placed from the box
    // each frame while open (follows any scroll or resize), below it, or above when there is no room.
    let follow = move || {
        let Some(el) = field.get_untracked() else {
            return;
        };
        let (r, vh) = (
            el.get_bounding_client_rect(),
            window()
                .inner_height()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(800.0),
        );
        // The page is scaled (`--z` zoom on `#app`): fixed offsets are in unscaled units, rects in scaled ones.
        let z = if el.offset_width() > 0 {
            (r.width() / f64::from(el.offset_width())).max(0.1)
        } else {
            1.0
        };
        let (below, above) = ((vh - r.bottom()) / z - 12.0, r.top() / z - 12.0);
        let up = below < 160.0 && above > below;
        let side = if up {
            format!(
                "bottom:{}px;max-height:{}px",
                (vh - r.top()) / z + 4.0,
                above.clamp(80.0, 320.0)
            )
        } else {
            format!(
                "top:{}px;max-height:{}px",
                r.bottom() / z + 4.0,
                below.clamp(80.0, 320.0)
            )
        };
        place.set(format!(
            "left:{}px;width:{}px;{side}",
            r.left() / z,
            r.width() / z
        ));
    };
    Effect::new(move || {
        fn run(open: RwSignal<bool>, follow: impl Fn() + Copy + 'static) {
            follow();
            request_animation_frame(move || {
                // The picker can be gone (its page drew again) while a frame is waiting.
                if open.try_get_untracked() == Some(true) {
                    run(open, follow)
                }
            });
        }
        if open.get() {
            run(open, follow)
        }
    });
    let name = move |v: &str| {
        if v.is_empty() {
            return none.to_string();
        }
        items
            .with(|l| l.iter().find(|(i, _)| i == v).map(|(_, n)| n.clone()))
            .unwrap_or_else(|| "not found (deleted, or not loaded)".into())
    };
    // The rows that match the search; the "nothing" row comes first when `none` is set.
    let rows = Memo::new(move |_| {
        let f = q.get().trim().to_lowercase();
        let mut v: Vec<(String, String)> = if none.is_empty() {
            vec![]
        } else {
            vec![(String::new(), none.to_string())]
        };
        v.extend(items.get());
        v.retain(|(_, n)| n.to_lowercase().contains(&f));
        v
    });
    let choose = move |id: String| {
        open.set(false);
        set.run(id)
    };
    let input = |e: &web_sys::Event| event_target::<web_sys::HtmlInputElement>(e);
    view! {
        <div class="lp">
            <input node_ref=field role="combobox" aria-expanded=move || open.get().to_string() aria-label=label autocomplete="off" prop:disabled=disabled class:need=need class:empty=move || !plain && get.get().is_empty()
                placeholder=move || Some(name(&get.get())).filter(|n| !n.is_empty()).unwrap_or_else(|| "Search".into()) prop:value=move || if open.get() { q.get() } else { name(&get.get()) }
                on:focus=move |_| { q.set(String::new()); hi.set(0) }
                on:click=move |_| open.set(true)
                on:blur=move |_| open.set(false)
                // Closed, the box shows the chosen name: text typed in another way starts the search after it.
                on:input=move |e| { let v = event_target_value(&e); let n = name(&get.get_untracked()); q.set(if open.get_untracked() { v } else { v.strip_prefix(n.as_str()).map(str::to_string).unwrap_or(v) }); hi.set(0); open.set(true) }
                on:keydown=move |e| match e.key().as_str() {
                    "ArrowDown" if !open.get_untracked() => { e.prevent_default(); open.set(true) }
                    "ArrowDown" => { e.prevent_default(); hi.update(|h| *h = (*h + 1).min(rows.with(Vec::len).saturating_sub(1))) }
                    "ArrowUp" => { e.prevent_default(); hi.update(|h| *h = h.saturating_sub(1)) }
                    "Enter" => { e.prevent_default(); if let Some((id, _)) = rows.with(|r| r.get(hi.get_untracked()).cloned()).filter(|_| open.get_untracked()) { choose(id); let _ = input(&e.into()).blur(); } }
                    "Escape" => { if open.get_untracked() { e.stop_propagation() } open.set(false); let _ = input(&e.into()).blur(); }
                    // A typed key, Backspace or a paste on the closed box opens the list with an empty search.
                    k if !open.get_untracked() && !e.alt_key() && (k.chars().count() == 1 && !e.ctrl_key() && !e.meta_key() || matches!(k, "Backspace" | "Delete") || k == "v" && (e.ctrl_key() || e.meta_key())) => {
                        input(&e.into()).set_value(""); open.set(true)
                    }
                    _ => {}
                } />
            <Show when=move || open.get()>
                <ul class="lpl" role="listbox" aria-label=label style=move || place.get()>
                    {move || rows.with(Vec::is_empty).then(|| view! { <li class="muted">"No match"</li> })}
                    {move || rows.get().into_iter().enumerate().map(|(i, (id, n))| {
                        let on = id == get.get_untracked();
                        view! { <li role="option" aria-selected=on.to_string() class:hi=move || hi.get() == i
                            // mousedown, not click: the box loses focus (and the list closes) before a click lands.
                            on:mousedown=move |e| { e.prevent_default(); choose(id.clone()) }>{n}</li> }
                    }).collect_view()}
                </ul>
            </Show>
        </div>
    }
}

/// One member (an ID string) through the shared member picker: the newest pick replaces the old one.
pub fn one_member(id: RwSignal<String>) -> impl IntoView {
    view! { <div class="one" class:picked=move || !id.get().is_empty()><UserPick get=Signal::derive(move || { let v = id.get(); if v.is_empty() { json!([]) } else { json!([v]) } })
    set=Callback::new(move |v: Value| id.set(strs(&v).pop().unwrap_or_default())) /></div> }
}

/// True when `id` is a category of this server. An id that is gone counts as a channel.
fn is_category(dc: &Value, id: &str) -> bool {
    items(dc, "categories").iter().any(|(i, _)| i == id)
}

/// Said before the error when a page could not read the channel and role names.
pub(crate) const NAMES_FAILED: &str = "The channel and role names could not be loaded. Reload the page";

/// Reads the channel and role names into `dc`; `fail` says it when they cannot be read.
pub(crate) fn load_discord(guild: String, dc: RwSignal<Value>, fail: impl FnOnce(String) + 'static) {
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{guild}/discord"), None).await {
            Ok(v) => {
                dc.try_set(v);
            }
            Err(e) => fail(format!("{NAMES_FAILED}: {e}")),
        }
    });
}

/// [`load_discord`] again for a form on the page: a refused read keeps the names it has.
fn read_names(guild: String, dc: RwSignal<Value>, msg: Msg) {
    load_discord(guild, dc, move |e| msg.err(e));
}

/// (id, label) pairs from `/discord` for `key`: "channels" (no categories), "categories" or "roles".
pub(crate) fn items(dc: &Value, key: &str) -> Vec<(String, String)> {
    let (list, pre) = match key {
        "roles" => ("roles", "@"),
        "categories" => ("channels", ""),
        "voices" => ("channels", ""),
        _ => ("channels", "#"),
    };
    dc[list]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|x| match key {
                    "roles" => true,
                    "categories" => x["kind"] == "category",
                    "voices" => x["kind"] == "voice",
                    _ => x["kind"] != "category" && x["kind"] != "voice",
                })
                .map(|x| {
                    (
                        x["id"].as_str().unwrap_or("").to_string(),
                        // @everyone's name already starts with "@".
                        format!(
                            "{pre}{}",
                            x["name"].as_str().unwrap_or("?").trim_start_matches(pre)
                        ),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Member select: chips of the picked users, a search box that also takes a pasted ID.
/// `at`: the search route (`?q=` is added) of a page outside the server's staff pages (a form on
/// the website); names of picked IDs are then not looked up.
#[component]
pub fn UserPick(
    get: Signal<Value>,
    set: Callback<Value>,
    #[prop(optional)] at: Option<String>,
) -> impl IntoView {
    let g = StoredValue::new(crate::hash().into_iter().next().unwrap_or_default());
    let at = StoredValue::new(at);
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let found = RwSignal::new(Vec::<(String, String)>::new());
    let query = RwSignal::new(String::new());
    let learn = move |v: &Value| {
        let l: Vec<(String, String)> = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| (show(&m["id"]), show(&m["name"])))
            .collect();
        names.update(|n| n.extend(l.clone()));
        l
    };
    // Every picked member shows as name (ID) (`records::who`). On a page outside the staff pages
    // only a search names a member: a pasted ID shows the ID alone there.
    Effect::new(move |_| {
        let ids = strs(&get.get());
        if at.with_value(Option::is_none) {
            spawn_local(crate::records::learn_names(g.get_value(), ids, names))
        } else {
            names.update(|n| ids.into_iter().for_each(|i| { n.entry(i).or_default(); }))
        }
    });
    let add = move |id: String| {
        let mut cur = strs(&get.get_untracked());
        if !cur.contains(&id) {
            cur.push(id);
        }
        set.run(json!(cur));
        found.set(vec![]);
        // The search text is done with once a member is picked.
        query.set(String::new());
    };
    let seq = crate::common::Newest::new();
    let search = move |q: String| {
        let q = q.trim().to_string();
        if q.len() >= 17 && q.bytes().all(|b| b.is_ascii_digit()) {
            return add(q);
        }
        let mine = seq.start();
        if q.is_empty() {
            return found.set(vec![]);
        }
        spawn_local(async move {
            let r = api(
                "GET",
                &format!(
                    "{}?q={}",
                    at.get_value()
                        .unwrap_or_else(|| format!("/api/guilds/{}/members", g.get_value())),
                    js_sys::encode_uri_component(&q)
                ),
                None,
            )
            .await;
            // An answer for an older search is dropped.
            if let (Ok(v), true) = (r, mine()) {
                found.set(learn(&v));
            }
        });
    };
    let shown = crate::records::once_known(get, names, strs);
    view! { <div class="pick">
        {move || strs(&shown.get()).into_iter().map(|id| {
            view! { <span class="chip">{crate::records::who(names, id.clone())}" "<crate::common::CloseButton label="remove" on:click=move |_| { let mut cur = strs(&get.get_untracked()); cur.retain(|x| *x != id); set.run(json!(cur)) } /></span> }
        }).collect_view()}
        <input placeholder="Search a member or paste an ID" aria-label="search a member or paste an ID" prop:value=query on:input=move |e| query.set(event_target_value(&e)) on:change=move |e| search(event_target_value(&e)) />
        {move || found.get().into_iter().map(|(id, name)| { let label = format!("{name} ({id})"); view! { <button class="ghost" on:click=move |_| add(id.clone())>{label}</button> } }).collect_view()}
    </div> }
}

/// Customize list over a `{key: channel}` object (review): a search box, "Set/Remove channel for
/// all types", folded categories with "Set category channel", and a tick box per type. Ticked types get one
/// channel with Apply. A type is unset by dropping its key.
#[component]
fn RoutePick(
    f: Value,
    get: Signal<Value>,
    set: Callback<Value>,
    dc: RwSignal<Value>,
) -> impl IntoView {
    let opts = StoredValue::new(f["options"].as_array().cloned().unwrap_or_default());
    let (query, picked, channel) = (
        RwSignal::new(String::new()),
        RwSignal::new(Vec::<String>::new()),
        RwSignal::new(String::new()),
    );
    // The types a channel is being chosen for (all, one category or the ticked ones); None while closed.
    let target = RwSignal::new(None::<Vec<String>>);
    let keys_of = move |group: Option<String>| -> Vec<String> {
        opts.with_value(|o| {
            o.iter()
                .filter(|x| group.as_ref().is_none_or(|g| show(&x["group"]) == *g))
                .map(|x| show(&x["key"]))
                .collect()
        })
    };
    let groups = move || {
        let mut g = Vec::<String>::new();
        opts.with_value(|o| {
            for x in o {
                let n = show(&x["group"]);
                if !g.contains(&n) {
                    g.push(n)
                }
            }
        });
        g
    };
    let title = move |k: &str| {
        opts.with_value(|o| {
            o.iter()
                .find(|x| x["key"] == k)
                .map_or_else(|| k.to_string(), |x| show(&x["title"]))
        })
    };
    let write = move |keys: Vec<String>, ch: Option<String>| {
        let mut cur = get.get_untracked();
        if !cur.is_object() {
            cur = json!({})
        }
        for k in keys {
            match &ch {
                Some(c) => cur[k.as_str()] = json!(c),
                None => {
                    if let Some(o) = cur.as_object_mut() {
                        o.remove(&k);
                    }
                }
            }
        }
        set.run(cur)
    };
    let drop_pick = move || {
        target.set(None);
        channel.set(String::new())
    };
    let apply = move |_: ()| {
        if let Some(keys) = target.get_untracked() {
            write(keys.clone(), Some(channel.get_untracked()));
            picked.update(|p| p.retain(|k| !keys.contains(k)));
        }
        drop_pick();
    };
    let window = crate::guard::guard(
        move || {
            target.try_with_untracked(Option::is_some) == Some(true)
                && channel.try_with_untracked(|c| !c.is_empty()) == Some(true)
        },
        || false,
        || None,
        move || apply(()),
    )
    .discard(move || {
        target.try_set(None);
        channel.try_set(String::new());
    })
    .editor();
    let close = move || window.close(drop_pick);
    let remove_all = move |_| {
        ask(
            Ask::new("Remove the channel for all types?")
                .text("Every type goes back to the default logs channel.")
                .yes("Remove")
                .danger(),
            move |_| {
                picked.set(vec![]);
                write(keys_of(None), None)
            },
        )
    };
    let matches = move |x: &Value| {
        let q = query.get().to_lowercase();
        q.is_empty()
            || show(&x["title"]).to_lowercase().contains(&q)
            || show(&x["key"]).to_lowercase().contains(&q)
    };
    view! { <div class="grow logcats">
        <input type="search" aria-label="search log types" placeholder="Search log types" prop:value=move || query.get() on:input=move |e| { picked.set(vec![]); query.set(event_target_value(&e)) } />
        <div class="row">
            <button class="ghost" disabled=move || !query.get().is_empty() title=move || (!query.get().is_empty()).then_some("Clear the search first") on:click=move |_| target.set(Some(keys_of(None)))>"Set channel for all types"</button>
            <button class="ghost" disabled=move || !query.get().is_empty() title=move || (!query.get().is_empty()).then_some("Clear the search first") on:click=remove_all>"Remove channel for all types"</button>
        </div>
        <Show when=move || !picked.get().is_empty()>
            <div class="row"><span class="muted">{move || format!("{} selected", picked.get().len())}</span>
                <button on:click=move |_| target.set(Some(picked.get_untracked()))>"Set channel"</button>
                <button class="ghost" on:click=move |_| picked.set(vec![])>"Clear"</button></div>
        </Show>
        {move || groups().into_iter().map(|g| {
            let rows: Vec<Value> = opts.with_value(|o| o.iter().filter(|x| show(&x["group"]) == g && matches(x)).cloned().collect());
            if rows.is_empty() { return ().into_any(); }
            let (g1, g2) = (g.clone(), g.clone());
            let set_count = move || { let ks = keys_of(Some(g1.clone())); get.with(|v| ks.iter().filter(|k| v[k.as_str()].is_string()).count()) };
            let total = keys_of(Some(g.clone())).len();
            view! { <details class="card logcat" open=!query.get_untracked().is_empty()>
                <summary><b>{g.clone()}</b><span class="chip">{move || format!("{} / {total} set", set_count())}</span><span class="sp"></span>
                    <button class="ghost" on:click=move |e| { e.prevent_default(); e.stop_propagation(); target.set(Some(keys_of(Some(g2.clone())))) }>"Set category channel"</button><crate::common::FoldArrow /></summary>
                {rows.into_iter().map(|x| {
                    let k = show(&x["key"]);
                    let (k1, k2, k3, k4) = (k.clone(), k.clone(), k.clone(), k.clone());
                    view! { <div class="row logrow">
                        <label><input type="checkbox" aria-label=format!("select {}", show(&x["title"])) prop:checked=move || picked.get().contains(&k1) on:change=move |e| picked.update(|p| { p.retain(|y| *y != k2); if event_target_checked(&e) { p.push(k2.clone()) } }) /> <b>{show(&x["title"])}</b></label>
                        {x["help"].as_str().map(|h| view! { <crate::common::Tip text=h.to_string() /> })}
                        <span class="sp"></span>
                        {move || { let (k, k4) = (k3.clone(), k4.clone()); get.with(|v| v[k.as_str()].is_string()).then(move || { view! { <span class="chip">{move || name_of(&dc.get(), "channels", &show(&get.get()[k.as_str()]))}</span><button class="link err" aria-label="remove channel" on:click=move |_| { picked.update(|p| p.retain(|y| *y != k4)); write(vec![k4.clone()], None) }>"Remove"</button> } }) }}
                    </div> }
                }).collect_view()}
            </details> }.into_any()
        }).collect_view()}
        <Show when=move || target.get().is_some()>
            <crate::common::Modal label="Pick a channel" close=Callback::new(move |_| close())><div class="card">
                <b>{move || { let t = target.get().unwrap_or_default(); if t.len() <= 3 { t.iter().map(|k| title(k)).collect::<Vec<_>>().join(", ") } else { format!("{} types", t.len()) } }}</b>
                <div class="row"><label>"Pick a channel"</label><ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=channel set=Callback::new(move |v| channel.set(v)) none="choose a channel" label="channel" /></div>
                <div class="row"><button class="ghost" on:click=move |_| close()>"Cancel"</button><button disabled=move || channel.get().is_empty() on:click=move |_| apply(())>"Apply"</button></div>
            </div></crate::common::Modal>
        </Show>
    </div> }
}

/// The section values as last saved, for a [`Field`] that must know the saved state.
#[derive(Clone, Copy)]
pub struct Saved(pub RwSignal<Value>);

/// The values a change is measured from: a [`Field`] set back to one holds it again (`same::write`).
#[derive(Clone, Copy)]
pub struct Start(pub Signal<Value>);

/// Writes `x` at `path` of `val`, measured from `start`.
fn write_from(
    val: RwSignal<Value>,
    start: Option<Start>,
    path: &str,
    kind: &str,
    default: &Value,
    x: Value,
) {
    let from = start.and_then(|s| s.0.try_get_untracked());
    val.update(|v| match &from {
        Some(from) => crate::same::write(v, from, path, kind, default, x),
        None => set_path(v, path, x),
    })
}

#[component]
pub fn Field(f: Value, val: RwSignal<Value>, dc: RwSignal<Value>) -> impl IntoView {
    let path = f["path"].as_str().unwrap_or("").to_string();
    let kind = f["kind"].as_str().unwrap_or("text").to_string();
    let p = StoredValue::new(path.clone());
    let default = StoredValue::new(f["default"].clone());
    let get = move || {
        let v = val.with(|v| get_path(v, &p.get_value()));
        if v.is_null() {
            default.get_value()
        } else {
            v
        }
    };
    // An emptied number or text field goes back to its default: most of these settings cannot be null,
    // and the save was refused with "invalid type: null".
    let numeric = matches!(kind.as_str(), "int" | "float" | "pct");
    let text = kind == "text";
    let (start, kind_of) = (use_context::<Start>(), StoredValue::new(kind.clone()));
    // A list emptied goes back to its default too, when Brim has one (the appeal question).
    let set = move |x: Value| {
        let emptied_list = x.as_array().is_some_and(Vec::is_empty)
            && default.with_value(|d| d.as_array().is_some_and(|d| !d.is_empty()));
        let x = if (numeric || text) && x.is_null() || emptied_list {
            default.get_value()
        } else {
            x
        };
        default.with_value(|d| write_from(val, start, &p.get_value(), &kind_of.get_value(), d, x))
    };
    let tail = path.rsplit('.').next().unwrap_or("").to_string();
    // The grey hint inside an empty text or number field: what Brim does then (schema `empty`).
    let hint = f["empty"].as_str().map(str::to_string);
    // A protection's settings for a user below its off bar: only a switch named `enabled` that is
    // off as saved may move, since any other change can make the protection weaker (`bars::change`).
    // The rule is here, in the one field component, so every field on every protection page follows it.
    let weaker = {
        let access = expect_context::<Access>();
        let sec = StoredValue::new(path.split('.').next().unwrap_or("").to_string());
        move || sec.with_value(|s| access.weaker(s))
    };
    let saved = use_context::<Saved>();
    let may_turn_on = kind == "bool" && tail == "enabled";
    let locked = move || {
        weaker().is_some()
            && !(may_turn_on && saved.is_none_or(|s| {
                s.0.with(|v| {
                    // An empty saved value is its default: a switch on by default is on.
                    let at = get_path(v, &p.get_value());
                    (if at.is_null() { default.get_value() } else { at }) != json!(true)
                })
            }))
    };
    let lock_tip = move || {
        weaker().filter(|_| locked()).map(|w| {
            if may_turn_on {
                format!("Only {w} can turn this off.")
            } else {
                format!("Only {w} can change this.")
            }
        })
    };
    let dur = kind == "int" && (tail.ends_with("_secs") || tail.ends_with("_ms"));
    // Typed values outside the range stay (with a note, and the server refuses to save them); +/- stop at the bounds.
    let (lo, fixed_hi) = range(&f);
    // A heat weight goes up to the max heat set in the same section.
    let max_path = StoredValue::new(f["max_path"].as_str().map(str::to_string));
    let hi = move || {
        max_path
            .get_value()
            .and_then(|m| val.with(|v| get_path(v, &m)).as_f64())
            .unwrap_or(fixed_hi)
    };
    let num = move || get().as_f64().unwrap_or(0.0);
    // Without a default, empty means off: - at the bottom of the range empties the field again.
    let at_floor = move || default.get_value().is_null() && !get().is_null() && num() == lo;
    // A single category picker is the channel picker listing categories.
    let input = match if kind == "category" { "channel" } else { kind.as_str() } {
        "bool" => {
            // `confirm_off` (schema): turning the switch off asks first; Cancel leaves it on.
            let confirm = f["confirm_off"].as_str().map(String::from);
            // `flip` (schema): stored the other way round ("do not"), so the saved value keeps its meaning.
            let flip = f["flip"] == true;
            let set = move |x: Value| set(if flip { json!(x != json!(true)) } else { x });
            view! { <input type="checkbox" class="sw" prop:checked=move || get().as_bool().unwrap_or(false) != flip on:change=move |e| {
                let on = event_target_checked(&e);
                match (&confirm, on) {
                    (Some(text), false) => {
                        event_target::<web_sys::HtmlInputElement>(&e).set_checked(true);
                        ask(Ask::new("Turn this off?").text(text.clone()).yes("Turn off").danger(), move |_| set(json!(false)));
                    }
                    _ => set(json!(on)),
                }
            } /> }.into_any()
        }
        "int" if dur => {
            let per = if tail.ends_with("_ms") { 0.001 } else { 1.0 }; // seconds per stored unit
            let secs = move || get().as_f64().unwrap_or(0.0) * per;
            let chosen = RwSignal::new(None::<usize>);
            let unit = move || chosen.get().unwrap_or_else(|| best_unit(secs()));
            let set_n = move |n: f64, clamp: bool| {
                let v = (n.max(0.0) * UNITS[unit()].1 / per).round();
                let v = if clamp { v.clamp(lo, hi()) } else { v } as i64;
                set(if v == 0 && default.get_value().is_null() { Value::Null } else { json!(v) });
            };
            let bad = RwSignal::new(false);
            view! { <div class="step"><button class="ghost" aria-label="less" disabled=move || num() <= lo && !at_floor() on:click=move |_| if at_floor() { set(Value::Null) } else { set_n(secs() / UNITS[unit()].1 - 1.0, true) }>"-"</button>
                <input placeholder=hint.clone() prop:value=move || if get().is_null() { String::new() } else { format!("{}", secs() / UNITS[unit()].1) } on:change=move |e| { let t = event_target_value(&e); if t.trim().is_empty() { bad.set(false); return set(Value::Null) } let x = t.trim().parse::<f64>(); bad.set(x.is_err()); if let Ok(x) = x { set_n(x, false) } } />
                <button class="ghost" aria-label="more" disabled=move || hi() <= num() on:click=move |_| set_n(secs() / UNITS[unit()].1 + 1.0, true)>"+"</button>
                <select aria-label="unit" on:change=move |e| chosen.set(UNITS.iter().position(|(u, _)| *u == event_target_value(&e)))>
                    {UNITS.iter().map(|(u, _)| view! { <option value=*u prop:selected=move || UNITS[unit()].0 == *u>{*u}</option> }).collect_view()}
                </select>
                <span class="chip">{move || { if get().is_null() { if let Some(h) = &hint { return h.clone() } } let s = secs(); let u = best_unit(s); let n = s / UNITS[u].1; format!("{n} {}{}", UNITS[u].0, if n == 1.0 { "" } else { "s" }) }}</span></div>
                {not_a_number(bad)}
                {move || (!get().is_null()).then(|| range_error((lo, hi()), num(), Some(per))).flatten().map(|e| view! { <span class="err">{e}</span> })} }.into_any()
        }
        "int" | "float" | "pct" => {
            let float = kind != "int";
            // "pct" is stored as a fraction (0.05) and shown as a percent (5).
            let k = if kind == "pct" { 100.0 } else { 1.0 };
            // Floats print through f64, so a stepped 100.0 shows as 100.
            let shown = move || if !float { show(&get()) } else { get().as_f64().map_or(String::new(), |x| format!("{}", (x * k * 1e6).round() / 1e6)) };
            let step = move |d: f64| {
                let x = (get().as_f64().unwrap_or(0.0) * k + d).clamp(lo * k, hi() * k);
                // Rounded, so 0.01 + 1 - 1 is 0.01 again and not 0.010000000000000009.
                // Without a default, empty means off; stepping back down to 0 empties it again, like the duration field.
                // (Join Raid "minimum matches" at 0 would flag every joiner in a raid.)
                if x == 0.0 && default.get_value().is_null() { return set(Value::Null) }
                set(if k != 1.0 { json!((x / k * 1e6).round() / 1e6) } else if float { json!((x * 1e6).round() / 1e6) } else { json!(x as i64) })
            };
            let unit = match path.rsplit('.').next().unwrap_or("") { n if n.ends_with("_secs") => "seconds", n if n.ends_with("_ms") => "ms", "webhook_multiplier" => "times", n if n.ends_with("_days") => "days", n if n.ends_with("points") => "Points", n if n.ends_with("_pct") || n == "heat" || kind == "pct" => "%", "per_minute" | "per_min" => "/min", "per_hour" => "/hour", "width" | "height" | "font_size" => "Pixels", "length" => "Characters", _ => "" };
            let bad = RwSignal::new(false);
            view! { <div class="step"><button class="ghost" aria-label="less" disabled=move || num() <= lo && !at_floor() on:click=move |_| if at_floor() { set(Value::Null) } else { step(-1.0) }>"-"</button>
                <input placeholder=hint prop:value=shown on:change=move |e| {
                    let s = event_target_value(&e);
                    let s = s.trim();
                    bad.set(false);
                    if s.is_empty() { set(Value::Null) }
                    else if float { match s.parse::<f64>() { Ok(x) => set(json!(x / k)), Err(_) => bad.set(true) } }
                    else { match s.parse::<i64>() { Ok(x) => set(json!(x)), Err(_) => bad.set(true) } }
                } />
                <button class="ghost" aria-label="more" disabled=move || hi() <= num() on:click=move |_| step(1.0)>"+"</button>{(!unit.is_empty()).then(|| view! { <span>{unit}</span> })}</div>
                {not_a_number(bad)}
                // Empty is no value (off, or the default): only a number can be out of range.
                {move || (!get().is_null()).then(|| range_error((lo, hi()), num(), None)).flatten().map(|e| view! { <span class="err">{e}</span> })} }.into_any()
        }
        "list" | "lines" => {
            // A comma box would split an entry that holds a comma (an imported phrase): such a list
            // shows one entry per line instead.
            let is_lines = kind == "lines";
            let lines = Memo::new(move |_| is_lines || strs(&get()).iter().any(|x| x.contains(',')));
            let box_ = move || if lines.get() {
                view! { <textarea class="ta-m" prop:value=move || strs(&get()).join("\n") on:change=move |e| set(json!(event_target_value(&e).lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>())) /> }.into_any()
            } else {
                view! { <input prop:value=move || csv(&get()) on:change=move |e| set(from_csv(&event_target_value(&e))) /> }.into_any()
            };
            let export = move || format!("data:text/plain;charset=utf-8,{}", js_sys::encode_uri_component(&strs(&get()).join("\n")));
            // Merges a text file (one entry per line, `#` comments skipped) into the list.
            let import = move |e: leptos::ev::Event| {
                let input = event_target::<web_sys::HtmlInputElement>(&e);
                let Some(file) = input.files().and_then(|l| l.get(0)) else { return };
                input.set_value("");
                spawn_local(async move {
                    let Ok(text) = wasm_bindgen_futures::JsFuture::from(file.text()).await else { return };
                    if p.is_disposed() { return }
                    let mut cur = strs(&get());
                    for l in text.as_string().unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                        if !cur.iter().any(|c| c == l) { cur.push(l.to_string()) }
                    }
                    set(json!(cur));
                });
            };
            view! { <div class="fullrow">{box_}<div class="io">
                <a class="ghost" download=format!("{tail}.txt") href=export>"Export"</a>
                <label class="ghost">"Import"<input type="file" accept=".txt,text/plain" hidden=true on:change=import /></label>
            </div></div> }.into_any()
        }
        "color" => {
            let value = Signal::derive(move || crate::colorpick::parse(&show(&get())));
            let dflt = crate::colorpick::parse(&show(&default.get_value()));
            let write = Callback::new(move |c: Option<u32>| set(json!(format!("#{:06x}", c.or(dflt).unwrap_or(0)))));
            view! { <crate::colorpick::ColorField value set=write default=dflt label="colour" /> }.into_any()
        }
        // Pictures to click (the giveaway banner): each option is a picture, "none" has no picture.
        "choice" if f["pictures"] == true => {
            let opts = f["options"].as_array().cloned().unwrap_or_default();
            view! { <div class="pics" role="radiogroup" aria-label="Banner">
                {opts.iter().map(|o| { let v = show(o); let on = { let v = v.clone(); move || show(&get()) == v };
                    let (c, n) = (v.clone(), v.clone());
                    let inner = if v == "none" { view! { <span>"No banner"</span> }.into_any() } else { view! { <img src=format!("/giveaway-{n}.png") alt=format!("Banner {}", n.to_uppercase()) loading="lazy" /> }.into_any() };
                    view! { <button type="button" class="pic" role="radio" aria-checked={ let on = on.clone(); move || on().to_string() } class:on=on on:click=move |_| set(json!(c))>{inner}</button> } }).collect_view()}
            </div> }.into_any()
        }
        "choice" => {
            let opts = f["options"].as_array().cloned().unwrap_or_default();
            let none = f["none_label"].as_str().unwrap_or("Off").to_string();
            view! { <select on:change=move |e| { let s = event_target_value(&e); set(if s.is_empty() { Value::Null } else { json!(s) }) }>
                {opts.iter().map(|o| { let v = show(o); let l = if v.is_empty() { none.clone() } else { opt_label(&v) };
                    view! { <option value=v.clone() prop:selected=move || show(&get()) == v>{l}</option> } }).collect_view()}
            </select> }.into_any()
        }
        "preset" => {
            let presets = StoredValue::new(f["presets"].as_array().cloned().unwrap_or_default());
            let base = f["base"].clone();
            let at = StoredValue::new(path.rsplit_once('.').map_or(String::new(), |(s, _)| s.to_string()));
            let at_base = StoredValue::new(presets.with_value(|p| p.iter().find(|x| x["name"] == base).map_or(Value::Null, |x| x["values"].clone())));
            // The values of the choice as `v` holds them: an empty one is the base's.
            let held = move |v: &Value| {
                let mut out = at_base.get_value();
                for (k, x) in out.as_object_mut().into_iter().flatten() {
                    let now = get_path(v, &format!("{}.{k}", at.get_value()));
                    if !now.is_null() { *x = now }
                }
                out
            };
            let named = move |v: &Value| preset_name(&presets.get_value(), &held(v));
            let now = Memo::new(move |_| val.with(named));
            let first = Memo::new(move |_| start.and_then(|s| s.0.with(|v| (named(v) == CUSTOM).then(|| held(v)))));
            let pick = move |e: leptos::ev::Event| {
                let name = event_target_value(&e);
                // Custom is no choice of its own: it puts the saved numbers back.
                let to = if name == CUSTOM { first.get_untracked() } else { presets.with_value(|p| p.iter().find(|x| x["name"] == name.as_str()).map(|x| x["values"].clone())) };
                for (k, x) in to.as_ref().and_then(Value::as_object).into_iter().flatten() {
                    let d = at_base.with_value(|b| b[k.as_str()].clone());
                    write_from(val, start, &format!("{}.{k}", at.get_value()), if x.is_number() { "int" } else { "choice" }, &d, x.clone());
                }
            };
            view! { <select on:change=pick>
                {presets.get_value().iter().map(|x| { let n = show(&x["name"]); let v = n.clone(); view! { <option value=n.clone() prop:selected=move || now.get() == v>{n.clone()}</option> } }).collect_view()}
                <Show when=move || now.get() == CUSTOM || first.with(Option::is_some)><option value=CUSTOM prop:selected=move || now.get() == CUSTOM>{CUSTOM}</option></Show>
            </select> }.into_any()
        }
        "form" => {
            let upd = move |i: usize, k: &'static str, x: Value| { let mut cur = get(); cur[i][k] = x; set(cur) };
            let count = move || get().as_array().map_or(0, Vec::len);
            // A ticket panel's form is one Discord modal: fewer fields and no choice questions.
            let key = if f["limit"] == "panel_fields" { "panel_fields" } else { "appeal_fields" };
            let choices = f["choices"] != false;
            view! { <div class="rows">
                <div class="row">
                    <AddButton label="Add new field" attr:disabled=move || !room(count(), key) on:click=move |_| { let mut cur = get().as_array().cloned().unwrap_or_default(); cur.push(json!({"label": "New question", "long": true, "required": false, "min": 4, "max": 500})); set(json!(cur)) } />
                    <Count n=Signal::derive(count) key />
                    <button class="danger" on:click=move |_| set(json!([]))>"Delete all fields"</button>
                </div>
                {move || (0..count()).map(|i| view! { <div class="row">
                    <input prop:value=move || get()[i]["label"].as_str().unwrap_or("").to_string() on:change=move |e| upd(i, "label", json!(event_target_value(&e))) />
                    <Show when=move || get()[i]["required"].as_bool().unwrap_or(true)><b>"*"</b></Show>
                    {move || { let (label, color) = field_type(&get()[i]); view! { <span class=format!("chip {color}")>{label}</span> } }}
                    <Show when=move || get()[i]["label"] == "Appeal Message"><span class="chip">"default"</span></Show>
                    <label><input type="checkbox" prop:checked=move || get()[i]["long"].as_bool().unwrap_or(false) on:change=move |e| upd(i, "long", json!(event_target_checked(&e))) /> "long"</label>
                    {choices.then(|| view! {
                    <input aria-label="choices, comma separated" placeholder="choices (comma separated)" prop:value=move || strs(&get()[i]["options"]).join(", ") on:change=move |e| upd(i, "options", json!(event_target_value(&e).split(',').map(str::trim).filter(|o| !o.is_empty()).collect::<Vec<_>>())) />
                    <label><input type="checkbox" prop:checked=move || get()[i]["multi"].as_bool().unwrap_or(false) on:change=move |e| upd(i, "multi", json!(event_target_checked(&e))) /> "multi"</label> })}
                    <input aria-label="min length" placeholder="min" prop:value=move || show(&get()[i]["min"]) on:change=move |e| upd(i, "min", event_target_value(&e).trim().parse::<u32>().map_or(Value::Null, |x| json!(x))) />
                    <input aria-label="max length" placeholder="max" prop:value=move || show(&get()[i]["max"]) on:change=move |e| upd(i, "max", event_target_value(&e).trim().parse::<u32>().map_or(Value::Null, |x| json!(x))) />
                    <label><input type="checkbox" prop:checked=move || get()[i]["required"].as_bool().unwrap_or(true) on:change=move |e| upd(i, "required", json!(event_target_checked(&e))) /> "required"</label>
                    <button class="ghost" on:click=move |_| { let mut cur = get(); if let Some(a) = cur.as_array_mut() { a.remove(i); } set(cur) }>"Remove"</button>
                </div> }).collect_view()}
                <details class="card"><summary>"Preview: what members see"<crate::common::FoldArrow /></summary>
                    {move || { let fs = get().as_array().cloned().unwrap_or_default(); let answers = RwSignal::new(vec![String::new(); fs.len()]); crate::appeals::questions(fs, answers) }}
                </details>
            </div> }.into_any()
        }
        "panels" => {
            // Each panel's settings are ordinary fields at `<path>.<i>.<key>`. A memo, so typing does not
            // rebuild the list and close the open panel.
            let count = Memo::new(move |_| get().as_array().map_or(0, Vec::len));
            // The button in #open-a-ticket is the first panel: its four settings up front, with the
            // message as members see it. No panel yet: the bot's default ones (`default_panels`).
            let first = move |key: &'static str, kind: &'static str, title: &'static str, help: &'static str, extra: Value| {
                let mut f = json!({"path": format!("{}.0.{key}", p.get_value()), "kind": kind, "title": title, "help": help});
                for (k, v) in extra.as_object().into_iter().flatten() { f[k] = v.clone() }
                view! { <Field f val dc /> }
            };
            // The default panels come from the schema (core `default_panels`).
            let fallback = StoredValue::new(f["panel_default"].clone());
            let guild = crate::hash().first().cloned().unwrap_or_default();
            // The default panels, less a ticket type the server removed (the save would refuse it).
            let types_path = StoredValue::new(match p.get_value().rsplit_once('.') {
                Some((head, _)) => format!("{head}.types"),
                None => "types".into(),
            });
            let start = move |_| {
                let types = val.with_untracked(|v| get_path(v, &types_path.get_value()));
                let mut ps = fallback.get_value();
                if let Some(list) = types.as_array() {
                    for p in ps.as_array_mut().into_iter().flatten() {
                        if p["kind"].as_str().is_some_and(|k| !list.iter().any(|t| t == k)) {
                            p.as_object_mut().map(|o| o.remove("kind"));
                        }
                    }
                }
                set(ps)
            };
            let add = move |_| {
                let mut cur = get().as_array().cloned().unwrap_or_default();
                let id = (1..).map(|n| format!("panel-{n}")).find(|id| !cur.iter().any(|p| p["id"] == id.as_str())).unwrap_or_default();
                // Each new button is posted in #open-a-ticket: a label members understand, no category (the ticket category).
                cur.push(json!({"id": id, "name": fallback.with_value(|f| f[0]["name"].clone()), "emoji": "{e:ticket}", "enabled": true, "style": "primary", "per_member": 1}));
                set(json!(cur))
            };
            view! { <div class="fullrow">
                <div class="card">
                    <h3>"The ticket button"</h3>
                    <p class="muted">"Members press it in #open-a-ticket. Save, and Brim edits the posted message."</p>
                    <p class="muted">"The message's title, text and color are on Default messages."</p>
                    // One row, so the two buttons keep the row gap and do not touch.
                    <div class="row">{move || (count.get() == 0).then(|| view! { <button on:click=start>"Edit the ticket button"</button> })}</div>
                    {move || if count.get() == 0 {
                        ().into_any()
                    } else {
                        view! {
                            {first("enabled", "bool", "Members can open tickets with this button", "Off: the button is left out of the message.", json!({"default": true}))}
                            {first("name", "text", "Button label", "1-80 characters.", json!({"default": ""}))}
                            {first("emoji", "text", "Button emoji", "One standard emoji, a Brim emoji like {e:ticket}, or empty. Server emoji are not supported.", json!({"default": ""}))}
                            {first("style", "choice", "Button color", "", json!({"default": "primary", "options": ["primary", "secondary", "success", "danger"]}))}
                        }.into_any()
                    }}
                    <TicketPreview guild=guild.clone() val greeting=false />
                </div>
                <details class="card"><summary>"More buttons and forms"<crate::common::FoldArrow /></summary>
                <p class="muted">"Each extra panel adds a button, with its own form, greeting, category and pings."</p>
                {move || (0..count.get()).map(|i| {
                    let at = format!("{}.{i}", p.get_value());
                    let sub = move |key: &str, kind: &str, title: &str, help: &str, extra: Value| {
                        let mut f = json!({"path": format!("{at}.{key}"), "kind": kind, "title": title});
                        if !help.is_empty() { f["help"] = json!(help) }
                        for (k, v) in extra.as_object().into_iter().flatten() { f[k] = v.clone() }
                        view! { <Field f val dc /> }
                    };
                    view! { <details class="card">
                        <summary>{move || { let p = get(); let off = if p[i]["enabled"] == false { " (off)" } else { "" }; format!("{} {}{off}", show(&p[i]["emoji"]), show(&p[i]["name"])).trim_start().to_string() }}<crate::common::FoldArrow /></summary>
                        {sub("id", "text", "Panel ID", "1-32 characters: a-z, 0-9 and -. Unique per server. Posted buttons use it, so publish again after you change it.", json!({"default": ""}))}
                        {sub("name", "text", "Name", "The button or menu label, 1-80 characters.", json!({"default": ""}))}
                        {sub("enabled", "bool", "Members can open this panel", "", json!({"default": true}))}
                        {sub("emoji", "text", "Emoji", "One standard emoji on the button, a Brim emoji like {e:ticket}, or empty. Server emoji are not supported.", json!({"default": ""}))}
                        {sub("style", "choice", "Button color", "", json!({"default": "primary", "options": ["primary", "secondary", "success", "danger"]}))}
                        {sub("description", "text", "Description", "Shown under the name in the menu and the panel message, up to 100 characters.", json!({"default": ""}))}
                        {sub("category", "category", "Ticket category", "Where this panel's tickets go. None: the ticket category of the General card.", Value::Null)}
                        {sub("per_member", "int", "Open tickets per member", "", json!({"default": 1, "min": 1, "max": 5}))}
                        {sub("greeting", "text", "Greeting", "Posted in the new ticket, up to 2000 characters. Empty: the server's greeting message is posted. Tags: {member.username} {member.id} {member} {tk_type}", json!({"default": ""}))}
                        {sub("ping_roles", "roles", "Roles pinged on a new ticket", "At most 10.", Value::Null)}
                        {sub("kind", "text", "Ticket type", "Its tickets start with this type, one from Ticket types. Empty: the member picks one, or staff at claim.", json!({"default": ""}))}
                        {sub("fields", "form", "Form questions", "Asked before the ticket opens, at most 5, with labels of 1-45 characters and a length of at most 1024. The answers go only to the ticket channel.", json!({"limit": "panel_fields", "choices": false}))}
                        <button class="ghost" on:click=move |_| { let mut cur = get(); if let Some(a) = cur.as_array_mut() { a.remove(i); } set(cur) }>"Remove panel"</button>
                    </details> }
                }).collect_view()}
                <div class="row">
                    <AddButton label="Add panel" attr:disabled=move || !room(count.get(), "ticket_panels") on:click=add />
                    <Count n=count key="ticket_panels" />
                </div>
                </details>
            </div> }.into_any()
        }
        "warn_actions" => {
            let upd = move |i: usize, k: &'static str, x: Value| { let mut cur = get(); cur[i][k] = x; set(cur) };
            let count = move || get().as_array().map_or(0, Vec::len);
            view! { <div class="rows">
                <div class="row">
                    <AddButton label="Add new action" attr:disabled=move || !room(count(), "warn_actions") on:click=move |_| { let mut cur = get().as_array().cloned().unwrap_or_default(); cur.push(json!({"points": 10, "action": "timeout", "secs": 3600})); set(json!(cur)) } />
                    <Count n=Signal::derive(count) key="warn_actions" />
                    <button class="danger" on:click=move |_| set(json!([]))>"Delete all actions"</button>
                </div>
                <Show when=move || count() == 0><span class="muted">"No custom actions"</span></Show>
                {move || (0..count()).map(|i| { let bad = RwSignal::new(false); view! { <div class="row">
                    <input aria-label="points" prop:value=move || show(&get()[i]["points"]) on:change=move |e| { let t = event_target_value(&e); let x = t.trim().parse::<i64>(); bad.set(x.is_err() && !t.trim().is_empty()); if let Ok(x) = x { upd(i, "points", json!(x)) } } /><span>"points"</span>
                    <select aria-label="action" on:change=move |e| upd(i, "action", json!(event_target_value(&e)))>
                        {["timeout", "kick", "ban"].map(|a| view! { <option value=a prop:selected=move || get()[i]["action"] == a>{a}</option> }).collect_view()}
                    </select>
                    <Show when=move || get()[i]["action"] == "timeout">
                        <input aria-label="seconds" placeholder="default" prop:value=move || show(&get()[i]["secs"]) on:change=move |e| { let t = event_target_value(&e); let x = t.trim().parse::<i64>(); bad.set(x.is_err() && !t.trim().is_empty()); if let Ok(x) = x { upd(i, "secs", json!(x)) } } /><span>"seconds"</span>
                    </Show>
                    <button class="ghost" on:click=move |_| { let mut cur = get(); if let Some(a) = cur.as_array_mut() { a.remove(i); } set(cur) }>"Remove"</button>
                    {not_a_number(bad)}
                </div> } }).collect_view()}
            </div> }.into_any()
        }
        "snippets" => {
            let cap = f["cap"].as_u64().unwrap_or(100);
            let upd = move |i: usize, k: &'static str, x: Value| { let mut cur = get(); cur[i][k] = x; set(cur) };
            let count = move || get().as_array().map_or(0, Vec::len);
            view! { <div class="vstack">
                <span><span class="count">{move || format!("{} / {cap}", count())}</span></span>
                {move || (0..count()).map(|i| view! { <div class="vstack tight">
                    <input aria-label="name" placeholder="name" prop:value=move || show(&get()[i]["name"]) on:change=move |e| upd(i, "name", json!(event_target_value(&e).trim().to_lowercase())) />
                    <textarea aria-label="content" maxlength="1000" class="ta-s" prop:value=move || show(&get()[i]["content"]) on:change=move |e| upd(i, "content", json!(event_target_value(&e))) />
                    <div><button class="ghost" on:click=move |_| { let mut cur = get(); if let Some(a) = cur.as_array_mut() { a.remove(i); } set(cur) }>"Remove"</button></div>
                </div> }).collect_view()}
                <div><AddButton label="Add snippet" attr:disabled=move || { count() as u64 >= cap } on:click=move |_| { let mut cur = get().as_array().cloned().unwrap_or_default(); cur.push(json!({"name": "", "content": ""})); set(json!(cur)) } /></div>
            </div> }.into_any()
        }
        "customs" => {
            let opts = f["options"].as_array().cloned().unwrap_or_default();
            view! { <div class="rows">
                {move || (0..get().as_array().map_or(0, Vec::len)).map(|i| {
                    let boxes = opts.iter().map(|o| {
                        let k = show(o);
                        let label = k.replace('_', " ");
                        let k2 = k.clone();
                        view! { <label><input type="checkbox" prop:checked=move || strs(&get()[i]["events"]).contains(&k) on:change=move |e| {
                            let mut cur = get();
                            let mut ev = strs(&cur[i]["events"]);
                            ev.retain(|x| *x != k2);
                            if event_target_checked(&e) { ev.push(k2.clone()); }
                            cur[i]["events"] = json!(ev);
                            set(cur);
                        } /> {label}</label> }
                    }).collect_view();
                    view! { <div class="row">
                        <ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=Signal::derive(move || get()[i]["channel"].as_str().unwrap_or("").to_string()) set=Callback::new(move |v: String| { let mut cur = get(); cur[i]["channel"] = json!(v); set(cur) }) none="choose a channel" label="channel" />
                        <div class="pick">{boxes}</div>
                        <button class="ghost" on:click=move |_| { let mut cur = get(); if let Some(a) = cur.as_array_mut() { a.remove(i); } set(cur) }>"Remove"</button>
                    </div> }
                }).collect_view()}
                <AddButton label="Add a new logging type" on:click=move |_| { let mut cur = get(); if !cur.is_array() { cur = json!([]); }
 if let Some(a) = cur.as_array_mut() { a.push(json!({"events": [], "channel": null})); } set(cur) } />
            </div> }.into_any()
        }
        "channel" | "role" => {
            let key = match kind.as_str() { "channel" => "channels", "category" => "categories", _ => "roles" };
            // An empty value that means a default channel names it (schema `none_label`).
            let none = f["none_label"].as_str().and_then(|l| NONE_LABELS.iter().find(|x| **x == l)).copied().unwrap_or("none");
            // A log route/event entry is unset by dropping its key: the bot cannot parse a null channel there.
            let entry = path.rsplit_once('.').filter(|(m, _)| m.ends_with(".routes") || m.ends_with(".events")).map(|(m, k)| (m.to_string(), k.to_string()));
            view! { <ListPick items=Signal::derive(move || items(&dc.get(), key)) get=Signal::derive(move || get().as_str().unwrap_or("").to_string())
                set=Callback::new(move |s: String| match (&entry, s.is_empty()) {
                    (Some((m, k)), true) => val.update(|v| { let mut o = get_path(v, m); if let Some(o) = o.as_object_mut() { o.remove(k); } set_path(v, m, o) }),
                    _ => set(if s.is_empty() { Value::Null } else { json!(s) }),
                }) none=none label=if kind == "role" { "role" } else { "channel" } /> }.into_any()
        }
        "users" => {
            let cap = f["cap"].as_u64();
            view! { <div class="vstack tight">
                <UserPick get=Signal::derive(get) set=Callback::new(set) />
                {cap.map(|cap| view! { <span class="muted">{move || format!("{} of {cap}", get().as_array().map_or(0, Vec::len))}</span> })}
            </div> }.into_any()
        }
        "route_pick" => view! { <RoutePick f=f.clone() get=Signal::derive(get) set=Callback::new(set) dc /> }.into_any(),
        "multi" => {
            let opts: Vec<String> = strs(&f["options"]);
            // The chip set part (as on the form page): a chip is orange while its choice is on.
            let lines: Vec<(String, String)> = serde_json::from_value(f["option_help"].clone()).unwrap_or_default();
            view! { <div class="vstack tight"><div class="chipset" role="group">
                {opts.into_iter().map(|o| {
                    let (o2, o3, l) = (o.clone(), o.clone(), opt_label(&o));
                    view! { <button class="chip" class:on=move || strs(&get()).contains(&o) aria-pressed=move || strs(&get()).contains(&o3).to_string() on:click=move |_| {
                        let mut cur = strs(&get());
                        if cur.contains(&o2) { cur.retain(|x| *x != o2); } else { cur.push(o2.clone()); }
                        set(json!(cur));
                    }>{l}</button> }
                }).collect_view()}
            </div>{(!lines.is_empty()).then(|| view! { <ul class="optlines">{lines.iter().map(|(o, t)| view! { <li><b>{opt_label(o)}</b>{format!(": {t}")}</li> }).collect_view()}</ul> })}</div> }.into_any()
        }
        "channels" | "categories" | "roles" => {
            // Chips of the picked ones and the shared picker (without them) to add another.
            let key = StoredValue::new(kind.clone());
            // `shared`: the channels and the categories are in one stored list. Each picker shows only its own,
            // and a change writes the whole list.
            let shared = f["shared"] == true;
            let label = if kind == "roles" { "add a role" } else if kind == "categories" { "add a category" } else { "add a channel" };
            view! { <div class="pick">
                {move || strs(&get()).into_iter().filter(|id| !shared || dc.with(|d| is_category(d, id)) == (key.get_value() == "categories")).map(|id| {
                    let label = items(&dc.get(), &key.get_value()).into_iter().find(|(i, _)| *i == id).map_or_else(|| name_of(&dc.get(), "voices", &id), |(_, l)| l);
                    view! { <span class="chip">{label}" "<crate::common::CloseButton label="remove" on:click=move |_| { let mut cur = strs(&get()); cur.retain(|x| *x != id); set(json!(cur)) } /></span> }
                }).collect_view()}
                <ListPick items=Signal::derive(move || { let on = strs(&get()); items(&dc.get(), &key.get_value()).into_iter().filter(|(i, _)| !on.contains(i)).collect() })
                    get=Signal::derive(String::new) none="" label=label
                    set=Callback::new(move |id: String| { let mut cur = strs(&get()); if !id.is_empty() && !cur.contains(&id) { cur.push(id); set(json!(cur)) } }) />
            </div> }.into_any()
        }
        _ => view! { <input placeholder=hint prop:value=move || show(&get()) on:change=move |e| { let s = event_target_value(&e); set(if s.is_empty() { Value::Null } else { json!(s) }) } /> }.into_any(),
    };
    // Tip and help both go behind the info icon (tip first), with the live texts below.
    let fixed = [f["tip"].as_str(), f["help"].as_str()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    let mut live: Vec<Signal<String>> = vec![];
    if f["helper"].is_object() {
        let h = f["helper"].clone();
        // Heat weights live at `<section>.heat.<w>`; max and decay are their siblings, the strike duration their cousin.
        let heat = path
            .rsplit_once('.')
            .map_or(String::new(), |(p, _)| p.to_string());
        let strike = heat.rsplit_once('.').map_or(String::new(), |(p, _)| {
            format!("{p}.strike.strike_timeout_ms")
        });
        live.push(Signal::derive(move || {
            let num = |p: &str, d: &Value| val.with(|v| get_path(v, p)).as_f64().or(d.as_f64()).unwrap_or(0.0);
            let (max, decay) = (num(&format!("{heat}.max"), &h["max"]), num(&format!("{heat}.decay_per_sec"), &h["decay"]));
            let w = get().as_f64().unwrap_or(0.0);
            heat_words(w, max, decay, num(&strike, &h["strike_ms"]), h["noun"].as_str().unwrap_or("messages"), h["instant"] == true)
        }));
    }
    if let Some((w, hour)) = path
        .strip_prefix("antinuke.limits.")
        .and_then(|r| r.split_once('.'))
        .and_then(|(a, k)| {
            NUKE_WORDS
                .iter()
                .find(|w| w.0 == a)
                .map(|w| (w, k == "per_hour"))
        })
        .filter(|_| tail == "per_minute" || tail == "per_hour")
    {
        live.push(Signal::derive(move || {
            let n = get().as_f64().unwrap_or(0.0);
            let (span, per, div) = if hour { ("1 hour", "minute", 60.0) } else { ("60 seconds", "second", 60.0) };
            format!("A staff member needs to {} {n} {} in less than {span}. That's an average of {:.2} {} every single {per} that they need to stay under if they want Brim not coming after them.", w.1, w.2, n / div, w.3)
        }));
    }
    if path.starts_with("automod.filters.") && tail == "action" {
        let when = if f["instant"] == true {
            "each time this filter finds something. It does not wait for heat"
        } else {
            "once this filter triggers and the total heat accumulated for the member surpasses the total allowed heat"
        };
        live.push(Signal::derive(move || {
            let a = get();
            let a = a.as_str().unwrap_or("");
            // The stored value is lower case ("timeout"); the sentence starts with its name.
            let name = if a.is_empty() { "Strike system".to_string() } else { a[..1].to_uppercase() + &a[1..] };
            format!("Trigger Action represents what Brim does {when}. {name} is {}.", action_desc(a))
        }));
    }
    if path == "joinraid.active_ms" {
        live.push(Signal::derive(move || val.with(raid_summary)));
    }
    // Help text of any kind sits behind the info icon next to the name (owner decision 2026-11-22).
    let tip = (!fixed.is_empty() || !live.is_empty()).then(|| {
        let text = Signal::derive(move || {
            let mut t = fixed.clone();
            for s in &live {
                if !t.is_empty() {
                    t.push(' ')
                }
                t.push_str(&s.get());
            }
            t
        });
        view! { <crate::common::Tip text /> }
    });
    let label = f["title"]
        .as_str()
        .map_or_else(|| tail.replace('_', " "), String::from);
    // The group's name labels the control inside, whatever kind it is.
    // A locked field is greyed and disabled as a whole: its inputs, its + and - and its list buttons.
    view! { <fieldset class="lock" prop:disabled=locked><div class="row" class:tog=kind == "bool" class:ro=locked title=lock_tip role="group" aria-label=label.clone()><label>{crate::common::tied(label.clone(), tip)}</label>{input}{f["warn"].as_str().map(|w| view! { <span class="warn wline">{w.to_string()}</span> })}</div></fieldset> }
}

/// Raw JSON of one section of the config in `val`.
fn raw_editor(val: RwSignal<Value>, name: String, msg: Msg) -> impl IntoView {
    let n = StoredValue::new(name);
    view! { <textarea prop:value=move || val.with(|v| serde_json::to_string_pretty(&v[n.get_value()])).unwrap_or_default()
    on:change=move |e| { match serde_json::from_str::<Value>(&event_target_value(&e)) { Ok(v) => val.update(|c| c[n.get_value()] = v), Err(e) => msg.err(format!("Not valid JSON, so nothing changed: {e}")) } }></textarea> }
}

/// The captcha as a member sees it, drawn by the server from the settings on the page (saved or
/// not), redrawn a moment after the last change.
#[component]
fn CaptchaPreview(guild: String, val: RwSignal<Value>) -> impl IntoView {
    let png = RwSignal::new(None::<String>);
    let seq = crate::common::Newest::new();
    // A memo: a change of another setting draws no new picture.
    let captcha = Memo::new(move |_| val.with(|v| v["verification"]["captcha"].clone()));
    Effect::new(move |_| {
        let cfg = captcha.get();
        let (mine, guild) = (seq.start(), guild.clone());
        crate::pageload::after_change(move || {
            if !mine() {
                return;
            }
            let body = if cfg.is_object() { cfg } else { json!({}) };
            spawn_local(async move {
                let r = api(
                    "POST",
                    &format!("/api/guilds/{guild}/verification/captcha-preview"),
                    Some(body),
                )
                .await;
                if let (Ok(v), false) = (r, png.is_disposed()) {
                    if mine() {
                        png.set(v["png"].as_str().map(String::from));
                    }
                }
            });
        });
    });
    let mode = Signal::derive(move || {
        val.with(|v| {
            v["verification"]["mode"]
                .as_str()
                .unwrap_or("Captcha")
                .to_string()
        })
    });
    view! { <div class="capprev"><p class="muted">"Preview"</p><crate::discord::VerifyPreview mode captcha=png /></div> }
}

/// The main message a settings section sends that no card of it shows yet: the page shows it as a preview with
/// Edit this message. Tickets and Verification show theirs in their own cards.
fn main_message(sec: &str) -> Option<&'static str> {
    match sec {
        "joingate" => Some("dm.join_gate"),
        "automod" => Some("dm.automod_timeout"),
        "appeals" => Some("dm.appeal_approved"),
        _ => None,
    }
}

/// The ticket messages as members see them, drawn by the server from the settings on the page
/// (saved or not; `POST .../tickets/preview` runs the code the bot posts with), asked a moment after
/// the last change. `greeting`: the greeting of a new ticket, else the panel message.
#[component]
pub fn TicketPreview(guild: String, val: RwSignal<Value>, greeting: bool) -> impl IntoView {
    let shown = RwSignal::new(Value::Null);
    let seq = crate::common::Newest::new();
    let g = guild.clone();
    // A memo: only a change of the ticket settings asks again.
    let tickets = Memo::new(move |_| val.with(|v| v["tickets"].clone()));
    Effect::new(move |_| {
        let t = tickets.get();
        let (mine, guild) = (seq.start(), g.clone());
        crate::pageload::after_change(move || {
            if !mine() {
                return;
            }
            let body = json!({"panels": if t["panels"].is_array() { t["panels"].clone() } else { json!([]) },
                "types": t["types"], "button_per_type": t["button_per_type"] == true, "greeting": t["greeting"]});
            spawn_local(async move {
                let r = api(
                    "POST",
                    &format!("/api/guilds/{guild}/tickets/preview"),
                    Some(body),
                )
                .await;
                if mine() {
                    shown.set(r.unwrap_or_else(|e| json!({"error": e})));
                }
            });
        });
    });
    let message = Signal::derive(move || {
        let v = shown.get();
        match (greeting, v.is_null()) {
            (_, true) => Value::Null,
            (true, _) => v["greeting"].clone(),
            (false, _) => v["panel"].clone(),
        }
    });
    let key = if greeting { "ticket.greeting" } else { "ticket.panel" };
    move || {
        let v = shown.get();
        if let Some(e) = v["error"].as_str() {
            return view! { <p class="err">{e.to_string()}</p> }.into_any();
        }
        if greeting && !v.is_null() && v["greeting"].is_null() {
            return view! { <p class="muted">"The greeting is empty: no message is sent."</p> }
                .into_any();
        }
        // The entry holds a whole message of its own: the text above has no place in it.
        let own = (greeting && v["greeting_own"] == true).then(|| {
            view! { <p class="muted">"The greeting has its own text in Default messages, so Brim sends that and not the text above. A panel with a greeting of its own still sends that one."</p> }
        });
        view! { {own}<crate::discord::MessagePreview guild=guild.clone() key message /> }.into_any()
    }
}

/// The note under a number box whose typed text is not a number: the stored value did not change.
fn not_a_number(bad: RwSignal<bool>) -> impl IntoView {
    move || {
        bad.get()
            .then(|| view! { <span class="err">"That is not a number, so the value did not change."</span> })
    }
}

/// The confirm text before Remove dangerous roles goes on, from `/enforce-permits`: who loses
/// which roles now, or that the list could not be read (`Err`).
pub fn enforce_text(r: Result<Value, String>) -> String {
    const HEAD: &str = "Brim takes roles with dangerous permissions from every member without a permit, the next time their roles or name change. The owner, Extra Owners, Trusted Admins, permit holders and bots keep theirs.";
    let v = match r {
        Ok(v) => v,
        Err(e) => {
            return format!(
            "{HEAD}\n\nBrim could not read who holds such roles now ({e}). Check Permits first."
        )
        }
    };
    let n = v["count"].as_u64().unwrap_or(0);
    if n == 0 {
        return format!("{HEAD}\n\nNobody loses a role now.");
    }
    let at = if v["more"] == true { "At least " } else { "" };
    let rows: Vec<String> = v["members"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let roles: Vec<&str> = m["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            format!(
                "- {}: {}",
                m["name"].as_str().unwrap_or_default(),
                roles.join(", ")
            )
        })
        .collect();
    let rest = n.saturating_sub(rows.len() as u64);
    let tail = if rest > 0 {
        format!("\n- and {rest} more")
    } else {
        String::new()
    };
    let who = if n == 1 {
        "member loses"
    } else {
        "members lose"
    };
    format!("{HEAD}\n\n{at}{n} {who} roles now. Give a permit first to anyone who must keep them:\n{}{tail}", rows.join("\n"))
}

/// Reads who loses roles (`busy` is true meanwhile), then asks before `yes` turns Remove
/// dangerous roles on.
pub fn ask_enforce(
    guild: String,
    yes_label: &'static str,
    busy: impl Fn(bool) + 'static,
    yes: impl FnOnce() + 'static,
) {
    busy(true);
    spawn_local(async move {
        let r = api("GET", &format!("/api/guilds/{guild}/enforce-permits"), None).await;
        busy(false);
        let a = Ask::new("Remove dangerous roles from members without permits?")
            .text(enforce_text(r))
            .yes(yes_label)
            .danger();
        ask(a, move |_| yes());
    });
}

/// Schema-driven form for the sections the backend describes; raw JSON stays available underneath.
/// Fields of other sections (`"section"` in the schema) are shown and saved alongside.
#[component]
pub fn Section(
    guild: String,
    name: String,
    #[prop(into, default = String::new())] part: String,
    /// Called after each good save.
    #[prop(optional)]
    on_save: Option<Callback<()>>,
    /// Set while the form has unsaved edits, for a page action that would rebuild the form.
    #[prop(optional)]
    dirty: Option<RwSignal<bool>>,
) -> impl IntoView {
    // The danger card belongs to the page with the section's fields that have no page of their own.
    let general = part.is_empty() || part.split(',').any(|p| p == "general");
    // The whole config, so fields of other sections share one form and one save.
    let val = RwSignal::new(json!({}));
    let version = RwSignal::new(0i64);
    // The one config signal of the app: a save here tells it, and a switch saved elsewhere reaches this form through it.
    let side = use_context::<crate::modules::Cfg>();
    let dc = RwSignal::new(json!({}));
    let fields = RwSignal::new(Vec::<Value>::new());
    let orig = RwSignal::new(json!({}));
    provide_context(Saved(orig));
    provide_context(Start(orig.into()));
    // The one answer to "is anything unsaved", for the save bar, the leave guard and the page.
    let changed = Memo::new(move |_| val.with(|v| orig.with(|o| !same(v, o))));
    let failed = RwSignal::new(false);
    if let Some(d) = dirty {
        Effect::new(move |_| d.set(changed.get()));
    }
    // The bot could not read the saved section and runs it on its defaults.
    let unread = RwSignal::new(false);
    let (msg, need) = (Msg::default(), step_up());
    // Until the schema answers, show a loading line instead of flashing the raw JSON editor.
    let loaded = RwSignal::new(false);
    let (g, n) = (guild.clone(), name.clone());
    let gs = StoredValue::new(guild.clone());
    spawn_local(async move {
        // The three reads need nothing from each other, so they run together.
        let url = format!("/api/guilds/{g}/schema");
        let schema = start(async move { api("GET", &url, None).await });
        let url = format!("/api/guilds/{g}/discord");
        let names = start(async move { api("GET", &url, None).await });
        let r = api("GET", &format!("/api/guilds/{g}/config"), None).await;
        // Leaving the page while a request runs disposes the signals, and reading one then panics.
        if val.is_disposed() {
            return;
        }
        match r {
            Ok(v) => {
                version.set(v["version"].as_i64().unwrap_or(0));
                unread.set(
                    v["unread"]
                        .as_array()
                        .is_some_and(|u| u.iter().any(|x| x == n.as_str())),
                );
                let mut c = if v["config"].is_object() {
                    v["config"].clone()
                } else {
                    json!({})
                };
                if !c[&n].is_object() {
                    c[&n] = json!({});
                }
                val.set(c);
                orig.set(val.get_untracked());
            }
            Err(e) => {
                // The form would show defaults as if they were stored: no Save from that.
                failed.set(true);
                msg.err(format!("The settings could not be loaded, so Save is off until you reload the page: {e}"));
            }
        }
        // Missing schema/discord data degrades to the raw editor.
        let s = schema.await;
        if val.is_disposed() {
            return;
        }
        if let Ok(s) = s {
            if let Some(sec) = s
                .as_array()
                .and_then(|a| a.iter().find(|x| x["name"] == n.as_str()))
            {
                // `part` picks the dashboard pages of the section: "" all fields, else a comma list where "general" means the fields without a page.
                let keep = |f: &Value| {
                    part.is_empty()
                        || part.split(',').any(|p| {
                            if p == "general" {
                                f["page"].is_null()
                            } else {
                                f["page"] == p
                            }
                        })
                };
                // The channel and role names come before the fields: drawn first, a set channel showed "none" until they came.
                let d = names.await;
                if val.is_disposed() {
                    return;
                }
                match d {
                    Ok(d) => dc.set(d),
                    Err(e) => msg.err(format!("The channel and role names could not be loaded, so set channels and roles show as not found: {e}")),
                }
                fields.set(
                    sec["fields"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|f| keep(f))
                        .map(|f| {
                            let mut f = f.clone();
                            f["path"] = json!(format!(
                                "{}.{}",
                                f["section"].as_str().unwrap_or(&n),
                                f["path"].as_str().unwrap_or("")
                            ));
                            f
                        })
                        .collect(),
                );
                // Unset values take their defaults, so changing one and back leaves nothing to save.
                let mut c = val.get_untracked();
                for f in fields.get_untracked() {
                    let p = f["path"].as_str().unwrap_or("");
                    // `fallback`: an older field of the same section that held this value in other units.
                    let old = f["fallback"]["path"].as_str().map(|o| {
                        get_path(
                            &c,
                            &format!("{}.{o}", p.rsplit_once('.').map_or("", |(s, _)| s)),
                        )
                    });
                    let old = old.and_then(|o| o.as_f64()).map(|o| {
                        json!((o * f["fallback"]["scale"].as_f64().unwrap_or(1.0)) as i64)
                    });
                    if get_path(&c, p).is_null() {
                        if let Some(d) =
                            old.or_else(|| (!f["default"].is_null()).then(|| f["default"].clone()))
                        {
                            set_path(&mut c, p, d)
                        }
                    }
                }
                orig.set(c.clone());
                val.set(c);
            }
        }
        loaded.set(true);
    });
    let n = StoredValue::new(name);
    let reload = {
        let g = guild.clone();
        move |v: i64| {
            let g = g.clone();
            spawn_local(async move {
                // The new version goes with the config it belongs to: with old values it would
                // pass the conflict check and overwrite what the action changed.
                match api("GET", &format!("/api/guilds/{g}/config"), None).await {
                    Ok(c) if !val.is_disposed() => {
                        unread.set(c["unread"].as_array().is_some_and(|u| u.iter().any(|x| x == n.get_value().as_str())));
                        version.set(c["version"].as_i64().unwrap_or(v));
                        val.set(c["config"].clone());
                        orig.set(c["config"].clone());
                        if let Some(s) = side {
                            s.0.try_set(c.clone());
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if !failed.is_disposed() {
                            failed.set(true);
                            msg.err(format!("The settings could not be loaded again, so Save is off until you reload the page: {e}"));
                        }
                    }
                }
            })
        }
    };
    // A newer config from another copy (a module switch in the menu or on the Overview): take it in, so the next
    // save is not a conflict. A section with typed edits keeps them; only its on/off switch follows, when it is unedited.
    if let Some(s) = side {
        Effect::new(move |_| {
            let c = s.0.get();
            let v = c["version"].as_i64().unwrap_or(0);
            if !c["config"].is_object() || !loaded.get_untracked() || v <= version.get_untracked() {
                return;
            }
            let (mut cur, mut before) = (val.get_untracked(), orig.get_untracked());
            for (k, now) in c["config"].as_object().into_iter().flatten() {
                if same(&cur[k.as_str()], &before[k.as_str()]) {
                    cur[k.as_str()] = now.clone();
                    before[k.as_str()] = now.clone();
                } else if cur[k.as_str()]["enabled"] == before[k.as_str()]["enabled"] && !now["enabled"].is_null() {
                    cur[k.as_str()]["enabled"] = now["enabled"].clone();
                    before[k.as_str()]["enabled"] = now["enabled"].clone();
                }
            }
            val.set(cur);
            orig.set(before);
            version.set(v);
            // A part turned on elsewhere can have made channels and roles.
            read_names(gs.get_value(), dc, msg);
        });
    }
    let saving = RwSignal::new(false);
    // The folded part at the page bottom: long optional cards, then import and the raw settings.
    let reload_adv = StoredValue::new_local(reload.clone());
    let advanced = move |extra: Vec<AnyView>| {
        view! { <details class="adv"><summary>"Advanced"<crate::common::FoldArrow /></summary>
            <div class="stack">{extra}</div>
            <crate::settings_import::ImportPanel guild=gs.get_value() version only=n.get_value() done=Callback::new(move |_| reload_adv.with_value(|r| r(0))) />
            <p class="muted">"Raw JSON"</p>
            {raw_editor(val, n.get_value(), msg)}
        </details> }
    };
    let reload_save = reload.clone();
    let do_save = move |_: ()| {
        // A second click while a save runs would send the same version again and get a conflict.
        if saving.get_untracked() {
            return;
        }
        saving.set(true);
        let (g, cur, before) = (guild.clone(), val.get_untracked(), orig.get_untracked());
        let mut names = vec![n.get_value()];
        names.extend(
            fields
                .get_untracked()
                .iter()
                .filter_map(|f| f["section"].as_str().map(String::from)),
        );
        names.sort();
        names.dedup();
        let own = n.get_value();
        let reload = reload_save.clone();
        run_change(
            async move {
                let r = async {
                    let mut last = json!({"version": version.get_untracked()});
                    let mut fixed: Vec<Value> = vec![];
                    let mut done: Vec<String> = vec![];
                    for s in names
                        .iter()
                        .filter(|s| !same(&cur[s.as_str()], &before[s.as_str()]))
                    {
                        let body =
                            json!({"expected_version": last["version"], "value": cur[s.as_str()]});
                        last = match api("PUT", &format!("/api/guilds/{g}/config/{s}"), Some(body)).await {
                            Ok(l) => l,
                            // A refusal after some sections were stored: say which parts are saved (a 2FA prompt passes as it is).
                            Err(e) if e != "step_up_required" && !done.is_empty() => {
                                return Err(format!("{e} Already saved: {}. Not saved: {s} and anything after it.", done.join(", ")));
                            }
                            Err(e) => return Err(e),
                        };
                        done.push(s.clone());
                        if *s == own {
                            unread.try_set(false);
                        }
                        // Only a stored section counts as saved: a refused or 2FA-held one keeps the
                        // Save bar, and a later section builds on the version this one made.
                        version.try_set(last["version"].as_i64().unwrap_or(0));
                        fixed.extend(last["fixed"].as_array().cloned().unwrap_or_default());
                        orig.try_update(|o| crate::modules::apply_save(o, s, &cur[s.as_str()], &last));
                        // Only then: the boxes are drawn again after each change of them.
                        if last["changed"].as_object().is_some_and(|c| !c.is_empty()) {
                            val.try_update(|v| crate::modules::take_changed(v, &cur, &last));
                            // The new ids need their names.
                            read_names(g.clone(), dc, msg);
                        }
                        if let Some(sd) = side {
                            sd.saved(s, &cur[s.as_str()], &last);
                        }
                    }
                    last["fixed"] = json!(fixed);
                    Ok(last)
                }
                .await;
                saving.try_set(false);
                r
            },
            msg,
            need,
            move |v| {
                version.set(v["version"].as_i64().unwrap_or(0));
                // The server put values the form cannot make at their default: show what is saved now.
                match v["fixed"].as_array().filter(|a| !a.is_empty()) {
                    Some(f) => {
                        msg.err(format!("Saved, but some values were not allowed and are set to their default: {}", f.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; ")));
                        reload(version.get_untracked());
                    }
                    None => msg.done("Saved!"),
                }
                if let Some(c) = on_save {
                    c.run(())
                }
            },
        );
    };
    // Turning the public ticket channel off deletes it: ask first (owner decision 11-15).
    let save = move |()| {
        let public = |v: &Value| v["tickets"]["public_channel"] != json!(false);
        let (cur, before) = (val.get_untracked(), orig.get_untracked());
        let enforce = |v: &Value| v["misc"]["enforce_permits"] == json!(true);
        // Turning it on takes roles from members: they are listed first, as Overview's Fix does.
        if enforce(&cur) && !enforce(&before) {
            if saving.get_untracked() {
                return;
            }
            let go = do_save.clone();
            ask_enforce(
                gs.get_value(),
                "Turn on and save",
                move |b| {
                    saving.try_set(b);
                },
                move || go(()),
            );
        } else if public(&before)
            && !public(&cur)
            && before["tickets"]["public_channel_id"].is_string()
        {
            let go = do_save.clone();
            ask(
                Ask::new("Delete the public ticket channel?")
                    .text("Brim deletes #open-a-ticket and its panel message. Members can no longer open a ticket there.")
                    .yes("Delete and save")
                    .danger(),
                move |_| go(()),
            )
        } else {
            do_save(())
        }
    };
    {
        let save = save.clone();
        crate::guard::guard(
            move || changed.try_get().unwrap_or(false),
            move || saving.try_get().unwrap_or(false),
            || None,
            move || save(()),
        );
    }
    // The boxes of the create channels are rebuilt only when one is added or removed, not on every keystroke.
    let creator_count = Memo::new(move |_| val.with(|v| v["voice"]["creators"].as_array().map_or(0, Vec::len)));
    view! {
        <Show when=move || unread.get()><p class="card err" role="alert">"Brim could not read these saved settings, so it runs this section on its defaults (off for most systems) whatever this page shows. A newer Brim version saved them: update Brim again, or fix and save this page."</p></Show>
        <Show when=move || !fields.get().is_empty() fallback=move || Some(if loaded.get() { raw_editor(val, n.get_value(), msg).into_any() } else { view! { <p class="wait-below"><Working /></p> }.into_any() })>
            <div>
                {move || {
                    // One card per path prefix ("limits.ban" -> "limits ban"); unprefixed fields go under "General".
                    let mut groups: Vec<(String, Vec<Value>)> = vec![];
                    // While searching, only the matching fields show (all of them when none match here).
                    let q = use_context::<crate::search::Search>().map(|s| s.q.get()).unwrap_or_default();
                    let all = fields.get();
                    let hits: Vec<Value> = all.iter().filter(|f| crate::search::field_score(f, &q) > 0).cloned().collect();
                    for f in if hits.is_empty() { all } else { hits } {
                        // The create channels are boxes of their own (`CreatorBox`), not a field of a card.
                        if f["kind"] == "creators" { continue; }
                        let p = f["path"].as_str().unwrap_or("").split_once('.').map_or("", |(_, p)| p);
                        let g = f["group"].as_str().map_or_else(|| p.rsplit_once('.').map_or("General".to_string(), |(g, _)| g.replace(['.', '_'], " ")), String::from);
                        match groups.iter_mut().find(|(k, _)| *k == g) { Some((_, v)) => v.push(f), None => groups.push((g, vec![f])) }
                    }
                    // That the whole section is off stands once, at the top of the page (`modules::OffBanner`).
                    let sec = n.get_value();
                    let id = |g: &str| format!("grp-{}", g.to_lowercase().replace(' ', "-"));
                    let cards = groups.into_iter().map(|(g, fs)| {
                        let gid = id(&g);
                        // A card whose `used` condition fails (e.g. captcha look in website mode) rings red.
                        let used: Vec<Value> = fs.iter().map(|f| f["used"].clone()).filter(|c| !c.is_null()).collect();
                        let ring = Signal::derive(move || val.with(|v| !used.iter().all(|c| holds(v, c))));
                        let fields = fs.into_iter().map(|f| { let only = f["only"].clone(); view! { <crate::common::Grow when=Signal::derive(move || val.with(|v| holds(v, &only)))><Field f=f.clone() val dc /></crate::common::Grow> } }).collect_view();
                        let captcha = (sec == "verification" && g == "Captcha").then(|| view! { <CaptchaPreview guild=gs.get_value() val /> });
                        let look = (sec == "tickets" && g == "Messages").then(|| view! { <TicketPreview guild=gs.get_value() val greeting=true /> });
                        let adv = g == "Advanced" || (sec == "joinraid" && g.ends_with(": numbers")) || (sec == "misc" && matches!(g.as_str(), "Data kept" | "Invites" | "Message buttons"));
                        (view! { <div class="card" id=gid class:off=ring><h2>{g}</h2>{fields}{captcha}{look}<crate::common::Grow when=ring><p class="offnote"><crate::common::Tip text="Your current choices do not use this card, so its settings have no effect.".to_string() />"Not in use right now"</p></crate::common::Grow></div> }.into_any(), adv)
                    }).collect::<Vec<_>>();
                    // Long optional settings sit in the folded "Advanced" part at the page bottom.
                    let (cards, adv): (Vec<_>, Vec<_>) = cards.into_iter().partition(|c| !c.1);
                    let mut cards: Vec<AnyView> = cards.into_iter().map(|(c, _)| c).collect();
                    // The main message the section sends, as members see it (design README, Messages on other pages).
                    if let Some(key) = main_message(&sec) {
                        cards.push(view! { <div class="card" id="grp-message"><h2>"Message"</h2><crate::discord::MessagePreview guild=gs.get_value() key /></div> }.into_any());
                    }
                    let mut adv: Vec<AnyView> = adv.into_iter().map(|(c, _)| c).collect();
                    // The danger card is the last thing on the Bot settings page, inside the fold.
                    if sec == "misc" && general {
                        adv.push(view! { <crate::pages::PurgeData guild=gs.get_value() /> }.into_any());
                    }
                    // Temporary voice channels: General on top over the full width, the create channels side by side as boxes of their own, then a small centered box to add one.
                    if sec == "voice" {
                        let n = creator_count.get();
                        let top = cards.into_iter().collect_view();
                        return view! { <div class="voicepage">
                            {top}
                            {(n > 0).then(|| view! { <div class="vgrid">{(0..n).map(|i| view! { <CreatorBox i val dc /> }).collect_view()}</div> })}
                            <div class="vadd"><AddCreatorBox val /></div>
                        </div> {advanced(adv)} }.into_any();
                    }
                    view! { <crate::common::Cards cards /> {advanced(adv)} }.into_any()
                }}
            </div>
        </Show>
        <Fade when=changed>
            <div class="bar"><b>"Unsaved changes"</b><button class="ghost" on:click=move |_| val.set(orig.get_untracked())>"Cancel"</button><button disabled=move || saving.get() || failed.get() on:click={ let save = save.clone(); move |_| save(()) }>{busy_label(move || saving.get(), "Save")}</button></div>
        </Fade>
        <Toast msg />
    }
}

/// Changes the create channels, with the leftovers of a set back list put away as [`Field`] does.
fn edit_creators(val: RwSignal<Value>, start: Option<Start>, f: impl FnOnce(&mut Vec<Value>)) {
    let mut a = val.with_untracked(|v| {
        v["voice"]["creators"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    });
    f(&mut a);
    write_from(
        val,
        start,
        "voice.creators",
        "creators",
        &Value::Null,
        json!(a),
    );
}

/// One create channel of Temporary voice channels, as a box of its own.
#[component]
fn CreatorBox(i: usize, val: RwSignal<Value>, dc: RwSignal<Value>) -> impl IntoView {
    let text = move |k: &'static str| val.with(|v| v["voice"]["creators"][i][k].as_str().unwrap_or("").to_string());
    let start = use_context::<Start>();
    let put = move |k: &'static str, x: Value| edit_creators(val, start, |a| a[i][k] = x);
    view! { <div class="card fq">
        <div class="row fqh">
            <b class="fqt">{format!("Join-to-create channel {}", i + 1)}</b>
            <button class="ghost" on:click=move |_| edit_creators(val, start, |a| { a.remove(i); })>"Remove"</button>
        </div>
        <div class="fqb">
            <div class="row"><label>"Voice channel members join"</label>
                <ListPick items=Signal::derive(move || items(&dc.get(), "voices")) get=Signal::derive(move || text("channel")) set=Callback::new(move |x: String| put("channel", json!(x))) none="choose a channel" label="create channel" need=Signal::derive(move || text("channel").is_empty()) /></div>
            <div class="row"><label>"Category"</label>
                <ListPick items=Signal::derive(move || items(&dc.get(), "categories")) get=Signal::derive(move || text("category")) set=Callback::new(move |x: String| put("category", if x.is_empty() { Value::Null } else { json!(x) })) none="same category as the create channel" label="category" /></div>
            <div class="row"><label>"Name of new channels"</label>
                <input aria-label="channel name" maxlength="100" placeholder="{member.display_name}'s channel" prop:value=move || text("name") on:change=move |e| put("name", json!(event_target_value(&e))) /></div>
            <div class="row"><label>"Member limit (0 is no limit)"</label>
                <input aria-label="member limit" type="number" min="0" max="99" prop:value=move || val.with(|v| v["voice"]["creators"][i]["limit"].as_u64().unwrap_or(0).to_string()) on:change=move |e| put("limit", json!(event_target_value(&e).parse::<u64>().unwrap_or(0).min(99))) /></div>
        </div>
    </div> }
}

/// The small box after the last create channel.
#[component]
fn AddCreatorBox(val: RwSignal<Value>) -> impl IntoView {
    let start = use_context::<Start>();
    let full = move || val.with(|v| v["voice"]["creators"].as_array().map_or(0, Vec::len)) >= 10;
    view! { <div class="card">
        <AddButton label="Create a voice channel" attr:disabled=full on:click=move |_| edit_creators(val, start, |a| a.push(json!({"channel": null, "name": "{member.display_name}'s channel", "limit": 0}))) />
    </div> }
}

#[cfg(test)]
mod enforce_tests {
    /// The confirm names who loses which role, says how many more, and still warns on a read error.
    #[test]
    fn enforce_confirm_lists_who_loses_roles() {
        use serde_json::json;
        let t = super::enforce_text(Ok(
            json!({"count": 27, "more": false, "members": [{"name": "Ada", "roles": ["@Admin", "@Mod"]}]}),
        ));
        assert!(t.contains("27 members lose roles now"), "{t}");
        assert!(
            t.contains("- Ada: @Admin, @Mod") && t.contains("- and 26 more"),
            "{t}"
        );
        let t = super::enforce_text(Ok(
            json!({"count": 1, "more": true, "members": [{"name": "Ada", "roles": ["@Admin"]}]}),
        ));
        assert!(t.contains("At least 1 member loses roles now"), "{t}");
        assert!(super::enforce_text(Ok(json!({"count": 0}))).contains("Nobody loses a role now."));
        let t = super::enforce_text(Err("timeout".into()));
        assert!(
            t.contains("could not read") && t.contains("without a permit"),
            "{t}"
        );
    }
}

#[cfg(test)]
mod raid_tests {
    #[test]
    fn numbers_outside_the_schema_range_get_a_note() {
        use super::{range, range_error};
        let f = serde_json::json!({"min": 2, "max": 500});
        assert_eq!(range_error(range(&f), 500.0, None), None);
        assert_eq!(
            range_error(range(&f), 501.0, None).as_deref(),
            Some("Must be between 2 and 500")
        );
        let age = serde_json::json!({"min": 5_000, "max": 8_640_000_000_i64});
        assert_eq!(
            range_error(range(&age), 0.0, Some(0.001)).as_deref(),
            Some("Must be between 5 seconds and 100 days")
        );
        assert_eq!(range_error(range(&serde_json::json!({})), -9.0, None), None);
    }

    #[test]
    fn role_names() {
        use super::name_of;
        let dc = serde_json::json!({"roles": [{"id": "1", "name": "@everyone"}, {"id": "2", "name": "Member"}]});
        assert_eq!(name_of(&dc, "roles", "1"), "@everyone");
        assert_eq!(name_of(&dc, "roles", "2"), "@Member");
    }

    /// Whole numbers and plain words: it said "61.33 messages" and "1 minute(s)".
    #[test]
    fn heat_is_said_in_whole_numbers() {
        use super::heat_words;
        let say = |w, instant| heat_words(w, 100.0, 0.08, 60_000.0, "messages", instant);
        assert_eq!(say(1.5, false), "About 62 messages in a row give a strike and a timeout of 1 minute.");
        assert_eq!(say(100.0, false), "One is enough for a strike and a timeout of 1 minute.");
        assert_eq!(say(0.0, false), "This adds no heat.");
        assert!(say(50.0, true).ends_with("the timeouts: about 2 messages in a row give a strike and a timeout of 1 minute."));
    }

    /// Numbers that are no choice stay and show as Custom; a missing number counts as its default.
    #[test]
    fn a_choice_names_the_numbers_behind_it() {
        use super::{preset_name, CUSTOM};
        let p = [
            serde_json::json!({"name": "Strict", "values": {"min": 3, "by": "Day"}}),
            serde_json::json!({"name": "Normal", "values": {"min": 4, "by": "Adaptive"}}),
        ];
        assert_eq!(preset_name(&p, &serde_json::json!({"min": 4, "by": "Adaptive"})), "Normal");
        assert_eq!(preset_name(&p, &serde_json::json!({"min": 3.0, "by": "Day"})), "Strict");
        assert_eq!(preset_name(&p, &serde_json::json!({"min": 5, "by": "Day"})), CUSTOM);
    }

    #[test]
    fn raid_summary_reads_the_settings() {
        assert_eq!(
            super::raid_summary(&serde_json::json!({})),
            "If 10 flagged accounts join within 3 hours, Brim will start banning flagged accounts for 30 minutes."
        );
        let c = serde_json::json!({"joinraid": {"count": 5, "span_ms": 600_000, "action": "Kick", "active_ms": 86_400_000}});
        assert_eq!(super::raid_summary(&c), "If 5 flagged accounts join within 10 minutes, Brim will start kicking flagged accounts for 1 day.");
    }
}
