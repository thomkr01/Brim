//! Feeds page: the RSS and YouTube feeds a server follows, one
//! row each with its on switch and a menu, then an Edit button at the right end (Send latest, Edit this message, Delete in the menu).
//! Posts look as if the source posted them; "Send as Brim" is an option, off by default.
//! Owner, Extra Owners and Trusted Admins change feeds; others only look.
//! GitHub and GitLab feeds  get no address: GitHub or GitLab sends each event to Brim,
//! signed with the feed's secret (shown once, in the setup window), and each event type has a switch.
use crate::common::*;
use crate::embeds::Editor;
use crate::form::items;
use crate::icons::icon;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The feed's name: the owner's own, else the source's, else its address.
fn name_of(f: &Value) -> String {
    [&f["name"], &f["source_name"], &f["target"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|n| !n.trim().is_empty())
        .unwrap_or("Feed")
        .to_string()
}

/// The list in the chosen order: by name, by channel name or newest post first.
fn sorted(mut list: Vec<Value>, by: &str, channel: impl Fn(&str) -> String) -> Vec<Value> {
    match by {
        "channel" => list.sort_by_cached_key(|f| {
            (
                channel(&s(&f["channel"])).to_lowercase(),
                name_of(f).to_lowercase(),
            )
        }),
        "post" => list.sort_by_key(|f| std::cmp::Reverse(f["last_post"].as_i64().unwrap_or(0))),
        _ => list.sort_by_cached_key(|f| name_of(f).to_lowercase()),
    }
    list
}

fn ago(t: &Value) -> String {
    match t.as_i64() {
        // `relative` takes the time from now and says "ago" itself; a clock a little behind the
        // server's must not read "in a few seconds".
        Some(t) => crate::discord::relative((t - (js_sys::Date::now() / 1000.0) as i64).min(-1)),
        None => "never".into(),
    }
}

fn blank() -> Value {
    json!({"id": null, "kind": "auto", "target": "", "channel": "", "ping_role": null, "name": "", "picture": "", "send_as_bot": false, "main_only": true,
           "events": ["push", "pull_request", "issues", "release"]})
}

/// GitHub and GitLab feeds: one message per event type, and event switches.
fn repo(f: &Value) -> bool {
    f["kind"] == "github" || f["kind"] == "gitlab"
}

/// A GitHub or GitLab feed through a webhook: events come in, nothing is fetched. A followed
/// GitHub repository (`webhook` false) is read by Brim, with no setup.
fn hooked(f: &Value) -> bool {
    repo(f) && f["webhook"] != false
}

/// Whether the dialog's feed uses a webhook: a new GitHub feed only when picked, GitLab always. A
/// saved GitHub feed is stored as "github" and says it in `webhook`.
fn webhook_of(v: &Value) -> bool {
    v["kind"] == "github_hook" || kind_of(v) == "gitlab" || v["webhook"] == true && repo(v)
}

/// What a pasted link is: the source a new feed gets when the owner picks none. `None` while empty.
/// YouTube: an @handle, a channel id or a youtube.com page (its own `/feeds/` links are plain RSS).
/// GitHub and GitLab: a link on github.com or gitlab.com. Anything else is an RSS or Atom address.
/// A self-hosted GitLab shows as RSS: the owner then picks GitLab in "More options".
fn guess_kind(input: &str) -> Option<&'static str> {
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    let rest = t.split_once("://").map_or(t, |(_, r)| r);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let id = t.len() == 24
        && t.starts_with("UC")
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    // A feed file on these hosts (releases.atom, ?format=atom) is plain Atom, not a repository.
    let file = [".atom", ".rss", ".xml", "format=atom"]
        .iter()
        .any(|e| rest.to_ascii_lowercase().contains(e));
    let page = matches!(host, "youtube.com" | "m.youtube.com") && !path.starts_with("feeds/");
    Some(if t.starts_with('@') || id || page {
        "youtube"
    } else if file {
        "rss"
    } else if host == "github.com" {
        "github"
    } else if host == "gitlab.com" {
        "gitlab"
    } else {
        "rss"
    })
}

/// The source a dialog's feed will have: the owner's pick, else the one the link shows. A GitHub
/// link is followed by Brim, as the webhook would post it, with no admin rights; the webhook is
/// picked under More options ("github_hook"). A GitLab link follows the feed its page names.
fn kind_of(v: &Value) -> &'static str {
    match v["kind"].as_str() {
        Some("rss") => "rss",
        Some("youtube") => "youtube",
        Some("github" | "github_hook") => "github",
        Some("gitlab") => "gitlab",
        _ => match guess_kind(v["target"].as_str().unwrap_or("")) {
            Some("youtube") => "youtube",
            Some("github") => "github",
            _ => "rss",
        },
    }
}

/// The event switches of a GitHub or GitLab feed (the dashboard's `feedhooks::TOGGLES`).
const TOGGLES: &[(&str, &str)] = &[
    ("push", "Commits pushed"),
    (
        "pull_request",
        "Pull or merge requests opened, closed, reopened",
    ),
    ("issues", "Issues opened, closed, reopened"),
    ("release", "Releases published"),
    ("create", "Branches and tags made or deleted"),
    ("comments", "Comments on issues, pull requests and commits"),
    (
        "reviews",
        "Pull request reviews and review comments (GitHub)",
    ),
    ("star", "Stars (GitHub)"),
    ("fork", "Forks (GitHub)"),
    ("ci", "Failed checks and pipelines"),
    ("discussions", "Discussions (GitHub)"),
    (
        "members",
        "Collaborator added, repository made public (GitHub)",
    ),
];

/// The entries of a GitHub or GitLab feed, one per event (the Bot messages page's `feed.github.*`).
const EVENTS: &[(&str, &str)] = &[
    ("push", "Commits pushed"),
    ("pull_request", "Pull request"),
    ("issues", "Issue"),
    ("release", "Release published"),
    ("create", "Branch or tag made"),
    ("delete", "Branch or tag deleted"),
    ("issue_comment", "Comment on an issue or pull request"),
    ("commit_comment", "Comment on a commit"),
    ("pull_request_review", "Pull request review"),
    ("pull_request_review_comment", "Pull request review comment"),
    ("watch", "Star added"),
    ("fork", "Fork made"),
    ("check_suite", "Checks failed"),
    ("discussion", "Discussion"),
    ("discussion_comment", "Discussion comment"),
    ("member", "Collaborator added"),
    ("public", "Repository made public"),
];

/// The source's name, and for GitHub and GitLab how the feed gets its events.
fn kind_name(f: &Value) -> String {
    let name = source_of(f).1;
    if !repo(f) {
        name.into()
    } else if hooked(f) {
        format!("{name} webhook")
    } else {
        format!("{name} followed")
    }
}

/// The provider's name for a GitHub or GitLab feed row, else the feed kind.
fn provider(kind: &Value) -> &'static str {
    if kind == "gitlab" {
        "GitLab"
    } else {
        "GitHub"
    }
}

/// A webhook call that Brim refused: what happened and what to do.
fn refusal(f: &Value) -> Option<String> {
    let r = f["refused"].as_object()?;
    let who = provider(&f["kind"]);
    let ago = ago(&r["last"]);
    Some(match r["why"].as_str() {
        Some("off") => format!("{who} called this feed {ago}, but the feed is off. Turn it on, or remove the webhook at {who}."),
        _ => format!("{who} called this feed {ago}, but the secret did not match. Make a new secret and paste it at {who}."),
    })
}

/// A deleted feed whose webhook still calls Brim.
fn gone_text(g: &Value) -> String {
    let who = provider(&g["kind"]);
    format!(
        "{who} still calls the deleted feed “{}” (last call {}). Remove that webhook in the {who} settings of the repository.",
        s(&g["label"]),
        ago(&g["last"])
    )
}

/// The source's icon and name.
fn source_of(f: &Value) -> (&'static str, &'static str) {
    match f["kind"].as_str() {
        Some("youtube") => ("video_new", "YouTube"),
        Some("github") => ("code", "GitHub"),
        Some("gitlab") => ("code", "GitLab"),
        _ => ("notifications_feed", "RSS"),
    }
}

#[component]
pub fn Feeds(guild: String) -> impl IntoView {
    let g = StoredValue::new(guild);
    let base = move || format!("/api/guilds/{}/feeds", g.get_value());
    let feeds = RwSignal::new(None::<Vec<Value>>);
    let failed = RwSignal::new(None::<String>);
    // Deleted webhook feeds that GitHub or GitLab still calls.
    let gone = RwSignal::new(Vec::<Value>::new());
    let max = RwSignal::new(10usize);
    let dc = RwSignal::new(json!({}));
    let msg = Msg::default();
    let access = expect_context::<Access>();
    let admin = move || access.rank() >= 3;
    let busy = RwSignal::new(false);
    // Which action runs ("add", "<id>:check" ...), so only its button shows the working sign.
    let doing = RwSignal::new(String::new());
    let sort = RwSignal::new("name");
    let dialog = RwSignal::new(None::<RwSignal<Value>>);
    // The open dialog's feed. Made here, not in a click handler: a signal made there belongs to the
    // list, and the list redraws (channel names arrive, a reload) while the dialog still reads it.
    let draft = RwSignal::new(Value::Null);
    // The draft as the window opened it.
    let start = StoredValue::new(Value::Null);
    let open_dialog = move |v: Value| {
        start.set_value(v.clone());
        draft.set(v);
        dialog.set(Some(draft))
    };
    // The setup window of a GitHub or GitLab feed (its secret only right after it was made).
    let setup = RwSignal::new(None::<Value>);
    // The feed whose own message is open in the editor, with its entry from Bot messages.
    let open = RwSignal::new(None::<(Value, Value)>);
    // GitHub and GitLab feeds: the event whose message is open.
    let open_event = RwSignal::new(String::from("push"));
    let cur = RwSignal::new(json!({"body": {}}));
    let orig = RwSignal::new(Value::Null);
    let dirty =
        Memo::new(move |_| cur.with(|c| orig.with(|o| !crate::same::same_draft(&c["body"], o))));
    let ed = Editor::new(cur, g, true);
    let (message_tab, preview_tab, pop_view) = ed.views();
    on_cleanup(|| crate::msgparts::set_bot_vars(&[]));
    let load = move || {
        spawn_local(async move {
            let r = api("GET", &base(), None).await;
            if feeds.is_disposed() {
                return;
            }
            match r {
                Ok(v) => {
                    max.set(v["max"].as_u64().unwrap_or(10) as usize);
                    gone.set(v["gone"].as_array().cloned().unwrap_or_default());
                    crate::common::read_ok(failed);
                    feeds.set(Some(v["feeds"].as_array().cloned().unwrap_or_default()))
                }
                Err(e) => {
                    read_failed(e, feeds, failed, msg);
                    // Runs the effect below again, so that one failed read does not end the reads.
                    feeds.update(|_| {});
                }
            }
        })
    };
    load();
    // A requested check or test shows on its row until Brim has done it, so read the list again until none waits.
    Effect::new(move |_| {
        if feeds.with(|l| {
            l.as_ref()
                .is_some_and(|l| l.iter().any(|f| !f["asked"].is_null()))
        }) {
            // replay: the state of the feeds
            set_timeout(
                move || {
                    if !feeds.is_disposed() {
                        load()
                    }
                },
                std::time::Duration::from_secs(10),
            );
        }
    });
    crate::form::load_discord(g.get_value(), dc, move |e| msg.err(e));
    let chan = move |id: &str| crate::form::name_of(&dc.get_untracked(), "channels", id);
    let act = move |path: String, body: Value, key: String, done: &'static str| {
        busy.set(true);
        doing.set(key);
        spawn_local(async move {
            let r = api("POST", &format!("{}/{path}", base()), Some(body)).await;
            // `try_set` hands the value back (Some) only when the page is gone.
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(_) => msg.done(done),
                Err(e) => msg.refused(e),
            }
            load();
        })
    };
    // `link`: what was pasted, for the setup window's button to the repository's webhook settings.
    let save_dialog = move |d: Value, link: String| {
        let new = d["id"].is_null();
        let path = if new {
            String::new()
        } else {
            format!("/{}", d["id"])
        };
        busy.set(true);
        doing.set("dialog".into());
        spawn_local(async move {
            let r = api("POST", &format!("{}{path}", base()), Some(d)).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(v) => {
                    dialog.set(None);
                    if new && hooked(&v) {
                        let mut v = v;
                        v["settings"] = json!(settings_link(&s(&v["kind"]), &link));
                        setup.set(Some(v));
                    } else {
                        msg.done(if new {
                            "Feed added. Brim remembers what is there now and posts only new items."
                        } else {
                            "Saved!"
                        });
                    }
                    load()
                }
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        })
    };
    // The open dialog's draft as the server takes it: the guard's Save and the button's.
    let submit = move || {
        let mut v = draft.get_untracked();
        let link = s(&v["target"]);
        let hook = webhook_of(&v);
        v["kind"] = json!(kind_of(&v));
        v["webhook"] = json!(hook);
        save_dialog(v, link)
    };
    let editor = crate::guard::guard(
        move || {
            dialog.try_with_untracked(Option::is_some) == Some(true)
                && draft.try_with_untracked(|d| {
                    start.try_with_value(|s| !crate::same::same_draft(d, s))
                }) == Some(Some(true))
        },
        move || busy.try_get_untracked() == Some(true),
        || None,
        submit,
    )
    // Its address to copy shows once, right after it is added: a leave would miss it.
    .unsent_as("Not added yet", "The feed is not added. Discard it?", move || {
        draft
            .try_get_untracked()
            .is_some_and(|v| v["id"].is_null() && webhook_of(&v))
    })
    .discard(move || {
        dialog.try_set(None);
    })
    .editor();
    let remove = move |f: Value| {
        let id = f["id"].to_string();
        ask(
            Ask::new(format!("Delete the feed “{}”?", name_of(&f)))
                .text("Brim stops posting it. Posts already sent stay in Discord.")
                .yes("Delete")
                .danger(),
            move |_| {
                act(
                    format!("{id}/delete"),
                    json!({}),
                    format!("{id}:delete"),
                    "Feed deleted.",
                )
            },
        )
    };
    // A new secret: the old one stops at once, so GitHub or GitLab needs the new one.
    let new_secret = move |f: Value| {
        let id = f["id"].to_string();
        ask(
            Ask::new("Make a new secret?")
                .text("The old secret stops working at once: events GitHub or GitLab sends with it are refused until you paste the new one in the webhook's settings.")
                .yes("Make new secret")
                .danger(),
            move |_| {
                busy.set(true);
                doing.set(format!("{id}:secret"));
                let id = id.clone();
                spawn_local(async move {
                    let r = api("POST", &format!("{}/{id}/secret", base()), Some(json!({}))).await;
                    if busy.try_set(false).is_some() {
                        return;
                    }
                    match r {
                        Ok(v) => setup.set(Some(v)),
                        Err(e) => msg.refused(e),
                    }
                    // A new secret also clears the refusal on the feed's row.
                    load()
                })
            },
        )
    };
    // Opens the feed's own message: its edited version, else the server's, else the default.
    // A GitHub or GitLab feed opens the message of `event`. `open_event` is set only with the loaded
    // message, so a save never goes to another event than the one in the editor.
    let edit_message = move |f: Value, event: String| {
        busy.set(true);
        doing.set(format!("{}:message", f["id"]));
        spawn_local(async move {
            let r = api(
                "GET",
                &format!("/api/guilds/{}/bot-messages", g.get_value()),
                None,
            )
            .await;
            if busy.try_set(false).is_some() {
                return;
            }
            let Ok(list) = r else {
                // The dropdown goes back to the event of the message still open.
                open_event.update(|_| {});
                return msg.err(r.err().unwrap_or_default());
            };
            let (key, own) = if repo(&f) {
                (
                    json!(format!("feed.github.{event}")),
                    f["message"][event.as_str()].clone(),
                )
            } else {
                (f["entry"].clone(), f["message"].clone())
            };
            let Some(row) = list
                .as_array()
                .and_then(|l| l.iter().find(|r| r["key"] == key).cloned())
            else {
                open_event.update(|_| {});
                return msg.err("This feed's entry was not found on the Default messages page.");
            };
            let vars: Vec<(String, String, String)> = row["vars"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| (s(&v["name"]), s(&v["label"]), s(&v["example"])))
                .collect();
            crate::msgparts::set_bot_vars(&vars);
            let body = [&own, &row["message"]]
                .into_iter()
                .find(|m| m.is_object())
                .cloned()
                .unwrap_or_else(|| row["default"].clone());
            orig.set(body.clone());
            // The preview shows the name and picture the posts carry.
            let pick = |a: &str, b: &str| [&f[a], &f[b]].into_iter().find(|v| v.as_str().is_some_and(|t| !t.trim().is_empty())).cloned().unwrap_or(Value::Null);
            let sender = if f["send_as_bot"] == true { Value::Null } else { json!({"name": pick("name", "source_name"), "avatar": pick("picture", "source_picture")}) };
            cur.set(json!({"body": body, "webhook": sender}));
            ed.reset();
            ed.edit.set(admin().then_some(true));
            open_event.set(event);
            open.set(Some((f, row)));
        })
    };
    let close_editor = move || {
        crate::msgparts::set_bot_vars(&[]);
        open.set(None);
        load();
    };
    let save_message = move |id: String, m: Value, done: &'static str| {
        busy.set(true);
        doing.set("save".into());
        let event = open_event.get_untracked();
        // What this save sends: text typed while it runs stays unsaved.
        let sent = cur.with_untracked(|c| c["body"].clone());
        spawn_local(async move {
            let r = api(
                "POST",
                &format!("{}/{id}/message", base()),
                Some(json!({"message": m, "event": event})),
            )
            .await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(v) => {
                    open.update(|o| {
                        if let Some(o) = o {
                            o.0 = v
                        }
                    });
                    orig.set(sent);
                    msg.done(done)
                }
                Err(e) => msg.err(e),
            }
        })
    };
    let row_view = move |f: Value| {
        let id = f["id"].to_string();
        let state = s(&f["state"]);
        let on = state == "on";
        let (f1, f2, f3, f4) = (f.clone(), f.clone(), f.clone(), f.clone());
        let (f5, f6) = (f.clone(), f.clone());
        let (i1, i2, i3) = (id.clone(), id.clone(), id.clone());
        let source = source_of(&f);
        let hook = hooked(&f);
        let mut line = vec![
            format!("#{}", chan(&s(&f["channel"])).trim_start_matches('#')),
            format!("last post {}", ago(&f["last_post"])),
        ];
        if hook && f["connected"] != true {
            line.push(format!("waiting for the first event from {}", source.1));
        }
        if f["send_as_bot"] == true {
            line.push("sends as Brim".into());
        }
        if f["message"].as_object().is_some_and(|m| !m.is_empty()) {
            line.push("own message".into());
        }
        let chip = match state.as_str() {
            "broken" => Some(view! { <span class="chip bad">"Stopped"</span> }),
            "paused" => Some(view! { <span class="chip">"Paused"</span> }),
            _ => None,
        };
        let asked = f["asked"].as_str().map(|a| view! { <div class="muted small">{if a == "test" { "Sending the latest item. It shows in the channel within 30 seconds." } else { "Checking the feed. This takes up to 30 seconds." }}</div> });
        let refused = refusal(&f).map(|e| view! { <div class="err small">{e}</div> });
        let error = f["last_error"]
            .as_str()
            .map(|e| view! { <div class="err small">{format!("Last check: {e}")}</div> });
        let toggle = move |e: leptos::ev::Event| {
            let want = event_target_checked(&e);
            act(
                format!("{i1}/state"),
                json!({"on": want}),
                format!("{i1}:state"),
                if want {
                    "Feed on. Brim checks it now."
                } else {
                    "Feed paused."
                },
            );
        };
        let menu_btn = move |label: &'static str, run: Box<dyn Fn() + Send + Sync>| view! { <button disabled=move || busy.get() on:click=move |e| { close_menu(&e); run() }>{label}</button> };
        view! {
            <li class="frow" class:off=!on>
                <input type="checkbox" class="sw" role="switch" aria-label=format!("{} on", name_of(&f)) prop:checked=on disabled=move || busy.get() || !admin() on:change=toggle />
                <span class="ico" title=kind_name(&f)>{icon(source.0)}</span>
                <div class="fmain"><div class="ftitle"><b>{name_of(&f)}</b>{chip}</div>
                    <div class="muted small">{kind_name(&f)}" · "{line.join(" · ")}</div>
                    {asked}{error}{refused}
                </div>
                <span class="sp"></span>
                {move || (busy.get() && doing.get().starts_with(&format!("{i3}:"))).then(|| view! { <Working /> })}
                {admin().then(|| view! {
                    <details class="rowmenu"><summary aria-label=format!("actions for {}", name_of(&f4))>{crate::common::MENU_DOTS}</summary><div>
                        {menu_btn("Send latest", Box::new(move || act(format!("{i2}/ask"), json!({"what": "test"}), format!("{i2}:ask"), "Sending. Brim posts the latest item within 30 seconds.")))}
                        {(hook && state == "broken").then(|| { let i = id.clone(); menu_btn("Turn on again", Box::new(move || act(format!("{i}/ask"), json!({"what": "check"}), format!("{i}:ask"), "Feed on again. New events post from now."))) })}
                        {hook.then(|| menu_btn("Show setup", Box::new(move || setup.set(Some(f5.clone())))))}
                        {hook.then(|| menu_btn("Make new secret", Box::new(move || new_secret(f6.clone()))))}
                        {menu_btn("Edit this message", Box::new(move || edit_message(f1.clone(), open_event.get_untracked())))}
                        {menu_btn("Delete", Box::new(move || remove(f3.clone())))}
                    </div></details>
                    <button class="ghost" disabled=move || busy.get() aria-label=format!("edit {}", name_of(&f2)) on:click={ let f = f2.clone(); move |_| open_dialog(f.clone()) }>{icon("edit")}" Edit"</button>
                })}
            </li>
        }
    };
    let list = move || {
        let Some(all) = feeds.get() else {
            if let Some(e) = failed.get() {
                return view! { <p class="err">{e}</p> }.into_any();
            }
            return view! { <p><Working /></p> }.into_any();
        };
        // Channel names can arrive after the feeds: redraw then.
        dc.track();
        let n = all.len();
        let off = move || busy.get() || n >= max.get();
        let add_btn = move || {
            admin().then(|| view! {
            <AddButton label="Add new feed" attr:disabled=off attr:title=move || (n >= max.get()).then_some("This server has the most feeds it can have: delete one first") on:click=move |_| open_dialog(blank()) />
        })
        };
        if all.is_empty() {
            return view! { <div class="card empty">
                <h3>"No feeds yet"</h3>
                <p class="muted">"Follow a website, a YouTube channel, or a GitHub or GitLab repository: paste its address. New posts appear in the channel you pick, as if the source posted them."</p>
                {add_btn}
                {(!admin()).then(|| view! { <p class="muted small">"Only the Owner, Extra Owners and Trusted Admins add feeds."</p> })}
            </div> }.into_any();
        }
        let rows = sorted(all, sort.get(), chan);
        view! {
            <div class="row fhead">
                <span class="count">{format!("{n} / {} feeds", max.get())}</span>
                <span class="muted small">"At most 3 per channel."</span>
                <span class="sp"></span>
                <div class="seg" role="group" aria-label="sort feeds">
                    {[("name", "Name"), ("channel", "Channel"), ("post", "Last post")].map(|(k, l)| view! { <button class:on=move || sort.get() == k on:click=move |_| sort.set(k)>{l}</button> }).collect_view()}
                </div>
                {add_btn}
            </div>
            {move || gone.get().into_iter().map(|g| { let id = g["id"].to_string(); view! { <div class="row"><span class="err small">{gone_text(&g)}</span><span class="sp"></span>
                <button class="ghost" disabled=move || busy.get() on:click=move |_| act(format!("gone/{id}/dismiss"), json!({}), "gone".into(), "Hidden. It shows again if the calls come again.")>"Hide"</button></div> } }).collect_view()}
            <ul class="feeds-list">{rows.into_iter().map(row_view).collect_view()}</ul>
            {(!admin()).then(|| view! { <p class="muted small">"Only the Owner, Extra Owners and Trusted Admins change feeds."</p> })}
        }.into_any()
    };
    let dialog_view = move || {
        dialog.get().map(|d| {
            let new = d.with_untracked(|v| v["id"].is_null());
            let close = move || editor.close(move || dialog.set(None));
            let text = move |k: &'static str| move |e: leptos::ev::Event| d.update(|v| v[k] = json!(event_target_value(&e)));
            let kind = move || d.with(kind_of);
            // Event switches: GitHub and GitLab, followed or through a webhook.
            let hook = move || matches!(kind(), "github" | "gitlab");
            let webhook = move || d.with(webhook_of);
            // What is missing, said on the disabled button's tooltip: the form itself stays calm.
            let why = move || d.with(|v| {
                if new && !webhook() && s(&v["target"]).trim().is_empty() {
                    Some("Paste a link first.")
                } else if s(&v["channel"]).is_empty() {
                    Some("Pick a channel.")
                } else {
                    None
                }
            });
            // One plain line under the link: what Brim took it for.
            let seen = move || d.with(|v| match (kind(), s(&v["target"]).trim().is_empty() && v["kind"] == "auto") {
                ("rss", _) if v["kind"] == "auto" && guess_kind(&s(&v["target"])) == Some("gitlab") => "A GitLab project. Brim posts its new activity. You manage it and want each event? Pick GitLab webhook under More options.",
                (_, true) => "A website, a YouTube channel, or a GitHub or GitLab repository: open it in your browser and copy the address bar.",
                ("youtube", _) => "A YouTube channel. New videos are posted.",
                ("github", _) if v["kind"] == "github_hook" => "A GitHub repository. Brim gives you an address to paste into its webhook settings.",
                ("github", _) => "A GitHub repository. Brim posts its events as GitHub's own webhook does, with no setup. They can come some minutes late, and check results come only through a webhook.",
                ("gitlab", _) => "A GitLab project. Brim gives you an address to paste into its webhook settings.",
                _ => "A website. Brim finds its feed (RSS or Atom) and posts new posts. You manage a self-hosted GitLab? Pick GitLab webhook under More options.",
            });
            let save = move |_| submit();
            view! {
                <crate::common::Modal label={if new { "Add new feed" } else { "Change feed" }} close=Callback::new(move |_| close())><div class="card feeds-dialog">
                    <h2>{if new { "Add new feed".to_string() } else { format!("Change “{}”", d.with_untracked(name_of)) }}</h2>
                    {new.then(|| view! {
                        <div class="row"><label for="feed-target">"Link"</label>
                            <input id="feed-target" autocomplete="off" prop:value=move || d.with(|v| s(&v["target"])) on:input=text("target")
                                placeholder="Paste a website, YouTube or repository link" /></div>
                        <p class="muted small hint">{seen}</p>
                    })}
                    <div class="row"><label for="feed-channel">"Channel"</label>
                        <crate::form::ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=Signal::derive(move || d.with(|v| s(&v["channel"]))) set=Callback::new(move |x: String| d.update(|v| v["channel"] = json!(x))) none="choose a channel" label="channel" /></div>
                    <div class="row"><label for="feed-role">"Ping role"<crate::common::Tip text="Only this role is pinged. A feed never pings @everyone, @here or members." /></label>
                        <crate::form::ListPick items=Signal::derive(move || { let gid = g.get_value(); items(&dc.get(), "roles").into_iter().filter(|(id, _)| *id != gid).collect() }) get=Signal::derive(move || d.with(|v| s(&v["ping_role"]))) set=Callback::new(move |x: String| d.update(|v| v["ping_role"] = if x.is_empty() { Value::Null } else { json!(x) })) none="no ping" label="ping role" /></div>
                    <details class="more"><summary>"More options"<crate::common::FoldArrow /></summary>
                        {new.then(|| view! {
                            <div class="row"><label for="feed-source">"Source"</label>
                                <select id="feed-source" on:change=text("kind")>
                                    {[("auto", "Detect from the link"), ("rss", "RSS or Atom"), ("youtube", "YouTube"), ("github", "GitHub (no setup)"), ("github_hook", "GitHub webhook (you manage the repository)"), ("gitlab", "GitLab webhook (you manage the project, also self-hosted)")].map(|(k, l)| view! { <option value=k prop:selected=move || d.with(|v| v["kind"] == k)>{l}</option> }).collect_view()}
                                </select></div>
                        })}
                        <div class="row"><label for="feed-name">"Name"</label>
                            <input id="feed-name" maxlength="80" prop:value=move || d.with(|v| s(&v["name"])) on:input=text("name") placeholder="the source's own name" /></div>
                        <div class="row"><label for="feed-pic">"Picture link"<crate::common::Tip text="Right-click a picture on a web page, pick Copy image address, and paste it here. Empty: the source's picture." /></label>
                            <input id="feed-pic" prop:value=move || d.with(|v| s(&v["picture"])) on:input=text("picture") placeholder="https://..." /></div>
                        <div class="row"><label for="feed-bot">"Send as Brim"<crate::common::Tip text="Off: posts carry the source's name and picture. On: Brim posts them as itself." /></label>
                            <input id="feed-bot" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["send_as_bot"] == true) on:change=move |e| { let c = event_target_checked(&e); d.update(|v| v["send_as_bot"] = json!(c)) } /></div>
                        <Show when=hook>
                            <fieldset class="events"><legend>"Post these events"</legend>
                                {TOGGLES.iter().map(|&(k, l)| view! {
                                    <label class="row"><input type="checkbox" class="sw" role="switch"
                                        prop:checked=move || d.with(|v| v["events"].as_array().is_some_and(|a| a.iter().any(|e| e == k)))
                                        on:change=move |e| { let on = event_target_checked(&e); d.update(|v| {
                                            let mut list: Vec<Value> = v["events"].as_array().cloned().unwrap_or_default();
                                            list.retain(|x| x != k);
                                            if on { list.push(json!(k)); }
                                            v["events"] = Value::Array(list);
                                        }) } />{l}</label>
                                }).collect_view()}
                            </fieldset>
                        </Show>
                    </details>
                    <Show when=webhook>
                        <details class="more"><summary>"Advanced"<crate::common::FoldArrow /></summary>
                            <div class="row"><label for="feed-main">"Only the main branch"<crate::common::Tip text="On: a push is posted only when it goes to the repository's main branch. Pushes to other branches and new or deleted branches are skipped. Pull requests, issues and the other events are not affected." /></label>
                                <input id="feed-main" type="checkbox" class="sw" role="switch" prop:checked=move || d.with(|v| v["main_only"] != false) on:change=move |e| { let c = event_target_checked(&e); d.update(|v| v["main_only"] = json!(c)) } /></div>
                            <p class="muted small">"Post an event type in another channel. The same address and secret are used."</p>
                            {move || TOGGLES.iter().copied()
                                .filter(|(k, _)| d.with(|v| v["events"].as_array().is_some_and(|a| a.iter().any(|e| e == k))))
                                .map(|(k, l)| view! {
                                    <div class="row"><label>{l}</label>
                                        <crate::form::ListPick items=Signal::derive(move || items(&dc.get(), "channels")) get=Signal::derive(move || d.with(|v| s(&v["routes"][k]))) set=Callback::new(move |x: String| d.update(|v| {
                                            if !v["routes"].is_object() { v["routes"] = json!({}); }
                                            v["routes"][k] = json!(x);
                                        })) none="Feed channel" label="channel" /></div>
                                }).collect_view()}
                        </details>
                    </Show>
                    <div class="acts">
                        <button class="ghost" on:click=move |_| close()>"Cancel"</button>
                        <button disabled=move || why().is_some() || busy.get() title=move || why().unwrap_or("") on:click=save>{busy_label(move || busy.get() && doing.get() == "dialog", if new { "Add feed" } else { "Save" })}</button>
                    </div>
                </div></crate::common::Modal>
            }
        })
    };
    crate::guard::guard(
        move || open.with(Option::is_some) && dirty.try_get().unwrap_or(false),
        move || busy.try_get().unwrap_or(false),
        move || {
            let gone = open.with(|o| {
                cur.with(|c| {
                    o.as_ref()
                        .is_some_and(|(_, r)| !crate::botmsgs::missing(r, &c["body"]).is_empty())
                })
            });
            gone.then(|| {
                "{feed_link} is missing: keep {feed_link} in the message text or the first embed."
                    .to_string()
            })
        },
        move || {
            if let Some((f, _)) = open.get_untracked() {
                save_message(
                    f["id"].to_string(),
                    cur.with_untracked(|c| c["body"].clone()),
                    "Saved!",
                )
            }
        },
    );
    let editor = move || {
        let (f, row) = open.get()?;
        let id = f["id"].to_string();
        let can = admin();
        let (i1, i2) = (id.clone(), id.clone());
        let r3 = row.clone();
        let r4 = r3.clone();
        let gone = move || cur.with(|c| !crate::botmsgs::missing(&r4, &c["body"]).is_empty());
        let own = if repo(&f) {
            f["message"][open_event.get_untracked().as_str()].is_object()
        } else {
            f["message"].is_object()
        };
        Some(view! {
            <div class="mbhead">
                <b class="name">{format!("Message of “{}”", name_of(&f))}</b>
                <span class="states">{if own { view! { <span class="chip info">"Own version"</span> }.into_any() } else { view! { <span class="chip">"Server's version"</span> }.into_any() }}</span>
                <span class="sp"></span>
                <button class="ghost" on:click=move |_| crate::guard::leave(close_editor)>"Close"</button>
                {(can && own).then(|| view! { <button class="danger" disabled=move || busy.get() on:click=move |_| { let d = r3_default(&row); cur.update(|c| c["body"] = d); save_message(i1.clone(), Value::Null, "This feed uses the server's version again.") }>"Use the server's version"</button> })}
            </div>
            {repo(&f).then(|| { let f7 = f.clone(); view! {
                <div class="row"><label for="feed-event">"Event"</label>
                    <select id="feed-event" disabled=move || dirty.get() || busy.get() on:change=move |e| edit_message(f7.clone(), event_target_value(&e))>
                        {EVENTS.iter().map(|&(k, l)| view! { <option value=k prop:selected=move || open_event.get() == k>{l}</option> }).collect_view()}
                    </select>
                    <Tip text="Each event has its own message. Save or cancel your changes before you pick another event." icon="info" /></div>
            } })}
            <p class="muted small">"Only this feed sends this version. The entry on the Default messages page is the version for every other feed of this kind. Edits apply to posts sent after the save."</p>
            {move || gone().then(|| view! { <p class="err">"{feed_link} is missing: keep {feed_link} in the message text or the first embed, or this cannot be saved."</p> })}
            {crate::embeds::split(ed.edit, message_tab, preview_tab)}
            {pop_view}
            {crate::msgparts::sub_view(ed.parts)}
            <Show when=move || can && dirty.get()>
                <div class="bar"><b>"Unsaved changes"</b>
                    <button class="ghost" on:click=move |_| { let o = orig.get_untracked(); cur.update(|c| c["body"] = o); ed.reset() }>"Cancel"</button>
                    <button disabled=move || busy.get() on:click={ let i = i2.clone(); move |_| save_message(i.clone(), cur.with_untracked(|c| c["body"].clone()), "Saved!") }>{busy_label(move || busy.get() && doing.get() == "save", "Save")}</button></div>
            </Show>
        })
    };
    let setup_view = move || {
        setup.get().map(|f| {
            let close = move || setup.set(None);
            let gitlab = f["kind"] == "gitlab";
            let url = s(&f["hook_url"]);
            let secret = f["secret"].as_str().map(String::from);
            let copied_url = RwSignal::new(None::<bool>);
            let copied_secret = RwSignal::new(None::<bool>);
            let shown = RwSignal::new(false);
            let u = url.clone();
            let steps: &[&str] = if gitlab {
                &["In GitLab, open the project, then Settings > Webhooks > Add new webhook.",
                  "URL: paste the address below.",
                  "Secret token: paste the secret below.",
                  "Trigger: tick every event you may want. Brim posts only the events switched on here.",
                  "SSL verification: leave \"Enable SSL verification\" ticked. Then click Add webhook."]
            } else {
                &["In GitHub, open the repository, then Settings > Webhooks > Add webhook.",
                  "Payload URL: paste the address below.",
                  "Content type: pick application/json.",
                  "Secret: paste the secret below.",
                  "SSL verification: leave \"Enable SSL verification\" on.",
                  "Which events: pick \"Send me everything\". Brim posts only the events switched on here.",
                  "Leave \"Active\" ticked. Then click Add webhook."]
            };
            view! {
                <crate::common::Modal label="Feed setup" close=Callback::new(move |_| close())><div class="card feeds-dialog">
                    <h2>{if gitlab { "Connect GitLab" } else { "Connect GitHub" }}</h2>
                    {f["settings"].as_str().map(|u| view! { <p><a class="btn" href=u.to_string() target="_blank" rel="noopener noreferrer">{if gitlab { "Open GitLab's webhook settings" } else { "Open GitHub's webhook settings" }}</a></p> })}
                    <ol>{steps.iter().map(|t| view! { <li>{*t}</li> }).collect_view()}</ol>
                    <div class="row"><label>"Address"</label><code class="grow">{url.clone()}</code>
                        <button class="ghost" on:click=move |_| { let t = u.clone(); spawn_local(async move { copied_url.set(Some(copy_text(&t).await)) }) }>{move || copy_label(copied_url.get())}</button></div>
                    {match secret {
                        Some(sec) => { let s2 = sec.clone(); view! {
                            <div class="row"><label>"Secret"</label><code class="grow" class:blur=move || !shown.get()>{sec}</code>
                                <button class="ghost" on:click=move |_| shown.update(|v| *v = !*v)>{move || if shown.get() { "Hide" } else { "Show" }}</button>
                                <button class="ghost" on:click=move |_| { let t = s2.clone(); spawn_local(async move { copied_secret.set(Some(copy_text(&t).await)) }) }>{move || copy_label(copied_secret.get())}</button></div>
                            <p class="muted small">"The secret is shown only now. Lost it? Use Make new secret in the feed's menu."</p>
                        } }.into_any(),
                        None => view! { <p class="muted small">"The secret was shown once, when it was made. Lost it? Use Make new secret in the feed's menu."</p> }.into_any(),
                    }}
                    <p class="muted small">{format!("When the first event arrives the feed shows as connected. If {} reports 404, the secret or the address is wrong, or the feed is paused.", if gitlab { "GitLab" } else { "GitHub" })}</p>
                    <div class="row"><span class="sp"></span><button on:click=move |_| close()>"Done"</button></div>
                </div></crate::common::Modal>
            }
        })
    };
    view! {
        <div class="feeds">
            {move || if open.with(Option::is_some) { editor().into_any() } else { list().into_any() }}
        </div>
        {dialog_view}
        {setup_view}
        <Toast msg />
    }
}

/// The page where a GitHub repository or GitLab project adds a webhook, from the pasted link:
/// `https://github.com/<owner>/<repo>/settings/hooks/new` or `https://<host>/<path>/-/hooks`.
/// `None` when the link names no repository.
fn settings_link(kind: &str, link: &str) -> Option<String> {
    let t = link.trim().trim_end_matches('/');
    let rest = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(t);
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let ok = |p: &&str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    // GitLab's own pages under a project start at "/-/"; GitHub's after owner/repo.
    let mut parts: Vec<&str> = path
        .split(['?', '#'])
        .next()?
        .split("/-/")
        .next()?
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    if let Some(last) = parts.last_mut() {
        *last = last.strip_suffix(".git").unwrap_or(last);
    }
    match kind {
        "github"
            if matches!(host.as_str(), "github.com" | "www.github.com")
                && parts.len() >= 2
                && parts[..2].iter().all(ok) =>
        {
            Some(format!(
                "https://github.com/{}/{}/settings/hooks/new",
                parts[0], parts[1]
            ))
        }
        "gitlab"
            if parts.len() >= 2
                && parts.iter().all(ok)
                && host.contains('.')
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-.".contains(c)) =>
        {
            Some(format!("https://{host}/{}/-/hooks", parts.join("/")))
        }
        _ => None,
    }
}

/// The server's version of the entry, else its default (what the editor shows after a revert).
fn r3_default(row: &Value) -> Value {
    if row["message"].is_object() {
        row["message"].clone()
    } else {
        row["default"].clone()
    }
}

/// Closes the ⋮ menu a click came from.
fn close_menu(e: &leptos::ev::MouseEvent) {
    use wasm_bindgen::JsCast;
    if let Some(d) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest("details").ok().flatten())
    {
        let _ = d.remove_attribute("open");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_shows_the_source() {
        let k = guess_kind;
        assert_eq!(k("  "), None);
        for y in [
            "@mkbhd",
            "UCBJycsmduvYEL83R_U4JriQ",
            "https://www.youtube.com/@mkbhd",
            "youtube.com/channel/UCBJycsmduvYEL83R_U4JriQ",
        ] {
            assert_eq!(k(y), Some("youtube"), "{y}");
        }
        assert_eq!(
            k("https://www.youtube.com/feeds/videos.xml?channel_id=UCBJycsmduvYEL83R_U4JriQ"),
            Some("rss")
        );
        assert_eq!(k("https://github.com/rust-lang/rust"), Some("github"));
        assert_eq!(k("https://gitlab.com/a/b"), Some("gitlab"));
        assert_eq!(
            k("https://github.com/rust-lang/rust/releases.atom"),
            Some("rss")
        );
        assert_eq!(k("https://gitlab.com/a/b/-/tags?format=atom"), Some("rss"));
        assert_eq!(k("https://gitlab.example.org/a/b"), Some("rss"));
        assert_eq!(k("https://example.com/feed.xml"), Some("rss"));
        assert_eq!(k("https://evil.com/github.com/x"), Some("rss"));
        assert_eq!(
            kind_of(&json!({"kind": "gitlab", "target": "https://example.com/f"})),
            "gitlab"
        );
        assert_eq!(
            kind_of(&json!({"kind": "auto", "target": "@abc"})),
            "youtube"
        );
        // A repository link is followed without a webhook unless the webhook is picked.
        let repo = "https://github.com/a/b";
        assert_eq!(kind_of(&json!({"kind": "auto", "target": repo})), "github");
        assert!(!webhook_of(&json!({"kind": "auto", "target": repo})));
        assert!(webhook_of(&json!({"kind": "github_hook", "target": repo})));
        // A saved feed: "github" with its `webhook` flag.
        assert!(webhook_of(
            &json!({"kind": "github", "webhook": true, "target": repo})
        ));
        assert!(!webhook_of(
            &json!({"kind": "github", "webhook": false, "target": repo})
        ));
        assert!(!webhook_of(
            &json!({"kind": "auto", "target": "https://gitlab.com/a/b"})
        ));
        assert_eq!(
            kind_of(&json!({"kind": "auto", "target": "https://gitlab.com/a/b"})),
            "rss"
        );
    }

    #[test]
    fn webhook_settings_links() {
        let l = settings_link;
        assert_eq!(
            l("github", "https://github.com/rust-lang/rust/tree/main/src").as_deref(),
            Some("https://github.com/rust-lang/rust/settings/hooks/new")
        );
        assert_eq!(
            l("github", "github.com/a/b").as_deref(),
            Some("https://github.com/a/b/settings/hooks/new")
        );
        assert_eq!(l("github", "https://github.com/a"), None);
        assert_eq!(
            l("github", "https://www.github.com/a/b.git").as_deref(),
            Some("https://github.com/a/b/settings/hooks/new")
        );
        assert_eq!(l("github", "https://evil.com/a/b"), None);
        assert_eq!(
            l("gitlab", "https://gitlab.com/grp/sub/proj/-/issues?x=1").as_deref(),
            Some("https://gitlab.com/grp/sub/proj/-/hooks")
        );
        assert_eq!(
            l("gitlab", "https://git.example.org/a/b/").as_deref(),
            Some("https://git.example.org/a/b/-/hooks")
        );
        assert_eq!(l("gitlab", "https://git.example.org/a/b\"x"), None);
        assert_eq!(l("gitlab", ""), None);
    }

    #[test]
    fn names_and_order() {
        let a = json!({"name": "", "source_name": "Zed", "target": "https://z", "channel": "2", "last_post": 5});
        let b = json!({"name": "alpha", "source_name": "x", "target": "https://a", "channel": "1", "last_post": 9});
        let c = json!({"name": null, "source_name": "", "target": "UCabc", "channel": "1"});
        assert_eq!(name_of(&a), "Zed");
        assert_eq!(name_of(&c), "UCabc");
        let ch = |id: &str| {
            if id == "1" {
                "#news".to_string()
            } else {
                "#blog".to_string()
            }
        };
        let names = |l: Vec<Value>| l.iter().map(name_of).collect::<Vec<_>>();
        assert_eq!(
            names(sorted(vec![a.clone(), b.clone(), c.clone()], "name", ch)),
            ["alpha", "UCabc", "Zed"]
        );
        assert_eq!(
            names(sorted(vec![a.clone(), b.clone(), c.clone()], "channel", ch)),
            ["Zed", "alpha", "UCabc"]
        );
        assert_eq!(
            names(sorted(vec![a, b, c], "post", ch)),
            ["alpha", "Zed", "UCabc"]
        );
    }
}
