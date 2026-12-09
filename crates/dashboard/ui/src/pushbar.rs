//! The Channel Setup push bar: what the server says about a queued push (`push` in the answer of
//! `GET channel-setup`, built by `crates/dashboard/src/push_queue.rs::page`) as words, a bar and the
//! buttons Cancel and Stop. The words are the owner's.
use crate::common::*;
use crate::update::{dur, every_frame, glide};
use leptos::prelude::*;
use serde_json::Value;

/// Seconds one step takes until the page has seen two steps end.
const FIRST_STEP: f64 = 3.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    /// Nothing runs or waits.
    Idle,
    /// A push waits for its turn.
    Waiting,
    /// Steps go to Discord.
    Pushing,
    /// The bot pauses the push for protection work.
    Paused,
    /// Discord asked Brim to wait.
    Discord,
    /// Stopped, with a reason; the changes stay.
    Stopped,
    /// Held until someone confirms with 2FA; the changes stay.
    TwoFa,
}

pub(crate) fn mode(p: &Value) -> Mode {
    let phase = p["phase"].as_str().unwrap_or("");
    if p["running"] == true {
        match phase {
            "wait" => Mode::Discord,
            "paused" => Mode::Paused,
            _ => Mode::Pushing,
        }
    } else if p["waiting"].is_object() {
        Mode::Waiting
    } else {
        match phase {
            "stopped" => Mode::Stopped,
            "2fa" => Mode::TwoFa,
            _ => Mode::Idle,
        }
    }
}

/// Whether the running push sends this row: `part` is "items" (channels and categories) or "roles".
/// Only the data of the page's own poll: no request of its own.
pub(crate) fn sending(p: &Value, part: &str, key: &str) -> bool {
    p["sending"][part]
        .as_array()
        .is_some_and(|l| l.iter().any(|k| k == key))
}

/// A push goes on now or waits: the page polls.
pub(crate) fn active(p: &Value) -> bool {
    p["running"] == true || p["waiting"].is_object()
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| {
            x.as_str()
                .map(String::from)
                .or_else(|| x.as_i64().map(|n| n.to_string()))
        })
        .collect()
}

/// The people whose changes the push holds, without `me`.
pub(crate) fn others(p: &Value, me: &str) -> Vec<String> {
    let mut all = ids(&p["waiting"]["by"]);
    all.extend(ids(&p["editors"]));
    let mut out: Vec<String> = Vec::new();
    for u in all {
        if u != me && !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

/// The line of the dialog about other people's changes.
pub(crate) fn also_line(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| format!("Also sends changes by {}.", names.join(", ")))
}

/// Whether a press of Push adds something: it does nothing when no change is left beyond the
/// running push, or when the waiting push already holds this person's changes.
pub(crate) fn can_push(p: &Value, me: &str, changes: u64) -> bool {
    let beyond = if p["running"] == true {
        p["queued"].as_u64().unwrap_or(0)
    } else {
        changes
    };
    beyond > 0 && !ids(&p["waiting"]["by"]).iter().any(|u| u == me)
}

/// Share done (0 to 1) of a push of `total` steps with `done` ended and `since` seconds into the
/// next one, when a step takes `avg` seconds. The next step is never counted as more than 95%
/// done, so the bar waits at the end of a step instead of running ahead.
pub(crate) fn share(total: f64, done: f64, avg: f64, since: f64) -> f64 {
    if total <= 0.0 {
        return 0.0;
    }
    let part = (since / avg.max(0.1)).clamp(0.0, 0.95);
    ((done + part) / total).clamp(0.0, 0.99)
}

fn plural(n: u64) -> String {
    crate::common::count(n, "change")
}

fn capital(t: &str) -> String {
    let mut c = t.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// The bold start and the rest of the bar's text; the two read as sentences.
pub(crate) fn words(p: &Value, changes: u64, now_s: i64) -> (String, String) {
    let queued = p["queued"].as_u64().unwrap_or(0);
    let (done, total) = (
        p["done"].as_u64().unwrap_or(0),
        p["total"].as_u64().unwrap_or(0),
    );
    // Beyond the running push: "queued" goes by itself (a push waits for it), "not pushed yet"
    // needs a press of Push.
    let more = match (queued, p["waiting"].is_object()) {
        (0, _) => String::new(),
        (n, true) => format!("{n} queued."),
        (n, false) => format!("{n} not pushed yet."),
    };
    let why = capital(p["why"].as_str().unwrap_or("").trim_end_matches('.'));
    match mode(p) {
        Mode::Idle => (plural(changes), "not pushed yet".into()),
        Mode::Waiting => (
            "Waiting to push.".into(),
            format!("{}. It starts in a moment.", plural(queued)),
        ),
        Mode::Pushing => (format!("Pushing: {done} of {}.", plural(total)), more),
        Mode::Paused => (
            "Paused to protect the server.".into(),
            "It goes on when it is safe.".into(),
        ),
        Mode::Discord => {
            let left = p["until"].as_i64().map(|u| (u - now_s).max(1));
            (
                "Discord asks Brim to wait.".into(),
                format!(
                    "{}It goes on by itself.",
                    left.map_or(String::new(), |s| format!("About {} left. ", dur(s)))
                ),
            )
        }
        Mode::Stopped => {
            let end = if why.to_lowercase().contains("push again") {
                ""
            } else {
                " Push again to finish."
            };
            match why.strip_prefix("Stopped ") {
                // "Stopped by Sam": the bold "Push stopped" and the rest are one sentence.
                Some(by) => (
                    "Push stopped".into(),
                    format!("{by}. {} left.{end}", plural(changes)),
                ),
                None if why.is_empty() => (
                    "Push stopped.".into(),
                    format!("{} left.{end}", plural(changes)),
                ),
                None => (
                    "Push stopped.".into(),
                    format!("{why}. {} left.{end}", plural(changes)),
                ),
            }
        }
        Mode::TwoFa => (
            "Confirm with 2FA to send.".into(),
            format!(
                "Your {} {}.",
                plural(changes),
                if changes == 1 { "stays" } else { "stay" }
            ),
        ),
    }
}

/// What the page keeps between frames to move the bar and count the time left.
#[derive(Clone, Copy, Default)]
struct Track {
    /// Steps ended, and the page clock (ms) when the page saw that number.
    done: u64,
    at: f64,
    /// The first number of steps the page saw, and when: the average step is measured from it.
    base_done: u64,
    base_at: f64,
    mode: Option<Mode>,
}

impl Track {
    fn avg(&self) -> f64 {
        if self.done > self.base_done {
            ((self.at - self.base_at) / 1000.0 / (self.done - self.base_done) as f64).max(0.1)
        } else {
            FIRST_STEP
        }
    }
}

/// The bar at the bottom of Channel Setup. Reuses the save bar `.bar.cs-bar` and the progress bar
/// `.wizprog` of the Update page (same frame loop, same glide: it moves each frame and never back).
#[component]
pub fn PushBar(
    data: RwSignal<Value>,
    pending: RwSignal<bool>,
    /// True while the press of Push is on its way to the server.
    pressing: RwSignal<bool>,
    discard: Callback<()>,
    open: Callback<()>,
    cancel: Callback<()>,
    stop: Callback<()>,
) -> impl IntoView {
    let me = expect_context::<ReadSignal<Option<Value>>>();
    let who = move || {
        me.with(|m| {
            m.as_ref()
                .and_then(|m| m["user_id"].as_str().map(String::from))
                .unwrap_or_default()
        })
    };
    let push = move || data.with(|v| v["push"].clone());
    let changes = move || data.with(|v| v["changes"].as_u64().unwrap_or(0));
    let m = Memo::new(move |_| mode(&push()));
    let (bar, left) = (RwSignal::new(-1.0_f64), RwSignal::new(0_i64));
    let speed = StoredValue::new(0.0_f64);
    let track = StoredValue::new(Track::default());
    let mut last = 0.0;
    every_frame(move || {
        if bar.is_disposed() {
            return false;
        }
        let t = js_sys::Date::now();
        let p = data.with_untracked(|v| v["push"].clone());
        let md = mode(&p);
        let live = matches!(md, Mode::Pushing | Mode::Paused | Mode::Discord);
        if !live {
            if bar.get_untracked() >= 0.0 {
                bar.set(-1.0);
                left.set(0);
            }
            speed.set_value(0.0);
            track.set_value(Track::default());
            last = t;
            return true;
        }
        let (done, total) = (
            p["done"].as_u64().unwrap_or(0),
            p["total"].as_u64().unwrap_or(0),
        );
        let mut k = track.get_value();
        if k.mode.is_none() {
            k = Track {
                done,
                at: t,
                base_done: done,
                base_at: t,
                mode: Some(md),
            };
        } else if done != k.done {
            k.done = done;
            k.at = t;
        }
        // The time left starts again when the push goes on after a Discord wait or a pause.
        if k.mode != Some(md) {
            k.mode = Some(md);
            left.set(0);
        }
        track.set_value(k);
        let goal = share(total as f64, done as f64, k.avg(), (t - k.at) / 1000.0);
        let (mut x, mut v) = (bar.get_untracked(), speed.get_value());
        if x < 0.0 {
            x = goal;
        } else {
            glide(&mut x, &mut v, goal, ((t - last) / 1000.0).clamp(0.0, 10.0));
        }
        bar.set(x);
        speed.set_value(v);
        let secs =
            ((total.saturating_sub(done)) as f64 * k.avg() - (t - k.at) / 1000.0).ceil() as i64;
        let secs = secs.max(1);
        if left.get_untracked() == 0 || secs < left.get_untracked() {
            left.set(secs)
        }
        last = t;
        true
    });
    let now_s = RwSignal::new(js_sys::Date::now() as i64 / 1000);
    let tick = set_interval_with_handle(
        move || now_s.set(js_sys::Date::now() as i64 / 1000),
        std::time::Duration::from_secs(1),
    );
    on_cleanup(move || {
        if let Ok(h) = tick {
            h.clear()
        }
    });
    // A stopped or held push with no change left has nothing to show.
    let shown = Signal::derive(move || {
        changes() > 0 || !matches!(m.get(), Mode::Idle | Mode::Stopped | Mode::TwoFa)
    });
    let text = move || {
        let (t, d) = words(&push(), changes(), now_s.get());
        let left_line = move || {
            (m.get() == Mode::Pushing && left.get() > 0)
                .then(|| view! { " " <span class="nw">{format!("About {} left.", dur(left.get()))}</span> })
        };
        view! { <b>{t}</b>" "{d}{left_line} }
    };
    let share_style = move || format!("--s:{:.3}", bar.get().max(0.0) * 100.0);
    let live = move || matches!(m.get(), Mode::Pushing | Mode::Paused | Mode::Discord);
    view! {
        <Fade when=shown>
            <div class="bar cs-bar" class:run=live>
                <span class="cs-text"><span class="dot"></span><span>{text}</span></span>
                {move || live().then(|| view! {
                    <div class="wizprog live cs-prog" style=share_style><div class="line" role="progressbar" aria-label="push progress"><i></i></div></div>
                })}
                <span class="cs-acts">
                    {move || push().get("waiting").is_some_and(Value::is_object).then(|| view! {
                        <button class="ghost" on:click=move |_| cancel.run(())>"Cancel"</button>
                    })}
                    {move || {
                        let p = push();
                        (changes() > 0 && (p["running"] != true || p["queued"].as_u64().unwrap_or(0) > 0)).then(|| view! {
                            <button class="ghost" disabled=move || pending.get() || pressing.get() on:click=move |_| discard.run(())>"Discard"</button>
                        })
                    }}
                    {move || (changes() > 0).then(|| view! {
                        <button class="go" disabled=move || pending.get() || pressing.get() || !can_push(&push(), &who(), changes()) on:click=move |_| open.run(())>"Push"</button>
                    })}
                    {move || matches!(m.get(), Mode::Pushing | Mode::Paused | Mode::Discord).then(|| view! {
                        <button class="danger" on:click=move |_| stop.run(())>"Stop"</button>
                    })}
                </span>
            </div>
        </Fade>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_mode_follows_the_server() {
        assert_eq!(
            mode(&json!({"running": true, "phase": "pushing"})),
            Mode::Pushing
        );
        let p = json!({"sending": {"items": ["5", "new-1"], "roles": ["7"], "server": false}});
        assert!(sending(&p, "items", "new-1") && sending(&p, "roles", "7"));
        assert!(!sending(&p, "items", "7") && !sending(&json!({}), "items", "5"));
        assert_eq!(
            mode(&json!({"running": true, "phase": "wait"})),
            Mode::Discord
        );
        assert_eq!(
            mode(&json!({"running": true, "phase": "paused"})),
            Mode::Paused
        );
        assert_eq!(
            mode(&json!({"running": false, "waiting": {"by": ["1"]}})),
            Mode::Waiting
        );
        assert_eq!(
            mode(&json!({"running": false, "phase": "stopped"})),
            Mode::Stopped
        );
        assert_eq!(
            mode(&json!({"running": false, "phase": "2fa"})),
            Mode::TwoFa
        );
        assert_eq!(
            mode(&json!({"running": false, "phase": "done"})),
            Mode::Idle
        );
        assert_eq!(mode(&json!({})), Mode::Idle);
    }

    #[test]
    fn the_words_are_the_owners() {
        let run = json!({"running": true, "phase": "pushing", "done": 12, "total": 40, "queued": 3, "waiting": {"by": ["1"]}});
        assert_eq!(
            words(&run, 43, 0),
            ("Pushing: 12 of 40 changes.".into(), "3 queued.".into())
        );
        let press =
            json!({"running": true, "phase": "pushing", "done": 1, "total": 2, "queued": 3});
        assert_eq!(words(&press, 5, 0).1, "3 not pushed yet.");
        let wait = json!({"running": true, "phase": "wait", "done": 1, "total": 2, "until": 190, "queued": 0});
        assert_eq!(
            words(&wait, 2, 100),
            (
                "Discord asks Brim to wait.".into(),
                "About 1 min 30 s left. It goes on by itself.".into()
            )
        );
        assert_eq!(
            words(&json!({"running": true, "phase": "paused"}), 2, 0),
            (
                "Paused to protect the server.".into(),
                "It goes on when it is safe.".into()
            )
        );
        let w = json!({"running": false, "waiting": {"by": ["1"]}, "queued": 1});
        assert_eq!(
            words(&w, 1, 0),
            (
                "Waiting to push.".into(),
                "1 change. It starts in a moment.".into()
            )
        );
        let s = json!({"running": false, "phase": "stopped", "why": "stopped by Sam"});
        assert_eq!(
            words(&s, 4, 0),
            (
                "Push stopped".into(),
                "by Sam. 4 changes left. Push again to finish.".into()
            )
        );
        let long = json!({"running": false, "phase": "stopped", "why": "Discord asked Brim to wait 3 hours; push again later"});
        assert_eq!(
            words(&long, 2, 0),
            (
                "Push stopped.".into(),
                "Discord asked Brim to wait 3 hours; push again later. 2 changes left.".into()
            )
        );
        assert_eq!(
            words(&json!({"running": false, "phase": "2fa"}), 2, 0),
            (
                "Confirm with 2FA to send.".into(),
                "Your 2 changes stay.".into()
            )
        );
        assert_eq!(
            words(&json!({"running": false, "phase": "2fa"}), 1, 0).1,
            "Your 1 change stays."
        );
    }

    #[test]
    fn a_press_that_adds_nothing_is_off() {
        // Nothing beyond the running push.
        assert!(!can_push(&json!({"running": true, "queued": 0}), "1", 8));
        assert!(can_push(&json!({"running": true, "queued": 2}), "1", 10));
        // A waiting push that already holds this person's changes.
        assert!(!can_push(
            &json!({"running": false, "waiting": {"by": ["1"]}, "queued": 3}),
            "1",
            3
        ));
        // Another person's press adds this person.
        assert!(can_push(
            &json!({"running": false, "waiting": {"by": ["2"]}, "queued": 3}),
            "1",
            3
        ));
        assert!(!can_push(&json!({"running": false}), "1", 0));
    }

    #[test]
    fn the_dialog_names_the_others_once() {
        let p = json!({"waiting": {"by": ["2", "1"]}, "editors": ["3", "2", "1"]});
        assert_eq!(others(&p, "1"), vec!["2", "3"]);
        assert_eq!(
            also_line(&["Sam".into(), "Kim".into()]).as_deref(),
            Some("Also sends changes by Sam, Kim.")
        );
        assert_eq!(also_line(&[]), None);
    }

    #[test]
    fn the_bar_waits_at_the_end_of_a_step_and_never_fills_early() {
        assert_eq!(share(10.0, 5.0, 2.0, 0.0), 0.5);
        assert!((share(10.0, 5.0, 2.0, 1.0) - 0.55).abs() < 1e-9);
        // A slow step stops at 95% of the step; a finished push is never the full bar.
        assert!((share(10.0, 5.0, 2.0, 60.0) - 0.595).abs() < 1e-9);
        assert_eq!(share(10.0, 10.0, 2.0, 60.0), 0.99);
        assert_eq!(share(0.0, 0.0, 2.0, 1.0), 0.0);
    }
}
