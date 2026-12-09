//! The wizard's one security step: a switch for each protection and one plain sentence about what
//! Brim does, written from the values it saves. The values come from `profile.json` and are not
//! shown as options; every setting is tuned later on its own page. A protection the owner never
//! saved starts on. Save writes each part on its own, at that part's own bar, so a part the user may
//! not change does not stop the others; Discord's own server settings go with the same Save.
use crate::common::*;
use crate::form::{get_path, set_path};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// (config section, name). The sentence of each is [`what`].
pub const ROWS: &[(&str, &str)] = &[
    ("antinuke", "Anti Nuke"),
    ("automod", "Auto Mod"),
    ("joingate", "Join Gate"),
    ("joinraid", "Join Raid"),
    ("verification", "Verification"),
    ("raider_list", "Raider List"),
    ("backups", "Backups"),
    ("panic", "Panic mode"),
];

/// A number at `path`, or the recommended one, or `default`.
fn num(c: &Value, path: &str, default: i64) -> i64 {
    get_path(c, path)
        .as_i64()
        .or_else(|| crate::wizard::profile().get(path).and_then(Value::as_i64))
        .unwrap_or(default)
}

fn on(c: &Value, path: &str) -> bool {
    get_path(c, path)
        .as_bool()
        .or_else(|| crate::wizard::profile().get(path).and_then(Value::as_bool))
        .unwrap_or(false)
}

/// "10 minutes", "3 hours", "5 days" from milliseconds.
fn span(ms: i64) -> String {
    let (n, unit) = match ms / 1000 {
        s if s >= 86_400 && s % 86_400 == 0 => (s / 86_400, "day"),
        s if s >= 3_600 && s % 3_600 == 0 => (s / 3_600, "hour"),
        s if s >= 60 => (s / 60, "minute"),
        s => (s, "second"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// "a, b and c".
fn list(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What Brim does with the values `c` would save (W12: the text reads the values).
pub fn what(sec: &str, c: &Value) -> String {
    match sec {
        "antinuke" => "Quarantines staff who ban, delete or add too much too fast, and puts back what they deleted.".into(),
        "automod" => {
            let f = |k: &str, word: &'static str| on(c, &format!("automod.filters.{k}.enabled")).then_some(word);
            let links: Vec<&str> = [f("scam_links", "scam"), f("bad_sites", "harmful"), f("nsfw_links", "NSFW"), f("invites", "invite")].into_iter().flatten().collect();
            let mut out = match links.is_empty() {
                true => "Checks messages".to_string(),
                false => format!("Deletes {} links", list(&links)),
            };
            if on(c, "automod.filters.regular.enabled") {
                out.push_str(" and spam");
            }
            out + ", and times out members who keep breaking the rules."
        }
        "joingate" => {
            let mut parts = vec![];
            if on(c, "joingate.unauthorized_bot.enabled") {
                parts.push("bots added by members without a permit".to_string());
            }
            if on(c, "joingate.account_age.enabled") {
                parts.push(format!("accounts younger than {}", span(num(c, "joingate.min_age_override_ms", 0))));
            }
            if on(c, "joingate.spammer.enabled") {
                parts.push("accounts Discord flags as spammers".into());
            }
            if on(c, "joingate.suspicious.enabled") {
                parts.push("accounts without a profile picture".into());
            }
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            match parts.is_empty() {
                true => "Checks new members when they join.".into(),
                false => format!("Stops {} when they join.", list(&parts)),
            }
        }
        "joinraid" => {
            let act = get_path(c, "joinraid.action").as_str().unwrap_or("Ban").to_lowercase();
            let mut out = format!(
                "Acts ({act}) on flagged accounts when {} join within {}",
                num(c, "joinraid.count", 10),
                span(num(c, "joinraid.span_ms", 600_000))
            );
            if on(c, "joinraid.voice.enabled") {
                out.push_str(", and stops raids in voice channels");
            }
            out + "."
        }
        "verification" => {
            let how = match get_path(c, "verification.mode").as_str().unwrap_or("Captcha") {
                "Web" => "verify on the website",
                "Button" => "press a button",
                _ => "solve a captcha",
            };
            let fail = match get_path(c, "verification.on_fail").as_str().unwrap_or("Kick") {
                "Ban" => " or they are banned",
                "Nothing" => "",
                _ => " or they are kicked",
            };
            let roles = if on(c, "verification.replace_roles") { " Until they pass, they have no other roles." } else { "" };
            format!("New members {how} within {}{fail}.{roles}", span(num(c, "verification.time_limit_ms", 300_000)))
        }
        "raider_list" => "Bans accounts caught raiding other servers. The bot owner checks every entry.".into(),
        "backups" => format!("Saves the server every {}, so Brim can put back deleted channels and roles.", span(num(c, "backups.interval_hours", 3) * 3_600_000)),
        "panic" => format!(
            "Locks the server for {} when {} accounts are quarantined within {}.",
            span(num(c, "panic.duration_secs", 60) * 1000),
            num(c, "panic.executors", 2),
            span(num(c, "panic.window_secs", 600) * 1000)
        ),
        _ => String::new(),
    }
}

/// Panic mode is on while an account count is set; the others have an `enabled` switch.
fn key(sec: &str) -> &'static str {
    if sec == "panic" {
        "executors"
    } else {
        "enabled"
    }
}

fn is_on(c: &Value, sec: &str) -> bool {
    let v = get_path(c, &format!("{sec}.{}", key(sec)));
    v.as_bool()
        .unwrap_or_else(|| v.as_u64().is_some_and(|n| n > 0))
}

fn unset(c: &Value, sec: &str) -> bool {
    get_path(c, &format!("{sec}.{}", key(sec))).is_null()
}

/// Turns a protection on: its switch, and every recommended value with no saved value. Panic's
/// switch is its account count, so an off one (0) gets the recommended count back.
fn turn_on(c: &mut Value, sec: &str) {
    let prefix = format!("{sec}.");
    for (p, v) in crate::wizard::profile()
        .iter()
        .filter(|(p, _)| p.starts_with(&prefix))
    {
        if get_path(c, p).is_null() || (sec == "panic" && p == "panic.executors") {
            set_path(c, p, v.clone());
        }
    }
    if sec != "panic" {
        set_path(c, &format!("{sec}.enabled"), json!(true));
    }
}

fn turn_off(c: &mut Value, sec: &str) {
    set_path(
        c,
        &format!("{sec}.{}", key(sec)),
        if sec == "panic" {
            json!(0)
        } else {
            json!(false)
        },
    );
}

/// The levels as a rank, as the server orders them.
fn rank(level: &str) -> u8 {
    match level {
        "viewer" => 1,
        "editor" => 2,
        "admin" => 3,
        "owner" => 4,
        _ => 0,
    }
}

/// Who may change a part, in words.
fn who(level: &str) -> &'static str {
    match level {
        "owner" => "Only the Owner and Extra Owners can change this.",
        "admin" => "Only Trusted Admins and up can change this.",
        _ => "You cannot change this.",
    }
}

#[component]
pub fn Security(guild: String) -> impl IntoView {
    let (val, orig) = (RwSignal::new(json!({})), RwSignal::new(json!({})));
    let version = RwSignal::new(0i64);
    // The user's level and each section's bar, from the config answer.
    let (mine, bars) = (RwSignal::new(String::new()), RwSignal::new(Value::Null));
    // Discord's own settings weaker than Brim's (None until read), and whether Save sets them.
    let (weaker, set_discord) = (RwSignal::new(None::<Vec<String>>), RwSignal::new(true));
    let (msg, need) = (Msg::default(), step_up());
    let (saving, failed) = (RwSignal::new(false), RwSignal::new(false));
    let g = guild.clone();
    spawn_local(async move {
        match api("GET", &format!("/api/guilds/{g}/config"), None).await {
            Ok(v) if !val.is_disposed() => {
                version.set(v["version"].as_i64().unwrap_or(0));
                mine.set(v["level"].as_str().unwrap_or_default().to_string());
                bars.set(v["bars"].clone());
                let c = if v["config"].is_object() {
                    v["config"].clone()
                } else {
                    json!({})
                };
                orig.set(c.clone());
                // A protection never saved starts on, so the owner only has to save.
                let mut c = c;
                for (sec, _) in ROWS {
                    if unset(&c, sec) {
                        turn_on(&mut c, sec);
                    }
                }
                val.set(c);
            }
            Ok(_) => {}
            Err(e) => {
                if !failed.is_disposed() {
                    failed.set(true);
                    msg.err(format!("The settings could not be loaded, so Save is off until you reload the page: {e}"));
                }
            }
        }
        if let Ok(v) = api(
            "GET",
            &format!("/api/guilds/{g}/wizard/discord-settings"),
            None,
        )
        .await
        {
            let list = v["weaker"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect();
            weaker.try_set(Some(list));
        }
    });
    // The level a part needs, and whether this user has it.
    let need_of =
        move |sec: &str| bars.with(|b| b[sec]["level"].as_str().unwrap_or("editor").to_string());
    let may = move |sec: &str| rank(&mine.get()) >= rank(&need_of(sec));
    let discord_due = move || {
        weaker.with(|w| w.as_ref().is_some_and(|w| !w.is_empty()))
            && set_discord.get()
            && rank(&mine.get()) >= rank("admin")
    };
    let dirty = move || val.with(|v| orig.with(|o| v != o)) || discord_due();
    let g = guild.clone();
    let save = move |()| {
        if saving.get_untracked() {
            return;
        }
        saving.set(true);
        let (g, cur, before) = (g.clone(), val.get_untracked(), orig.get_untracked());
        let discord = discord_due();
        run_change(
            async move {
                let r = async {
                    let mut last = json!({"version": version.get_untracked()});
                    // Each part on its own: one the user may not change does not stop the rest.
                    let mut refused = vec![];
                    for (s, name) in ROWS.iter().filter(|(s, _)| cur[*s] != before[*s]) {
                        let body = json!({"expected_version": last["version"], "value": cur[*s]});
                        match api("PUT", &format!("/api/guilds/{g}/config/{s}"), Some(body)).await {
                            Ok(v) => {
                                last = v;
                                version.try_set(last["version"].as_i64().unwrap_or(0));
                                orig.try_update(|o| o[*s] = cur[*s].clone());
                            }
                            // The 2FA prompt: Save again after it saves the rest.
                            Err(e) if e == "step_up_required" => return Err(e),
                            Err(e) => refused.push(format!("{name}: {e}")),
                        }
                    }
                    if discord {
                        let body = json!({"expected_version": last["version"]});
                        match api(
                            "POST",
                            &format!("/api/guilds/{g}/wizard/discord-settings"),
                            Some(body),
                        )
                        .await
                        {
                            Ok(_) => {
                                weaker.try_set(Some(vec![]));
                            }
                            Err(e) if e == "step_up_required" => return Err(e),
                            Err(e) => refused.push(format!("Discord's own server settings: {e}")),
                        }
                    }
                    match refused.is_empty() {
                        true => Ok(last),
                        false => Err(format!(
                            "Not saved: {}. The rest is saved.",
                            refused.join("; ")
                        )),
                    }
                }
                .await;
                saving.try_set(false);
                r
            },
            msg,
            need,
            move |v| {
                version.set(v["version"].as_i64().unwrap_or(0));
                msg.done("Saved!");
            },
        );
    };
    {
        let save = save.clone();
        crate::guard::guard(
            move || val.try_with(|v| orig.with(|o| v != o)).unwrap_or(false) || discord_due(),
            move || saving.try_get().unwrap_or(false),
            || None,
            move || save(()),
        );
    }
    let g2 = guild.clone();
    view! {
        <div class="card">
            <h2>"Recommended security"</h2>
            <p class="muted">"Brim sets these up with the settings we recommend. Turn off what you do not want, then save. Every setting can be tuned later on its own page in the menu on the left."</p>
            {ROWS.iter().map(|(sec, name)| view! {
                <div class="row note sec-row">
                    <div class="sec-text"><b>{*name}</b><br/><span class="muted">{move || what(sec, &val.get())}</span>
                        {move || (!may(sec) && !mine.get().is_empty()).then(|| view! { <br/><span class="muted">{who(&need_of(sec))}</span> })}
                    </div>
                    <input type="checkbox" class="sw" aria-label=format!("Use {name}") prop:disabled=move || failed.get() || !may(sec) prop:checked=move || is_on(&val.get(), sec)
                        on:change=move |e| { let on = event_target_checked(&e); val.update(|c| if on { turn_on(c, sec) } else { turn_off(c, sec) }) } />
                </div>
            }).collect_view()}
            <div class="row note sec-row">
                <div class="sec-text"><b>"Golden channel"</b><br/><span class="muted">{move || match crate::form::get_path(&val.get(), "catch.channel").as_str() {
                    Some(_) => "A channel nobody should write in. Brim acts on any account that writes there, as hacked accounts that spam every channel do.".to_string(),
                    None => "Not made yet. Auto Setup makes it at the bottom of Information, or set it up on its page.".to_string(),
                }}</span></div>
                {move || match crate::form::get_path(&val.get(), "catch.channel").as_str() {
                    Some(_) => view! {
                        <input type="checkbox" class="sw" aria-label="Use the golden channel" prop:disabled=move || failed.get() || !may("catch") prop:checked=move || on(&val.get(), "catch.enabled")
                            on:change=move |e| { let on = event_target_checked(&e); val.update(|c| set_path(c, "catch.enabled", json!(on))) } />
                    }.into_any(),
                    None => view! { <a class="btn ghost" href=format!("#/{g2}/catch")>"Open"</a> }.into_any(),
                }}
            </div>
            <div class="row note sec-row">
                <div class="sec-text"><b>"Discord's own server settings"</b><br/><span class="muted">{move || match weaker.get() {
                    None => "Reading Discord's settings...".to_string(),
                    Some(w) if w.is_empty() => "Already set: a medium verification level or higher, the media filter for everyone, and notifications for mentions only.".to_string(),
                    Some(_) if rank(&mine.get()) < rank("admin") => format!("Brim would set a medium verification level, the media filter for everyone, and notifications for mentions only. {}", who("admin")),
                    Some(_) => "Save sets a medium verification level, the media filter for everyone, and notifications for mentions only, where Discord has a weaker one now.".to_string(),
                }}</span></div>
                <Show when=move || weaker.with(|w| w.as_ref().is_some_and(|w| !w.is_empty()))>
                    <input type="checkbox" class="sw" aria-label="Set Discord's own server settings" prop:disabled={move || failed.get() || rank(&mine.get()) < rank("admin")} prop:checked={move || set_discord.get() && rank(&mine.get()) >= rank("admin")}
                        on:change=move |e| { set_discord.set(event_target_checked(&e)) } />
                </Show>
            </div>
        </div>
        <Fade when=Signal::derive(dirty)>
            <div class="bar"><b>"Changes detected!"</b><button class="ghost" on:click=move |_| { val.set(orig.get_untracked()); set_discord.set(false) }>"Cancel"</button><button disabled=move || saving.get() || failed.get() on:click={ let save = save.clone(); move |_| save(()) }>{busy_label(move || saving.get(), "Save")}</button></div>
        </Fade>
        <Toast msg />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Panic's switch is its account count: off sets 0, and on again gives the count back (B25).
    #[test]
    fn panic_can_be_turned_on_again() {
        let mut c = json!({});
        turn_on(&mut c, "panic");
        assert!(is_on(&c, "panic"));
        turn_off(&mut c, "panic");
        assert!(!is_on(&c, "panic"));
        turn_on(&mut c, "panic");
        assert!(is_on(&c, "panic"));
    }

    /// The sentences read the values that are saved (W12).
    #[test]
    fn the_texts_say_the_saved_values() {
        let mut c = json!({});
        for (sec, _) in ROWS {
            turn_on(&mut c, sec);
        }
        assert_eq!(what("joinraid", &c), "Acts (ban) on flagged accounts when 10 join within 3 hours, and stops raids in voice channels.");
        assert_eq!(
            what("panic", &c),
            "Locks the server for 10 minutes when 2 accounts are quarantined within 10 minutes."
        );
        assert_eq!(what("verification", &c), "New members solve a captcha within 5 minutes or they are kicked. Until they pass, they have no other roles.");
        // Regular spam is off in the profile, so the text does not say "spam".
        assert_eq!(what("automod", &c), "Deletes scam, harmful, NSFW and invite links, and times out members who keep breaking the rules.");
        // "No avatar" is off (owner decision 2026-11-25): the text names what is on.
        assert_eq!(what("joingate", &c), "Stops bots added by members without a permit, accounts younger than 5 days and accounts Discord flags as spammers when they join.");
        set_path(&mut c, "panic.executors", json!(3));
        assert!(what("panic", &c).contains("when 3 accounts"));
    }
}
