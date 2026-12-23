//! "Give a role to everyone" in the folded "Advanced" part of Channel Setup > Roles: Trusted Admin
//! and above give one role to all members, humans or bots only, or the members with another role.
//! The bot runs it member page by member page; the page reads its state every 2 seconds while it
//! runs. The progress bar is the `.wizprog` bar of the Update page and moves each frame.
use crate::common::*;
use crate::pushbar::share;
use crate::update::{every_frame, glide};
use leptos::prelude::*;
use serde_json::{json, Value};

/// Seconds one page of 1000 members takes until the page has seen one end.
const FIRST_PAGE: f64 = 60.0;
const PAGE: f64 = 1000.0;

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn n(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// The words of a run that ended: how many got the role and why any were left out.
pub(crate) fn result(r: &Value, role: &str) -> (bool, String) {
    let given = count(n(&r["given"]), "member");
    let mut out = vec![];
    for (k, what) in [
        ("had", "had it already"),
        ("quarantined", "quarantined"),
        ("raiders", "caught in a raid"),
        ("refused", "refused by Discord"),
    ] {
        if n(&r[k]) > 0 {
            out.push(format!("{} {what}", n(&r[k])));
        }
    }
    let left = if out.is_empty() {
        String::new()
    } else {
        format!(" Left out: {}.", out.join(", "))
    };
    match r["state"].as_str() {
        Some("failed") => (
            true,
            format!(
                "Failed: {}. {given} got {role} before that.{left}",
                s(&r["why"])
            ),
        ),
        Some("stopped") => (false, format!("Stopped. {given} got {role}.{left}")),
        _ => (false, format!("Done. {given} got {role}.{left}")),
    }
}

#[component]
pub fn GiveRole(data: RwSignal<Value>, guild: String) -> impl IntoView {
    let g = StoredValue::new(guild);
    let path = move || format!("/api/guilds/{}/give-role", g.get_value());
    let (msg, need) = (Msg::default(), step_up());
    let state = RwSignal::new(Value::Null);
    let (role, who, with_role) = (
        RwSignal::new(String::new()),
        RwSignal::new("all".to_string()),
        RwSignal::new(String::new()),
    );
    let running = move || state.with(|v| v["run"]["state"] == "running");
    // Open while a run runs, so its bar and Stop are in sight.
    let open = RwSignal::new(false);
    // Each read has a number: an answer older than the last one shown is dropped.
    let (asked, shown) = (StoredValue::new(0_u64), StoredValue::new(0_u64));
    let load = move || {
        asked.update_value(|n| *n += 1);
        let mine = asked.get_value();
        leptos::task::spawn_local(async move {
            if let Ok(v) = api("GET", &path(), None).await {
                if !state.is_disposed() && mine > shown.get_value() {
                    shown.set_value(mine);
                    if v["run"]["state"] == "running" {
                        open.set(true)
                    }
                    // Unchanged: nothing is drawn again (the form keeps what is typed in it).
                    if state.with_untracked(|o| *o != v) {
                        state.set(v)
                    }
                }
            }
        })
    };
    load();
    // Read again every 2 seconds while a run runs or the part is open (a run another page started).
    // replay: the run of Give a role
    let tick = set_interval_with_handle(
        move || {
            if open.get_untracked() || state.with_untracked(|v| v["run"]["state"] == "running") {
                load()
            }
        },
        std::time::Duration::from_secs(2),
    );
    on_cleanup(move || {
        if let Ok(h) = tick {
            h.clear()
        }
    });

    // The live roles of the server; roles not pushed yet have no id Discord knows.
    let roles = Signal::derive(move || {
        data.with(|d| {
            d["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["new"] != true && r["deleted"] != true && r["locked"].is_null())
                .map(|r| (s(&r["id"]), s(&r["name"])))
                .filter(|(id, _)| *id != g.get_value())
                .collect::<Vec<_>>()
        })
    });
    let name = move |id: &str| {
        roles
            .get()
            .into_iter()
            .find(|(r, _)| r == id)
            .map_or_else(|| "the role".to_string(), |(_, n)| format!("@{n}"))
    };

    // The bar: a page is one step; it moves each frame and never back.
    let (bar, speed) = (RwSignal::new(-1.0_f64), StoredValue::new(0.0_f64));
    let seen = StoredValue::new((0_u64, 0.0_f64, 0_u64, 0.0_f64));
    let run_no = StoredValue::new(-1_i64);
    let mut last = 0.0;
    every_frame(move || {
        if bar.is_disposed() {
            return false;
        }
        let t = js_sys::Date::now();
        let r = state.with_untracked(|v| v["run"].clone());
        let no = r["no"].as_i64().unwrap_or(-1);
        if r["state"] != "running" || no != run_no.get_value() {
            if bar.get_untracked() >= 0.0 {
                bar.set(-1.0);
            }
            speed.set_value(0.0);
            seen.set_value((0, 0.0, 0, 0.0));
            run_no.set_value(if r["state"] == "running" { no } else { -1 });
            last = t;
            return true;
        }
        let done = n(&r["seen"]);
        let (mut d, mut at, mut d0, mut at0) = seen.get_value();
        if at0 == 0.0 {
            (d, at, d0, at0) = (done, t, done, t);
        } else if done != d {
            (d, at) = (done, t);
        }
        seen.set_value((d, at, d0, at0));
        let pages = |m: u64| m as f64 / PAGE;
        let avg = if d > d0 {
            (at - at0) / 1000.0 / (pages(d) - pages(d0))
        } else {
            FIRST_PAGE
        };
        let total = pages(n(&r["total"]).max(done + 1)).ceil();
        let goal = share(total, pages(done), avg, (t - at) / 1000.0);
        let (mut x, mut v) = (bar.get_untracked(), speed.get_value());
        if x < 0.0 {
            x = goal;
        } else {
            glide(&mut x, &mut v, goal, ((t - last) / 1000.0).clamp(0.0, 10.0));
        }
        bar.set(x);
        speed.set_value(v);
        last = t;
        true
    });

    let start = move |_| {
        let (r, w, wr) = (
            role.get_untracked(),
            who.get_untracked(),
            with_role.get_untracked(),
        );
        if r.is_empty() {
            return msg.err("Pick the role to give.");
        }
        if w == "role" && wr.is_empty() {
            return msg.err("Pick the role members must have.");
        }
        let most = state.with_untracked(|v| n(&v["members"]));
        let to = match w.as_str() {
            "humans" => "human members",
            "bots" => "bots",
            "role" => "members with",
            _ => "members",
        };
        let to = if w == "role" {
            format!("{to} {}", name(&wr))
        } else {
            to.to_string()
        };
        let title = format!("Give {} to up to {} {to}?", name(&r), most);
        let a = Ask::new(title)
            .text("Members who have it already, quarantined members and members caught in a raid are skipped. You can stop it, but there is no undo.")
            .yes("Give role");
        ask(a, move |_| {
            let body = json!({"role": r, "who": w, "with_role": (w == "role").then_some(wr)});
            run_resumable(
                move || {
                    let body = body.clone();
                    async move { api("POST", &path(), Some(body)).await }
                },
                msg,
                need,
                move |_| load(),
            );
            // A refused start (a run of another page): its run shows.
            load();
        });
    };
    let stop = move |_| {
        let a = Ask::new("Stop giving the role?")
            .text("Members who got it keep it. The rest is cancelled, with no undo.")
            .yes("Stop")
            .danger();
        ask(a, move |_| {
            let to = format!("{}/stop", path());
            run_act(
                async move { api("POST", &to, Some(json!({}))).await },
                msg,
                need,
                move |_| load(),
            );
        });
    };

    let body = move || {
        let r = state.with(|v| v["run"].clone());
        if running() {
            let text = format!(
                "Giving {}: {} so far.",
                name(&s(&r["role_id"])),
                count(n(&r["given"]), "member")
            );
            let style = move || format!("--s:{:.3}", bar.get().max(0.0) * 100.0);
            return view! {
                <p class="line">{text}</p>
                <div class="wizprog live"><div class="line" role="progressbar" aria-label="progress" style=style><i></i></div></div>
                <div class="row end"><button class="ghost" on:click=stop>"Stop"</button></div>
            }
            .into_any();
        }
        let last = r.is_object().then(|| {
            let (bad, t) = result(&r, &name(&s(&r["role_id"])));
            view! { <p class="line" class:bad=bad>{t}</p> }
        });
        view! {
            {last}
            <div class="lbl">"Role"</div>
            <crate::form::ListPick items=roles get=role set=Callback::new(move |v| role.set(v)) none="Pick a role" label="role to give" />
            <div class="lbl"><label for="give-who">"Who gets it"</label></div>
            <select id="give-who" prop:value=move || who.get() on:change=move |e| who.set(event_target_value(&e))>
                <option value="all">"Everyone"</option>
                <option value="humans">"Humans only"</option>
                <option value="bots">"Bots only"</option>
                <option value="role">"Members with a role"</option>
            </select>
            {move || (who.get() == "role").then(|| view! {
                <div class="lbl">"Members with"</div>
                <crate::form::ListPick items=roles get=with_role set=Callback::new(move |v| with_role.set(v)) none="Pick a role" label="role members must have" />
            })}
            <div class="row end"><button on:click=start>"Give role"</button></div>
        }
        .into_any()
    };

    view! {
        <details class="adv" prop:open=move || open.get() on:toggle=move |e| open.set(event_target::<web_sys::HtmlElement>(&e).has_attribute("open"))>
            <summary>"Advanced"<crate::common::FoldArrow /></summary>
            <div class="card">
                <h2>"Give a role to everyone"</h2>
                <p class="muted">"Brim gives one role to many members at once, a few at a time. It waits while Brim protects the server."</p>
                {body}
            </div>
            <Toast msg />
        </details>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_result_says_how_many_and_why_any_were_left_out() {
        let r = json!({"state": "done", "given": 12, "had": 3, "quarantined": 1, "raiders": 2});
        assert_eq!(
            result(&r, "@Fans"),
            (
                false,
                "Done. 12 members got @Fans. Left out: 3 had it already, 1 quarantined, 2 caught in a raid.".into()
            )
        );
        let why = "Brim cannot give this role: it has a dangerous permission";
        let r = json!({"state": "failed", "given": 1, "why": why});
        assert_eq!(
            result(&r, "@Fans"),
            (
                true,
                format!("Failed: {why}. 1 member got @Fans before that.")
            )
        );
        let r = json!({"state": "stopped", "given": 0});
        assert_eq!(
            result(&r, "@Fans"),
            (false, "Stopped. 0 members got @Fans.".into())
        );
    }
}
