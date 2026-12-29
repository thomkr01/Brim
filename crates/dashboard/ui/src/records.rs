use crate::common::*;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// The case types of the filter: the same list as `brim_core::cases::KINDS` (a dashboard test checks it).
pub(crate) const CASE_KINDS: [&str; 14] = ["ban", "softban", "unban", "kick", "timeout", "untimeout", "warn", "unwarn", "quarantine", "unquarantine", "sanitize", "purge", "slowmode", "verify"];

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// Who wrote a note or an edit: a person, or an AI client through MCP acting as that person (the bot owner).
fn by(id: &Value, ai: &Value) -> String {
    match ai.as_str() {
        Some(t) => format!("AI via bot owner {}, token {t}", s(id)),
        None => s(id),
    }
}

/// [`by`] with the member's name, as the case pages show it.
fn by_name(names: RwSignal<std::collections::HashMap<String, String>>, id: &Value, ai: &Value) -> AnyView {
    match ai.as_str() {
        Some(_) => by(id, ai).into_any(),
        None => who(names, s(id)).into_any(),
    }
}

/// Filter chips writing into `sig`; every change reloads through `load`.
fn chips(
    sig: RwSignal<String>,
    opts: &'static [(&'static str, &'static str)],
    load: impl Fn() + Copy + 'static,
) -> impl IntoView {
    view! { <div class="chips">{opts.iter().map(|(k, l)| view! { <button class="ghost" class:on=move || sig.get() == *k on:click=move |_| { sig.set((*k).into()); load() }>{*l}</button> }).collect_view()}</div> }
}

thread_local! {
    /// The newest request number per list, so an older answer that lands last is dropped.
    /// shortcut: entries of closed pages stay (a few bytes each), clear them if this ever matters.
    static LATEST: std::cell::RefCell<std::collections::HashMap<WriteSignal<Vec<Value>>, u64>> =
        Default::default();
}

/// Reads the page of a list that `page` names. When the last row of a later page went, the page before it is read,
/// so the list never says that it is empty. `None`: the list is gone or another page was asked for meanwhile.
pub(crate) async fn read_page<F: std::future::Future<Output = Result<Value, String>>>(
    page: RwSignal<i64>,
    read: impl Fn(i64) -> F,
) -> Option<Result<Value, String>> {
    loop {
        let at = page.try_get_untracked()?;
        let r = read(at).await;
        if page.try_get_untracked() != Some(at) {
            return None;
        }
        let rows = |v: &Value| v["rows"].as_array().or(v.as_array()).map(Vec::len);
        if at == 0 || r.as_ref().ok().and_then(rows) != Some(0) {
            return Some(r);
        }
        page.set(at - 1);
    }
}

/// [`fetch`] for a list with a [`pager`]: `list` is a list URL ending in `page=`, as for [`export_csv`].
pub(crate) fn fetch_page(
    list: String,
    page: RwSignal<i64>,
    rows: WriteSignal<Vec<Value>>,
    msg: Msg,
    loaded: RwSignal<bool>,
) {
    let read = move |at| {
        let path = format!("{list}{at}");
        async move { api("GET", &path, None).await }
    };
    fill(async move { read_page(page, read).await }, rows, msg, loaded)
}

/// Loads `path` into `rows`, errors into `msg`; `loaded` turns on after the first answer.
pub(crate) fn fetch(path: String, rows: WriteSignal<Vec<Value>>, msg: Msg, loaded: RwSignal<bool>) {
    fill(async move { Some(api("GET", &path, None).await) }, rows, msg, loaded)
}

fn fill(
    answer: impl std::future::Future<Output = Option<Result<Value, String>>> + 'static,
    rows: WriteSignal<Vec<Value>>,
    msg: Msg,
    loaded: RwSignal<bool>,
) {
    let seq = LATEST.with_borrow_mut(|l| {
        let n = l.entry(rows).or_default();
        *n += 1;
        *n
    });
    spawn_local(async move {
        let r = answer.await;
        if LATEST.with_borrow(|l| l.get(&rows) != Some(&seq)) || loaded.is_disposed() {
            return;
        }
        match r {
            Some(Ok(v)) => {
                msg.clear_error();
                rows.set(v.as_array().cloned().unwrap_or_default())
            }
            // A failed load is no empty list: only the error shows.
            Some(Err(e)) => return msg.err(e),
            None => return,
        }
        loaded.set(true);
    });
}

/// "Export CSV": loads every page of `list` (a list URL ending in `page=`, so the export keeps the
/// current filter) and downloads it as `{name}.csv`.
pub fn export_csv(
    list: impl Fn() -> String + Copy + 'static,
    name: &'static str,
    cols: &'static [&'static str],
    msg: Msg,
) -> impl IntoView {
    let go = move |_| {
        let base = list();
        spawn_local(async move {
            let mut all = vec![];
            for p in 0.. {
                match api("GET", &format!("{base}{p}"), None).await {
                    Ok(v) => {
                        let page = v.as_array().cloned().unwrap_or_default();
                        let last = page.len() < 50;
                        all.extend(page);
                        if last {
                            break;
                        }
                    }
                    Err(e) => return msg.err(e),
                }
            }
            download(
                &format!("{name}.csv"),
                &format!("data:text/csv;charset=utf-8,{}", enc(&to_csv(cols, &all))),
            );
        });
    };
    view! { <button class="ghost" on:click=go>"Export CSV"</button> }
}

/// Every cell quoted; text starting with = + - @ gets a leading ' so spreadsheets do not run it as a formula.
fn csv_cell(v: &Value) -> String {
    let t = match v {
        Value::String(t) => t.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    };
    let t = if t.starts_with(['=', '+', '-', '@']) {
        format!("'{t}")
    } else {
        t
    };
    format!("\"{}\"", t.replace('"', "\"\""))
}

fn to_csv(cols: &[&str], rows: &[Value]) -> String {
    let mut out = cols.join(",") + "\r\n";
    for r in rows {
        out += &cols
            .iter()
            .map(|c| csv_cell(&r[*c]))
            .collect::<Vec<_>>()
            .join(",");
        out += "\r\n";
    }
    out
}

/// Previous/next buttons for lists the API serves 50 rows a page.
pub fn pager(
    page: RwSignal<i64>,
    count: impl Fn() -> usize + Copy + Send + Sync + 'static,
    load: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let shown = move || page.get() > 0 || count() == 50;
    view! { <Show when=shown><div class="row pager">
        <button class="ghost ib" aria-label="previous page" disabled=move || page.get() == 0 on:click=move |_| crate::guard::leave_editors(move || { page.update(|p| *p -= 1); load() })>{crate::icons::icon("page_prev")}</button>
        <span>{move || format!("Page {}", page.get() + 1)}</span>
        <button class="ghost ib" aria-label="next page" disabled=move || count() < 50 on:click=move |_| crate::guard::leave_editors(move || { page.update(|p| *p += 1); load() })>{crate::icons::icon("page_next")}</button>
    </div></Show> }
}

type Names = RwSignal<std::collections::HashMap<String, String>>;

/// The members with `ids` that the server has, in no order. The requests (25 ids each, the API's cap) run side by
/// side; a member who left, or a request that failed, is just not in the answer.
pub(crate) async fn find_members(guild: &str, ids: &[String]) -> Vec<Value> {
    let found = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let all = js_sys::Array::new();
    for chunk in ids.chunks(25) {
        let path = format!("/api/guilds/{guild}/members?ids={}", chunk.join(","));
        let found = found.clone();
        all.push(&wasm_bindgen_futures::future_to_promise(async move {
            if let Ok(Value::Array(m)) = api("GET", &path, None).await {
                found.borrow_mut().extend(m);
            }
            Ok(wasm_bindgen::JsValue::UNDEFINED)
        }));
    }
    let _ = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::all(&all)).await;
    found.take()
}

/// Looks up member names for `ids` and ends when all are in `names`; members who left
/// keep their ID. A page sets its new data after this (or shows it through [`named`]), never before: a name that comes
/// into rows already in view changes the width of their columns.
pub(crate) async fn learn_names(guild: String, mut ids: Vec<String>, names: Names) {
    ids.sort();
    ids.dedup();
    ids.retain(|i| asked(i) && names.try_with_untracked(|n| !n.contains_key(i)).unwrap_or(false));
    let found = find_members(&guild, &ids).await;
    // A member who is not found (left, or the lookup failed) is stored as "" and shows the ID.
    let _ = names.try_update(|n| {
        n.extend(ids.into_iter().map(|i| (i, String::new())));
        n.extend(found.iter().map(|m| (s(&m["id"]), s(&m["name"]))))
    });
}

/// `data` as the page shows it: a new value shows once the names of its members (`ids`) are known, and the one before
/// stays in view until then. Every list with members uses it.
pub(crate) fn named<T: Clone + Default + PartialEq + Send + Sync + 'static>(
    guild: StoredValue<String>,
    data: impl Into<Signal<T>>,
    names: Names,
    ids: impl Fn(&T) -> Vec<String> + Copy + Send + Sync + 'static,
) -> Memo<T> {
    let data = data.into();
    Effect::new(move |_| spawn_local(learn_names(guild.get_value(), data.with(ids), names)));
    once_known(data, names, ids)
}

/// [`named`] for a part that asks for the names itself.
pub(crate) fn once_known<T: Clone + Default + PartialEq + Send + Sync + 'static>(
    data: Signal<T>,
    names: Names,
    ids: impl Fn(&T) -> Vec<String> + Copy + Send + Sync + 'static,
) -> Memo<T> {
    Memo::new(move |shown: Option<&T>| {
        let known = names.with(|n| data.with(ids).iter().all(|i| !asked(i) || n.contains_key(i)));
        // A page that opens is hidden until its names are in; when they take too long, it shows the IDs.
        if known || crate::pageload::waiting() {
            return data.get();
        }
        shown.cloned().unwrap_or_default()
    })
}

/// An ID the lookup asks for: not empty and not the code of a deleted member.
fn asked(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-')
}

/// The member's name for a text (a CSV cell), or "" when it is not known.
pub(crate) fn name_of(names: RwSignal<std::collections::HashMap<String, String>>, id: &str) -> String {
    names.with(|n| n.get(id).cloned()).unwrap_or_default()
}

fn enc(v: &str) -> String {
    js_sys::encode_uri_component(v).into()
}

/// A member as every list shows them: name (ID). The ID is there from the first paint; until the
/// lookup answers, a pulse holds the name's place in front of it. A page that opens waits for its
/// names (`pageload.rs`), and a list read again shows its new rows with them ([`named`]). A member who is not found
/// shows the ID alone.
pub(crate) fn who(
    names: RwSignal<std::collections::HashMap<String, String>>,
    id: String,
) -> impl IntoView {
    if !asked(&id) {
        return view! { <b>{crate::common::shown_id(&id)}</b> }.into_any();
    }
    let tail = format!(" ({id})");
    (move || match names.with(|n| n.get(&id).cloned()) {
        None => view! { <span><span class="skel who" aria-label="loading the name"></span>{tail.clone()}</span> }.into_any(),
        Some(n) if n.is_empty() => view! { <span>{id.clone()}</span> }.into_any(),
        Some(n) => view! { <span><b>{n}</b>{tail.clone()}</span> }.into_any(),
    })
    .into_any()
}

/// A case's member, or `None` for a case without one (a purge of a channel, a slowmode).
fn target(names: RwSignal<std::collections::HashMap<String, String>>, id: &Value) -> AnyView {
    match id.as_str() {
        Some(id) => who(names, id.to_string()).into_any(),
        None => view! { <code>"None"</code> }.into_any(),
    }
}

/// The case list: one clean row per case; a click opens the case page.
#[component]
pub fn CaseList(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let loaded = RwSignal::new(false);
    let (q, kind, state, msg) = (
        crate::common::url_text("q", ""),
        crate::common::url_text("kind", ""),
        crate::common::url_text("state", ""),
        Msg::default(),
    );
    let g = StoredValue::new(guild);
    let page = RwSignal::new(0i64);
    let list = move || {
        format!(
            "/api/guilds/{}/cases?q={}&kind={}&state={}&page=",
            g.get_value(),
            enc(&q.get_untracked()),
            kind.get_untracked(),
            state.get_untracked()
        )
    };
    let load = move || {
        if page.is_disposed() {
            return;
        }
        fetch_page(list(), page, set_rows, msg, loaded)
    };
    let first = move || {
        page.set(0);
        load()
    };
    load();
    // Picking a member searches at once.
    Effect::new(move |prev: Option<()>| {
        q.track();
        if prev.is_some() {
            first()
        }
    });
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let rows = named(g, rows, names, |rows: &Vec<Value>| rows.iter().flat_map(|r| [s(&r["user_id"]), s(&r["mod_id"])]).collect());
    // A picked member: their Auto Mod strikes that still count and their active warn points.
    let (standing, newest) = (RwSignal::new(None::<Value>), crate::common::Newest::new());
    Effect::new(move || {
        let id = q.get().trim().to_string();
        let mine = newest.start();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
            standing.set(None);
            return;
        }
        let url = format!("/api/guilds/{}/members/{id}/standing", g.get_value());
        spawn_local(async move {
            let r = api("GET", &url, None).await;
            // Another member was picked meanwhile.
            if !mine() {
                return;
            }
            if let Err(e) = &r {
                msg.err(format!("The strikes and warn points could not be loaded: {e}"));
            }
            standing.set(r.ok());
        });
    });
    view! {
        <div class="card row">
            {chips(state, &[("", "All"), ("open", "Active"), ("closed", "Closed")], first)}
            <select aria-label="case type" on:change=move |e| { kind.set(event_target_value(&e)); first() }>
                <option value="">"Any type"</option>
                {CASE_KINDS.map(|k| view! { <option value=k prop:selected=move || kind.get() == k>{crate::common::sentence(k)}</option> }).to_vec()}
            </select>
            {crate::form::one_member(q)}
            {export_csv(list, "cases", &["case_no", "kind", "user_id", "mod_id", "reason", "proofs", "points", "active", "at"], msg)}
            <Toast msg />
        </div>
        {move || standing.get().map(|v| view! { <p class="card muted">{format!("Strikes: {} · Warn points: {}", v["strikes"], v["warn_points"])}</p> })}
        <Show when=move || loaded.get() && rows.get().is_empty()><p class="card empty muted">"No cases found."</p></Show>
        <div class="stack caselist">
        <For each=move || rows.get() key=|r| r.to_string() let:r>
            {
                let no = r["case_no"].as_i64().unwrap_or(0);
                let active = r["active"].as_bool().unwrap_or(true);
                view! { <a class="card link" href=format!("#/{}/cases/{no}", g.get_value())>
                    <b class="no">{format!("#{no}")}</b>
                    <span class="what"><span><b>{s(&r["kind"])}</b>" "<span class="chip" class:ok=active>{if active { "Active" } else { "Closed" }}</span></span>
                        <span class="muted">{target(names, &r["user_id"])}" by "{who(names, s(&r["mod_id"]))}" · "{crate::datareq::when(&r["at"])}</span></span>
                    <span class="sp"></span>{crate::icons::icon("chevron_right")}
                </a> }
            }
        </For>
        </div>
        {pager(page, move || rows.get().len(), load)}
    }
}

/// One proof's label: what kind it is, with a tick on the bot's own copy of the member's message.
fn proof_label(p: &Value) -> (&'static str, bool) {
    match (p["verified"].as_bool().unwrap_or(false), p["kind"].as_str()) {
        (true, _) => ("Verified", true),
        (_, Some("link")) => ("Link", false),
        (_, Some("image")) => ("File", false),
        _ => ("Text", false),
    }
}

/// One history line: "reason: old → new", "closed", or "removed a proof (link)".
fn edit_text(e: &Value) -> String {
    let (old, new) = (s(&e["old"]), s(&e["new"]));
    let none = |t: String| {
        if t.is_empty() {
            "(none)".to_string()
        } else {
            t
        }
    };
    match e["field"].as_str() {
        Some("reason") => format!("Reason: {} → {}", none(old), none(new)),
        Some("active") => {
            // Stored as "open" or "closed"; the dashboard calls an open case Active.
            let word = |t: String| if t == "open" { "Active".to_string() } else { sentence(&t) };
            format!("State: {} → {}", word(old), word(new))
        }
        _ => format!("Removed a proof ({old})"),
    }
}

/// The case page: details with Edit, the proofs and the edit history.
#[component]
pub fn CasePage(guild: String, no: String) -> impl IntoView {
    let case = RwSignal::new(None::<Value>);
    let (msg, need) = (Msg::default(), step_up());
    let rank = expect_context::<Access>().rank();
    let g = StoredValue::new(guild);
    let base = StoredValue::new(format!("/api/guilds/{}/cases/{no}", g.get_value()));
    let back = StoredValue::new(format!("#/{}/cases", g.get_value()));
    let missing = RwSignal::new(false);
    // The newest request wins: an older answer that lands last would show the case before a change.
    let seq = crate::common::Newest::new();
    let load = move || {
        if g.is_disposed() {
            return;
        }
        let mine = seq.start();
        spawn_local(async move {
            let r = api("GET", &base.get_value(), None).await;
            if !mine() {
                return;
            }
            match r {
                Ok(v) => case.set(Some(v)),
                Err(e) => {
                    missing.set(e == "not found");
                    msg.err(e)
                }
            }
        });
    };
    load();
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let case = named(g, case, names, |c: &Option<Value>| {
        let Some(c) = c else { return vec![] };
        let people = |list: &Value| -> Vec<String> { list.as_array().into_iter().flatten().map(|x| s(&x["by"])).collect() };
        let mut ids = vec![s(&c["user_id"]), s(&c["mod_id"])];
        ids.extend(people(&c["proofs"]));
        ids.extend(people(&c["edits"]));
        ids
    });
    let (editing, reason, open, proof) = (
        RwSignal::new(false),
        RwSignal::new(String::new()),
        RwSignal::new(true),
        RwSignal::new(String::new()),
    );
    // Every change loads the case again, so the proofs and the history show what the server kept.
    // One request at a time: a double click must not add a proof twice.
    let busy = RwSignal::new(false);
    let post = move |path: String, body: Value, done: fn(RwSignal<bool>, RwSignal<String>)| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let url = format!("{}{path}", base.get_value());
        let sent = async move {
            let r = api("POST", &url, Some(body)).await;
            busy.try_set(false);
            r
        };
        run_act(or_read(sent, msg, load), msg, need, move |_| {
            done(editing, proof);
            load()
        });
    };
    let by = move |id: &Value, ai: &Value| {
        let ai = ai
            .as_str()
            .map(|t| format!(" (AI via bot owner, token {t})"));
        view! { {who(names, s(id))}{ai} }
    };
    // The reason and state as Edit opened them.
    let case_start = StoredValue::new((String::new(), true));
    let save_case = move || {
        post(
            String::new(),
            json!({"reason": reason.get_untracked(), "active": open.get_untracked()}),
            |editing, _| editing.set(false),
        )
    };
    let case_editor = crate::guard::guard(
        move || {
            editing.try_get_untracked() == Some(true)
                && reason.try_get_untracked().zip(open.try_get_untracked()) != case_start.try_get_value()
        },
        move || busy.try_get_untracked() == Some(true),
        || None,
        save_case,
    )
    .discard(move || {
        editing.try_set(false);
    })
    .editor();
    view! {
        <div class="stack casepage">
        <Toast msg />
        <Show when=move || missing.get() && case.get().is_none()><p class="card empty muted">"This case does not exist (any more)."</p></Show>
        {move || case.get().map(|c| {
            let active = c["active"].as_bool().unwrap_or(true);
            let kind = s(&c["kind"]);
            let proofs = c["proofs"].as_array().cloned().unwrap_or_default();
            let edits = c["edits"].as_array().cloned().unwrap_or_default();
            let (count, max) = (proofs.len(), c["proofs_max"].as_u64().unwrap_or(0) as usize);
            let old_reason = s(&c["reason"]);
            let start = old_reason.clone();
            let case_no = c["case_no"].as_i64().unwrap_or(0);
            view! {
                <div class="card">
                    <div class="row"><h2>{format!("#{case_no} {kind}")}</h2><span class="chip" class:ok=active>{if active { "Active" } else { "Closed" }}</span><span class="sp"></span>
                        <span class="caseacts">
                        <button on:click=move |_| { let start = start.clone(); if !editing.get_untracked() { case_editor.close(move || { case_start.set_value((start.clone(), active)); reason.set(start); open.set(active); editing.set(true) }) } }>"Edit"</button>
                        {lift_button(g.get_value(), &kind, active, s(&c["user_id"]), Some(case_no), (busy, msg, need), || ())}
                        {(rank >= 3 && !matches!(kind.as_str(), "purge" | "slowmode")).then(|| view! { <button class="ghost" disabled=move || busy.get() on:click=move |_| { ask(Ask::new("Reset this member's strikes?").text("The strike count of this member goes back to none. Their cases stay.").yes("Reset"), move |_| post("/strikes/clear".into(), json!({}), |_, _| ())) }>"Reset strikes"</button> })}
                        {(rank >= 3).then(|| view! { <button class="ghost" disabled=move || busy.get() on:click=move |_| { ask(Ask::new("Delete this case for good?").text("Its proofs and its history go with it.").yes("Delete").danger(), move |_| { let (url, to) = (format!("{}/delete", base.get_value()), back.get_value()); run_act(guard(busy, async move { api("POST", &url, Some(json!({}))).await }), msg, need, move |_| { let _ = window().location().set_hash(&to); }) }) }>"Delete"</button> })}
                        </span>
                    </div>
                    <dl class="facts">
                        <dt>"Member"</dt><dd>{target(names, &c["user_id"])}</dd>
                        <dt>"Moderator"</dt><dd>{who(names, s(&c["mod_id"]))}</dd>
                        <dt>"Date"</dt><dd>{crate::datareq::when(&c["at"])}</dd>
                        {c["expires_at"].as_str().map(|_| view! { <dt>"Ends"</dt><dd>{crate::datareq::when(&c["expires_at"])}</dd> })}
                        {(kind == "warn").then(|| view! { <dt>"Points"</dt><dd>{c["points"].to_string()}</dd> })}
                        <dt>"Reason"</dt><dd>{if old_reason.is_empty() { "(none)".to_string() } else { old_reason.clone() }}</dd>
                    </dl>
                    <Show when=move || editing.get()>
                        <div class="row">
                            <input placeholder="Reason" aria-label="reason" maxlength="1000" prop:value=reason on:input=move |e| reason.set(event_target_value(&e)) />
                            <select aria-label="case state" on:change=move |e| open.set(event_target_value(&e) == "open")>
                                <option value="open" prop:selected=move || open.get()>"Active"</option>
                                <option value="closed" prop:selected=move || !open.get()>"Closed"</option>
                            </select>
                            <button on:click=move |_| save_case()>"Save"</button>
                            <button class="ghost" on:click=move |_| case_editor.close(move || editing.set(false))>"Cancel"</button>
                        </div>
                    </Show>
                    {(rank == 4 && matches!(kind.as_str(), "ban" | "kick" | "quarantine")).then(|| view! { <div class="row">{report(g.get_value(), case_no, msg, need)}</div> })}
                </div>
                <div class="card">
                    <div class="row"><h3>"Proof"</h3><span class="count">{format!("{count} / {max}")}</span></div>
                    {proofs.is_empty().then(|| view! { <p class="muted">"No proof yet. Add a link or a short text here, or a file in Discord with the proof command."</p> })}
                    <ul class="proofs">{proofs.iter().map(|p| {
                        let (label, verified) = proof_label(p);
                        let id = p["id"].as_i64().unwrap_or(0);
                        let body = s(&p["body"]);
                        let web = body.starts_with("https://") || body.starts_with("http://");
                        let shown = match (p["kind"].as_str(), web) {
                            (Some("image"), true) => view! { <a href=body.clone() target="_blank" rel="noopener noreferrer">"File on the mod log"</a> }.into_any(),
                            (Some("link"), true) => view! { <a href=body.clone() target="_blank" rel="noopener noreferrer"><code>{body.clone()}</code></a> }.into_any(),
                            _ => view! { <span class="said">{body.clone()}</span> }.into_any(),
                        };
                        let files: Vec<String> = p["files"].as_array().into_iter().flatten().map(s).collect();
                        // Where the message was; the link works only while the message still exists.
                        let jump = match (verified, p["channel_id"].as_str().filter(|c| *c != "0"), p["message_id"].as_str()) {
                            (true, Some(ch), Some(m)) => Some(format!("https://discord.com/channels/{}/{ch}/{m}", g.get_value())),
                            _ => None,
                        };
                        let from = if verified {
                            // A message Discord AutoMod blocked has no id, and its time is when the copy was stored.
                            let sent = if p["message_id"].is_null() { "stored" } else { "sent" };
                            format!("Message {sent} {}, stored by Brim", crate::datareq::when(&p["sent_at"]))
                        } else {
                            format!("Added {} by ", crate::datareq::when(&p["at"]))
                        };
                        view! { <li>
                            <span class="chip" class:ok=verified>{verified.then(|| crate::icons::icon("approve"))}{label}</span>
                            <span class="body">{shown}
                                {(!files.is_empty()).then(|| view! { <span class="muted">{format!("Files (not kept): {}", files.join(", "))}</span> })}
                                <span class="muted">{from}{(!verified).then(|| by(&p["by"], &p["ai_client"]))}{jump.map(|j| view! { ". "<a href=j target="_blank" rel="noopener noreferrer">"Open in Discord"</a>" (if it still exists)" })}</span></span>
                            {(!verified || rank >= 3).then(|| view! { <button class="ghost" aria-label="remove proof" on:click=move |_| { ask(Ask::new("Remove this proof?").text("It cannot be brought back. The history keeps only that a proof was removed.").yes("Remove").danger(), move |_| post(format!("/proofs/{id}/delete"), json!({}), |_, _| ())) }>"Remove"</button> })}
                        </li> }
                    }).collect_view()}</ul>
                    <div class="row">
                        <input placeholder="Link or short text" aria-label="new proof" maxlength="1000" prop:value=proof on:input=move |e| proof.set(event_target_value(&e)) />
                        <AddButton label="Add proof" attr:disabled={move || count >= max && max > 0} on:click=move |_| post("/proofs".into(), json!({"text": proof.get_untracked()}), |_, proof| proof.set(String::new())) />
                    </div>
                </div>
                <div class="card">
                    <h3>"History"</h3>
                    {edits.is_empty().then(|| view! { <p class="muted">"No edits. Every change staff make to this case is listed here; a case that ends by itself is not."</p> })}
                    <ul class="edits">{edits.iter().map(|e| view! { <li><span class="muted">{crate::datareq::when(&e["at"])}" by "{by(&e["by"], &e["ai_client"])}": "</span><span class="said">{edit_text(e)}</span></li> }).collect_view()}</ul>
                </div>
            }
        })}
        </div>
    }
}

/// Unban on an open ban case, Release on an open quarantine case. The bot does it with the same
/// `unban` or `unquarantine` as the command; a refusal goes to the mod log. `done` runs once the bot has the job.
/// The case page names its `case`, so the server refuses one that no longer holds the member.
fn lift_button(
    guild: String,
    kind: &str,
    active: bool,
    user: String,
    case: Option<i64>,
    (busy, msg, need): (RwSignal<bool>, Msg, RwSignal<bool>),
    done: impl Fn() + Copy + 'static,
) -> Option<impl IntoView> {
    let (what, label, question) = match kind {
        "ban" => ("unban", "Unban", "Unban this member?"),
        "quarantine" => ("unquarantine", "Release", "Release this member from quarantine?"),
        _ => return None,
    };
    (active && !user.is_empty()).then(|| {
        let click = move |_| {
            let (g, u) = (guild.clone(), user.clone());
            ask(
                Ask::new(question)
                    .text("Brim does this as the command does: the same permit, case and mod log. It asks for your 2FA code. If Brim cannot do it, the mod log says why.")
                    .yes(label),
                move |_| {
                    let url = format!("/api/guilds/{g}/members/{u}/lift");
                    run_act(
                        or_read(guard(busy, async move { api("POST", &url, Some(json!({"what": what, "case": case}))).await }), msg, done),
                        msg,
                        need,
                        move |_| {
                            msg.ok("Brim is doing it now. The case list and the mod log show the result.");
                            done()
                        },
                    )
                },
            )
        };
        view! { <button class="ghost" disabled=move || busy.get() on:click=click>{label}</button> }
    })
}

/// "3 days ago" for an age in seconds.
fn ago(secs: f64) -> String {
    let d = (secs / 86400.0).floor() as i64;
    match d {
        i64::MIN..=0 => "today".into(),
        1 => "yesterday".into(),
        d => format!("{d} days ago"),
    }
}

/// The change against the period before: "new" when that one was empty.
fn trend(now: i64, prev: i64) -> (String, &'static str) {
    match (now, prev) {
        (0, 0) => ("–".into(), "muted"),
        (_, 0) => ("new".into(), "info"),
        _ => {
            let pct = (now - prev) * 100 / prev;
            let cls = if pct > 0 {
                "warn"
            } else if pct < 0 {
                "muted"
            } else {
                ""
            };
            (format!("{}{pct} %", if pct > 0 { "+" } else { "" }), cls)
        }
    }
}

/// Small bar row of a member's actions over the period, oldest first.
fn bars(series: &[i64]) -> impl IntoView {
    let max = series.iter().copied().max().unwrap_or(0).max(1) as f64;
    let w = series.len().max(1) * 4;
    let rects = series
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(i, n)| {
            let h = (*n as f64 / max * 20.0).max(2.0);
            view! { <rect x=(i * 4).to_string() y=format!("{:.1}", 20.0 - h) width="3" height=format!("{h:.1}") rx="1" /> }
        })
        .collect_view();
    view! { <svg class="bars" viewBox=format!("0 0 {w} 20") preserveAspectRatio="none" aria-hidden="true">{rects}</svg> }
}

#[component]
pub fn ModStats(guild: String) -> impl IntoView {
    let data = RwSignal::new(Value::Null);
    let open = RwSignal::new(None::<String>);
    let detail = RwSignal::new(Vec::<Value>::new());
    let (days, msg) = (RwSignal::new("30".to_string()), Msg::default());
    let g = StoredValue::new(guild);
    let load = move || {
        if days.is_disposed() {
            return;
        }
        let d = days.get_untracked();
        let path = format!("/api/guilds/{}/mod_stats?days={d}", g.get_value());
        spawn_local(async move {
            let r = api("GET", &path, None).await;
            // A slower answer for a period chip clicked earlier must not overwrite the newer one.
            if days.try_get_untracked().as_deref() != Some(d.as_str()) {
                return;
            }
            match r {
                Ok(v) => {
                    msg.clear_error();
                    data.set(v)
                }
                Err(e) => msg.err(e),
            }
        });
    };
    load();
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let data = named(g, data, names, |d: &Value| d["mods"].as_array().into_iter().flatten().map(|m| s(&m["mod_id"])).collect());
    let show = move |id: String| {
        if open.get_untracked().as_deref() == Some(&id) {
            return open.set(None);
        }
        detail.set(vec![]);
        open.set(Some(id.clone()));
        let path = format!("/api/guilds/{}/mod_stats/{id}", g.get_value());
        let guild = g.get_value();
        spawn_local(async move {
            let r = api("GET", &path, None).await;
            if let Ok(v) = &r {
                let ids = v.as_array().into_iter().flatten().map(|r| s(&r["target_id"])).collect();
                learn_names(guild, ids, names).await;
            }
            // Another row may have been opened meanwhile, or the page left.
            if open.try_get_untracked().flatten().as_deref() != Some(id.as_str()) {
                return;
            }
            match r {
                Ok(v) => detail.set(v.as_array().cloned().unwrap_or_default()),
                Err(e) => {
                    open.set(None);
                    msg.err(e)
                }
            }
        });
    };
    let kinds = move || {
        data.with(|d| {
            d["kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .map(s)
                .collect::<Vec<_>>()
        })
    };
    let csv = move |_| {
        let ks = kinds();
        let mut out = format!(
            "mod_id,name,{},total,previous,last_action\r\n",
            ks.join(",")
        );
        data.with_untracked(|d| {
            for m in d["mods"].as_array().into_iter().flatten() {
                let id = s(&m["mod_id"]);
                let mut row = vec![json!(id), json!(name_of(names, &id))];
                row.extend(ks.iter().map(|k| m["by_kind"][k].clone()));
                row.extend([
                    m["total"].clone(),
                    m["prev_total"].clone(),
                    m["last_at"].clone(),
                ]);
                out += &row.iter().map(csv_cell).collect::<Vec<_>>().join(",");
                out += "\r\n";
            }
        });
        download(
            "mod-stats.csv",
            &format!("data:text/csv;charset=utf-8,{}", enc(&out)),
        );
    };
    let now = js_sys::Date::now();
    let age = move |m: &Value| {
        m["last_at"]
            .as_str()
            .map(|t| ago((now - js_sys::Date::parse(t)) / 1000.0))
            .unwrap_or_default()
    };
    let rows = move || {
        let ks = kinds();
        data.with(|d| d["mods"].as_array().cloned().unwrap_or_default()).into_iter().map(|m| {
            let id = s(&m["mod_id"]);
            let total = m["total"].as_i64().unwrap_or(0);
            let (change, cls) = trend(total, m["prev_total"].as_i64().unwrap_or(0));
            let series: Vec<i64> = m["series"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
            let (key, man) = (id.clone(), id.clone());
            let cells = ks.iter().map(|k| view! { <td data-label=crate::common::plural(k)>{m["by_kind"][k].as_i64().unwrap_or(0)}</td> }).collect_view();
            let span = (ks.len() + 5).to_string();
            view! {
                <tr class="click" class:quiet=total == 0 on:click=move |_| show(key.clone())>
                    <td>{who(names, man)}</td>{cells}<td data-label="Total"><b>{total}</b></td>
                    <td data-label="Change" class=cls>{change}</td><td data-label="Last action" class="muted">{age(&m)}</td><td data-label="Over time">{bars(&series)}</td>
                </tr>
                <Show when={ let id = id.clone(); move || open.get().as_deref() == Some(&id) }>
                    <tr class="detail"><td colspan=span.clone()>
                        <Show when=move || !detail.get().is_empty() fallback=|| view! { <p><Working /></p> }>
                            <ul>{move || detail.get().into_iter().map(|r| {
                                let t = s(&r["target_id"]);
                                let case = r["case_no"].as_i64().map(|n| format!(" (case\u{a0}#{n})")).unwrap_or_default();
                                let at = crate::datareq::when(&r["at"]);
                                view! { <li><span class="muted">{at}</span>" "<b>{sentence(&s(&r["kind"]))}</b>" "{who(names, t)}{case}<span class="muted">{format!(" · {}", s(&r["source"]))}</span></li> }
                            }).collect_view()}</ul>
                        </Show>
                    </td></tr>
                </Show>
            }
        }).collect_view()
    };
    let empty = move || data.with(|d| d["mods"].as_array().is_some_and(|m| m.is_empty()));
    view! {
        <div class="card row">
            {chips(days, &[("7", "7 days"), ("30", "30 days"), ("90", "90 days"), ("365", "1 year")], move || { open.set(None); load() })}
            <button class="ghost" on:click=csv>"Export CSV"</button>
            <Toast msg />
        </div>
        <p class="muted">"Actions per staff member in the period, against the period before. Bans, kicks and timeouts done in the Discord app count too. Staff with nothing in the period are dimmed. Click a row for their last 50 actions."</p>
        <Show when=empty fallback=move || view! {
            <div class="card scroll"><table class="data stats people">
                <thead><tr><th>"Staff"</th>{move || kinds().into_iter().map(|k| view! { <th>{crate::common::plural(&k)}</th> }).collect_view()}<th>"Total"</th><th>"Change"</th><th>"Last action"</th><th>"Over time"</th></tr></thead>
                <tbody>{rows}</tbody>
            </table></div>
        }><p class="card empty muted">"No staff actions recorded yet."</p></Show>
    }
}

/// "Report to Raider List": a category and a button. The report waits for the bot owner's review.
fn report(guild: String, no: i64, msg: Msg, need: RwSignal<bool>) -> impl IntoView {
    let cat = RwSignal::new("raid".to_string());
    let reason = RwSignal::new(String::new());
    let path = StoredValue::new(format!("/api/guilds/{guild}/cases/{no}/raider_report"));
    let busy = RwSignal::new(false);
    let go = move |_| {
        ask(
            Ask::new("Report this user to the Raider List?")
                .text("The bot owner reviews every report before other servers use it.")
                .yes("Report"),
            move |_| {
                let body =
                    json!({"category": cat.get_untracked(), "reason": reason.get_untracked()});
                let path = path.get_value();
                run_act(
                    guard(busy, async move { api("POST", &path, Some(body)).await }),
                    msg,
                    need,
                    move |_| msg.ok("Reported. The bot owner reviews it."),
                );
            },
        )
    };
    view! {
        <select aria-label="Raider List category" on:change=move |e| cat.set(event_target_value(&e))>
            {["raid", "nuke", "scam", "spam"].map(|c| view! { <option value=c prop:selected=move || cat.get() == c>{c}</option> }).to_vec()}
        </select>
        <input placeholder="Reason (only the bot owner sees it)" aria-label="Raider List report reason" maxlength="400" prop:value=reason on:input=move |e| reason.set(event_target_value(&e)) />
        <button class="ghost" disabled=move || busy.get() on:click=go>{busy_label(move || busy.get(), "Report to Raider List")}</button>
    }
}

#[component]
pub fn NoteList(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let loaded = RwSignal::new(false);
    let (q, text, msg) = (
        crate::common::url_text("q", ""),
        RwSignal::new(String::new()),
        Msg::default(),
    );
    let g = StoredValue::new(guild);
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let rows = named(g, rows, names, |rows: &Vec<Value>| {
        rows.iter()
            .flat_map(|r| {
                let edits = r["edits"].as_array().into_iter().flatten().map(|e| s(&e["by"]));
                [s(&r["user_id"]), s(&r["author_id"])].into_iter().chain(edits)
            })
            .collect()
    });
    let page = RwSignal::new(0i64);
    let list = move || {
        format!(
            "/api/guilds/{}/notes?q={}&page=",
            g.get_value(),
            enc(&q.get_untracked())
        )
    };
    let load = move || {
        if page.is_disposed() {
            return;
        }
        fetch_page(list(), page, set_rows, msg, loaded)
    };
    let first = move || {
        page.set(0);
        load()
    };
    load();
    // Picking a member searches at once.
    Effect::new(move |prev: Option<()>| {
        q.track();
        if prev.is_some() {
            // The other member's rows replace these, edits and all.
            untrack(|| crate::guard::leave_editors(first))
        }
    });
    let busy = RwSignal::new(false);
    // `kept`: a row's stored text and what it holds once this save took.
    // `busy` is per row, so Save changes saves every changed row at once.
    let post = move |path: String, body: Value, busy: RwSignal<bool>, kept: Option<(RwSignal<String>, String)>| {
        if busy.get_untracked() {
            return;
        }
        let url = format!("/api/guilds/{}/notes{path}", g.get_value());
        let call = crate::common::guard(busy, async move { api("POST", &url, Some(body)).await });
        spawn_local(async move {
            match call.await {
                Ok(_) => {
                    // A new note's text is cleared only once it is stored, so a refusal keeps it.
                    if path.is_empty() {
                        text.try_set(String::new());
                    }
                    if let Some((stored, sent)) = kept {
                        stored.try_set(sent);
                    }
                    load()
                }
                Err(e) => {
                    msg.refused(e);
                    // Not after a refused edit of a row: the row can be gone, and its text with it.
                    if kept.is_none() {
                        load()
                    }
                }
            }
        })
    };
    let add = move || {
        post(String::new(), json!({"user_id": q.get_untracked(), "text": text.get_untracked()}), busy, None)
    };
    crate::guard::guard(
        move || text.try_with_untracked(|t| !t.trim().is_empty()) == Some(true),
        move || busy.try_get_untracked() == Some(true),
        move || {
            (q.try_with_untracked(String::is_empty) == Some(true))
                .then(|| "Choose a member for the new note first.".to_string())
        },
        add,
    )
    .discard(move || {
        text.try_set(String::new());
    });
    view! {
        <div class="card row">
            {crate::form::one_member(q)}
            <input placeholder="New note" aria-label="new note" title="5 to 500 characters" maxlength="500" class:need=move || text.with(|t| short_note(t)) prop:value=text on:input=move |e| text.set(event_target_value(&e)) />
            <AddButton label="Add note" attr:disabled=move || busy.get() on:click=move |_| add() />
            <button class="ghost" on:click=move |_| { ask(Ask::new("Remove every note of this user?").yes("Sweep user").danger(), move |_| post("/sweep".into(), json!({"user_id": q.get_untracked()}), busy, None)) }>"Sweep user"</button>
            <button class="ghost" on:click=move |_| { ask(Ask::new("Remove every note in this server?").text("This cannot be undone.").yes("Sweep server").danger(), move |_| post("/sweep".into(), json!({"all": true}), busy, None)) }>"Sweep server"</button>
            {export_csv(list, "notes", &["id", "user_id", "author_id", "ai_client", "text", "at"], msg)}
            <Toast msg />
        </div>
        <Show when=move || loaded.get() && rows.get().is_empty()><p class="card empty muted">"No notes found."</p></Show>
        <For each=move || rows.get() key=|r| (s(&r["id"]), s(&r["text"])) let:r>
            {
                let id = s(&r["id"]);
                let del = id.clone();
                let body = RwSignal::new(s(&r["text"]));
                let stored = RwSignal::new(s(&r["text"]));
                let row = StoredValue::new(id.clone());
                let saving = RwSignal::new(false);
                let save = move || {
                    let sent = body.get_untracked();
                    post(format!("/{}", row.get_value()), json!({"text": sent.clone()}), saving, Some((stored, sent)))
                };
                crate::guard::guard(
                    move || body.try_with(|b| stored.try_with(|s| b != s)) == Some(Some(true)),
                    move || saving.try_get_untracked() == Some(true),
                    || None,
                    save,
                )
                .discard(move || {
                    body.try_set(stored.get_untracked());
                })
                .editor();
                let edits = r["edits"].as_array().cloned().unwrap_or_default();
                view! { <div class="card">
                    <div class="row"><b>{id.clone()}</b>{who(names, s(&r["user_id"]))}<span class="muted">{format!("Created {} by ", s(&r["at"]))}{by_name(names, &r["author_id"], &r["ai_client"])}</span></div>
                    {(!edits.is_empty()).then(|| view! { <details><summary>{format!("History ({})", edits.len())}<crate::common::FoldArrow /></summary><ul>
                        {edits.iter().map(|e| view! { <li><span class="muted">{format!("{} by ", s(&e["at"]))}{by_name(names, &e["by"], &e["ai_client"])}": "</span>{s(&e["old"])}" → "{s(&e["new"])}</li> }).collect_view()}
                    </ul></details> })}
                    <div class="row"><input maxlength="500" aria-label="note text" title="5 to 500 characters" class:need=move || body.with(|t| short_note(t)) prop:value=body on:input=move |e| body.set(event_target_value(&e)) />
                        <button on:click=move |_| save()>"Save"</button>
                        <button class="ghost" on:click=move |_| { let del = del.clone(); ask(Ask::new("Delete this note?").yes("Delete").danger(), move |_| post(format!("/{del}/delete"), json!({}), busy, None)) }>"Delete"</button></div>
                </div> }
            }
        </For>
        {pager(page, move || rows.get().len(), load)}
    }
}

/// A typed note that the server refuses as too short (`brim_core::notes::NOTE_MIN`). An empty box is not wrong yet.
fn short_note(text: &str) -> bool {
    let n = text.trim().chars().count();
    n > 0 && n < 5
}

/// Whether a report can be dismissed or opened again here: one that was actioned in Discord stays as it was recorded.
fn can_turn(report: &Value) -> bool {
    matches!(report["status"].as_str(), Some("open" | "dismissed"))
}

#[component]
pub fn ReportList(guild: String) -> impl IntoView {
    let cfg = expect_context::<crate::modules::Cfg>().0;
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let loaded = RwSignal::new(false);
    let (state, msg) = (RwSignal::new("open".to_string()), Msg::default());
    let need = step_up();
    let access = expect_context::<Access>();
    let may_route = move || crate::setup::may(&cfg.get()["bars"], access.rank(), "logging");
    let g = StoredValue::new(guild);
    let page = RwSignal::new(0i64);
    let list = move || {
        format!(
            "/api/guilds/{}/reports?state={}&page=",
            g.get_value(),
            state.get_untracked()
        )
    };
    let load = move || {
        if page.is_disposed() {
            return;
        }
        fetch_page(list(), page, set_rows, msg, loaded)
    };
    let first = move || {
        page.set(0);
        load()
    };
    load();
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let rows = named(g, rows, names, |rows: &Vec<Value>| {
        rows.iter().flat_map(|r| [s(&r["reporter_id"]), s(&r["target_id"]), s(&r["handled_by"])]).collect()
    });
    let busy = RwSignal::new(false);
    let set_open = move |id: i64, open: bool| {
        let url = format!("/api/guilds/{}/reports/{id}/status", g.get_value());
        let call = guard(busy, async move { api("POST", &url, Some(json!({"open": open}))).await });
        spawn_local(async move {
            match call.await {
                Ok(_) => load(),
                // Actioned in Discord meanwhile: the list shows it.
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        })
    };
    view! {
        <div class="card row">
            {chips(state, &[("open", "Open"), ("dismissed", "Dismissed"), ("actioned", "Actioned"), ("", "All")], first)}
            <span class="muted">"Warn, timeout, kick and ban are done with the buttons on the report in Discord."</span>
            {export_csv(list, "reports", &["id", "reporter_id", "target_id", "channel_id", "message_id", "content", "reason", "status", "action", "handled_by", "at"], msg)}
            <Toast msg />
        </div>
        <Show when=move || loaded.get() && rows.get().is_empty()><div class="card empty muted"><p>"No reports."{move || (!reports_have_channel(&cfg.get())).then(|| view! { " Members cannot report messages yet: no channel is set for reports." {(!may_route()).then(|| view! { " " <a href=format!("#/{}/logging", g.get_value())>"Pick one on the Logging page"</a> "." })} })}</p>
            <Show when=move || !reports_have_channel(&cfg.get()) && may_route()><crate::pick_here::ChannelHere guild=g.get_value() section="logging".to_string() path="routes.report".to_string() msg need saved=Callback::new(|_| ()) /></Show></div></Show>
        <For each=move || rows.get() key=|r| (r["id"].as_i64(), r["status"].as_str().map(String::from)) let:r>
            {
                let id = r["id"].as_i64().unwrap_or(0);
                let open = r["status"] == "open";
                let g_id = g.get_value();
                let jump = format!("https://discord.com/channels/{g_id}/{}/{}", s(&r["channel_id"]), s(&r["message_id"]));
                let handled = match r["handled_by"].as_str() {
                    Some(by) => view! { {format!("{} by ", r["action"].as_str().unwrap_or(r["status"].as_str().unwrap_or("")))}{who(names, by.to_string())} }.into_any(),
                    None => s(&r["status"]).into_any(),
                };
                let reason = s(&r["reason"]);
                view! { <div class="card">
                    <div class="row"><b>{format!("Report #{id}")}</b><span class="muted">{handled}</span>
                        <span>"Reported by "{who(names, s(&r["reporter_id"]))}</span><span>"Member "{who(names, s(&r["target_id"]))}</span>
                        <a href=jump target="_blank" rel="noopener">"Jump to message"</a></div>
                    <p>{s(&r["content"])}</p>
                    {(!reason.is_empty()).then(|| view! { <p class="muted">"Reason: "{reason}</p> })}
                    {can_turn(&r).then(|| view! { <div class="row"><button class="ghost" disabled=move || busy.get() on:click=move |_| set_open(id, !open)>{if open { "Dismiss" } else { "Reopen" }}</button></div> })}
                </div> }
            }
        </For>
        {pager(page, move || rows.get().len(), load)}
    }
}

/// Every account each join raid caught; the raid trigger log links here.
#[component]
pub fn RaidLog(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let msg = Msg::default();
    let loaded = RwSignal::new(false);
    fetch(
        format!("/api/guilds/{guild}/raid_log"),
        set_rows,
        msg,
        loaded,
    );
    view! {
        <Toast msg />
        <Show when=move || loaded.get() && rows.get().is_empty()><p class="card empty muted">"No join raids caught yet."</p></Show>
        {move || rows.get().into_iter().map(|r| {
            let accounts = r["accounts"].as_array().cloned().unwrap_or_default();
            view! { <div class="card">
                <h3>{format!("Raid at {} ({} caught)", crate::recovery::when(r["raid_ms"].as_i64().unwrap_or(0) / 1000), accounts.len())}</h3>
                {accounts.iter().map(|a| view! { <div class="row"><code>{s(&a["user_id"])}</code><span>{s(&a["name"])}</span></div> }).collect_view()}
            </div> }
        }).collect_view()}
    }
}

/// Every Join Gate punishment: the filters that matched, the bot and who added it, and Discord's refusal.
#[component]
pub fn JoinGateLog(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let (msg, loaded, page) = (Msg::default(), RwSignal::new(false), RwSignal::new(0i64));
    let g = StoredValue::new(guild);
    let load = move || {
        if g.is_disposed() {
            return;
        }
        let list = format!("/api/guilds/{}/joingate_log?page=", g.get_value());
        fetch_page(list, page, set_rows, msg, loaded)
    };
    load();
    view! {
        <Toast msg />
        <Show when=move || loaded.get() && rows.get().is_empty()><p class="card empty muted">"Join Gate has not punished anyone yet."</p></Show>
        {move || rows.get().into_iter().map(|r| {
            let filters: Vec<String> = r["filters"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect();
            let bot = r["is_bot"].as_bool().unwrap_or(false).then(|| match r["adder_id"].as_str() {
                Some(a) => format!("Bot added by {a}"),
                None => "Bot, adder unknown".into(),
            });
            let result = match r["ok"].as_bool() {
                Some(true) if s(&r["action"]).starts_with("Test mode") => "Only logged".to_string(),
                Some(true) => "Done".to_string(),
                _ => format!("Failed: {}", s(&r["error"])),
            };
            view! { <div class="card">
                <div class="row"><b>{s(&r["action"])}</b><code>{s(&r["user_id"])}</code><span class="muted">{s(&r["at"])}</span><span>{result}</span></div>
                <p>{s(&r["reason"])}{(!filters.is_empty()).then(|| format!(" ({})", filters.join(", ")))}</p>
                {bot.map(|b| view! { <p class="muted">{b}</p> })}
            </div> }
        }).collect_view()}
        {pager(page, move || rows.get().len(), load)}
    }
}

/// The shown name of a Verification log outcome (`verify_actions.outcome`).
fn outcome_name(o: &str) -> &'static str {
    match o {
        "passed" => "Passed",
        "not_verified" => "Not verified in time",
        "blocked" => "Blocked",
        "alt" => "Possible alt account",
        "refused" => "Roles not given",
        _ => "Other",
    }
}

/// Newest or oldest first, for a list with a date.
const SORT: &[(&str, &str)] = &[("", "Newest first"), ("old", "Oldest first")];

/// A member filter and a date sort; the list reloads from its first page on each change.
fn search_bar(
    q: RwSignal<String>,
    sort: RwSignal<String>,
    page: RwSignal<i64>,
    load: impl Fn() + Copy + Send + Sync + 'static,
    msg: Msg,
) -> impl IntoView {
    let first = move || {
        page.set(0);
        load()
    };
    Effect::new(move |prev: Option<()>| {
        q.track();
        if prev.is_some() {
            first()
        }
    });
    view! {
        <div class="card row searchbar">
            {crate::form::one_member(q)}
            {chips(sort, SORT, first)}
            <Toast msg />
        </div>
    }
}

/// Every verification outcome the bot posted to the Verification log channel, kept 30 days.
/// A possible alt account row has a "Not an alt" button: the pair never matches again.
#[component]
pub fn VerificationLog(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let (msg, loaded, page) = (Msg::default(), RwSignal::new(false), RwSignal::new(0i64));
    let (q, sort) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let g = StoredValue::new(guild);
    let load = move || {
        if page.is_disposed() {
            return;
        }
        let list = format!(
            "/api/guilds/{}/verification_log?q={}&sort={}&page=",
            g.get_value(),
            enc(&q.get_untracked()),
            sort.get_untracked()
        );
        fetch_page(list, page, set_rows, msg, loaded)
    };
    load();
    // Names for the members and for the other members of an alt account row.
    let rows = named(g, rows, names, |rows: &Vec<Value>| {
        rows.iter()
            .flat_map(|x| {
                let mut l = vec![s(&x["user_id"])];
                l.extend(x["same_network"].as_array().into_iter().flatten().map(s));
                l
            })
            .collect()
    });
    let busy = RwSignal::new(false);
    let not_alt = move |user: String, others: Vec<String>| {
        let url = format!("/api/guilds/{}/not_alt", g.get_value());
        let body = json!({"user_id": user, "others": others});
        let call = crate::common::guard(busy, async move { api("POST", &url, Some(body)).await });
        spawn_local(async move {
            match call.await {
                Ok(_) => {
                    msg.ok("Marked as not an alt. They do not match again.");
                    load()
                }
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        });
    };
    view! {
        {search_bar(q, sort, page, load, msg)}
        <Show when=move || loaded.get() && rows.get().is_empty()><p class="card empty muted">"No verification results yet. Brim keeps them 30 days."</p></Show>
        {move || rows.get().into_iter().map(|r| {
            let outcome = s(&r["outcome"]);
            let detail = s(&r["detail"]);
            let user = s(&r["user_id"]);
            let ids: Vec<String> = r["same_network"].as_array().into_iter().flatten().map(s).collect();
            let mark = (outcome == "alt" && !ids.is_empty()).then(|| {
                if r["not_alt"].as_bool().unwrap_or(false) {
                    view! { <span class="chip ok">"Marked not an alt"</span> }.into_any()
                } else {
                    let (user, ids) = (user.clone(), ids.clone());
                    view! { <button class="ghost" disabled=move || busy.get() on:click=move |_| not_alt(user.clone(), ids.clone())>"Not an alt"</button> }.into_any()
                }
            });
            let detail = if outcome == "alt" && !ids.is_empty() {
                // Rows from before the browser match say nothing: they matched by network.
                let how = if detail.is_empty() { "Same network".to_string() } else { detail };
                view! { <p>{how}" as "{ids.into_iter().map(|i| who(names, i)).collect_view()}</p> }.into_any()
            } else {
                (!detail.is_empty()).then(|| view! { <p>{detail}</p> }).into_any()
            };
            view! { <div class="card">
                <div class="row"><b>{outcome_name(&outcome)}</b>{who(names, user)}<span class="muted">{crate::datareq::when(&r["at"])}</span><span class="sp"></span>{mark}</div>
                {detail}
            </div> }
        }).collect_view()}
        {pager(page, move || rows.get().len(), load)}
    }
}

/// Pairs staff marked "Not an alt" on the Verification Log or with /notalt. Remove lets the alt
/// account finder match them again.
#[component]
pub fn NotAltList(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let (msg, loaded, page) = (Msg::default(), RwSignal::new(false), RwSignal::new(0i64));
    let (q, sort) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let g = StoredValue::new(guild);
    let load = move || {
        if page.is_disposed() {
            return;
        }
        let list = format!(
            "/api/guilds/{}/not_alt?q={}&sort={}&page=",
            g.get_value(),
            enc(&q.get_untracked()),
            sort.get_untracked()
        );
        fetch_page(list, page, set_rows, msg, loaded)
    };
    load();
    let rows = named(g, rows, names, |rows: &Vec<Value>| {
        rows.iter().flat_map(|x| [s(&x["user_id"]), s(&x["other_id"]), s(&x["by"])]).collect()
    });
    let busy = RwSignal::new(false);
    let remove = move |a: String, b: String| {
        let url = format!("/api/guilds/{}/not_alt/{a}/{b}/remove", g.get_value());
        let call = crate::common::guard(busy, async move { api("POST", &url, None).await });
        spawn_local(async move {
            match call.await {
                Ok(_) => {
                    msg.clear();
                    load()
                }
                Err(e) => {
                    msg.refused(e);
                    load()
                }
            }
        });
    };
    view! {
        {search_bar(q, sort, page, load, msg)}
        <Show when=move || loaded.get() && rows.get().is_empty()><p class="card empty muted">"No pairs yet. Press Not an alt on a match in the Verification Log, or use /notalt."</p></Show>
        <div class="stack caselist"><For each=move || rows.get() key=|r| r.to_string() let:r>
            {
                let (a, b) = (s(&r["user_id"]), s(&r["other_id"]));
                let (a2, b2) = (a.clone(), b.clone());
                view! { <div class="card row bl">
                    <div class="grow">{who(names, a)}" and "{who(names, b)}<div class="muted small">{crate::datareq::when(&r["at"])}" by "{who(names, s(&r["by"]))}</div></div>
                    <button class="ghost" disabled=move || busy.get() on:click=move |_| remove(a2.clone(), b2.clone())>"Remove"</button>
                </div> }
            }
        </For></div>
        {pager(page, move || rows.get().len(), load)}
    }
}

/// One transcript line, `[time] Name (Role): text`, as (time, name, role, text).
fn log_line(l: &str) -> (&str, &str, &str, &str) {
    let Some((time, rest)) = l.strip_prefix('[').and_then(|r| r.split_once("] ")) else {
        return ("", "", "", l);
    };
    let Some((who, text)) = rest.split_once(": ") else {
        return (time, "", "", rest);
    };
    match who.rsplit_once(" (") {
        Some((name, role)) => (time, name, role.trim_end_matches(')'), text),
        None => (time, who, "", text),
    }
}

/// A closed ticket's conversation, opened from the link on its ticket log.
#[component]
pub fn TicketLog(guild: String, channel: String, message: String) -> impl IntoView {
    let (text, set_text) = signal(String::new());
    let msg = Msg::default();
    let path = format!("/api/guilds/{guild}/tickets/log/{channel}/{message}");
    spawn_local(async move {
        match api("GET", &path, None).await {
            Ok(v) => set_text.set(v["text"].as_str().unwrap_or("").to_string()),
            Err(e) => msg.err(e),
        }
    });
    view! {
        <Toast msg />
        <div class="card">
            <h3>{crate::icons::icon("modmail")}" Ticket transcript"</h3>
            {move || text.get().lines().map(|l| {
                let (time, name, role, body) = log_line(l);
                let chip = match role { "User" => "chip blue", "Staff" => "chip", _ => "chip muted" };
                view! { <div class="row">
                    <span class="muted">{time.to_string()}</span>
                    <b>{name.to_string()}</b>
                    {(!role.is_empty()).then(|| view! { <span class=chip>{role.to_string()}</span> })}
                    <span>{body.to_string()}</span>
                </div> }
            }).collect_view()}
        </div>
    }
}

/// Runs a future whose steps never wait.
#[cfg(test)]
pub(crate) fn at_once<T>(f: impl std::future::Future<Output = T>) -> T {
    let mut f = std::pin::pin!(f);
    match f.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(v) => v,
        std::task::Poll::Pending => panic!("it waits"),
    }
}

#[cfg(test)]
mod log_tests {
    #[test]
    fn transcript_lines_split_into_parts() {
        assert_eq!(
            super::log_line("[2026-11-03 08:55:29] ann (User): hi: there"),
            ("2026-11-03 08:55:29", "ann", "User", "hi: there")
        );
        assert_eq!(super::log_line("odd"), ("", "", "", "odd"));
        // A continuation line (indented by the bot) is never parsed as a speaker.
        let l = "  [2026-11-03 09:10:00] Mod (Staff): yes";
        assert_eq!(super::log_line(l), ("", "", "", l));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_later_page_shows_the_page_before_it() {
        // Pages 0 and 1 hold rows; the last row of page 3 went, and page 2 is empty too.
        let read = |at: i64| std::future::ready(Ok(if at > 1 { json!([]) } else { json!([{"id": at}]) }));
        let page = RwSignal::new(3i64);
        assert_eq!(at_once(read_page(page, read)), Some(Ok(json!([{"id": 1}]))));
        assert_eq!(page.get_untracked(), 1);
        // The first page may be empty, and an answer with `rows` counts those.
        let none = |_: i64| std::future::ready(Ok(json!({"rows": [], "more": false})));
        assert_eq!(at_once(read_page(page, none)), Some(Ok(json!({"rows": [], "more": false}))));
        assert_eq!(page.get_untracked(), 0);
        // A failed read stays on its page.
        page.set(2);
        assert_eq!(at_once(read_page(page, |_| std::future::ready(Err("lost".into())))), Some(Err("lost".into())));
        assert_eq!(page.get_untracked(), 2);
        // Another page asked for meanwhile: this answer counts for nothing.
        let left = |_: i64| {
            page.set(0);
            std::future::ready(Ok(json!([])))
        };
        assert_eq!(at_once(read_page(page, left)), None);
        assert_eq!(page.get_untracked(), 0);
    }

    #[test]
    fn an_actioned_report_has_no_button() {
        let can = |s: &str| can_turn(&json!({"status": s}));
        assert!(can("open") && can("dismissed") && !can("actioned"));
    }

    #[test]
    fn mod_stats_texts() {
        assert_eq!(ago(10.0), "today");
        assert_eq!(ago(86400.0 * 1.5), "yesterday");
        assert_eq!(ago(86400.0 * 45.0), "45 days ago");
        assert_eq!(trend(0, 0).0, "–");
        assert_eq!(trend(4, 0).0, "new");
        assert_eq!(trend(14, 10), ("+40 %".into(), "warn"));
        assert_eq!(trend(5, 10).0, "-50 %");
    }

    #[test]
    fn case_history_names_the_state_as_the_dashboard_does() {
        let e = json!({"field": "active", "old": "open", "new": "closed"});
        assert_eq!(edit_text(&e), "State: Active → Closed");
    }

    #[test]
    fn csv_quotes_cells_and_defuses_formulas() {
        let rows = [
            json!({"a": "say \"hi\"", "b": 3, "c": null}),
            json!({"a": "=HYPERLINK(1)", "b": true}),
        ];
        assert_eq!(
            to_csv(&["a", "b", "c"], &rows),
            "a,b,c\r\n\"say \"\"hi\"\"\",\"3\",\"\"\r\n\"'=HYPERLINK(1)\",\"true\",\"\"\r\n"
        );
    }
}

/// The members in quarantine now, with Release for each. Release runs the same `unquarantine`
/// as the command.
#[component]
pub fn QuarantineList(guild: String) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Value>::new());
    let loaded = RwSignal::new(false);
    let (msg, need, busy) = (Msg::default(), step_up(), RwSignal::new(false));
    let g = StoredValue::new(guild);
    let load = move || {
        if g.is_disposed() {
            return;
        }
        fetch(
            format!("/api/guilds/{}/quarantined", g.get_value()),
            set_rows,
            msg,
            loaded,
        )
    };
    load();
    // "Releasing…" stays on a row until the bot has done it, so the list is read again until no row says it.
    let waits = rows;
    // replay: the members in quarantine
    let tick = set_interval_with_handle(
        move || {
            if waits.with_untracked(|l| l.iter().any(|r| r["releasing"] == true)) {
                load()
            }
        },
        std::time::Duration::from_secs(5),
    );
    on_cleanup(move || {
        if let Ok(h) = tick {
            h.clear()
        }
    });
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let rows = named(g, rows, names, |rows: &Vec<Value>| rows.iter().map(|r| s(&r["user_id"])).collect());
    view! {
        <Toast msg />
        <Show when=move || loaded.get() && rows.get().is_empty()><p class="card empty muted">"Nobody is in quarantine."</p></Show>
        <div class="stack">
        <For each=move || rows.get() key=|r| r.to_string() let:r>
            {
                let user = s(&r["user_id"]);
                let case = r["case_no"].as_i64();
                let why = match (r["on_join"].as_bool().unwrap_or(false), s(&r["reason"])) {
                    (true, _) => "Waits for verification".to_string(),
                    (_, reason) if !reason.is_empty() => reason,
                    _ => "No reason given".to_string(),
                };
                let releasing = r["releasing"].as_bool().unwrap_or(false);
                view! { <div class="card row">
                    {who(names, user.clone())}
                    <span class="muted">{why}" · "{crate::datareq::when(&r["since"])}</span>
                    {case.map(|n| view! { <a href=format!("#/{}/cases/{n}", g.get_value())>{format!("Case #{n}")}</a> })}
                    <span class="sp"></span>
                    {if releasing {
                        view! { <span class="muted">"Releasing…"</span> }.into_any()
                    } else {
                        lift_button(g.get_value(), "quarantine", true, user, None, (busy, msg, need), load).into_any()
                    }}
                </div> }
            }
        </For>
        </div>
    }
}

/// The bot's rule (`reports.rs`): a report goes to the Report log route, else to the fallback log
/// channel. A config that has not loaded counts as set, so the note never flashes.
fn reports_have_channel(v: &Value) -> bool {
    let l = &v["config"]["logging"];
    let set = |x: &Value| !(x.is_null() || x == "");
    v["config"].is_null() || set(&l["routes"]["report"]) || set(&l["fallback"])
}

#[cfg(test)]
mod note_tests {
    #[test]
    fn a_note_of_one_to_four_characters_is_marked() {
        for (text, short) in [("", false), ("   ", false), ("x", true), (" abcd ", true), ("abcde", false), ("æøåæø", false)] {
            assert_eq!(super::short_note(text), short, "{text:?}");
        }
    }
}
