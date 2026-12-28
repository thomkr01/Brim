//! Discord look-alike messages for the wizard previews and the Message Builder. The bot's own
//! messages come from `/api/previews`: the bot builds them at startup with the code that sends
//! them, so the previews match Discord.
use crate::md::{esc, inline, md};
use leptos::prelude::*;
use serde_json::{json, Value};

thread_local! {
    static SAMPLES: ArcRwSignal<Value> = {
        let s = ArcRwSignal::new(Value::Null);
        #[cfg(target_arch = "wasm32")]
        {
            let s = s.clone();
            leptos::task::spawn_local(async move {
                // Retry with a growing pause: a slow or failed first call must not leave the front page empty.
                for secs in [0u32, 1, 2, 4, 8, 15] {
                    // replay: none, it tries the first load again
                    if secs > 0 { pause(secs * 1000).await; }
                    if let Ok(v) = crate::common::api("GET", "/api/previews", None).await { s.set(v); break }
                }
            });
        }
        s
    };
}

#[cfg(target_arch = "wasm32")]
async fn pause(ms: u32) {
    let p = js_sys::Promise::new(&mut |ok, _| {
        if let Some(w) = web_sys::window() {
            // replay: none, the line that calls `pause` has the name
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&ok, ms as i32);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
}

/// One of the bot's sample messages; null until they have loaded or before the bot first started.
pub fn sample(key: &str) -> Value {
    SAMPLES.with(|s| s.with(|v| v[key].clone()))
}

/// The name behind a sample id: `kind` is users, channels or roles.
pub fn name(kind: &str, id: &str) -> Option<String> {
    SAMPLES.with(|s| s.with_untracked(|v| v["names"][kind][id].as_str().map(String::from)))
}

/// The day of the week in UTC, as Brim posts it (the other date parts show in the browser's own zone, like Discord does).
#[cfg(target_arch = "wasm32")]
pub fn weekday_utc() -> String {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    DAYS[js_sys::Date::new_0().get_utc_day() as usize % 7].to_string()
}

/// A `<t:unix:style>` timestamp as Discord shows it; 0 is now.
#[cfg(target_arch = "wasm32")]
pub fn time(secs: i64, style: &str) -> String {
    let d = if secs == 0 {
        js_sys::Date::new_0()
    } else {
        js_sys::Date::new(&(secs as f64 * 1000.0).into())
    };
    let o = js_sys::Object::new();
    let set = |k: &str, v: &str| {
        let _ = js_sys::Reflect::set(&o, &k.into(), &v.into());
    };
    if style == "R" {
        return relative(secs - (js_sys::Date::now() / 1000.0) as i64);
    }
    match style {
        "t" | "T" => {}
        "d" => {
            set("year", "numeric");
            set("month", "2-digit");
            set("day", "2-digit");
        }
        "F" => {
            set("weekday", "long");
            set("year", "numeric");
            set("month", "long");
            set("day", "numeric");
        }
        _ => {
            set("year", "numeric");
            set("month", "long");
            set("day", "numeric");
        }
    }
    if !matches!(style, "d" | "D") {
        set("hour", "numeric");
        set("minute", "2-digit");
    }
    if style == "T" {
        set("second", "2-digit");
    }
    String::from(d.to_locale_string("en-US", &o)).replace(" at ", " ")
}

/// Discord's relative time ("in 2 hours", "3 days ago") for `d` seconds from now.
pub fn relative(d: i64) -> String {
    let a = d.unsigned_abs() as f64;
    let n = |unit: f64| (a / unit).round() as u64;
    let t = match a {
        a if a < 45.0 => "a few seconds".to_string(),
        a if a < 90.0 => "a minute".into(),
        a if a < 45.0 * 60.0 => format!("{} minutes", n(60.0)),
        a if a < 90.0 * 60.0 => "an hour".into(),
        a if a < 22.0 * 3600.0 => format!("{} hours", n(3600.0)),
        a if a < 36.0 * 3600.0 => "a day".into(),
        a if a < 26.0 * 86_400.0 => format!("{} days", n(86_400.0)),
        a if a < 45.0 * 86_400.0 => "a month".into(),
        a if a < 320.0 * 86_400.0 => format!("{} months", n(30.0 * 86_400.0).max(2)),
        a if a < 548.0 * 86_400.0 => "a year".into(),
        _ => format!("{} years", n(365.0 * 86_400.0).max(2)),
    };
    if d >= 0 {
        format!("in {t}")
    } else {
        format!("{t} ago")
    }
}

/// Native unit tests have no browser clock.
#[cfg(not(target_arch = "wasm32"))]
pub fn time(secs: i64, style: &str) -> String {
    format!("{secs}:{style}")
}

#[cfg(not(target_arch = "wasm32"))]
pub fn weekday_utc() -> String {
    "Monday".to_string()
}

/// "Today at 9:11 PM", the time beside a message's author.
fn now() -> String {
    format!("Today at {}", time(0, "t"))
}

/// Seconds since 1970 for an embed `timestamp`: "now", "+seconds" after posting, or a date.
#[cfg(target_arch = "wasm32")]
pub fn stamp_secs(t: &str) -> Option<i64> {
    let now = js_sys::Date::now() / 1000.0;
    let s = match t {
        "now" => now,
        _ => match t.strip_prefix('+') {
            Some(n) => now + n.parse::<f64>().ok()?,
            None => js_sys::Date::parse(t) / 1000.0,
        },
    };
    s.is_finite().then_some(s as i64)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn stamp_secs(t: &str) -> Option<i64> {
    t.strip_prefix('+').and_then(|n| n.parse().ok())
}

/// The footer time as Discord shows it: "Today at 18:00", else the date and the time.
pub fn stamp(t: &str) -> String {
    match stamp_secs(t) {
        Some(s) if time(s, "d") == time(0, "d") => format!("Today at {}", time(s, "t")),
        Some(s) => format!("{} {}", time(s, "d"), time(s, "t")),
        None => String::new(),
    }
}

/// Discord's field rows: inline fields share a row, up to 3 (2 next to a thumbnail); any other field takes a row.
pub fn field_rows(inline: &[bool], thumb: bool) -> Vec<Vec<usize>> {
    let max = if thumb { 2 } else { 3 };
    let (mut rows, mut cur) = (Vec::new(), Vec::new());
    for (i, &inl) in inline.iter().enumerate() {
        if !inl && !cur.is_empty() {
            rows.push(std::mem::take(&mut cur));
        }
        cur.push(i);
        if !inl || cur.len() == max {
            rows.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        rows.push(cur);
    }
    rows
}

fn button(b: &Value, at: Option<(usize, usize)>, place: (usize, usize)) -> AnyView {
    let style = match b["style"].as_u64() {
        Some(1) => "primary",
        Some(3) => "success",
        Some(4) => "danger",
        _ => "secondary",
    };
    let link = b["style"] == 5;
    let emoji = emoji(&b["emoji"]);
    // `data-url`: the Message Builder's preview opens it after asking, as Discord does.
    let url = b["url"]
        .as_str()
        .filter(|_| b["added"] != true)
        .map(String::from);
    let added = b["added"] == true;
    let id = b["custom_id"].as_str().filter(|_| !added).map(String::from);
    // `data-b`: the button's row and place, for click-to-edit (never on a button Brim adds).
    let at = at.filter(|_| !added).map(|(r, i)| format!("{r}:{i}"));
    // `data-ans`: an answer button; a click in the editor's preview shows its answer.
    let ans = (b["action"] == "answer" && !added).then(|| format!("{}:{}", place.0, place.1));
    view! { <span class=format!("dbtn blk {style}") class:added=added data-url=url data-id=id data-b=at data-ans=ans><span inner_html=emoji />{b["label"].as_str().unwrap_or("").to_string()}{link.then_some(" ↗")}</span> }.into_any()
}

/// A button's or menu option's emoji as HTML: the image of a custom one, else the character.
fn emoji(e: &Value) -> Option<String> {
    let name = e["name"].as_str()?;
    Some(match e["id"].as_str() {
        Some(id) if id.bytes().all(|b| b.is_ascii_digit()) => format!(
            "<img class=\"emo\" alt=\":{}:\" src=\"{}\"> ",
            esc(name),
            crate::msgparts::emoji_url(id, e["animated"] == true)
        ),
        _ => crate::icons::fill_tags(&format!("{} ", esc(name))),
    })
}

/// A select menu; the Message Builder's preview opens it (`.open`) and answers a pick (`data-opt`).
fn menu(r: usize, m: &Value) -> AnyView {
    let ph = m["placeholder"]
        .as_str()
        .filter(|p| !p.is_empty())
        .unwrap_or("Make a selection")
        .to_string();
    let opts = m["options"].as_array().cloned().unwrap_or_default();
    view! {
        <div class="dmenu blk"><div class="dsel">{ph}<span class="caret">"⌄"</span></div>
            <div class="dopts">{opts.into_iter().enumerate().map(|(o, x)| view! {
                <div class="dopt" data-opt=format!("{r}:{o}")><span inner_html=emoji(&x["emoji"]) />
                    <div><b>{x["label"].as_str().unwrap_or("").to_string()}</b>
                    {x["description"].as_str().filter(|d| !d.is_empty()).map(|d| view! { <small class="muted">{d.to_string()}</small> })}</div></div>
            }).collect_view()}</div>
        </div>
    }.into_any()
}

fn embed(e: &Value) -> AnyView {
    // `_i`: the embed's place in the editor's message; it makes each part click-to-edit (`data-p`).
    let dp = |part: &str| e["_i"].as_u64().map(|k| format!("/body/embeds/{k}{part}"));
    let s = |p: &str| {
        p.split('.')
            .fold(e, |v, k| &v[k])
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    // Only https images load: another address would learn the viewer's IP (as the editor does).
    // A png data address is the bot's own captcha sample; it makes no request.
    let img = |p: &str| {
        Some(s(p))
            .filter(|u| u.starts_with("https://") || u.starts_with("data:image/png;base64,"))
            .unwrap_or_default()
    };
    // Discord's bar for an embed without a colour.
    let color = e["color"]
        .as_u64()
        .map_or("#1e1f22".into(), |c| format!("#{c:06x}"));
    let image = img("image.url");
    let footer = [s("footer.text"), stamp(&s("timestamp"))]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" • ");
    view! {
        // The thumbnail sits in the top right corner, as in Discord (the same layout as the editor).
        <div class="embed" class:th=!img("thumbnail.url").is_empty() style=format!("border-left-color:{color}")>
            {(!img("thumbnail.url").is_empty()).then(|| view! { <span class="thumbslot"><img class="thumbimg" src=img("thumbnail.url") alt="" /></span> })}
            {(!s("author.name").is_empty()).then(|| view! { <small class="author blk">
                {(!img("author.icon_url").is_empty()).then(|| view! { <img class="ico" src=img("author.icon_url") alt="" /> })}
                <b class:link=!s("author.url").is_empty() data-url=Some(s("author.url")).filter(|u| !u.is_empty()) data-p=dp("/author/name")>{s("author.name")}</b></small> })}
            {(!s("title").is_empty()).then(|| view! { <b class="blk" class:link=!s("url").is_empty() data-url=Some(s("url")).filter(|u| !u.is_empty()) data-p=dp("/title") inner_html=crate::icons::fill_tags(&inline(&esc(&s("title")))) /> })}
            {(!s("description").is_empty()).then(|| view! { <div class="md" data-p=dp("/description") inner_html=md(&s("description")) /> })}
            {e["fields"].as_array().filter(|f| !f.is_empty()).map(|fs| {
                let inl: Vec<bool> = fs.iter().map(|f| f["inline"] == true).collect();
                view! { <div class="fields">{field_rows(&inl, !img("thumbnail.url").is_empty()).into_iter().flat_map(|r| {
                    let span = 12 / r.len();
                    r.into_iter().map(move |i| (i, span))
                }).map(|(i, span)| { let f = &fs[i]; view! {
                    <div class="blk" style=format!("grid-column:span {span}")><b data-p=dp(&format!("/fields/{i}/name")) inner_html=crate::icons::fill_tags(&inline(&esc(f["name"].as_str().unwrap_or("")))) /><div class="md" data-p=dp(&format!("/fields/{i}/value")) inner_html=md(f["value"].as_str().unwrap_or("")) /></div> } }).collect_view()}</div> }
            })}
            {(!image.is_empty()).then(|| view! { <img src=image alt="" /> })}
            {(!footer.is_empty()).then(|| view! { <small class="muted author blk" data-p=dp("/footer/text")>
                {(!img("footer.icon_url").is_empty()).then(|| view! { <img class="ico" src=img("footer.icon_url") alt="" /> })}{footer}</small> })}
        </div>
    }.into_any()
}

/// The one way a page outside the Messages module shows a message Brim sends (design README, "Messages on other
/// pages"): the word Preview, the message as members see it, the notice for what Brim adds, and Edit this message, which
/// opens that message on Default messages with a way back. `message`: the message as the page's unsaved settings
/// make it; without it, the server's copy with example values (`vars` fill its variables). `note`: the page's own
/// words for what Brim adds, else the shared notice. `children` stand under the message (a press demo).
#[component]
pub fn MessagePreview(
    guild: String,
    key: &'static str,
    #[prop(optional, into)] message: Option<Signal<Value>>,
    #[prop(optional, into)] vars: Option<Signal<Vec<(&'static str, String)>>>,
    #[prop(optional, into)] note: Option<Signal<String>>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let copy = RwSignal::new(Value::Null);
    let failed = RwSignal::new(false);
    if message.is_none() {
        let g = guild.clone();
        let turn = StoredValue::new(0u32);
        // A memo: the server is asked again only when a value in the address changes.
        let url = Memo::new(move |_| {
            let enc = |t: &str| js_sys::encode_uri_component(t).as_string().unwrap_or_default();
            let q: Vec<String> = vars.map(|v| v.get()).unwrap_or_default().iter().map(|(k, v)| format!("{k}={}", enc(v))).collect();
            format!("/api/guilds/{g}/bot-messages/{key}/shown?{}", q.join("&"))
        });
        Effect::new(move |_| {
            let url = url.get();
            let me = turn.get_value() + 1;
            turn.set_value(me);
            leptos::task::spawn_local(async move {
                let r = crate::common::api("GET", &url, None).await;
                if turn.try_get_value() == Some(me) {
                    match r {
                        Ok(v) => _ = copy.try_set(v),
                        Err(_) => _ = failed.try_set(true),
                    }
                }
            });
        });
    }
    let shown = move || match message {
        Some(m) => {
            let m = m.get();
            let added = json!({"added": m["components"].clone()});
            (m, added)
        }
        None => {
            let c = copy.get();
            (crate::embeds::with_added(&c, c["message"].clone()), c)
        }
    };
    view! {
        <div class="msgprev">
            <p class="muted">"Preview"</p>
            {move || {
                let (m, added) = shown();
                if m.is_null() {
                    if failed.get() {
                        return view! { <p class="muted">"The preview could not be loaded. Reload the page to try again."</p> }.into_any();
                    }
                    return view! { <p class="loading"><crate::common::Working /></p> }.into_any();
                }
                let said = note.map(|n| n.get()).filter(|n| !n.is_empty());
                view! {
                    {bot(&m)}
                    {match said {
                        Some(t) => Some(view! { <p class="added-note">{crate::icons::icon("info")}<span><b>{t}</b></span></p> }.into_any()),
                        None => crate::embeds::added_notice(&added),
                    }}
                }.into_any()
            }}
            {children.map(|c| c())}
            <EditMessage guild key />
        </div>
    }
}

/// The one Edit this message button: it opens `key` on Default messages, and the editor's Back returns to this page
/// (the same tab: the page state after "?" goes along).
#[component]
pub fn EditMessage(guild: String, key: &'static str) -> impl IntoView {
    let edit = move |_| {
        let h = web_sys::window().unwrap().location().hash().unwrap_or_default();
        let here = h.trim_start_matches('#').trim_start_matches('/');
        let (path, state) = here.split_once('?').unwrap_or((here, ""));
        let page = path.split_once('/').map_or("", |(_, p)| p);
        let mut to = format!("/{guild}/bot_messages/{key}");
        if !page.is_empty() {
            to.push_str(&format!("/from/{page}"));
        }
        if !state.is_empty() {
            to.push_str(&format!("?{state}"));
        }
        crate::guard::leave(move || {
            let _ = web_sys::window().unwrap().location().set_hash(&to);
        })
    };
    view! { <div class="row"><button class="ghost" on:click=edit>"Edit this message"</button></div> }
}

/// A message the bot sends: content, embeds, button rows; flag 64 marks it "only you can see this".
pub fn bot(m: &Value) -> AnyView {
    let content = m["content"].as_str().unwrap_or("");
    let (name, avatar) = sender(&m["_as"]);
    // `_edit`: the editor's own preview, where a click on a part opens that part for editing.
    let edit = m["_edit"] == true;
    view! {
        <div class="dmsg">
            <img class="avatar" src=avatar alt="" />
            <div>
                <b>{name}" "</b><span class="chip">"APP"</span>" "<small class="muted">{now()}</small>
                {(!content.is_empty()).then(|| view! { <div class="md" data-p=edit.then_some("/body/content") inner_html=md(content) /> })}
                {m["embeds"].as_array().into_iter().flatten().map(embed).collect_view()}
                {m["components"].as_array().into_iter().flatten().enumerate().map(|(i, r)| view! { <div class="drow">{r["components"].as_array().into_iter().flatten().enumerate().map(|(j, c)| if c["type"] == 3 { menu(i, c) } else { button(c, edit.then_some((i, j)), (i, j)) }).collect_view()}</div> }).collect_view()}
                {(m["flags"] == 64).then(|| view! { <small class="muted eph">"Only you can see this • "<span class="dismiss" data-dismiss="">"Dismiss message"</span></small> })}
            </div>
        </div>
    }.into_any()
}

/// Who a message shows as sent by: Brim, or `as` = `{"name", "avatar"}` (a webhook or a feed's
/// own name and picture). A webhook with no picture shows Brim's here.
pub fn sender(as_: &Value) -> (String, String) {
    let name = as_["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
    // The server checks the link at save (https, or its own uploads on a local setup).
    let avatar = as_["avatar"].as_str().filter(|a| a.starts_with("http") || a.starts_with('/'));
    (name.unwrap_or("Brim").to_string(), avatar.unwrap_or("/logo.svg").to_string())
}

/// The verification panel as a member sees it, and pressable: Verify and Help show what Discord
/// answers (only to the member) under the panel, as the bot sends it for `mode`. `captcha` is the
/// picture in the challenge when the page draws its own (else the bot's sample).
#[component]
pub fn VerifyPreview(
    #[prop(into)] mode: Signal<String>,
    #[prop(into, optional)] captcha: Signal<Option<String>>,
) -> impl IntoView {
    let pressed = RwSignal::new(None::<&'static str>);
    // On a server's page: the server's copy of the panel, and the link to its editor.
    let guild = crate::hash()
        .into_iter()
        .next()
        .filter(|g| g.parse::<u64>().is_ok());
    let copy = |key: &'static str| {
        let copy = RwSignal::new(Value::Null);
        if let Some(g) = guild.clone() {
            leptos::task::spawn_local(async move {
                let url = format!("/api/guilds/{g}/bot-messages/{key}/shown?steps=%7Bsteps%7D");
                if let Ok(v) = crate::common::api("GET", &url, None).await {
                    if !copy.is_disposed() {
                        copy.set(v["message"].clone());
                    }
                }
            });
        }
        copy
    };
    let (panel_copy, help_copy) = (copy("verify.panel"), copy("verify.help"));
    // As the bot posts it: the text above and every embed. The steps of the Help answer stay the
    // sample's, which are those of a real check.
    let whole = |key: &'static str, copy: RwSignal<Value>| {
        let mut m = sample(key);
        let steps = m.pointer("/embeds/0/description").cloned();
        copy.with(|c| {
            for part in ["content", "embeds"] {
                if !c[part].is_null() && !m.is_null() {
                    m[part] = c[part].clone();
                }
            }
        });
        fill_steps(&mut m, steps.as_ref().and_then(Value::as_str).unwrap_or(""));
        m
    };
    let click = move |e: leptos::ev::MouseEvent| {
        use wasm_bindgen::JsCast;
        let id = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest("[data-id]").ok().flatten())
            .and_then(|b| b.get_attribute("data-id"));
        match id.as_deref() {
            Some("verify:start") => pressed.set(Some("verify")),
            Some("verify:help") => pressed.set(Some("help")),
            _ => {}
        }
    };
    let reply = move || {
        let key = pressed.get()?;
        let mode = mode.get();
        let mut challenge = sample("verify_captcha");
        if let (Some(png), false) = (captcha.get(), challenge.is_null()) {
            challenge["embeds"][0]["image"]["url"] =
                Value::from(format!("data:image/png;base64,{png}"));
        }
        let note = |t: &'static str| view! { <p class="muted">{t}</p> };
        Some(if key == "help" {
            show_msg(whole("verify_help", help_copy))
        } else {
            match mode.as_str() {
                "Web" => show("verify_web"),
                "Dm" => {
                    let mut dm = challenge;
                    dm["flags"] = Value::Null;
                    view! { {show("verify_dm")}{note("In DMs:")}{bot(&dm)} }.into_any()
                }
                "Button" => show("verify_button"),
                "SimpleCaptcha" => show("verify_simple"),
                _ => show_msg(challenge),
            }
        })
    };
    move || {
        if sample("verify_panel").is_null() {
            // The bot has not published its samples yet: just the picture, as before.
            return match captcha.get() {
                Some(png) => view! { <div class="dmsg"><img src=format!("data:image/png;base64,{png}") alt="captcha preview" /></div> }.into_any(),
                None => show("verify_panel"),
            };
        }
        view! {
            <div class="vprev" on:click=click>
                {move || show_msg(whole("verify_panel", panel_copy))}
                {crate::embeds::added_notice(&serde_json::json!({"added": sample("verify_panel")["components"]}))}
                {guild.clone().map(|g| view! { <EditMessage guild=g key="verify.panel" /> })}
                <p class="muted">{move || if pressed.get().is_some() { "Press Verify or Help again to see the other answer." } else { "Press Verify or Help, as in Discord." }}</p>
                {reply}
            </div>
        }.into_any()
    }
}

/// Puts `steps` in every text of `m` that has the `{steps}` placeholder.
fn fill_steps(m: &mut Value, steps: &str) {
    match m {
        Value::String(s) if s.contains("{steps}") => *s = s.replace("{steps}", steps),
        Value::Array(a) => a.iter_mut().for_each(|v| fill_steps(v, steps)),
        Value::Object(o) => o.values_mut().for_each(|v| fill_steps(v, steps)),
        _ => {}
    }
}

/// A sample by key, as the bot sends it.
pub fn show(key: &str) -> AnyView {
    show_msg(sample(key))
}

/// A sample message, or a note while the samples have not loaded.
pub fn show_msg(m: Value) -> AnyView {
    match m {
        Value::Null => {
            view! { <p class="muted">"The preview appears once Brim has started."</p> }.into_any()
        }
        m => bot(&m),
    }
}

#[cfg(test)]
mod tests {
    use super::{field_rows, relative};

    #[test]
    fn relative_times_read_as_in_discord() {
        assert_eq!(relative(10), "in a few seconds");
        assert_eq!(relative(7200), "in 2 hours");
        assert_eq!(relative(-3 * 86_400), "3 days ago");
        assert_eq!(relative(60), "in a minute");
        assert_eq!(relative(400 * 86_400), "in a year");
    }

    #[test]
    fn fields_sit_in_rows_as_in_discord() {
        let t = true;
        assert_eq!(
            field_rows(&[t, t, t, t], false),
            vec![vec![0, 1, 2], vec![3]]
        );
        assert_eq!(field_rows(&[t, t, t], true), vec![vec![0, 1], vec![2]]);
        assert_eq!(
            field_rows(&[t, false, t, t], false),
            vec![vec![0], vec![1], vec![2, 3]]
        );
        assert_eq!(field_rows(&[], false), Vec::<Vec<usize>>::new());
    }
}

#[cfg(test)]
#[path = "xss_tests.rs"]
mod xss_tests;
