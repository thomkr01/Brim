use crate::common::*;
use crate::form::Section;
use leptos::{prelude::*, task::spawn_local};
use serde_json::Value;
use std::time::Duration;

pub(crate) fn when(secs: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(secs as f64 * 1000.0));
    d.to_locale_string("en-GB", &wasm_bindgen::JsValue::UNDEFINED)
        .as_string()
        .unwrap_or_default()
}

/// Runs a queued bot action, then reloads after a few seconds, once the bot has picked the job up.
/// After a 2FA code, `make` sends the same request again (its button may be gone or show the other action by then).
/// `busy` stays on until that reload, so the button cannot queue the same job twice.
fn queued<F: std::future::Future<Output = Result<Value, String>> + 'static>(
    busy: RwSignal<bool>,
    make: impl Fn() -> F + 'static,
    msg: Msg,
    need: RwSignal<bool>,
    reload: impl Fn() + Clone + 'static,
) {
    let refused = reload.clone();
    let make = move || {
        busy.set(true);
        let f = make();
        let refused = refused.clone();
        async move {
            let r = or_read(f, msg, refused).await;
            if r.is_err() {
                busy.try_set(false);
            }
            r
        }
    };
    run_resumable(make, msg, need, move |_| {
        msg.ok("Queued: the bot runs it within a few seconds.");
        // replay: the backups after a press
        set_timeout(
            move || {
                busy.try_set(false);
                reload()
            },
            Duration::from_secs(6),
        );
    });
}

#[component]
pub fn Backups(guild: String, open: String) -> impl IntoView {
    let access = expect_context::<Access>();
    let rows = RwSignal::new(Vec::<Value>::new());
    // (backup id, changes to roles, channels and settings, the message part of the load)
    let preview = RwSignal::new(None::<(i64, Vec<String>, Option<String>)>);
    let detail = RwSignal::new(None::<(i64, Value)>);
    let (msg, need) = (Msg::default(), step_up());
    let busy = RwSignal::new(false);
    let loaded = RwSignal::new(false);
    let load = {
        let g = guild.clone();
        move || {
            let g = g.clone();
            spawn_local(async move {
                match api("GET", &format!("/api/guilds/{g}/backups"), None).await {
                    Ok(v) => rows.set(v.as_array().cloned().unwrap_or_default()),
                    // A failed load is no empty list: only the error shows.
                    Err(e) => return msg.err(e),
                }
                loaded.set(true);
            })
        }
    };
    load();
    let (gc, lc) = (guild.clone(), load.clone());
    let again = load.clone();
    let reread = Callback::new(move |_| again());
    let create = move |_| {
        let g = gc.clone();
        queued(
            busy,
            move || {
                let g = g.clone();
                async move { api("POST", &format!("/api/guilds/{g}/backups"), None).await }
            },
            msg,
            need,
            lc.clone(),
        )
    };
    let (gp, gl, gd) = (guild.clone(), guild.clone(), guild.clone());
    let show = Callback::new(move |id: i64| {
        let g = gp.clone();
        msg.clear();
        run_act(
            async move {
                api(
                    "GET",
                    &format!("/api/guilds/{g}/backups/{id}/preview"),
                    None,
                )
                .await
            },
            msg,
            need,
            move |v| {
                let lines = v["lines"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|l| l.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let messages = v["messages"].as_str().map(String::from);
                preview.set(Some((id, lines, messages)));
            },
        )
    });
    let gv = guild.clone();
    let fetch = Callback::new(move |(id, code): (i64, String)| {
        let g = gv.clone();
        run_act(
            async move { api("GET", &format!("/api/guilds/{g}/backups/{id}"), None).await },
            msg,
            need,
            move |mut v| {
                v["code"] = code.into();
                detail.set(Some((id, v)))
            },
        )
    });
    // `#/<server>/backups/<code>` is one backup's page (the crumb names it); it opens once the list has loaded.
    // The list shows until then, so a failed or unknown code never leaves an empty page.
    let opened = StoredValue::new(open.is_empty());
    Effect::new(move || {
        if !loaded.get() || opened.get_value() {
            return;
        }
        opened.set_value(true);
        match rows.with(|r| {
            r.iter()
                .find(|r| r["code"].as_str() == Some(open.as_str()))
                .and_then(|r| r["id"].as_i64())
        }) {
            Some(id) => fetch.run((id, open.clone())),
            None => msg.err(format!("There is no backup #{open}.")),
        }
    });
    let gv = guild.clone();
    let view_it = move |code: String| {
        let _ = web_sys::window()
            .unwrap()
            .location()
            .set_hash(&format!("/{gv}/backups/{code}"));
    };
    let list = load.clone();
    let apply = Callback::new(move |id: i64| {
        let g = gl.clone();
        preview.set(None);
        queued(
            busy,
            move || {
                let g = g.clone();
                async move { api("POST", &format!("/api/guilds/{g}/backups/{id}/load"), None).await }
            },
            msg,
            need,
            // Deleted meanwhile: the list shows it.
            list.clone(),
        )
    });
    let remove = Callback::new(move |id: i64| {
        let (g, g2, l) = (gd.clone(), gd.clone(), load.clone());
        ask(
            Ask::new("Delete this backup for good?")
                .yes("Delete")
                .danger(),
            move |_| {
                let read = l.clone();
                run_act(
                    or_read(
                        async move {
                            api(
                                "POST",
                                &format!("/api/guilds/{g}/backups/{id}/delete"),
                                None,
                            )
                            .await
                        },
                        msg,
                        read,
                    ),
                    msg,
                    need,
                    move |_| {
                        // Its preview goes too: "Apply" on it could only fail.
                        preview.update(|p| {
                            if p.as_ref().is_some_and(|x| x.0 == id) {
                                *p = None;
                            }
                        });
                        // Deleted from its own page: back to the list (that page loads it again).
                        if detail.get_untracked().is_some() {
                            let _ = web_sys::window()
                                .unwrap()
                                .location()
                                .set_hash(&format!("/{g2}/backups"));
                        } else {
                            l()
                        }
                    },
                )
            },
        )
    });
    // Who made each backup, by name, as the case pages show it.
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let by_id = |r: &Value| r["by"].as_i64().map(|i| i.to_string()).or_else(|| r["by"].as_str().map(String::from));
    let rows = crate::records::named(StoredValue::new(guild.clone()), rows, names, move |rows: &Vec<Value>| rows.iter().filter_map(by_id).collect());
    // The settings export and import work on the saved version, which the one config signal holds.
    let cfg = expect_context::<crate::modules::Cfg>().0;
    let version = RwSignal::new(0i64);
    Effect::new(move |_| version.set(cfg.with(|c| c["version"].as_i64().unwrap_or(0))));
    let g3 = guild.clone();
    let imported = Callback::new(move |_| {
        let g = g3.clone();
        spawn_local(async move {
            match api("GET", &format!("/api/guilds/{g}/config"), None).await {
                Ok(c) => _ = cfg.try_set(c),
                Err(e) => msg.err(format!("The settings were imported, but this page could not read them again. Reload the page: {e}")),
            }
        })
    });
    view! {
        <div class:hide=move || detail.with(Option::is_some)>
        <RecoveryLinks guild=guild.clone() here="backups" />
        // Saving Backups settings needs the owner level (write_bar); below it they are only shown.
        {move || (access.rank() < 4).then(|| view! { <p class="card info" role="note">"Only the owner and Extra Owners can change these settings or create or delete backups."</p> })}
        <fieldset class:ro=move || access.rank() < 4 disabled=move || access.rank() < 4><Section guild=guild.clone() name="backups".to_string() /></fieldset>
        <div class="card">
            <div class="row"><h2>"Backups"</h2><span class="sp"></span><button disabled=move || access.rank() < 4 || busy.get() title=move || (access.rank() < 4).then_some("Needs the owner or an Extra Owner") on:click=create>{busy_label(move || busy.get(), "Create backup")}</button></div>
            <p class="muted">"Brim also saves one on the interval set above; each of those removes the oldest past Max Images. A backup you create never removes one. Loading a backup syncs the server to it: it recreates what is missing, fixes what changed and removes what was added since."</p>
            <For each=move || rows.get() key=|r| r["id"].as_i64() let:r>
                {
                    let id = r["id"].as_i64().unwrap_or(0);
                    view! {
                        <div class="row">
                            <b>{format!("#{}", r["code"].as_str().unwrap_or_default())}</b>
                            <span class="muted bktext">{match by_id(&r) { Some(id) => crate::records::who(names, id).into_any(), None => "Brim".into_any() }}{format!(" · {} · {} roles · {} channels", when(r["at"].as_i64().unwrap_or(0)), r["roles"], r["channels"])}</span>
                            <span class="bkbtns">
                            <button class="ghost" on:click={let (c, v) = (r["code"].as_str().unwrap_or_default().to_string(), view_it.clone()); move |_| v(c.clone())}>"View"</button>
                            <button class="ghost" on:click=move |_| show.run(id)>"Load backup"</button>
                            <button class="ghost" disabled=move || access.rank() < 4 title=move || (access.rank() < 4).then_some("Needs the owner or an Extra Owner") on:click=move |_| remove.run(id)>"Delete"</button>
                            </span>
                        </div>
                    }
                }
            </For>
            <Show when=move || loaded.get() && rows.get().is_empty()><p class="muted">"No backups yet."</p></Show>
        </div>
        <crate::settings_import::ImportPanel guild=guild.clone() version done=imported />
        <crate::layout_file::LayoutCard guild=guild.clone() changed=reread />
        </div>
        {move || detail.get().map(|(id, v)| view! { <BackupView id v load=show remove /> })}
        {move || preview.get().map(|(id, lines, messages)| view! {
            <div class="card">
                <h2>{format!("Load backup #{id}")}</h2>
                {match (lines.is_empty(), messages.is_none()) {
                    (true, true) => view! { <p class="info">"The server already matches this backup."</p> }.into_any(),
                    (true, false) => view! { <p class="muted">"No roles, channels or server settings change."</p> }.into_any(),
                    _ => view! { <p class="muted">{format!("This would change {} things:", lines.len())}</p><pre>{lines.join("\n")}</pre> }.into_any(),
                }}
                {messages.clone().map(|m| view! { <p class="info">{m}</p> })}
                <div class="row">
                    <button class="ghost" on:click=move |_| preview.set(None)>"Cancel"</button>
                    <Show when={let n = lines.len() + usize::from(messages.is_some()); move || n > 0}><button disabled=move || access.rank() < 4 || busy.get() title=move || (access.rank() < 4).then_some("Needs the owner or an Extra Owner") on:click=move |_| apply.run(id)>"Apply"</button></Show>
                </div>
            </div>
        })}
        <Toast msg />
    }
}

fn verification_text(n: u64) -> (&'static str, &'static str) {
    match n {
        0 => ("NONE", "unrestricted"),
        1 => ("LOW", "must have a verified email"),
        2 => ("MEDIUM", "must be registered for longer than 5 minutes"),
        3 => ("HIGH", "must be a member for longer than 10 minutes"),
        _ => ("HIGHEST", "must have a verified phone number"),
    }
}

fn filter_text(n: u64) -> (&'static str, &'static str) {
    match n {
        0 => ("DISABLED", "media content will not be scanned"),
        1 => (
            "MEMBERS WITHOUT ROLES",
            "media from members without a role is scanned",
        ),
        _ => ("ALL MEMBERS", "media from all members is scanned"),
    }
}

fn channel_icon(kind: u64) -> AnyView {
    crate::icons::icon(crate::channels::kind_icon(kind))
}

/// One channel in the tree; a click shows its permission overwrites.
fn channel_row(c: &Value, child: bool) -> AnyView {
    let open = RwSignal::new(false);
    let ows: Vec<String> = c["overwrites"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| {
            let p = |k: &str| {
                o[k].as_str()
                    .filter(|p| !p.is_empty())
                    .unwrap_or("none")
                    .to_string()
            };
            format!(
                "{}: allow {} / deny {}",
                o["target"].as_str().unwrap_or(""),
                p("allow"),
                p("deny")
            )
        })
        .collect();
    let cat = c["kind"] == 4;
    let has = !ows.is_empty();
    view! {
        <div class="tr" class:cat=cat class:child=child class:has=has title=if has { "Show permissions" } else { "" } on:click=move |_| open.update(|o| *o = !*o)>
            {channel_icon(c["kind"].as_u64().unwrap_or(0))}" "{c["name"].as_str().unwrap_or("").to_string()}
        </div>
        <crate::common::Grow when=move || has && open.get()>
            <div class="perms" class:child=child>{ows.iter().map(|l| view! { <div>{l.clone()}</div> }).collect_view()}</div>
        </crate::common::Grow>
    }
    .into_any()
}

/// Channels as Discord shows them: loose channels first, then each category with its channels.
/// Takes the backup detail shape (`id`, `parent_id`, `kind`, `name`, `overwrites`), in order.
#[component]
pub fn ChannelTree(channels: Vec<Value>) -> impl IntoView {
    let top = channels
        .iter()
        .filter(|c| c["parent_id"].is_null() && c["kind"] != 4)
        .map(|c| channel_row(c, false))
        .collect_view();
    let cats = channels
        .iter()
        .filter(|c| c["kind"] == 4)
        .map(|c| {
            let kids = channels
                .iter()
                .filter(|k| k["parent_id"] == c["id"] && k["kind"] != 4)
                .map(|k| channel_row(k, true))
                .collect_view();
            view! { {channel_row(c, false)}{kids} }
        })
        .collect_view();
    view! { {top}{cats} }
}

/// What a saved webhook does. The backup keeps only its name and channel.
fn hook_text(w: &Value) -> &'static str {
    // Brim makes one per channel to send messages and feeds with their own name and picture.
    if w["name"] == "Brim messages" {
        "Brim sends messages and feeds with it."
    } else {
        "Made by a member or another app, not by Brim."
    }
}

/// One backup as its own page: the channel tree, server settings, webhooks and roles.
#[component]
fn BackupView(id: i64, v: Value, load: Callback<i64>, remove: Callback<i64>) -> impl IntoView {
    let access = expect_context::<Access>();
    let (show_ch, show_roles) = (RwSignal::new(true), RwSignal::new(true));
    // Remembered per browser, like the motion choice: big servers want it on every time.
    let storage = || web_sys::window().and_then(|w| w.local_storage().ok().flatten());
    let compact = RwSignal::new(
        storage()
            .and_then(|s| s.get_item("backup_compact").ok().flatten())
            .is_some(),
    );
    let toggle_compact = move |_| {
        compact.update(|c| *c = !*c);
        if let Some(s) = storage() {
            let _ = if compact.get_untracked() {
                s.set_item("backup_compact", "1")
            } else {
                s.remove_item("backup_compact")
            };
        }
    };
    let role_open = RwSignal::new(None::<usize>);
    let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    let (channels, roles, hooks) = (list("channels"), list("roles"), list("webhooks"));
    let st = v["settings"].clone();
    let settings = if st.is_null() {
        view! { <p class="muted">"This backup was taken before server settings were saved."</p> }
            .into_any()
    } else {
        let (vl, vd) = verification_text(st["verification"].as_u64().unwrap_or(0));
        let (fl, fd) = filter_text(st["content_filter"].as_u64().unwrap_or(0));
        view! {
            <div class="set"><b>{crate::icons::icon("server")}" Server Name"</b><div>{st["name"].as_str().unwrap_or("").to_string()}</div></div>
            <div class="set"><b>{crate::icons::icon("verification")}" Verification Level"</b><div>{vl}<small>{vd}</small></div></div>
            <div class="set"><b>{crate::icons::icon("nsfw_filter")}" Explicit Media Content Filter"</b><div>{fl}<small>{fd}</small></div></div>
        }
        .into_any()
    };
    let role_perms = roles.clone();
    view! {
        <div class="bk">
            <div class="bh">
                <span class="sp"></span>
                <button class="go" on:click=move |_| load.run(id)>{crate::icons::icon("restore")}"Load"</button>
                <button class="danger" disabled=move || access.rank() < 4 title=move || (access.rank() < 4).then_some("Needs the owner or an Extra Owner") on:click=move |_| remove.run(id)>{crate::icons::icon("trash")}"Delete"</button>
            </div>
            <div class="cards">
                <div class="col">
                <div class="card">
                    <div class="ttlrow">
                    <button class="ttl" aria-expanded=move || show_ch.get().to_string() on:click=move |_| show_ch.update(|o| *o = !*o)>
                        {crate::icons::icon("channel_text")}" Channels"<span class="sp"></span><crate::common::FoldArrow open=Signal::derive(move || show_ch.get()) />
                    </button>
                        <button class="ghost compact-btn" class:on=move || compact.get() aria-pressed=move || compact.get().to_string() on:click=toggle_compact>"Compact"</button>
                    </div>
                    <crate::common::Grow when=show_ch><div class="tree" class:compact=move || compact.get()><ChannelTree channels=channels.clone() /></div></crate::common::Grow>
                </div>
                </div>
                <div class="col">
                <div class="card">
                    <h3 class="ttl">{crate::icons::icon("info")}" General Settings"</h3>
                    {settings}
                    <h3 class="ttl mt">{crate::icons::icon("webhook")}" Webhooks"</h3>
                    <p class="muted">"Saved: the name and channel of each webhook. Not saved: its secret link (token) and its picture. Load does not make webhooks again and does not delete them. A panic restore deletes webhooks made after the backup, but not Brim's own."</p>
                    {hooks.iter().map(|w| view! { <div class="set"><b>{crate::icons::icon("webhook")}" "{w["name"].as_str().unwrap_or("").to_string()}</b><div>{w["channel"].as_str().map_or_else(|| "Channel not in the backup".to_string(), |c| format!("#{c}"))}<small>{hook_text(w)}</small></div></div> }).collect_view()}
                    <Show when={let n = hooks.is_empty(); move || n}><p class="muted">"No webhooks."</p></Show>
                </div>
                </div>
            </div>
            <div class="card">
                <button class="ttl" aria-expanded=move || show_roles.get().to_string() on:click=move |_| show_roles.update(|o| *o = !*o)>
                    {crate::icons::icon("role")}" Roles"<span class="sp"></span><crate::common::FoldArrow open=Signal::derive(move || show_roles.get()) />
                </button>
                <crate::common::Grow when=show_roles>{ let (roles, role_perms) = (roles.clone(), role_perms.clone()); move || { let role_perms = role_perms.clone(); view! { <div>
                    <div class="chips">
                        {roles.iter().enumerate().map(|(i, r)| {
                            let c = r["color"].as_u64().unwrap_or(0);
                            let style = if c == 0 { String::new() } else { format!("--rc:#{c:06x}") };
                            view! {
                                <button class="role" class:on=move || role_open.get() == Some(i) class:tinted=c != 0 style=style title="Show permissions"
                                    on:click=move |_| role_open.update(|o| *o = if *o == Some(i) { None } else { Some(i) })>
                                    <i></i>{r["name"].as_str().unwrap_or("").to_string()}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                    {move || role_open.get().and_then(|i| role_perms.get(i)).map(|r| view! {
                        <p class="perms">{format!("{}: {}", r["name"].as_str().unwrap_or(""), r["perm_names"].as_str().filter(|p| !p.is_empty()).unwrap_or("no permissions"))}</p>
                    })}
                </div> } } }</crate::common::Grow>
            </div>
        </div>
    }
}

/// Live state of panic mode with a manual start and end; `part` picks the settings the page shows.
#[component]
pub fn Panic(guild: String) -> impl IntoView {
    // None until the first good read: the page does not say "off" of a state it does not know.
    let status = RwSignal::new(None::<Value>);
    let failed = RwSignal::new(None::<String>);
    let (msg, need) = (Msg::default(), step_up());
    let busy = RwSignal::new(false);
    let load = {
        let g = guild.clone();
        move || {
            let g = g.clone();
            spawn_local(async move {
                match api("GET", &format!("/api/guilds/{g}/panic"), None).await {
                    Ok(v) => status.set(Some(v)),
                    Err(e) => read_failed(e, status, failed, msg),
                }
            })
        }
    };
    load();
    let active = move || status.with(|v| v.as_ref().is_some_and(|v| v["active"] == true));
    let g = guild.clone();
    let toggle = move |_| {
        let (g, what) = (g.clone(), if active() { "end" } else { "start" });
        queued(
            busy,
            move || {
                let g = g.clone();
                async move { api("POST", &format!("/api/guilds/{g}/panic/{what}"), None).await }
            },
            msg,
            need,
            load.clone(),
        );
    };
    view! {
        <div class="card">
            <Show when=active><Pose pose=Brim::Alarm class="pose-side" /></Show>
            <h2>"Status"</h2>
            {move || match (status.get(), failed.get()) {
                (None, Some(e)) => view! { <p class="err">{format!("The state of panic mode could not be loaded. Reload the page to try again: {e}")}</p> }.into_any(),
                (None, None) => view! { <p><Working /></p> }.into_any(),
                (Some(v), _) => match v["ends_at"].as_i64().filter(|_| v["active"] == true) {
                    Some(t) => view! { <p>{format!("Panic mode is on until {}.", when(t))}</p> }.into_any(),
                    None => view! { <p>"Panic mode is off."</p> }.into_any(),
                },
            }}
            <div class="row" class:hide=move || status.with(Option::is_none)><button disabled=move || busy.get() on:click=toggle>{move || if busy.get() { view! { <Working /> }.into_any() } else { (if active() { "End panic mode now" } else { "Start panic mode now" }).into_any() }}</button></div>
            <Toast msg />
        </div>
        <Section guild=guild.clone() name="panic".to_string() />
    }
}

/// One line on each Recovery page that names the other ways back: settings and layout roll back on
/// History, a whole server loads from Backups, and what one member did is reverted in the Revert Center.
#[component]
pub fn RecoveryLinks(guild: String, here: &'static str) -> impl IntoView {
    let pages = [
        ("history", "History", "rolls back settings and the channel layout"),
        ("backups", "Backups", "load a whole server"),
        ("revert", "Revert Center", "reverts what one member did"),
    ];
    view! {
        <p class="muted">"Other ways back: "{pages.into_iter().filter(|(k, ..)| *k != here).enumerate().map(|(i, (k, name, does))| view! { {(i > 0).then_some("; ")}<a href=format!("#/{guild}/{k}")>{name}</a>" "{does} }).collect_view()}"."</p>
    }
}
