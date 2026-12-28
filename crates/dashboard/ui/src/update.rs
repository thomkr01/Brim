//! Bot-owner page that installs a release of a self-hosted Brim (the newest, or one of the last
//! 10 to go back to), with live progress.
use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc, time::Duration};

/// The repository of the builds.
const GH: &str = "https://github.com/thomkr01/Brim";

/// One change: its line, with a link to its pull request only when it has one (plain text).
fn change(c: &Value) -> AnyView {
    let what = c["what"].as_str().unwrap_or("").to_string();
    let pr = c["pr"].as_u64().map(|pr| view! { <a href=format!("{GH}/pull/{pr}") target="_blank" rel="noopener">{format!("#{pr}")}</a>" " });
    view! { <li>{pr}{if what.is_empty() { view! { <span class="muted">"No description"</span> }.into_any() } else { what.into_any() }}</li> }.into_any()
}

/// The most change lines a list shows; the rest are counted in "and N more".
const MAX_LINES: usize = 10;

/// The list of changes under a version: at most `MAX_LINES` lines, then "and N more" for the rest
/// and the `more` the server did not send.
fn changes(lines: Vec<AnyView>, more: u64) -> AnyView {
    let more = more + lines.len().saturating_sub(MAX_LINES) as u64;
    view! {
        <ul class="small">
            {lines.into_iter().take(MAX_LINES).collect_view()}
            {(more > 0).then(|| view! { <li class="muted">{format!("and {more} more")}</li> })}
        </ul>
    }
    .into_any()
}

/// The changes a published build brought, from the build list (none for the oldest listed build).
fn build_changes(d: &Value, sha: &str) -> Vec<Value> {
    d["builds"].as_array().into_iter().flatten().find(|b| b["sha"].as_str() == Some(sha)).and_then(|b| b["changes"].as_array()).cloned().unwrap_or_default()
}

/// The release text (markdown from GitHub) of build `sha`, when it has one.
fn notes_of(d: &Value, sha: &str) -> Option<String> {
    d["builds"].as_array().into_iter().flatten().find(|b| b["sha"].as_str() == Some(sha)).and_then(|b| b["notes"].as_str()).map(String::from)
}

/// The bullets of a release text, one change line each: escaped, then its inline marks (bold kind
/// word, italics, code). Headings and other lines are left out.
fn note_lines(text: &str) -> Vec<AnyView> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("- "))
        .map(|item| view! { <li inner_html=crate::md::inline(&crate::md::esc(item))></li> }.into_any())
        .collect()
}

/// What a release brought, as the list of changes: the bullets of its release text when it has
/// one, else `lines` (its commits).
fn what_came(d: &Value, sha: &str, lines: Option<AnyView>) -> Option<AnyView> {
    notes_of(d, sha).map(|t| note_lines(&t)).filter(|l| !l.is_empty()).map(|l| changes(l, 0)).or(lines)
}

/// Where a build's version links to: the GitHub release of its tag, else (a build that is no
/// listed release) its commit; none when the commit is not known.
fn version_url(d: &Value, sha: &Value) -> Option<String> {
    let sha = sha.as_str().filter(|s| !s.is_empty())?;
    let release = d["builds"].as_array().into_iter().flatten().find(|b| b["sha"] == sha).and_then(|b| b["version"].as_str());
    Some(match release {
        Some(v) => format!("{GH}/releases/tag/{v}"),
        None => format!("{GH}/commit/{sha}"),
    })
}

/// A build's version (or short commit), linked by `version_url`; plain when the commit is not known.
fn version_link(d: &Value, sha: &Value) -> AnyView {
    let label = view! { <code>{name(d, sha)}</code> };
    match version_url(d, sha) {
        Some(url) => view! { <a href=url target="_blank" rel="noopener">{label}</a> }.into_any(),
        None => label.into_any(),
    }
}

/// Where the owner finds the server steps. The page shows no command: a changed page could swap it for a harmful one.
const SERVER_HELP: &str = "Follow the steps in DEPLOY.md in the Brim repository on GitHub, section 5 \"Updating\", paragraph \"When the script is missing or old\".";

const STEPS: [&str; 5] = [
    "Checking the running version",
    "Downloading the new version",
    "Backing up the database and restarting the bot",
    "Restarting the dashboard (and MCP server)",
    "Checking that everything runs",
];

fn short(v: &Value) -> String {
    v.as_str()
        .map(|s| s.chars().take(7).collect())
        .unwrap_or_else(|| "unknown".into())
}

/// The release name (v1.2.3) of commit `sha` from the release list, else its short commit (a build
/// from before releases, or one older than the list).
fn name(d: &Value, sha: &Value) -> String {
    d["builds"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| sha.is_string() && b["sha"] == *sha)
        .and_then(|b| b["version"].as_str())
        .map_or_else(|| short(sha), String::from)
}

/// Where the images of the newest release are while it cannot be installed yet (none once they are out).
fn release_line(d: &Value) -> Option<impl IntoView> {
    let v = d["release"]["version"].as_str()?;
    let (class, text) = match d["release"]["images"].as_str()? {
        "checks" => ("muted", format!("{v} is out. GitHub checks it first, then builds its images. The update shows here when they are ready.")),
        "building" => ("muted", format!("The images of {v} are being built. The update shows here when they are ready.")),
        "failed" => ("warn", format!("The images of {v} could not be built, so it cannot be installed yet.")),
        _ => return None,
    };
    Some(view! { <p class=class>{text}</p> })
}

/// The updater is down only when the server said so: before the first answer nothing is known.
fn updater_down(d: &Value) -> bool {
    !d.is_null() && !d["updater"].as_bool().unwrap_or(false)
}

pub(crate) fn dur(s: i64) -> String {
    if s >= 60 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}

/// Share done (0 to 1) and seconds left, from the per-step estimate and the seconds spent in the current step.
fn progress(est: &[i64], step: usize, elapsed: f64) -> (f64, i64) {
    let step = step.min(est.len() - 1);
    let total = est.iter().sum::<i64>().max(1) as f64;
    let done = est[..step].iter().sum::<i64>() as f64 + elapsed.clamp(0.0, est[step] as f64);
    let left =
        est[step + 1..].iter().sum::<i64>() + ((est[step] as f64 - elapsed).ceil() as i64).max(1);
    (done / total, left)
}

/// The seconds each step takes, from the server (the mean of earlier runs).
fn estimate(d: &Value) -> Vec<i64> {
    d["estimate"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .filter(|e: &Vec<i64>| e.len() == STEPS.len())
        .unwrap_or_else(|| vec![10; STEPS.len()])
}

/// How fast the bar follows its goal (per second). A spring with no bounce: the bar eases into a
/// new pace and out of it, so a step that ends early or late changes its speed and never jumps.
const PULL: f64 = 5.0;

/// Moves the bar `x` with speed `v` toward `goal` for `dt` seconds, in small steps so a long frame
/// (a hidden tab) stays smooth. The bar never moves back.
pub(crate) fn glide(x: &mut f64, v: &mut f64, goal: f64, dt: f64) {
    let n = (dt * 240.0).ceil().max(1.0);
    let h = dt / n;
    for _ in 0..n as usize {
        let a = PULL * PULL * (goal - *x) - 2.0 * PULL * *v;
        *v = (*v + a * h).max(0.0);
        *x += *v * h;
    }
}

/// Calls `tick` once per frame of the screen (60 times a second) until it returns false.
pub(crate) fn every_frame(tick: impl FnMut() -> bool + 'static) {
    fn go(tick: Rc<RefCell<dyn FnMut() -> bool>>) {
        request_animation_frame(move || {
            if (tick.borrow_mut())() {
                go(tick)
            }
        });
    }
    go(Rc::new(RefCell::new(tick)));
}

#[component]
pub fn Update() -> impl IntoView {
    let data = RwSignal::new(Value::Null);
    // Set while the dashboard cannot be reached, which is expected while it restarts itself.
    let away = RwSignal::new(false);
    // Set when the first answer failed: the page then says so instead of waiting for ever.
    let failed = RwSignal::new(false);
    let loaded_sha = StoredValue::new(None::<Value>);
    // The step the page counts and when it began on the page's own clock. It is set once per step
    // from the server's whole seconds, so later answers (or none, while the dashboard restarts)
    // do not move the clock back or on.
    let begun = StoredValue::new((usize::MAX, 0.0_f64));
    // The bar's place (0 to 1, below 0 before the first frame) and the seconds left, moved on each
    // frame of the screen: the bar follows the clock and never jumps, the time left only counts down.
    let (bar, speed, left) = (
        RwSignal::new(-1.0_f64),
        StoredValue::new(0.0_f64),
        RwSignal::new(0_i64),
    );
    let msg = Msg::default();
    let need = step_up();
    // Set from the click until the page has the queued run, so the button shows the working sign at
    // once and cannot be pressed twice while the server checks the build (it asks GitHub first).
    let busy = RwSignal::new(String::new());
    let load = move |clear: bool| {
        spawn_local(async move {
            let r = api("GET", "/api/update", None).await;
            // The user may have left the page while the request ran (the dashboard restarts mid-update).
            if data.is_disposed() {
                return;
            }
            match r {
                Ok(v) => {
                    if loaded_sha.get_value().is_none() {
                        loaded_sha.set_value(Some(v["current"].clone()))
                    }
                    let r = &v["run"];
                    let step = r["step"].as_u64().unwrap_or(0) as usize;
                    if r["status"] == "running" && begun.get_value().0 != step {
                        // The server rounds the step's time to whole seconds.
                        let at = js_sys::Date::now()
                            - r["step_elapsed"].as_f64().unwrap_or(0.0) * 1000.0;
                        begun.set_value((step, at));
                    }
                    data.set(v);
                    away.set(false);
                }
                Err(e) if data.get_untracked().is_null() => {
                    failed.set(true);
                    msg.err(e)
                }
                Err(_) => away.set(true),
            }
            // Only the answer after the POST clears it: a poll answering earlier must not re-enable the button.
            if clear {
                busy.try_set(String::new());
            }
        })
    };
    load(false);
    let mut last = 0.0;
    every_frame(move || {
        if bar.is_disposed() {
            return false;
        }
        let t = js_sys::Date::now();
        let run = data.with_untracked(|d| {
            (d["run"]["status"] == "running")
                .then(|| (estimate(d), d["run"]["step"].as_u64().unwrap_or(0) as usize))
        });
        let (k, at) = begun.get_value();
        match run {
            Some((est, step)) if step == k => {
                let (goal, secs) = progress(&est, step, (t - at) / 1000.0);
                // Never the full bar while the update runs: only the finished run shows that.
                let goal = goal.min(0.99);
                let (mut x, mut v) = (bar.get_untracked(), speed.get_value());
                if x < 0.0 {
                    x = goal;
                } else {
                    glide(&mut x, &mut v, goal, ((t - last) / 1000.0).clamp(0.0, 10.0));
                }
                bar.set(x);
                speed.set_value(v);
                if left.get_untracked() == 0 || secs < left.get_untracked() {
                    left.set(secs)
                }
            }
            Some(_) => {}
            None => {
                if bar.get_untracked() >= 0.0 {
                    bar.set(-1.0);
                    left.set(0);
                }
                speed.set_value(0.0);
                begun.set_value((usize::MAX, 0.0));
            }
        }
        last = t;
        true
    });
    // The page is built from this: it changes only when something but the step's clock changed, so the
    // card is not drawn again every second (the bar and the dots would start over).
    let still = Memo::new(move |_| {
        let mut d = data.get();
        d["run"]["step_elapsed"] = Value::Null;
        d
    });
    let empty = Memo::new(move |_| data.with(Value::is_null));
    let active = move || {
        matches!(
            still.with(|d| d["run"]["status"].as_str().map(String::from)).as_deref(),
            Some("queued" | "running")
        )
    };
    // replay: the Update page
    let poll = set_interval_with_handle(
        move || {
            if active() || away.get_untracked() {
                load(false)
            }
        },
        Duration::from_secs(1),
    );
    on_cleanup(move || {
        if let Ok(h) = poll {
            h.clear()
        }
    });
    // Installs exactly this build: the server pulls its images by digest and refuses anything else.
    let start = move |sha: String| {
        run_resumable(
            move || {
                busy.set(sha.clone());
                let sha = sha.clone();
                async move {
                    let post = api("POST", "/api/update", Some(serde_json::json!({"sha": sha})));
                    // Refused (a run of another page): that run shows.
                    let r = or_read(post, msg, move || load(true)).await;
                    // Kept on after a good answer: `load` clears it once the queued run is shown.
                    if r.is_err() {
                        busy.try_set(String::new());
                    }
                    r
                }
            },
            msg,
            need,
            move |_| load(true),
        )
    };

    let run = move |d: &Value| -> Option<AnyView> {
        let r = &d["run"];
        let status = r["status"].as_str()?.to_string();
        let step = r["step"].as_u64().unwrap_or(0) as usize;
        let rows = STEPS
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let class = match status.as_str() {
                    "done" => "ok",
                    "running" if i == step => "run",
                    "failed" | "rolled_back" if i == step => "err",
                    _ if i < step => "ok",
                    _ => "",
                };
                let took = r["step_times"]
                    .get(i)
                    .and_then(Value::as_i64)
                    .map(|s| format!(" · {}", dur(s)));
                view! { <li class=class>{*name}<span class="muted">{took}</span></li> }
            })
            .collect_view();
        let summary = match status.as_str() {
            "queued" => view! { <p class="muted"><Working />" Waiting for the updater to pick it up..."</p> }.into_any(),
            "running" => {
                // A card built again (a new step) draws the bar where it is now, so it does not jump.
                let share = move || format!("--s:{:.3}", bar.get().max(0.0) * 100.0);
                view! {
                    <div class="wizprog live" style=share><div class="line" role="progressbar" aria-label="update progress"><i></i></div></div>
                    <p class="muted">{move || format!("About {} left", dur(left.get().max(1)))}{move || away.get().then_some(". The dashboard is restarting, this page reconnects by itself.")}</p>
                }.into_any()
            }
            "done" => {
                // The changes of the installed build show under Running, as for any build that runs.
                let reload = loaded_sha.get_value().is_some_and(|s| s != d["current"]);
                reload.then(|| view! { <button on:click=|_| { web_sys::window().unwrap().location().reload().ok(); }>"Reload the dashboard"</button> }).into_any()
            }
            _ => view! { <p class="err">{r["error"].as_str().unwrap_or("The update failed.").to_string()}</p> }.into_any(),
        };
        Some(view! { {(status != "done").then(|| view! { <ul class="checks">{rows}</ul> })}{summary} }.into_any())
    };

    let head = move || {
        let d = still.get();
        let (cur, new) = (
            d["current"].as_str().map(String::from),
            d["latest"]["sha"].as_str().map(String::from),
        );
        // "Newest" can be older than what runs (it is cached, and a finished update may run images
        // of a newer commit): only an answer that Newest is ahead offers the update.
        let offer = d["newer"]
            .as_bool()
            .unwrap_or_else(|| cur.is_some() && new.is_some() && cur != new);
        let fresh = cur.is_some() && new.is_some() && !offer;
        let compare = cur.zip(new).filter(|_| offer).map(|(c, n)| format!("{GH}/compare/{c}...{n}"));
        // What the update brings: one line per change, newest first (plain text).
        let news_lines = (offer && d["changes"].as_array().is_some_and(|a| !a.is_empty()))
            .then(|| changes(d["changes"].as_array().into_iter().flatten().map(change).collect(), d["more"].as_u64().unwrap_or(0)));
        let news_lines = if offer { what_came(&d, d["latest"]["sha"].as_str().unwrap_or(""), news_lines) } else { news_lines };
        // What the running build brought (the oldest listed build has none).
        let running_lines = d["current"].as_str().and_then(|c| {
            let lines = Some(build_changes(&d, c)).filter(|l| !l.is_empty()).map(|l| changes(l.iter().map(change).collect(), 0));
            what_came(&d, c, lines)
        });
        let push = (d["push_running"] == true).then(|| view! { <p class="muted">"A Channel Setup push is running. It goes on after the update."</p> });
        let latest_sha = d["latest"]["sha"].as_str().unwrap_or("").to_string();
        // Up to date but on another commit: what runs is newer than the list, so it is the newest.
        let newest = if fresh {
            &d["current"]
        } else {
            &d["latest"]["sha"]
        };
        // An updater from before it reported its commit would pull whatever is tagged: it must go first.
        let old_updater = d["updater"].as_bool().unwrap_or(false) && d["updater_sha"].is_null();
        let behind: Vec<String> = d["behind"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| f.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let side = (!old_updater && !behind.is_empty()).then(|| view! {
            <p class="warn">{format!("Changed since the server was last updated by hand: {}. The Update button does not update these. {SERVER_HELP}", behind.join(", "))}</p>
        });
        let run_part = run(&d);
        let updating = active();
        // The update box is there while an update is on offer or runs; an up to date server shows only the
        // Running box. A finished run belongs to Running, the rest of a run to the update it belongs to.
        let top = offer || updating;
        let finished = d["run"]["status"] == "done";
        let (run_top, run_now) = if top && !finished { (run_part, None) } else { (None, run_part) };
        let blocked = updater_down(&d) || old_updater;
        let notices = view! {
            {push}
            {side}
            {if updater_down(&d) {
                view! { <p class="warn">"The updater is not running, so updates cannot start. Start it as DEPLOY.md in the Brim repository on GitHub says, section 5 \"Updating\", paragraph \"From the dashboard\"."</p> }.into_any()
            } else if old_updater {
                view! { <p class="warn">"The updater on the server is too old to install an approved build. "{SERVER_HELP}</p> }.into_any()
            } else {
                ().into_any()
            }}
        };
        let (notes_top, notes_now) = if top { (Some(notices), None) } else { (None, Some(notices)) };
        let can_start = offer && !updating && !blocked;
        // The version the box is about: the newest on offer, else the build a run installs (an older release
        // picked with Install), else none.
        let target = if offer { Some(newest.clone()) } else { d["run"]["to_sha"].as_str().map(Value::from) };
        // "See what's new in v1.2.3", with a colon when the list of changes follows it.
        let colon = if news_lines.is_some() { ":" } else { "" };
        let newest_view = target.map(|t| match compare {
            Some(url) => view! { <p><a href=url target="_blank" rel="noopener">"See what's new"</a>" in "{version_link(&d, &t)}{colon}</p> }.into_any(),
            None => view! { <p>{version_link(&d, &t)}</p> }.into_any(),
        });
        view! {
            {top.then(|| view! {
                <div class="card upd">
                    <div class="row">
                        <div class="grow">
                            {if updating {
                                view! { <h3><span class="working"><span class="dots" aria-hidden="true"><i></i><i></i><i></i><i></i></span>"Updating"</span></h3> }.into_any()
                            } else {
                                view! { <h3>"New update available"</h3> }.into_any()
                            }}
                            {newest_view}
                        </div>
                        {can_start.then(|| view! { <div class="row"><button class="go" disabled=move || !busy.with(String::is_empty) on:click={ let s = latest_sha.clone(); move |_| start(s.clone()) }>{busy_label(move || !busy.with(String::is_empty), "Update now")}</button></div> })}
                    </div>
                    {news_lines}
                    {notes_top}
                    {run_top}
                </div>
            })}
            <div class="card">
                <h3>"Running"</h3>
                <p>{version_link(&d, &d["current"])}</p>
                {d["latest"].is_null().then(|| view! { <p class="muted">{format!("Could not ask GitHub: {}.", d["error"].as_str().unwrap_or("no answer"))}</p> })}
                {d["error"].as_str().filter(|_| !d["latest"].is_null()).map(|e| view! { <p class="warn">{format!("GitHub could not be asked just now ({e}); the list may be out of date.")}</p> })}
                {notes_now}
                {(fresh && !updating).then(|| view! { <p class="ok">"Brim is up to date."</p> })}
                {release_line(&d)}
                {run_now}
                {running_lines}
            </div>
        }
    };

    // The other releases, to go back to one (GHCR keeps the newest 10).
    let earlier = move || {
        let d = still.get();
        let cur = d["current"].as_str().unwrap_or("").to_string();
        let builds: Vec<Value> = d["builds"].as_array().cloned().unwrap_or_default();
        let can =
            d["updater"].as_bool().unwrap_or(false) && !d["updater_sha"].is_null() && !active();
        // Newest is offered by the Update button above, so it is not older yet.
        let new = d["latest"]["sha"].as_str().map(String::from);
        let offer = d["newer"]
            .as_bool()
            .unwrap_or_else(|| !cur.is_empty() && new.is_some() && new.as_deref() != Some(cur.as_str()));
        let newest = new.filter(|_| offer).unwrap_or_default();
        // The list is newest first: a build after the one that runs is older than it.
        let at_cur = builds.iter().position(|b| b["sha"].as_str() == Some(cur.as_str()));
        let rows = builds.into_iter().enumerate().filter(|(_, b)| b["sha"].as_str() != Some(cur.as_str()) && b["sha"].as_str() != Some(newest.as_str())).map(|(i, b)| {
            let older = at_cur.is_some_and(|c| i > c);
            let sha = b["sha"].as_str().unwrap_or("").to_string();
            let at = crate::datareq::when(&b["at"]);
            let (pick, mine) = (sha.clone(), sha.clone());
            let named = b["version"].as_str().map_or_else(|| short(&b["sha"]), String::from);
            // One row: version and date on the left (they wrap inside), Install on the right, at every width.
            view! { <li class="row"><div class="grow">{version_link(&d, &b["sha"])}" "<span class="muted">{at}" UTC"</span></div>
                {can.then(|| view! { <button class="ghost" disabled=move || !busy.with(String::is_empty) on:click={ let (p, label) = (pick.clone(), named.clone()); move |_| {
                    let p = p.clone();
                    // Going back is allowed, but it takes out every fix made since: say so and ask once more.
                    if older {
                        let a = Ask::new(format!("Install {label}?")).text("This release is older than the one that runs now. Every fix made since, security fixes too, is gone until you update again.").yes("Install older release").danger();
                        ask(a, move |_| start(p.clone()))
                    } else {
                        start(p)
                    }
                } }>{busy_label(move || busy.get() == mine, "Install")}</button> })}</li> }
        }).collect_view();
        view! {
            <div class="card">
                <h3>"Older releases"</h3>
                <p class="muted">"Install any of the recent releases, for example to go back to one that worked. The database stays as it is: the server keeps a backup from before each update."</p>
                <ul class="checks">{rows}</ul>
            </div>
        }
    };

    view! {
        <Head guild=String::new() page="Brim".into() big="Update".into() />
        // Only the change from loading to loaded draws the page again; each poll answer updates the parts that read it.
        {move || match (empty.get(), failed.get()) {
            (true, false) => view! { <p><Working /></p> }.into_any(),
            (true, true) => view! { <p class="err">"The update page could not be loaded. Reload the page to try again."</p> }.into_any(),
            _ => view! { {head} {earlier} }.into_any(),
        }}
        <Toast msg />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_shows_its_version_and_other_builds_their_commit() {
        let d = serde_json::json!({"builds": [{"sha": "a".repeat(40), "version": "v1.2.0"}]});
        assert_eq!(name(&d, &serde_json::json!("a".repeat(40))), "v1.2.0");
        assert_eq!(name(&d, &serde_json::json!("b".repeat(40))), "bbbbbbb");
        assert_eq!(name(&d, &Value::Null), "unknown");
    }

    #[test]
    fn a_release_links_to_its_release_page_and_other_builds_to_their_commit() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let d = serde_json::json!({"builds": [{"sha": a, "version": "v1.2.0"}]});
        assert_eq!(version_url(&d, &Value::from(a)).as_deref(), Some("https://github.com/thomkr01/Brim/releases/tag/v1.2.0"));
        assert_eq!(version_url(&d, &Value::from(b.clone())), Some(format!("https://github.com/thomkr01/Brim/commit/{b}")));
        assert_eq!(version_url(&d, &Value::Null), None);
    }

    #[test]
    fn no_warning_before_the_first_answer() {
        assert!(!updater_down(&Value::Null));
        assert!(!updater_down(&serde_json::json!({"updater": true})));
        assert!(updater_down(&serde_json::json!({"updater": false})));
    }

    #[test]
    fn progress_follows_the_estimate_and_never_runs_out() {
        let est = [2, 60, 10, 10, 18];
        assert_eq!(progress(&est, 0, 0.0), (0.0, 100));
        assert_eq!(progress(&est, 1, 30.0), (0.32, 68));
        // Part of a second still counts as a second left.
        assert_eq!(progress(&est, 1, 29.5).1, 69);
        // Slower than estimated: the bar waits at the step's end and says about a second is left for it.
        assert_eq!(progress(&est, 4, 99.0), (1.0, 1));
    }

    #[test]
    fn the_bar_eases_to_a_new_goal_without_a_jump_and_never_moves_back() {
        let (mut x, mut v) = (0.2, 0.0);
        let mut prev = x;
        // A step ends early: the goal moves on by 40 % at once. One 60 fps frame at a time.
        for _ in 0..120 {
            glide(&mut x, &mut v, 0.6, 1.0 / 60.0);
            assert!(
                x >= prev && x - prev < 0.015,
                "moved {} in one frame",
                x - prev
            );
            prev = x;
        }
        assert!((0.59..=0.6).contains(&x), "did not land: {x}");
        // The goal falls behind (a late answer): the bar waits, it does not go back.
        glide(&mut x, &mut v, 0.5, 1.0);
        assert!(x >= prev);
        // A long frame (a hidden tab) still lands, without overshooting far.
        let (mut x, mut v) = (0.1, 0.0);
        glide(&mut x, &mut v, 0.5, 10.0);
        assert!((0.49..=0.51).contains(&x), "{x}");
    }
}
