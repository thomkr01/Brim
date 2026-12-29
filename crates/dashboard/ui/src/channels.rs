//! Channel Setup: the server's channels plus a draft of changes. Nothing changes in Discord until Push.
//! Every edit sends the whole draft and the page shows the server's reply (tree, issues, change count).
use crate::common::*;
use crate::icons::icon;
use leptos::{html, prelude::*};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

/// Icon for a Discord channel type. Kept in one place so #164's `ChannelTree` mapping can replace it.
/// Also the Backups tree icons.
pub(crate) fn kind_icon(kind: u64) -> &'static str {
    match kind {
        2 => "channel_voice",
        4 => "category",
        5 => "announcement",
        13 => "channel_stage",
        15 => "forum",
        _ => "channel_text",
    }
}

fn kind_name(kind: u64) -> &'static str {
    match kind {
        2 => "Voice channel",
        4 => "Category",
        5 => "Announcement channel",
        13 => "Stage channel",
        15 => "Forum",
        _ => "Text channel",
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(String::from))
        .collect()
}

fn is_cat(n: &Value) -> bool {
    n["kind"] == 4
}

/// The name as Discord shows it: `#name` for text-like channels.
fn label(n: &Value) -> String {
    match n["kind"].as_u64() {
        Some(2 | 4 | 13) => s(&n["name"]),
        _ => format!("#{}", s(&n["name"])),
    }
}

fn find<'a>(t: &'a [Value], id: &str) -> Option<&'a Value> {
    t.iter().find(|n| n["id"] == id)
}

/// The channel's category, when that category is in the tree (otherwise it is shown as loose).
fn parent(t: &[Value], n: &Value) -> Option<String> {
    let p = n["parent"].as_str()?;
    t.iter()
        .any(|c| is_cat(c) && c["id"] == p)
        .then(|| p.to_string())
}

/// The tree's categories by id: whether the draft deletes each one.
fn categories(t: &[Value]) -> HashMap<&str, bool> {
    t.iter()
        .filter(|n| is_cat(n))
        .filter_map(|n| Some((n["id"].as_str()?, n["deleted"] == true)))
        .collect()
}

/// Every list of [`siblings`] in one pass, by (category, holds categories).
fn lists(t: &[Value]) -> HashMap<(Option<&str>, bool), Vec<String>> {
    let cats = categories(t);
    let mut out: HashMap<_, Vec<String>> = HashMap::new();
    // Voice ones last. A temporary channel (open ticket, lockdown) keeps its place: a drag never renumbers it.
    for voice in [false, true] {
        for n in t.iter().filter(|n| n["temp"].is_null() && is_voice(n) == voice) {
            let cat = is_cat(n);
            let parent = n["parent"].as_str().filter(|p| !cat && cats.contains_key(p));
            out.entry((parent, cat)).or_default().push(s(&n["id"]));
        }
    }
    out
}

/// Voice and stage channels: Discord always lists them below the text channels of a category.
fn is_voice(n: &Value) -> bool {
    matches!(n["kind"].as_u64(), Some(2 | 13))
}

/// Ids in tree order (the server sends Discord's order): the categories (`cat`), or the channels in
/// `parent` (None: no category), voice ones last.
fn siblings(t: &[Value], parent_id: Option<&str>, cat: bool) -> Vec<String> {
    lists(t)
        .remove(&(parent_id.filter(|_| !cat), cat))
        .unwrap_or_default()
}

/// A category the draft deletes: nothing new goes into it.
fn gone(t: &[Value], id: &str) -> bool {
    find(t, id).is_some_and(|n| is_cat(n) && n["deleted"] == true)
}

/// The draft item for `id` (an omitted field means unchanged).
fn item<'a>(d: &'a mut Value, id: &str) -> &'a mut Value {
    let it = &mut d["items"][id];
    if !it.is_object() {
        *it = json!({});
    }
    it
}

// The panel and the grid are drawn from the server's last answer. An edit made since is only in the
// draft, so a switch builds on the draft, with the tree as the fallback.

/// A channel's field as the next save sends it.
fn latest<'a>(d: &'a Value, t: &'a [Value], id: &str, key: &str) -> &'a Value {
    let v = &d["items"][id][key];
    if !v.is_null() {
        return v;
    }
    find(t, id).map_or(&Value::Null, |n| &n[key])
}

/// The tree with the places of the draft in it: a second drag, or a second new channel, before the
/// answer counts from where the first one put things.
fn edited(t: &[Value], d: &Value) -> Vec<Value> {
    let mut t = t.to_vec();
    for (id, it) in d["items"].as_object().into_iter().flatten() {
        let at = t.iter().position(|n| n["id"] == id.as_str()).or_else(|| {
            // A new one that is deleted again is in no list.
            (it["kind"].is_u64() && it["delete"] != true).then(|| {
                t.push(json!({"id": id, "name": it["name"], "kind": it["kind"], "parent": null}));
                t.len() - 1
            })
        });
        let Some(row) = at.map(|i| &mut t[i]) else { continue };
        for (key, as_key) in [("parent", "parent"), ("position", "position"), ("delete", "deleted")] {
            if let Some(v) = it.get(key) {
                row[as_key] = v.clone();
            }
        }
    }
    t.sort_by_key(|n| n["position"].as_i64().unwrap_or(0));
    t
}

/// A new access for a channel.
fn put_access(d: &mut Value, id: &str, a: Value) {
    let it = item(d, id);
    it["access"] = a;
    it["reset"] = json!(false);
    // A new level starts clean: the Advanced grid is set on top of it again.
    if let Some(o) = it.as_object_mut() {
        o.remove("grid");
    }
}

/// One change to "Some roles": the picked roles or "Staff can see it".
fn change_roles(d: &mut Value, t: &[Value], id: &str, f: impl Fn(&mut Vec<String>, &mut bool)) {
    let a = latest(d, t, id, "access");
    let (mut roles, mut staff) = (strs(&a["roles"]), a["staff"].as_bool().unwrap_or(true));
    f(&mut roles, &mut staff);
    put_access(d, id, access(&roles, staff, true));
}

/// One Advanced switch: `on` lets members do it.
fn switch_limit(d: &mut Value, t: &[Value], id: &str, bit: u64, on: bool) {
    let l = latest(d, t, id, "limits").as_u64().unwrap_or(0);
    item(d, id)["limits"] = json!(if on { l & !bit } else { l | bit });
}

/// One press on a grid cell.
fn press_cell(d: &mut Value, t: &[Value], id: &str, role: &str, bit: u64) {
    let pair = |r: &Value, at: usize| Some((r[at].as_u64()?, r[at + 1].as_u64()?));
    let (allow, deny) = pair(&d["items"][id]["grid"][role], 0)
        .or_else(|| {
            let rows = find(t, id)?["grid"].as_array()?;
            pair(rows.iter().find(|r| r[0] == role)?, 1)
        })
        .unwrap_or_default();
    let (a, b) = cycle(allow, deny, bit);
    item(d, id)["grid"][role] = json!([a, b]);
}

/// Access as the draft takes it: `limited` false is Everyone, `roles` empty and limited is staff only.
fn access(roles: &[String], staff: bool, limited: bool) -> Value {
    json!({"roles": roles, "staff": staff, "limited": limited})
}

/// The row under a mouse press that may start a drag: not on the grip (it drags itself), not in a text box.
fn row_start(e: &web_sys::PointerEvent) -> Option<web_sys::HtmlElement> {
    use wasm_bindgen::JsCast;
    if e.pointer_type() != "mouse" || e.button() != 0 || on_grip(e) {
        return None;
    }
    let typing = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .is_some_and(|t| t.closest("input, select, textarea").ok().flatten().is_some());
    if typing {
        return None;
    }
    e.current_target()?.dyn_into().ok()
}

/// Whether the event came from the three grey lines of a row.
fn on_grip(e: &web_sys::PointerEvent) -> bool {
    use wasm_bindgen::JsCast;
    e.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .is_some_and(|t| t.closest(".grip").ok().flatten().is_some())
}

// The screen can be one edit behind the draft, so a move names the rows above its place, not an index.

/// Puts `id` among the siblings in `parent`, after the nearest row of `above` (on screen, top to bottom)
/// that is in that list, else first. Renumbers the ones that moved.
fn place(d: &mut Value, t: &[Value], id: &str, parent_id: Option<String>, above: &[String]) {
    let t = &edited(t, d);
    // A temporary channel never moves (the server drops such a move too).
    let Some(n) = find(t, id).filter(|n| n["temp"].is_null()) else {
        return;
    };
    let cat = is_cat(n);
    let mut list = siblings(t, parent_id.as_deref(), cat);
    list.retain(|x| x != id);
    let at = above.iter().rev().find_map(|a| list.iter().position(|x| x == a));
    list.insert(at.map_or(0, |i| i + 1), id.to_string());
    list.sort_by_key(|x| find(t, x).is_some_and(is_voice));
    if !cat && parent(t, n) != parent_id {
        item(d, id)["parent"] = json!(parent_id);
    }
    for (i, x) in list.iter().enumerate() {
        if find(t, x).and_then(|n| n["position"].as_i64()) != Some(i as i64) {
            item(d, x)["position"] = json!(i);
        }
    }
}

/// The rows above the place of `id` after one press of Move up or Move down in its list.
fn stepped(list: &[String], id: &str, down: bool) -> Vec<String> {
    let at = list.iter().position(|x| x == id).unwrap_or(0);
    let rest: Vec<String> = list.iter().filter(|x| *x != id).cloned().collect();
    let n = if down { at + 1 } else { at.saturating_sub(1) };
    rest[..n.min(rest.len())].to_vec()
}

/// Where a row dropped between two rows of the tree goes. `from`, `prev` and `next` are places in the tree's order:
/// `prev` is the row right above the drop. A channel goes after `prev` in its category (first in it right after the
/// category's row, last in the category above when dropped under its last channel); a category goes before the
/// category of `next`, or last. The answer is its category and the rows above it there (for [`place`]).
/// None when it may not go there (a deleted category takes nothing).
fn landing_place(
    t: &[Value],
    from: usize,
    prev: Option<usize>,
    next: Option<usize>,
) -> Option<(Option<String>, Vec<String>)> {
    let d = t.get(from)?;
    let dragged = s(&d["id"]);
    if is_cat(d) {
        let above = t[..next.unwrap_or(t.len()).min(t.len())]
            .iter()
            .filter(|c| is_cat(c) && c["id"] != dragged.as_str())
            .map(|c| s(&c["id"]))
            .collect();
        return Some((None, above));
    }
    let p = prev.and_then(|p| t.get(p));
    let parent_id = p.and_then(|p| {
        if is_cat(p) {
            Some(s(&p["id"]))
        } else {
            parent(t, p)
        }
    });
    if parent_id.as_deref().is_some_and(|c| gone(t, c)) {
        return None;
    }
    let above = prev.map_or_else(Vec::new, |p| {
        t[..=p.min(t.len() - 1)]
            .iter()
            .filter(|r| {
                !is_cat(r)
                    && r["id"] != dragged.as_str()
                    && r["temp"].is_null()
                    && parent(t, r) == parent_id
            })
            .map(|r| s(&r["id"]))
            .collect()
    });
    Some((parent_id, above))
}

/// Applies an issue's fix to the draft: `{strip: target}` adds the target to the item's strip list,
/// `{access}` sets the item's access.
fn apply_fix(d: &mut Value, id: &str, fix: &Value) {
    let it = item(d, id);
    if let Some(r) = fix["strip"].as_str() {
        let mut cur = strs(&it["strip"]);
        if !cur.iter().any(|x| x == r) {
            cur.push(r.to_string());
        }
        it["strip"] = json!(cur);
    }
    if fix["access"].is_object() {
        it["access"] = fix["access"].clone();
    }
}

/// A key for a new draft item: `new-<n>`, one higher than any in the draft and not below the
/// server's `next` (keys a push already created are refused).
pub(crate) fn new_id(d: &Value) -> String {
    // Roles take keys from the same numbers.
    let n = ["items", "roles"]
        .iter()
        .flat_map(|m| d[*m].as_object().into_iter().flatten())
        .filter_map(|(k, _)| k.strip_prefix("new-")?.parse::<u64>().ok())
        .map(|n| n + 1)
        .chain(d["next"].as_u64())
        .max();
    format!("new-{}", n.unwrap_or(1).max(1))
}

/// The aria-label of the focused element inside `.cs-panel`, so it can be focused again after the
/// panel is rebuilt.
pub(crate) fn panel_focus() -> Option<String> {
    let a = web_sys::window()?.document()?.active_element()?;
    a.closest(".cs-panel").ok()??;
    a.get_attribute("aria-label")
}

/// Focuses the control labelled `label` inside `scope` once the rebuilt view is in (pitfalls/view-made-again-on-every-change.md).
pub(crate) fn refocus(scope: &'static str, label: String) {
    use wasm_bindgen::JsCast;
    request_animation_frame(move || {
        let Some(list) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.query_selector_all(&format!("{scope} [aria-label]")).ok())
        else {
            return;
        };
        for i in 0..list.length() {
            let el = list
                .item(i)
                .and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok());
            if let Some(el) =
                el.filter(|e| e.get_attribute("aria-label").as_deref() == Some(&label))
            {
                let _ = el.focus();
                return;
            }
        }
    });
}

fn summary(t: &[Value], n: u64) -> String {
    let parts: Vec<String> = [
        ("new", "new"),
        ("deleted", "deleted"),
        ("renamed", "renamed"),
        ("moved", "moved"),
    ]
    .iter()
    .filter_map(|(k, l)| {
        let c = t
            .iter()
            .filter(|x| x[*k] == true && (*k == "deleted" || x["deleted"] != true))
            .count();
        (c > 0).then(|| format!("{c} {l}"))
    })
    .collect();
    let more = if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    };
    format!("{n} change{}{more}", if n == 1 { "" } else { "s" })
}

/// How open a channel or category is, for the safe default after a move (plan 3.2a): higher is
/// more open. Uses the server's badge and access, so it matches what the row shows.
fn openness(n: &Value) -> u8 {
    let a = &n["access"];
    if n["tag"] == "Unverified" {
        3
    } else if a["limited"] != true {
        if n["tag"] == "Members read only" {
            4
        } else {
            5
        }
    } else if !strs(&a["roles"]).is_empty() {
        2
    } else if a["staff"] != false {
        1
    } else {
        0
    }
}

fn level_name(r: u8) -> &'static str {
    match r {
        5 => "Members see and write",
        4 => "Members read, staff write",
        3 => "Unverified",
        2 => "Some roles",
        1 => "Staff",
        _ => "Hidden from staff",
    }
}

/// The access levels (plan 3.2): key, what it means (the button's tip).
const LEVELS: [(&str, &str); 6] = [
    ("public", "Members see and write"),
    ("read", "Members read, staff write"),
    ("staff", "Only staff (the Moderators permit and above) see it"),
    ("admins", "Only Admins, Trusted Admins and the Owner role see it"),
    ("owner", "Only the Owner role sees it"),
    ("roles", "Only the roles you pick, plus staff"),
];

/// The Staff level's text while the Staff role is on.
const STAFF_WITH_ROLE: &str =
    "Only staff see it: the Moderators permit and above, and the Staff role";

/// "Verified members" while the server has a verified role, else "@everyone".
pub(crate) fn members_name(verified: bool) -> &'static str {
    if verified {
        "Verified members"
    } else {
        "@everyone"
    }
}

/// The name of a "Who can see it" answer.
pub(crate) fn see_name(k: &str, members: &'static str) -> &'static str {
    match k {
        "members" => members,
        "staff" => "Staff",
        "admins" => "Admins",
        "owner" => "Owner",
        _ => "Some roles",
    }
}

/// The "Who can see it" answers in order, for Channel Setup and the Edit in Discord Save. In a
/// category (`cat`: its answer, "" when not known yet) "Category: <its answer>" comes first and its
/// answer is not offered twice; "Some roles" stays (other roles).
pub(crate) fn see_answers(
    cat: Option<&str>,
    keys: &[&'static str],
    members: &'static str,
) -> Vec<(&'static str, String)> {
    let mut out = vec![];
    if let Some(c) = cat {
        let text = match c {
            "" => "Category".to_string(),
            k => format!("Category: {}", see_name(k, members)),
        };
        out.push(("category", text));
    }
    for &k in keys {
        if k == "roles" || cat != Some(k) {
            out.push((k, see_name(k, members).to_string()));
        }
    }
    out
}

/// The "Who can see it" answer of an access level.
fn see_of(level: &str) -> &'static str {
    match level {
        "public" | "read" => "members",
        "staff" => "staff",
        "admins" => "admins",
        "owner" => "owner",
        _ => "roles",
    }
}

/// The level a channel's access is at.
fn level_key(a: &Value) -> &'static str {
    match (a["limited"] == true, a["only"].as_str()) {
        (false, _) if a["read_only"] == true => "read",
        (false, _) => "public",
        (true, Some("owner")) => "owner",
        (true, Some("admins")) => "admins",
        (true, _) if !strs(&a["roles"]).is_empty() => "roles",
        _ => "staff",
    }
}

/// The draft access a level button sets.
fn level_access(k: &str) -> Value {
    match k {
        "public" => access(&[], true, false),
        "read" => json!({"roles": [], "staff": true, "limited": false, "read_only": true}),
        "admins" | "owner" => json!({"roles": [], "staff": true, "limited": true, "only": k}),
        _ => access(&[], true, true),
    }
}

/// The Advanced grid's Discord permissions, in the order shown: bit, short name, for voice.
const GRID: [(u64, &str, bool); 9] = [
    (1 << 10, "View", true),
    (1 << 11, "Send", true),
    (1 << 16, "History", false),
    (1 << 15, "Files", false),
    (1 << 14, "Links", false),
    (1 << 6, "Reactions", false),
    (1 << 18, "Emoji", false),
    (1 << 20, "Connect", true),
    (1 << 21, "Speak", true),
];

/// Create Public Threads and Create Private Threads: one switch.
const THREADS: u64 = (1 << 35) | (1 << 36);
/// The Advanced switches (Discord's names): bits, name, for voice. `LIMITS` in the push rules.
const LIMITS: [(u64, &str, bool); 6] = [
    (1 << 15, "Attach Files", false),
    (1 << 14, "Embed Links", false),
    (1 << 6, "Add Reactions", false),
    (1 << 18, "Use External Emojis", false),
    (THREADS, "Create Threads", false),
    (1 << 21, "Speak", true),
];

/// Neutral, then Allow, then Deny, then Neutral again.
fn cycle(allow: u64, deny: u64, bit: u64) -> (u64, u64) {
    if allow & bit != 0 {
        (allow & !bit, deny | bit)
    } else if deny & bit != 0 {
        (allow, deny & !bit)
    } else {
        (allow | bit, deny)
    }
}

/// The per-role part of "Advanced": each harmless Discord permission as Allow / Neutral / Deny.
/// Dangerous Discord permissions are not in it (plan question 4).
fn grid_view(
    n: &Value,
    kind: u64,
    sid: StoredValue<String>,
    added: RwSignal<Vec<String>>,
    press: impl Fn(String, String, u64) + Copy + 'static,
    dc: RwSignal<Value>,
    grid_roles: Vec<String>,
) -> impl IntoView {
    let voice = matches!(kind, 2 | 13);
    let cols: Vec<(u64, &str)> = GRID
        .iter()
        .filter(|(_, _, v)| *v || !voice)
        .filter(|(b, _, _)| voice || !matches!(*b, x if x == 1 << 20 || x == 1 << 21))
        .map(|(b, name, _)| (*b, *name))
        .collect();
    let mut rows: Vec<(String, u64, u64)> = n["grid"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r[0].as_str()?.to_string(), r[1].as_u64()?, r[2].as_u64()?)))
        .collect();
    let chan = sid.get_value();
    for k in added.get() {
        if let Some(r) = k.strip_prefix(&format!("{chan} ")) {
            if !rows.iter().any(|x| x.0 == r) {
                rows.push((r.to_string(), 0, 0));
            }
        }
    }
    let name_of = move |id: &str| {
        dc.with(|d| {
            d["roles"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["id"] == id))
                .and_then(|r| r["name"].as_str().map(String::from))
        })
        .unwrap_or_else(|| id.to_string())
    };
    let shown: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let add = RwSignal::new(String::new());
    let options: Vec<_> = dc
        .with(|d| arr(&d["roles"]))
        .into_iter()
        .filter(|r| grid_roles.contains(&s(&r["id"])) && !shown.contains(&s(&r["id"])))
        .map(|r| (s(&r["id"]), s(&r["name"])))
        .collect();
    let head = cols
        .iter()
        .map(|(_, c)| view! { <th scope="col">{*c}</th> })
        .collect_view();
    let body = rows
        .into_iter()
        .map(|(role, allow, deny)| {
            let rname = name_of(&role);
            let cells = cols
                .iter()
                .map(|&(bit, cname)| {
                    let (mark, state) = if allow & bit != 0 {
                        (crate::icons::icon("approve"), "allowed")
                    } else if deny & bit != 0 {
                        (crate::icons::icon("deny"), "denied")
                    } else {
                        ("–".into_any(), "neutral")
                    };
                    let (role, label) = (role.clone(), format!("{cname} for {rname}: {state}"));
                    view! { <td><button class="link cell" class:al=allow & bit != 0 class:de=deny & bit != 0 aria-label=label on:click=move |_| press(sid.get_value(), role.clone(), bit)>{mark}</button></td> }
                })
                .collect_view();
            view! { <tr><th scope="row">{rname}</th>{cells}</tr> }
        })
        .collect_view();
    view! {
        <p class="muted">"Each role's Discord permissions here. Click a cell to switch it between allow, deny and neutral (a dash). Dangerous Discord permissions are not here: Brim does those with permits."</p>
        <div class="gridwrap"><table class="data matrix"><thead><tr><th></th>{head}</tr></thead><tbody>{body}</tbody></table></div>
        <div class="row2">
            <crate::form::ListPick items=Signal::derive(move || options.clone()) get=add set=Callback::new(move |v| add.set(v)) none="Add a role" label="role to add to the grid" />
            <button class="ghost" aria-label="add the role to the grid" on:click=move |_| { let r = add.get_untracked(); if r.is_empty() { return } added.update(|a| a.push(format!("{} {r}", sid.get_value()))) }>"Add"</button>
        </div>
    }
}

/// A move into another category that waits for "Permissions after the move".
#[derive(Clone, PartialEq)]
struct MoveAsk {
    id: String,
    parent: Option<String>,
    /// The rows above its place there (see `place`).
    above: Vec<String>,
    /// How open the channel is now, and the new category.
    from: u8,
    to: u8,
    /// The feature whose channel it is: it keeps its own permissions.
    fixed: Option<String>,
}

impl MoveAsk {
    /// "Keep its own" is not offered when it would leave a more open channel in Staff or stricter.
    fn can_keep(&self) -> bool {
        self.fixed.is_some() || self.to > 1 || self.from <= self.to
    }
    /// The safe default: whichever is less open.
    fn keep_by_default(&self) -> bool {
        self.fixed.is_some() || (self.can_keep() && self.from <= self.to)
    }
}

/// The note on a temporary channel ("Ticket", "Form", "Temporary" or "Lockdown" in `temp`).
fn temp_note(kind: &str) -> &'static str {
    match kind {
        "Form" => "A channel Brim made for a form. It is temporary: Brim removes it when the form closes, so Layout Guard leaves it out and you cannot move, rename or delete it here.",
        "Temporary" => "A temporary voice channel. It goes away when it is empty, so Layout Guard leaves it out and you cannot move, rename or delete it here.",
        "Lockdown" => "The lockdown's channel. It is temporary: Brim deletes it when the lock ends, so Layout Guard leaves it out and you cannot move, rename or delete it here.",
        _ => "An open ticket's channel. It is temporary: it closes with its ticket, so Layout Guard leaves it out and you cannot move, rename or delete it here.",
    }
}

async fn api_post(path: String) -> Result<Value, String> {
    api("POST", &path, None).await
}

/// Counts the pushes that the Edit in Discord card started, so the page below reads again.
#[derive(Clone, Copy)]
pub struct Pushed(pub RwSignal<u32>);

#[component]
pub fn ChannelSetup(guild: String) -> impl IntoView {
    let data = RwSignal::new(Value::Null);
    let denied = RwSignal::new(false);
    let failed = RwSignal::new(false);
    let dc = RwSignal::new(Value::Null);
    let sel = RwSignal::new(None::<String>);
    // (id, true when the name is edited in the right panel rather than in the tree)
    let editing = RwSignal::new(None::<(String, bool)>);
    let kind_pick = NodeRef::<html::Select>::new();
    // Some(true): push stopped by issues; Some(false): confirm the push.
    let dialog = RwSignal::new(None::<bool>);
    let (msg, need) = (Msg::default(), step_up());
    let seq = StoredValue::new(0u32);
    // The draft as the server last gave it: a save sends it along, so the server merges what this
    // page changed with what another tab saved (`push::merge`).
    let base = StoredValue::new(Value::Null);
    let adopt = move |v: Value| {
        base.set_value(v["draft"].clone());
        data.set(v);
    };
    let g = StoredValue::new(guild);
    let path = move || format!("/api/guilds/{}/channel-setup", g.get_value());
    // One request at a time: two PUTs in flight could be stored in the wrong order. Edits made
    // meanwhile stay in the local draft, and the newest one is sent when the reply is back.
    let pending = RwSignal::new(false);
    let load = move || {
        if data.is_disposed() {
            return;
        }
        let (p, gid, n) = (path(), g.get_value(), seq.get_value());
        leptos::task::spawn_local(async move {
            let d = start(async move { api("GET", &format!("/api/guilds/{gid}/discord"), None).await });
            let r = api("GET", &p, None).await;
            let d = d.await;
            if data.is_disposed() {
                return;
            }
            // Before the page's own error, which is the one to show when both fail.
            match d {
                Ok(d) => dc.set(d),
                Err(e) => msg.err(format!("{}: {e}", crate::form::NAMES_FAILED)),
            }
            match r {
                // An edit made while this was read is newer: its own answer brings the page up to date.
                Ok(_) if seq.get_value() != n || pending.get_untracked() => {}
                Ok(v) => adopt(v),
                // A permit holder of Edit in Discord only: the card above the page is theirs.
                Err(e) if e.contains("insufficient dashboard access") => denied.set(true),
                Err(e) => {
                    failed.set(true);
                    msg.err(e)
                }
            }
        });
    };
    load();
    // The press of Push is on its way to the server.
    let pushing = RwSignal::new(false);
    let queued = StoredValue::new(false);
    let sender = StoredValue::new_local(None::<Box<dyn Fn(&'static str, bool)>>);
    let send = move |method: &'static str| sender.with_value(|f| f.as_ref().map(|f| f(method, false)));
    // The edits made while a save ran. Sent by the page, so a refusal shown just now stays (`api_quiet`).
    let send_rest = move || sender.with_value(|f| f.as_ref().map(|f| f("PUT", true)));
    let send_now = move |method: &'static str, rest: bool| {
        if pending.get_untracked() {
            queued.set_value(true);
            return;
        }
        pending.set(true);
        let n = seq.get_value() + 1;
        seq.set_value(n);
        let sent = data.with_untracked(|v| v["draft"].clone());
        let body = (method == "PUT").then(|| {
            let b = base.get_value();
            if b.is_null() {
                json!({"draft": sent.clone()})
            } else {
                json!({"draft": sent.clone(), "base": b})
            }
        });
        let version = data.with_untracked(|v| v["version"].as_str().map(str::to_string));
        let mut p = path();
        // A discard names the version the page showed: another tab's draft is not dropped.
        if let (Some(v), "DELETE") = (version, method) {
            p = format!("{p}?version={}", js_sys::encode_uri_component(&v));
        }
        let sent_then = sent.clone();
        run_act(
            async move {
                let r = if rest {
                    crate::common::api_quiet(method, &p, body).await
                } else {
                    api(method, &p, body).await
                };
                pending.set(false);
                // The refused edit is already in the local draft: show the server's draft again,
                // with the edits made while it was on its way (the local draft less what was sent).
                if r.is_err() {
                    queued.set_value(false);
                    let get = p.split('?').next().unwrap_or_default().to_string();
                    if let Ok(mut v) = api("GET", &get, None).await {
                        if seq.try_get_value() == Some(n) {
                            let local = data.with_untracked(|d| d["draft"].clone());
                            let later = crate::draft_merge::merge(
                                Some(&v["draft"]),
                                Some(&sent_then),
                                Some(&local),
                            );
                            let keep = method == "PUT"
                                && later.as_ref().is_some_and(|l| *l != v["draft"]);
                            base.set_value(v["draft"].clone());
                            if let (true, Some(l)) = (keep, later) {
                                v["draft"] = l;
                                data.set(v);
                                send_rest();
                            } else {
                                data.set(v);
                            }
                        }
                    }
                }
                r
            },
            msg,
            need,
            move |mut v| {
                if seq.get_value() != n {
                    return;
                }
                let again = queued.get_value() && method == "PUT";
                queued.set_value(false);
                base.set_value(v["draft"].clone());
                if let Some(t) = v["notice"].as_str() {
                    msg.ok(t.to_string());
                }
                let local = data.with_untracked(|d| d["draft"].clone());
                if again && local != sent {
                    // What the server merged in stays: only the edits made since go on top.
                    let sent_draft = sent.clone();
                    v["draft"] = crate::draft_merge::merge(Some(&v["draft"]), Some(&sent_draft), Some(&local))
                        .unwrap_or(local);
                    data.set(v);
                    send_rest();
                } else {
                    data.set(v);
                }
            },
        );
    };
    sender.set_value(Some(Box::new(send_now)));
    let edit = move |f: &dyn Fn(&mut Value, &[Value])| {
        // Before the draft is loaded an edit would replace the stored one.
        if data.with_untracked(Value::is_null) {
            return;
        }
        let (mut d, t) = data.with_untracked(|v| (v["draft"].clone(), arr(&v["tree"])));
        f(&mut d, &t);
        // The next edit builds on this one before the reply is back.
        data.update_untracked(|v| v["draft"] = d);
        send("PUT");
    };
    let tree = Memo::new(move |_| arr(&data.get()["tree"]));
    // Channels | Roles | Server (plan 3.1); one draft and one Push for all three.
    let tab = RwSignal::new("channels");
    let changes = move || data.with(|v| v["changes"].as_u64().unwrap_or(0));

    let rename = move |id: String, name: String| {
        if editing.get_untracked().is_none_or(|(e, _)| e != id) {
            return;
        }
        editing.set(None);
        let name = name.trim().to_string();
        if name.is_empty()
            || find(&tree.get_untracked(), &id).is_some_and(|n| n["name"] == name.as_str())
        {
            return;
        }
        edit(&move |d: &mut Value, _: &[Value]| item(d, &id)["name"] = json!(name));
    };
    let set_delete = move |id: String, on: bool| {
        edit(&move |d: &mut Value, _: &[Value]| item(d, &id)["delete"] = json!(on))
    };
    let set_access = move |id: String, a: Value| {
        edit(&move |d: &mut Value, _: &[Value]| put_access(d, &id, a.clone()))
    };
    let set_limit = move |id: String, bit: u64, on: bool| {
        edit(&move |d: &mut Value, t: &[Value]| switch_limit(d, t, &id, bit, on))
    };
    let press = move |id: String, role: String, bit: u64| {
        edit(&move |d: &mut Value, t: &[Value]| press_cell(d, t, &id, &role, bit))
    };
    let add_role = move |id: String, r: String| {
        edit(&move |d: &mut Value, t: &[Value]| {
            change_roles(d, t, &id, |roles, _| {
                if !roles.contains(&r) {
                    roles.push(r.clone());
                }
            })
        })
    };
    let remove_role = move |id: String, r: String| {
        edit(&move |d: &mut Value, t: &[Value]| {
            change_roles(d, t, &id, |roles, _| roles.retain(|x| *x != r))
        })
    };
    let set_staff = move |id: String, on: bool| {
        edit(&move |d: &mut Value, t: &[Value]| change_roles(d, t, &id, |_, staff| *staff = on))
    };
    // "Some roles" picked with no role yet, and the Advanced grid folded open: kept per page.
    let roles_mode = RwSignal::new(None::<String>);
    let adv_open = RwSignal::new(false);
    // Roles added to the grid with nothing set yet: "channel role" keys, so they show as a row.
    let grid_added = RwSignal::new(Vec::<String>::new());
    let reset = move |id: String| {
        edit(&move |d: &mut Value, _: &[Value]| {
            let it = item(d, &id);
            it["reset"] = json!(true);
            if let Some(o) = it.as_object_mut() {
                o.remove("access");
                o.remove("limits");
            }
        })
    };
    let move_to = move |id: String, parent_id: Option<String>, above: Vec<String>| {
        edit(&move |d: &mut Value, t: &[Value]| place(d, t, &id, parent_id.clone(), &above))
    };
    // Into another category: ask what happens to the permissions unless both levels are the same.
    let moving = RwSignal::new(None::<MoveAsk>);
    let ask_move = move |id: String, parent_id: Option<String>, above: Vec<String>| {
        let t = tree.get_untracked();
        let Some(n) = find(&t, &id) else { return };
        let cat = parent_id.as_deref().and_then(|p| find(&t, p));
        // A new channel always takes its category's permissions: nothing to ask.
        let (Some(c), false, false) = (cat, is_cat(n), n["new"] == true) else {
            return move_to(id, parent_id, above);
        };
        if parent(&t, n) == parent_id {
            return move_to(id, parent_id, above);
        }
        let m = MoveAsk {
            id: id.clone(),
            parent: parent_id.clone(),
            above: above.clone(),
            from: openness(n),
            to: openness(c),
            fixed: n["fixed"].as_str().map(String::from),
        };
        // The same level (and, for some roles, the same roles): the move just happens, and an
        // earlier "Keep its own" no longer holds, so it follows the category it is now in.
        let roles = |v: &Value| {
            let mut r = strs(&v["access"]["roles"]);
            r.sort();
            r
        };
        if m.fixed.is_none() && m.from == m.to && (m.from != 2 || roles(n) == roles(c)) {
            return edit(&move |d: &mut Value, t: &[Value]| {
                place(d, t, &id, parent_id.clone(), &above);
                if let Some(o) = item(d, &id).as_object_mut() {
                    o.remove("keep");
                }
            });
        }
        moving.set(Some(m));
    };
    let finish_move = move |keep: bool| {
        let Some(m) = moving.get_untracked() else {
            return;
        };
        moving.set(None);
        edit(&move |d: &mut Value, t: &[Value]| {
            place(d, t, &m.id, m.parent.clone(), &m.above);
            let it = item(d, &m.id);
            it["keep"] = json!(keep);
            it["reset"] = json!(!keep);
            if !keep {
                if let Some(o) = it.as_object_mut() {
                    o.remove("access");
                }
            }
        })
    };
    let create = move |kind: u8| {
        if data.with_untracked(Value::is_null) {
            return;
        }
        let t = data.with_untracked(|v| edited(&tree.get_untracked(), &v["draft"]));
        let id = data.with_untracked(|v| new_id(&v["draft"]));
        let parent_id = (kind != 4)
            .then(|| {
                sel.get_untracked().and_then(|x| {
                    find(&t, &x).and_then(|n| {
                        if is_cat(n) {
                            Some(x.clone())
                        } else {
                            parent(&t, n)
                        }
                    })
                })
            })
            .flatten()
            .filter(|p| !gone(&t, p));
        let name = match kind {
            4 => "New Category",
            2 => "New Voice",
            5 => "new-announcements",
            _ => "new-channel",
        };
        let at = siblings(&t, parent_id.as_deref(), kind == 4).len();
        {
            let id = id.clone();
            edit(&move |d: &mut Value, _: &[Value]| {
                let it = item(d, &id);
                it["kind"] = json!(kind);
                it["name"] = json!(name);
                it["parent"] = json!(parent_id);
                it["position"] = json!(at);
            });
        }
        sel.set(Some(id.clone()));
        editing.set(Some((id, true)));
    };
    let role_of = move |id: &str| {
        dc.with(|d| {
            d["roles"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["id"] == id).cloned())
        })
        .unwrap_or(Value::Null)
    };
    let role_style = |r: &Value| {
        r["color"]
            .as_u64()
            .filter(|c| *c > 0)
            .map(|c| format!("--rc:#{c:06x}"))
    };
    // The server picks the badge (owner decision 2026-11-18): none for a members' channel.
    let chips = move |n: &Value| {
        let roles = strs(&n["tag_roles"]);
        if roles.is_empty() {
            return n["tag"]
                .as_str()
                .map(|t| view! { <span class="mini">{t.to_string()}</span> })
                .into_any();
        }
        roles.iter().map(|id| { let r = role_of(id); view! { <span class="mini r" style=role_style(&r)>{r["name"].as_str().unwrap_or(id).to_string()}</span> } }).collect_view().into_any()
    };
    let name_input = move |id: String, cur: String| {
        let r = NodeRef::<html::Input>::new();
        // The value is set here too: the effect can run before `prop:value` is applied, and then there is nothing to select.
        let v = cur.clone();
        Effect::new(move || {
            if let Some(i) = r.get() {
                i.set_value(&v);
                let _ = i.focus();
                i.select();
            }
        });
        let id2 = id.clone();
        view! { <input class="nm" node_ref=r aria-label="name" maxlength="100" prop:value=cur on:click=|e| e.stop_propagation()
        on:keydown=move |e| { if crate::common::is_enter(&e) { rename(id.clone(), event_target_value(&e)) } else if e.key() == "Escape" { editing.set(None) } }
        on:blur=move |e| rename(id2.clone(), event_target_value(&e)) /> }
    };
    let acts = move |id: String, deleted: bool, panel: bool| {
        if deleted {
            return view! { <button class="link ib" title="Undo delete" aria-label="undo delete" on:click=move |_| set_delete(id.clone(), false)>{icon("restore")}</button> }.into_any();
        }
        let id2 = id.clone();
        view! {
            <button class="link ib" title="Rename" aria-label="rename" on:click=move |_| editing.set(Some((id.clone(), panel)))>{icon("edit")}</button>
            <button class="link ib" title="Delete" aria-label="delete" on:click=move |_| set_delete(id2.clone(), true)>{icon("trash")}</button>
        }
        .into_any()
    };

    // A drop between two rows: the places are the rows' places in the tree.
    let sorter = Sorter::new(Callback::new(move |l: crate::sortplan::Landing| {
        if let Some((p, above)) = landing_place(&tree.get_untracked(), l.from, l.prev, l.next) {
            if let Some(d) = tree.get_untracked().get(l.from).map(|n| s(&n["id"])) {
                ask_move(d, p, above)
            }
        }
    }));

    // `up`: the menu opens upwards, so on the last rows it is not cut off by the page end or the push bar.
    // `place`: the row's place in the tree; `block`: for a category, how many rows follow it in the tree.
    let row = move |n: Value,
                    up: bool,
                    place: usize,
                    block: Option<usize>,
                    cats: &HashMap<&str, bool>,
                    lists: &HashMap<(Option<&str>, bool), Vec<String>>,
                    opts: Arc<Vec<(String, String)>>| {
        let id = s(&n["id"]);
        let (cat, deleted) = (is_cat(&n), n["deleted"] == true);
        let ed = editing.get().is_some_and(|(e, p)| e == id && !p);
        let issues = arr(&n["issues"]);
        let risk = issues
            .iter()
            .map(|i| s(&i["title"]))
            .collect::<Vec<_>>()
            .join(" ");
        let (i1, i5, i6) = (id.clone(), id.clone(), id.clone());
        // Order inside its list, for Alt+Up / Alt+Down and the ⋮ menu.
        let under = n["parent"].as_str().filter(|p| cats.contains_key(p));
        let pv = under.filter(|_| !cat).map(String::from);
        let list: &[String] = lists.get(&(pv.as_deref(), cat)).map_or(&[], Vec::as_slice);
        let at = list.iter().position(|x| *x == id).unwrap_or(0);
        let last = list.len().saturating_sub(1);
        let (k1, pv2) = (id.clone(), pv.clone());
        let row_label = label(&n);
        let rl = StoredValue::new(row_label.clone());
        let temp = n["temp"].as_str().map(String::from);
        let ticket = temp.is_some();
        let step = move |id: String, p: Option<String>, down: bool| {
            if !ticket && ((down && at < last) || (!down && at > 0)) {
                let list = siblings(&tree.get_untracked(), p.as_deref(), cat);
                let above = stepped(&list, &id, down);
                move_to(id, p, above);
                // The tree is rebuilt: the moved row gets the focus back, for the next Alt+Arrow.
                refocus(".cs-grid", rl.get_value());
            }
        };
        let drag_ok = !ed && !ticket;
        let gone = |c: &str| cats.get(c) == Some(&true);
        let nodrop = ticket || deleted || under.is_some_and(gone) || gone(&id);
        let child = !cat && under.is_some();
        let menu = (!deleted && !ticket).then(|| {
            let (m1, m2, m3, m4, m5) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
            let (p1, p2) = (pv.clone(), pv.clone());
            let close = |e: &leptos::ev::MouseEvent| {
                if let Some(d) = event_target::<web_sys::Element>(e).closest("details").ok().flatten() {
                    let _ = d.remove_attribute("open");
                }
            };
            view! { <details class="rowmenu" class:up=up on:click=|e| e.stop_propagation() on:touchstart=|e| e.stop_propagation()
                on:keydown=|e| { e.stop_propagation(); if e.key() == "Escape" { if let Some(d) = event_target::<web_sys::Element>(&e).closest("details").ok().flatten() { let _ = d.remove_attribute("open"); } } }><summary class="link" title="More" aria-label="more actions">{crate::common::MENU_DOTS}</summary><div>
                // Rename and Delete live here and not as row buttons: a row holds nothing hidden, so its badges stand next to this menu.
                <button on:click=move |e| { close(&e); editing.set(Some((m4.clone(), false))) }>"Rename"</button>
                <button disabled={at == 0} on:click=move |e| { close(&e); step(m1.clone(), p1.clone(), false) }>"Move up"</button>
                <button disabled={at >= last} on:click=move |e| { close(&e); step(m2.clone(), p2.clone(), true) }>"Move down"</button>
                // A picker in the menu itself: focusing the panel's picker from here did nothing on iOS
                // (no focus outside a tap) and the panel sits under the whole list on a phone.
                {(!cat).then(|| {
                    let cur = pv.clone().unwrap_or_default();
                    view! { <label class="mv">"Move to category"<crate::form::ListPick items=Signal::derive(move || opts.to_vec()) get=Signal::derive(move || cur.clone()) none="No category" label="move to category"
                        set=Callback::new(move |v: String| {
                            // A cancelled move does not rebuild the row, so the box shows the current category again; a done one does.
                            if v == pv.clone().unwrap_or_default() { return }
                            let np = (!v.is_empty()).then_some(v);
                            let above = siblings(&tree.get_untracked(), np.as_deref(), false);
                            ask_move(m3.clone(), np, above)
                        }) /></label> }
                })}
                <button on:click=move |e| { close(&e); set_delete(m5.clone(), true) }>"Delete"</button>
            </div></details> }
        });
        let name = if ed {
            name_input(id.clone(), s(&n["name"])).into_any()
        } else {
            view! { <button class="link nm">{s(&n["name"])}</button> }.into_any()
        };
        view! {
            <div class="tr" class:cat=cat class:child=child class:sel=move || sel.get().as_deref() == Some(i6.as_str()) class:del=deleted class:risk={!issues.is_empty()}
                data-key=id.clone() data-i=place.to_string() data-b=block.map(|b| b.to_string()) data-nodrop=nodrop.then_some("")
                on:click=move |_| sel.set(Some(i1.clone()))
                on:pointerdown=move |e| { if drag_ok { if let Some(r) = row_start(&e) { sorter.down(&e, &r, 6) } } }
                on:pointermove=move |e| { if drag_ok && !on_grip(&e) { sorter.moved(&e) } }
                on:pointerup=move |e| { if drag_ok && !on_grip(&e) { sorter.up() } }
                on:pointercancel=move |e| { if drag_ok && !on_grip(&e) { sorter.cancel() } }
                tabindex="0" aria-label=row_label
                on:keydown=move |e| {
                    let typing = event_target::<web_sys::Element>(&e).tag_name() == "INPUT";
                    if !typing && e.alt_key() && (e.key() == "ArrowUp" || e.key() == "ArrowDown") { e.prevent_default(); step(k1.clone(), pv2.clone(), e.key() == "ArrowDown") }
                }>
                {if drag_ok { view! { <Grip sorter /> }.into_any() } else { view! { <span class="h" style:visibility="hidden">{icon("menu")}</span> }.into_any() }}
                {icon(kind_icon(n["kind"].as_u64().unwrap_or(0)))}
                // The name and its badges: one line on a wide screen; on a phone the badges wrap under the name, and the menu stays at the side.
                <span class="nmline"><span class="nmw">{name}
                // A row the running push sends shows "Pushing" in place of "New", so the name keeps its room.
                {let (k, new) = (id.clone(), n["new"] == true); move || match data.with(|d| crate::pushbar::sending(&d["push"], "items", &k)) {
                    true => Some(view! { <span class="chip">"Pushing"</span> }.into_any()),
                    false => new.then(|| view! { <span class="chip blue">"New"</span> }.into_any()),
                }}
                {(n["exception"] == true).then(|| view! { <span class="exc"><Tip text="Has its own settings. Category changes do not change it.".to_string() /></span> })}
                {(!issues.is_empty()).then(|| view! { <span class="risk-i"><Tip icon="warning" text=risk /></span> })}</span>
                <span class="sp"></span>
                {temp.map(|k| view! { <span class="mini" title=temp_note(&k)>{k.clone()}</span> })}
                {chips(&n)}</span>
                // A deleted row keeps its Undo button in sight.
                {deleted.then(|| view! { <span class="acts">{acts(i5, true, false)}</span> })}
                {menu}
            </div>
        }
    };

    let rows = move || {
        let t = tree.get();
        let len = t.len();
        // A category carries the rows after it, up to the next category.
        let blocks: Vec<Option<usize>> = (0..len)
            .map(|i| is_cat(&t[i]).then(|| t[i + 1..].iter().take_while(|x| !is_cat(x)).count()))
            .collect();
        // What every row asks of the whole tree, made once.
        let (cats, lists) = (categories(&t), lists(&t));
        let opts: Arc<Vec<(String, String)>> = Arc::new(
            t.iter()
                .filter(|c| is_cat(c) && c["deleted"] != true)
                .map(|c| (s(&c["id"]), s(&c["name"])))
                .collect(),
        );
        t.iter()
            .enumerate()
            .map(|(i, n)| row(n.clone(), len > 4 && i + 3 >= len, i, blocks[i], &cats, &lists, opts.clone()).into_any())
            .collect_view()
    };

    let panel = move || {
        // Every reply rebuilds the panel; the control that was used gets the focus back.
        let had = panel_focus();
        let t = tree.get();
        let Some(n) = sel.get().and_then(|id| find(&t, &id).cloned()) else {
            return view! { <div class="card cs-panel"><p class="muted">"Pick a channel or category to see who can see it."</p></div> }.into_any();
        };
        let id = s(&n["id"]);
        let (cat, deleted, kind) = (
            is_cat(&n),
            n["deleted"] == true,
            n["kind"].as_u64().unwrap_or(0),
        );
        let ed = editing.get().is_some_and(|(e, p)| e == id && p);
        // The name box focuses itself.
        if let Some(l) = had.filter(|_| !ed) {
            refocus(".cs-panel", l);
        }
        let title = if ed {
            name_input(id.clone(), s(&n["name"])).into_any()
        } else {
            view! { <h2>{s(&n["name"])}</h2> }.into_any()
        };
        let temp = n["temp"].as_str().map(temp_note);
        let ticket = temp.is_some();
        let head = view! { <div class="ttl">{title}<span class="muted">{kind_name(kind)}</span><span class="sp"></span><span class="acts">{(!ticket).then(|| acts(id.clone(), deleted, true))}</span></div> };
        if deleted {
            return view! { <div class="card cs-panel">{head}<p class="muted">"Deleted when you push. Undo keeps it."</p></div> }.into_any();
        }
        let acc = n["access"].clone();
        let picked = strs(&acc["roles"]);
        let staff = acc["staff"].as_bool().unwrap_or(true);
        let (can, pickable) = data.with(|v| {
            (
                v["can_unstaff"].as_bool().unwrap_or(false),
                strs(&v["pickable_roles"]),
            )
        });
        let p = parent(&t, &n);
        let sid = StoredValue::new(id.clone());
        let role_pick = RwSignal::new(String::new());
        let role_chips = picked.iter().map(|r| {
            let (role, r2) = (role_of(r), r.clone());
            let name = role["name"].as_str().unwrap_or(r).to_string();
            view! { <span class="mini r big" style=role_style(&role)>{name.clone()}" "<crate::common::CloseButton label={format!("remove {name}")} on:click=move |_| remove_role(sid.get_value(), r2.clone()) /></span> }
        }).collect_view();
        let options: Vec<_> = dc
            .with(|d| arr(&d["roles"]))
            .into_iter()
            .filter(|r| pickable.contains(&s(&r["id"])) && !picked.contains(&s(&r["id"])))
            .map(|r| (s(&r["id"]), s(&r["name"])))
            .collect();
        let none_left = options.is_empty();
        let note = (n["tag"] == "Unverified").then(|| view! { <p class="line muted">"Only members who have not verified yet see it."</p> });
        let follow = if cat {
            t.iter().filter(|c| c["exception"] == true && c["fixed"].is_null() && parent(&t, c).as_deref() == Some(id.as_str())).map(|c| {
                let cid = s(&c["id"]);
                view! { <p class="line"><span class="exc">{icon("info")}</span>{format!("{} has its own settings. ", label(c))}<button class="link info" on:click=move |_| reset(cid.clone())>"Reset to category"</button></p> }
            }).collect_view().into_any()
        } else if p.is_none() {
            ().into_any()
        } else if let Some(f) = n["fixed"].as_str() {
            view! { <p class="line muted">{format!("Keeps its own permissions: {f} needs it.")}</p> }.into_any()
        } else if n["exception"] == true {
            view! { <p class="line"><span class="exc">{icon("info")}</span>"Has its own settings. Category changes do not change it. "<button class="link info" on:click=move |_| reset(sid.get_value())>"Reset to category"</button></p> }.into_any()
        } else {
            ().into_any()
        };
        // The level list (plan 3.2): one control instead of Everyone / Only these roles.
        let key = level_key(&acc);
        let show_roles = key == "roles" || roles_mode.get().as_deref() == Some(id.as_str());
        let tiers = data.with(|v| v["tiers"].clone());
        let unverified = n["tag"] == "Unverified";
        let staff_role = data.with(|v| v["staff_role"] == true);
        // "Who can see it" and "Who can write", as the Edit in Discord Save asks them.
        let members = members_name(data.with(|v| v["verified"] == true));
        let in_cat = !cat && p.is_some() && n["fixed"].is_null();
        let follows = in_cat && n["exception"] != true;
        let cat_acc = p.as_deref().and_then(|c| find(&t, c)).map(|c| c["access"].clone()).unwrap_or(Value::Null);
        let cat_see = see_of(level_key(&cat_acc));
        let own_see = see_of(key);
        // Seen by the same members as its category (not "Some roles"): "Category: <its answer>", also
        // when who can write differs. An answer is never shown twice.
        let same = in_cat && own_see == cat_see && own_see != "roles";
        let see_now = match () {
            _ if show_roles => "roles",
            _ if follows || same => "category",
            _ => own_see,
        };
        let levels = (!unverified).then(|| {
            let keys: Vec<&'static str> = ["members", "staff", "admins", "owner", "roles"]
                .into_iter()
                .filter(|k| match *k {
                    "admins" => tiers["admins"] == true,
                    "owner" => tiers["owner"] == true,
                    _ => true,
                })
                .collect();
            let roles = picked.clone();
            let opts: Vec<_> = see_answers(in_cat.then_some(cat_see), &keys, members).into_iter().map(|(k, text)| {
                let on = k == see_now;
                // Admins only and Owner only hide it from part of staff: owner or extra owner only.
                let locked = !can && matches!(k, "admins" | "owner") && !on;
                let tip = match k {
                    _ if locked => "Only the owner or an extra owner can hide a channel from staff.",
                    "category" => "It takes its category's permissions",
                    "staff" if staff_role => STAFF_WITH_ROLE,
                    k => LEVELS.iter().find(|(l, _)| *l == if k == "members" { "public" } else { k }).map_or("", |(_, t)| *t),
                };
                let roles = roles.clone();
                let aria = format!("can see: {text}");
                view! { <button class="ghost" class:on=on aria-label=aria aria-pressed=on.to_string() title=tip disabled=locked on:click=move |_| {
                    if on { return }
                    let id = sid.get_value();
                    roles_mode.set((k == "roles").then(|| id.clone()));
                    match k {
                        "category" => reset(id),
                        "roles" if !roles.is_empty() => {}
                        "members" => set_access(id, level_access("public")),
                        k => set_access(id, level_access(k)),
                    }
                }>{text}</button> }
            }).collect();
            view! { <div class="seg lv" role="group" aria-label="who can see it">{opts}</div> }
        });
        // Members who see it: who can write. A limited channel: everyone who sees it writes.
        let open_to_members = !show_roles && matches!(see_now, "members" | "category") && (if see_now == "category" { cat_see } else { own_see }) == "members";
        let read_only = acc["read_only"] == true;
        let write = (!unverified).then(|| if open_to_members {
            let pick = move |on: bool, text: &'static str, level: &'static str| view! {
                <button class="ghost" class:on=on aria-label=format!("can write: {text}") aria-pressed=on.to_string() on:click=move |_| if !on { set_access(sid.get_value(), level_access(level)) }>{text}</button>
            };
            view! {
                <div class="lbl">"Who can write"</div>
                <div class="seg lv" role="group" aria-label="who can write">{pick(!read_only, members, "public")}{pick(read_only, "Staff only", "read")}</div>
            }.into_any()
        } else {
            view! { <p class="line muted">"Everyone who can see it can write."</p> }.into_any()
        });
        // The Advanced switches: what members may do here, on by default as in Discord.
        let limits = n["limits"].as_u64().unwrap_or(0);
        let locked = data.with(|v| v["locked"] == true);
        let switches = LIMITS
            .iter()
            // A category gives them to text and voice channels alike.
            .filter(|(_, _, v)| cat || *v == matches!(kind, 2 | 13))
            // Members who cannot write cannot attach, embed or start threads either (Discord needs
            // Send Messages for those); reactions and external emojis in reactions stay theirs.
            .filter(|(b, _, _)| !(read_only && [1 << 15, 1 << 14, THREADS].contains(b)))
            .map(|&(bit, name, _)| {
                let off = limits & bit == bit;
                view! { <div class="row tog"><label for=format!("adv-{bit}")>{name}</label>
                    <input id=format!("adv-{bit}") type="checkbox" class="sw" role="switch" aria-label=name prop:checked=!off disabled=locked
                        on:change=move |e| set_limit(sid.get_value(), bit, event_target_checked(&e)) /></div> }
            })
            .collect_view();
        let switches = view! {
            <p class="muted">"What members can do here. All are on by default, as in Discord. Turn one off to stop it in this channel. Staff keep it."</p>
            {locked.then(|| view! { <p class="line muted">"A lock is on. Change these after it ends."</p> })}
            <div class="advsw">{switches}</div>
            <div class="lbl">"Per role"</div>
        }
        .into_any();
        let grid_roles = data.with(|v| strs(&v["grid_roles"]));
        let grid = grid_view(
            &n,
            kind,
            sid,
            grid_added,
            press,
            dc,
            grid_roles,
        );
        let staff_tip = match (can, staff_role) {
            (true, false) => "Staff are the roles of the Moderators permit and every permit above it. Turn this off to hide it from them too.",
            (true, true) => "Staff are the roles of the Moderators permit and every permit above it and the Staff role. Turn this off to hide it from them too.",
            (false, false) => "Staff are the roles of the Moderators permit and every permit above it. Only the owner or an extra owner can hide a channel from staff.",
            (false, true) => "Staff are the roles of the Moderators permit and every permit above it and the Staff role. Only the owner or an extra owner can hide a channel from staff.",
        };
        view! { <div class="card cs-panel">
            {head}
            <div class="lbl">"Who can see it"</div>
            {levels}
            {note}
            {show_roles.then(|| view! {
                <div class="chips">{role_chips}
                    // One control in two parts: pick, then Add. Not on change (see the channel kind pick).
                    {none_left.then(|| view! { <span class="muted">"No other roles to add. Staff, member, bot and quarantine roles are set elsewhere."</span> })}
                    <span hidden=none_left><crate::form::ListPick items=Signal::derive(move || options.clone()) get=role_pick set=Callback::new(move |v| role_pick.set(v)) none="Choose a role to add" label="role to add" /></span>
                    <button class="ghost" aria-label="add the chosen role" hidden=none_left on:click=move |_| { let r = role_pick.get_untracked(); if r.is_empty() { return } add_role(sid.get_value(), r) }>"Add"</button>
                </div>
                <div class="row tog">
                    <label for="cs-staff">"Staff can see it"<Tip text=staff_tip.to_string() /></label>
                    <input id="cs-staff" type="checkbox" class="sw" role="switch" aria-label="staff can see it" prop:checked=staff disabled={ !can } title=(!can).then_some("Only the owner or an extra owner can change this")
                        on:change=move |e| set_staff(sid.get_value(), event_target_checked(&e)) />
                </div>
            })}
            {write}
            {follow}
            <details class="adv" prop:open=move || adv_open.get() on:toggle=move |e| adv_open.set(event_target::<web_sys::HtmlElement>(&e).has_attribute("open"))>
                <summary>"Advanced"<crate::common::FoldArrow /></summary>
                {switches}
                {grid}
            </details>
            {temp.map(|t| view! { <p class="line muted">{t}</p> })}
        </div> }.into_any()
    };

    let fix = move || {
        let issues = data.with_untracked(|v| arr(&v["issues"]));
        dialog.set(None);
        edit(&move |d: &mut Value, _: &[Value]| {
            for i in &issues {
                apply_fix(d, &s(&i["channel"]), &i["fix"]);
            }
        });
    };
    let layout_tick = RwSignal::new(0u32);
    // The page reads the server's answer again, unless an edit is on its way: that edit is newer.
    // A page left open while a push ended (or while someone else edited) would otherwise send its old
    // draft back with the next edit, for example an icon that was sent already (PITFALLS.md).
    // Coming back to the window fires two events: one read for both.
    let reading = StoredValue::new(false);
    let refresh = move || {
        if data.is_disposed() || pending.get_untracked() || reading.get_value() {
            return;
        }
        reading.set_value(true);
        let (p, n) = (path(), seq.get_value());
        leptos::task::spawn_local(async move {
            let r = api("GET", &p, None).await;
            let _ = reading.try_set_value(false);
            if data.is_disposed() || seq.get_value() != n || pending.get_untracked() {
                return;
            }
            let Ok(v) = r else { return };
            let before = data.with_untracked(|d| d["push"].clone());
            let (was, now) = (crate::pushbar::active(&before), crate::pushbar::active(&v["push"]));
            adopt(v.clone());
            // Layout Guard hides its list while a push runs.
            if was != now {
                layout_tick.update(|n| *n += 1);
            }
            if was && !now {
                load();
                if v["push"]["phase"] == "done" {
                    let n = before["total"].as_u64().unwrap_or(0);
                    msg.ok(format!("Pushed {n} change{}.", if n == 1 { "" } else { "s" }));
                }
            }
        });
    };
    // replay: the push of Channel Setup
    let poll = set_interval_with_handle(
        move || {
            if !data.is_disposed() && data.with_untracked(|v| crate::pushbar::active(&v["push"])) {
                refresh()
            }
        },
        std::time::Duration::from_secs(2),
    );
    on_cleanup(move || {
        if let Ok(h) = poll {
            h.clear()
        }
    });
    let pushed = expect_context::<Pushed>().0;
    Effect::new(move |seen: Option<u32>| {
        let n = pushed.get();
        if seen.is_some_and(|s| s != n) {
            refresh();
            // A Save with no Discord steps starts no push, and Layout Guard has a new layout to compare.
            layout_tick.update(|n| *n += 1);
        }
        n
    });
    // Back to the page after some time away: it may have missed a push.
    // replay: Channel Setup when the window comes back
    let on_focus = window_event_listener(leptos::ev::focus, move |_| refresh());
    // replay: Channel Setup when the window comes back
    let on_shown = window_event_listener(leptos::ev::visibilitychange, move |_| {
        if !document().hidden() {
            refresh()
        }
    });
    on_cleanup(move || {
        on_focus.remove();
        on_shown.remove();
    });
    let names = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let me = expect_context::<ReadSignal<Option<Value>>>();
    let my_id = move || me.with_untracked(|m| m.as_ref().and_then(|m| m["user_id"].as_str().map(String::from)).unwrap_or_default());
    // The people whose changes a push holds, with their names for the dialog.
    let others = move || data.with_untracked(|v| crate::pushbar::others(&v["push"], &my_id()));
    // Their names come with the data, before the dialog can open (records::who, name (ID)).
    Effect::new(move |_| {
        data.track();
        leptos::task::spawn_local(crate::records::learn_names(g.get_value(), others(), names))
    });
    let cancel_push = move || {
        let p = format!("{}/push/cancel", path());
        run_act(or_read(api_post(p), msg, refresh), msg, need, move |_| refresh());
    };
    let stop_push = move || {
        ask(
            Ask::new("Stop the push?")
                .text("Changes already sent stay in Discord. The rest is not sent and stays here as changes. Nothing is undone.")
                .yes("Stop")
                .danger(),
            move |_| {
                let p = format!("{}/push/stop", path());
                run_act(or_read(api_post(p), msg, refresh), msg, need, move |_| refresh());
            },
        );
    };
    let push = move || {
        dialog.set(None);
        let p = path();
        // The version the user reviewed: the server refuses a push of any other draft.
        let body = data.with_untracked(|v| json!({"version": v["version"]}));
        let n = seq.get_value();
        // The dialog's Push button is gone once it closes, so a 2FA code resumes this push itself.
        let make = move || {
            let (p, body) = (p.clone(), body.clone());
            async move {
                pushing.set(true);
                let r = api("POST", &format!("{p}/push"), Some(body)).await;
                pushing.set(false);
                // Refused (unsafe or changed since): show the server's draft and what stops it.
                if r.as_ref().is_err_and(|e| e != "step_up_required") {
                    if let Ok(v) = api("GET", &p, None).await {
                        if seq.try_get_value() == Some(n) {
                            let stopped = v["issues"].as_array().is_some_and(|a| !a.is_empty());
                            adopt(v);
                            if stopped {
                                dialog.set(Some(true));
                            }
                        }
                    }
                }
                r
            }
        };
        // The bot sends the changes: the answer says whether the push goes now or waits, and the bar
        // follows it from there (every 2 s while it waits or runs).
        run_resumable(make, msg, need, move |v| {
            if v["push"].is_object() {
                data.update(|d| d["push"] = v["push"].clone());
            }
            load();
        });
    };
    // Every moved channel with what its permissions do (plan 3.2a).
    let moves = move |t: &[Value]| {
        let items = data.with_untracked(|v| v["draft"]["items"].clone());
        let list: Vec<_> = t
            .iter()
            .filter(|n| n["new"] != true && n["deleted"] != true && !is_cat(n))
            .filter(|n| items[s(&n["id"]).as_str()].get("parent").is_some())
            .map(|n| {
                let it = &items[s(&n["id"]).as_str()];
                let how = if parent(t, n).is_none() {
                    "no category, keeps its permissions"
                } else if it["keep"] == true || (it["reset"] != true && n["exception"] == true) {
                    "keeps its own permissions"
                } else {
                    "follows its category"
                };
                view! { <li>{format!("{}: {how}", label(n))}</li> }
            })
            .collect();
        (!list.is_empty()).then(|| view! { <ul class="muted">{list}</ul> })
    };
    let dlg =
        Memo::new(move |prev: Option<&Option<bool>>| dialog.get().or(prev.copied().flatten()));
    let dialog_view = move |stopped: bool| {
        let (t, issues, n) = data.with_untracked(|v| {
            // A push is running: this press sends what is beyond it.
            let beyond = v["push"]["running"] == true;
            (
                if beyond { vec![] } else { arr(&v["tree"]) },
                arr(&v["issues"]),
                if beyond { v["push"]["queued"].as_u64().unwrap_or(0) } else { v["changes"].as_u64().unwrap_or(0) },
            )
        });
        let sum = summary(&t, n);
        let busy = data.with_untracked(|v| crate::pushbar::active(&v["push"]));
        let also = move || {
            let list = others();
            (!list.is_empty()).then(|| {
                let people = list.into_iter().enumerate().map(|(i, u)| view! { {(i > 0).then_some(", ")}{crate::records::who(names, u)} }).collect_view();
                view! { <p class="muted">"Also sends changes by "{people}"."</p> }
            })
        };
        let body = if stopped {
            let fixable = issues.iter().any(|i| i["fix"].is_object());
            let list = issues.iter().map(|i| {
                let ch = s(&i["channel"]);
                let name = find(&t, &ch).map_or(ch, label);
                view! { <div class="issue"><b>{name}</b>" "{s(&i["title"])}<small>{s(&i["detail"])}</small></div> }
            }).collect_view();
            view! {
                <h2><span class="risk-i">{icon("warning")}</span>{format!("Push stopped: {} unsafe change{}", issues.len(), if issues.len() == 1 { "" } else { "s" })}</h2>
                <p class="muted">"Nothing was sent to Discord. Fix this first, then push again."</p>
                {list}
                <p class="muted">{format!("Also in this push: {sum}. A backup is taken first.")}</p>
                <div class="row end"><button class="ghost" on:click=move |_| dialog.set(None)>"Close"</button><button class="go" disabled={ !fixable } on:click=move |_| fix()>"Fix"</button></div>
            }.into_any()
        } else {
            view! {
                <h2>"Push to Discord?"</h2>
                <p>{format!("This push makes {sum}.")}</p>
                {busy.then(|| view! { <p class="muted">"It starts when the push before it ends."</p> })}
                {also}
                {moves(&t)}
                <p class="muted">"A backup is taken first, so Backups can undo it."</p>
                <div class="row end"><button class="ghost" on:click=move |_| dialog.set(None)>"Cancel"</button><button class="go" on:click=move |_| push()>"Push"</button></div>
            }.into_any()
        };
        view! { <crate::common::Modal label={{ if stopped { "Push stopped" } else { "Push to Discord" } }} close=Callback::new(move |_| { dialog.set(None) })><div class="card">{body}</div></crate::common::Modal> }
    };

    let shown_move =
        Memo::new(move |prev: Option<&Option<MoveAsk>>| moving.get().or(prev.cloned().flatten()));
    let move_view = move |m: MoveAsk| {
        let t = tree.get_untracked();
        let name = find(&t, &m.id).map(label).unwrap_or_default();
        let default = NodeRef::<html::Button>::new();
        Effect::new(move || {
            if let Some(b) = default.get() {
                let _ = b.focus();
            }
        });
        let keep_first = m.keep_by_default();
        let line = format!(
            "Now: {}. New category: {}.",
            level_name(m.from),
            level_name(m.to)
        );
        let body = match &m.fixed {
            Some(f) => view! {
                <p>{format!("This channel keeps its own permissions: {f} needs it.")}</p>
                <div class="row end"><button class="ghost" on:click=move |_| moving.set(None)>"Cancel"</button><button class="go" node_ref=default on:click=move |_| finish_move(true)>"OK"</button></div>
            }.into_any(),
            None => {
                let keep = m.can_keep().then(|| view! { <button class=if keep_first { "go" } else { "ghost" } node_ref=if keep_first { default } else { NodeRef::new() } on:click=move |_| finish_move(true)>"Keep its own"</button> });
                view! {
                    <p>{line}</p>
                    <p class="muted">"Use the new category's: it follows the category from now on. Keep its own: it keeps what it has now and gets the yellow mark."</p>
                    <div class="row end"><button class="ghost" on:click=move |_| moving.set(None)>"Cancel"</button>{keep}
                        <button class=if keep_first { "ghost" } else { "go" } node_ref=if keep_first { NodeRef::new() } else { default } on:click=move |_| finish_move(false)>"Use the new category's"</button></div>
                }.into_any()
            }
        };
        view! { <crate::common::Modal label="Permissions after the move" close=Callback::new(move |_| { moving.set(None) })><div class="card">
            <h2>"Permissions after the move"</h2><p class="muted">{name}</p>{body}
        </div></crate::common::Modal> }
    };

    view! {
        <div class="cs" hidden=move || denied.get()>
            <Fade when=Signal::derive(move || moving.get().is_some())>{move || shown_move.get().map(move_view)}</Fade>
            <crate::layout::LayoutGuard guild=g.get_value() msg reload=layout_tick />
            {move || {
                let c = data.with(|v| strs(&v["push"]["cancelled"]));
                (!c.is_empty()).then(|| view! {
                    <div class="card"><h2>"Not sent"</h2><p class="muted">"These changes no longer fit the server."</p>
                        <ul>{c.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}</ul></div>
                })
            }}
            <div class="seg cs-tabs" role="tablist" aria-label="what to set up">
                {[("channels", "Channels"), ("roles", "Roles"), ("server", "Server")].map(|(k, name)| view! {
                    <button role="tab" class:on=move || tab.get() == k aria-selected=move || (tab.get() == k).to_string() on:click=move |_| tab.set(k)>{name}</button>
                })}
            </div>
            {move || match tab.get() {
                "roles" => view! {
                    {crate::roles::roles_tab(data, edit)}
                    <crate::give_role::GiveRole data guild=g.get_value() />
                }.into_any(),
                "server" => crate::roles::server_tab(data, edit, g.get_value()).into_any(),
                _ => ().into_any(),
            }}
            <div class="cs-grid" hidden=move || tab.get() != "channels">
                <div class="card">
                    <div class="ttl"><h2>{icon("channel_text")}"Channels"</h2><span class="sp"></span>
                        // A pick plus a button: Chrome fires `change` on every arrow key of a closed select, so acting on change made a keyboard user create channels while browsing.
                        <span class="addgrp"><select class="addch" node_ref=kind_pick aria-label="kind to add" disabled=move || data.with(Value::is_null)>
                            <option value="0">"Text channel"</option><option value="2">"Voice channel"</option><option value="5">"Announcement channel"</option><option value="4">"Category"</option>
                        </select>
                        <AddButton label="Add" attr:aria-label="add it" attr:disabled=move || data.with(Value::is_null) on:click=move |_| { if let Some(k) = kind_pick.get_untracked().and_then(|s| s.value().parse().ok()) { create(k) } } /></span>
                    </div>
                    <p class="muted">"Drag any row to move it. On a phone, drag the three lines."</p>
                    {move || if !data.with(Value::is_null) { rows().into_any() } else if failed.get() { view! { <p class="muted">"Could not be loaded. Reload the page to try again."</p> }.into_any() } else { view! { <p class="loading"><Working /></p> }.into_any() }}
                </div>
                {panel}
            </div>
            <Fade when=Signal::derive(move || dialog.get().is_some())>{move || dlg.get().map(dialog_view)}</Fade>
            <crate::pushbar::PushBar data pending pressing=pushing
                discard=Callback::new(move |_| { ask(Ask::new(format!("Discard all {} change(s)?", changes())).text("Discord is not touched.").yes("Discard").danger(), move |_| { send("DELETE"); }) })
                open=Callback::new(move |_| dialog.set(Some(data.with_untracked(|v| v["issues"].as_array().is_some_and(|a| !a.is_empty())))))
                cancel=Callback::new(move |_| cancel_push())
                stop=Callback::new(move |_| stop_push()) />
            <Toast msg />
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_press_before_the_answer_keeps_the_first() {
        // The tree stays as the server last gave it: both presses see the same one.
        let t = vec![json!({"id": "a", "limits": 0, "access": {"roles": ["1", "2"], "staff": true},
            "grid": [["9", 0, 0]]})];
        let mut d = json!({"items": {}});
        switch_limit(&mut d, &t, "a", 1 << 15, false);
        switch_limit(&mut d, &t, "a", 1 << 14, false);
        assert_eq!(d["items"]["a"]["limits"], (1u64 << 15) | (1 << 14));
        press_cell(&mut d, &t, "a", "9", 1 << 10);
        press_cell(&mut d, &t, "a", "9", 1 << 11);
        assert_eq!(d["items"]["a"]["grid"]["9"], json!([(1u64 << 10) | (1 << 11), 0]));
        change_roles(&mut d, &t, "a", |r, _| r.retain(|x| x != "1"));
        change_roles(&mut d, &t, "a", |r, _| r.retain(|x| x != "2"));
        change_roles(&mut d, &t, "a", |_, staff| *staff = false);
        assert_eq!(d["items"]["a"]["access"], access(&[], false, true));
    }

    #[test]
    fn a_second_drag_before_the_answer_counts_from_the_first() {
        let row = |id: &str, at: u64| json!({"id": id, "name": id, "kind": 0, "parent": null, "position": at});
        let t: Vec<Value> = (0..).zip(["a", "b", "c", "d"]).map(|(i, id)| row(id, i)).collect();
        let mut d = json!({"items": {}});
        // Both to the end, one after the other.
        let ids = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        place(&mut d, &t, "a", None, &ids(&["b", "c", "d"]));
        place(&mut d, &t, "b", None, &ids(&["c", "d", "a"]));
        assert_eq!(siblings(&edited(&t, &d), None, false), ["c", "d", "a", "b"]);
        for (id, at) in [("c", 0), ("d", 1), ("a", 2), ("b", 3)] {
            assert_eq!(d["items"][id]["position"], at, "{id}");
        }
        // A channel made just now is in the list for the next one.
        d["items"]["new-1"] = json!({"kind": 0, "name": "n", "parent": null, "position": 4});
        assert_eq!(siblings(&edited(&t, &d), None, false).len(), 5);
    }

    #[test]
    fn a_deleted_new_channel_stays_out_of_the_list() {
        let t = tree();
        let d = json!({"items": {
            "new-1": {"kind": 4, "name": "n", "parent": null, "position": 2, "delete": true},
            "new-2": {"kind": 0, "name": "n", "parent": "c1", "position": 2, "delete": true},
            "c2": {"delete": true},
        }});
        let e = edited(&t, &d);
        assert_eq!(siblings(&e, None, true), ["c1", "c2"]);
        assert_eq!(siblings(&e, Some("c1"), false), ["a", "b"]);
        // A category that is deleted just now takes no new channel.
        assert!(gone(&e, "c2"));
    }

    #[test]
    fn a_drag_on_the_old_screen_goes_below_the_row_it_was_dropped_under() {
        let row = |id: &str, at: u64| json!({"id": id, "name": id, "kind": 0, "parent": null, "position": at});
        let t: Vec<Value> = (0..).zip(["a", "b", "c", "d"]).map(|(i, id)| row(id, i)).collect();
        let mut d = json!({"items": {}});
        // "a" goes to the end. Before the answer the screen still shows a b c d.
        let all: Vec<String> = ["b", "c", "d"].map(String::from).into();
        place(&mut d, &t, "a", None, &all);
        let (p, above) = landing_place(&t, 2, Some(0), Some(1)).unwrap();
        place(&mut d, &t, "c", p, &above);
        assert_eq!(siblings(&edited(&t, &d), None, false), ["b", "d", "a", "c"]);
        // Move down one press: below the row that is under it on screen.
        let screen = siblings(&t, None, false);
        assert_eq!(stepped(&screen, "c", true), ["a", "b", "d"]);
        assert_eq!(stepped(&screen, "c", false), ["a"]);
        place(&mut d, &t, "c", None, &stepped(&screen, "c", true));
        assert_eq!(siblings(&edited(&t, &d), None, false), ["b", "d", "c", "a"]);
    }

    #[test]
    fn see_answers_put_the_category_first_and_once() {
        let m = members_name(true);
        let keys = ["members", "staff", "roles"];
        let names = |v: Vec<(&str, String)>| v.into_iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(names(see_answers(None, &keys, m)), ["Verified members", "Staff", "Some roles"]);
        assert_eq!(
            names(see_answers(Some("members"), &keys, m)),
            ["Category: Verified members", "Staff", "Some roles"]
        );
        // "Some roles" stays: other roles than the category's.
        assert_eq!(
            names(see_answers(Some("roles"), &keys, members_name(false))),
            ["Category: Some roles", "@everyone", "Staff", "Some roles"]
        );
        assert_eq!(see_answers(Some(""), &keys, m)[0].1, "Category");
        for (k, _) in LEVELS {
            assert!(["members", "staff", "admins", "owner", "roles"].contains(&see_of(k)));
        }
    }

    #[test]
    fn levels_read_and_set_the_access() {
        for (k, _) in LEVELS.iter().filter(|(k, _)| *k != "roles") {
            assert_eq!(level_key(&level_access(k)), *k);
        }
        assert_eq!(
            level_key(&json!({"limited": true, "roles": ["9"]})),
            "roles"
        );
        // Neutral -> allow -> deny -> neutral.
        assert_eq!(cycle(0, 0, 4), (4, 0));
        assert_eq!(cycle(4, 0, 4), (0, 4));
        assert_eq!(cycle(0, 4, 4), (0, 0));
    }

    #[test]
    fn a_move_defaults_to_the_less_open_choice() {
        let m = |from, to, fixed: Option<&str>| MoveAsk {
            id: "1".into(),
            parent: None,
            above: vec![],
            from,
            to,
            fixed: fixed.map(String::from),
        };
        // Staff channel into a public category: keep its own.
        assert!(m(1, 5, None).keep_by_default());
        // Public channel into Staff: only the new category's is offered.
        assert!(!m(5, 1, None).can_keep() && !m(5, 1, None).keep_by_default());
        // Public channel into Information (read-only): the new category's by default, keep offered.
        assert!(m(5, 4, None).can_keep() && !m(5, 4, None).keep_by_default());
        // A feature's channel always keeps its own.
        assert!(m(5, 1, Some("Logging")).keep_by_default());
        let n = json!({"tag": "Members read only", "access": {"limited": false}});
        assert_eq!(openness(&n), 4);
        assert_eq!(
            openness(&json!({"access": {"limited": true, "roles": ["9"]}})),
            2
        );
        assert_eq!(
            openness(
                &json!({"tag": "Staff", "access": {"limited": true, "roles": [], "staff": true}})
            ),
            1
        );
    }

    fn tree() -> Vec<Value> {
        json!([
            {"id": "r", "name": "rules", "kind": 0, "parent": null, "position": 0},
            {"id": "o", "name": "orphan", "kind": 0, "parent": "gone", "position": 1},
            {"id": "c1", "name": "TEXT", "kind": 4, "parent": null, "position": 0},
            {"id": "a", "name": "general", "kind": 0, "parent": "c1", "position": 0},
            {"id": "b", "name": "memes", "kind": 0, "parent": "c1", "position": 1},
            {"id": "c2", "name": "VOICE", "kind": 4, "parent": null, "position": 1},
            {"id": "v", "name": "General", "kind": 2, "parent": "c2", "position": 0}
        ])
        .as_array()
        .cloned()
        .unwrap()
    }

    /// What `landing_place` answers: the category ("" for none) and the rows above.
    fn at(parent: &str, above: &[&str]) -> Option<(Option<String>, Vec<String>)> {
        let parent = (!parent.is_empty()).then(|| parent.to_string());
        Some((parent, above.iter().map(|x| x.to_string()).collect()))
    }

    #[test]
    fn siblings_follow_the_tree_and_treat_a_missing_category_as_none() {
        assert_eq!(siblings(&tree(), None, false), ["r", "o"]);
        assert_eq!(siblings(&tree(), None, true), ["c1", "c2"]);
        assert_eq!(siblings(&tree(), Some("c1"), false), ["a", "b"]);
    }

    #[test]
    fn an_open_tickets_channel_is_never_renumbered_or_a_drop_target() {
        let mut t = tree();
        t.push(json!({"id": "tk", "name": "ticket-1", "kind": 0, "parent": "c1", "position": 2, "temp": "Ticket"}));
        assert_eq!(siblings(&t, Some("c1"), false), ["a", "b"]);
        // Dropped under the ticket's row it goes last among the ones that are not temporary.
        assert_eq!(landing_place(&t, 0, Some(7), None), at("c1", &["a", "b"]));
        let mut d = json!({"items": {}});
        place(&mut d, &t, "b", Some("c1".into()), &[]);
        assert!(d["items"].get("tk").is_none());
        // Moving the ticket row itself (Alt+Arrow, long press) changes nothing.
        let mut d = json!({"items": {}});
        place(&mut d, &t, "tk", Some("c1".into()), &[]);
        assert_eq!(d, json!({"items": {}}));
    }

    #[test]
    fn place_and_drop_renumber_only_what_moved() {
        let t = tree();
        let mut d = json!({"items": {}});
        place(&mut d, &t, "b", Some("c1".into()), &[]);
        assert_eq!(d["items"]["b"]["position"], 0);
        assert_eq!(d["items"]["a"]["position"], 1);
        assert!(d["items"]["b"].get("parent").is_none());
        // A channel dropped right under a category's row goes first in it and changes parent.
        assert_eq!(landing_place(&t, 0, Some(5), Some(6)), at("c2", &[]));
        let mut d = json!({});
        place(&mut d, &t, "r", Some("c2".into()), &[]);
        assert_eq!(d["items"]["r"]["parent"], "c2");
        assert_eq!(d["items"]["v"]["position"], 1);
        // A category dropped before the first category goes first; after the last it goes last.
        assert_eq!(landing_place(&t, 5, Some(1), Some(2)), at("", &[]));
        assert_eq!(landing_place(&t, 2, Some(6), None), at("", &["c2"]));
        // A channel dropped under the last channel of a category stays in that category.
        assert_eq!(landing_place(&t, 0, Some(4), Some(5)), at("c1", &["a", "b"]));
        assert_eq!(landing_place(&t, 4, Some(2), Some(3)), at("c1", &[]));
        // Above everything it is loose and first.
        assert_eq!(landing_place(&t, 4, None, Some(0)), at("", &[]));
    }

    #[test]
    fn fix_merges_into_the_draft_item() {
        let mut d = json!({"items": {"new-2": {"strip": ["1"]}}});
        apply_fix(&mut d, "new-2", &json!({"strip": "1"}));
        apply_fix(&mut d, "new-2", &json!({"strip": "2"}));
        apply_fix(&mut d, "x", &json!({"access": access(&[], true, true)}));
        assert_eq!(d["items"]["new-2"]["strip"], json!(["1", "2"]));
        assert_eq!(
            d["items"]["x"],
            json!({"access": {"roles": [], "staff": true, "limited": true}})
        );
        assert_eq!(new_id(&d), "new-3");
        assert_eq!(new_id(&json!({})), "new-1");
        // Keys a push created are not used again.
        assert_eq!(new_id(&json!({"items": {}, "next": 5})), "new-5");
    }

    #[test]
    fn voice_stays_below_text_and_deleted_categories_take_nothing() {
        let mut t = tree();
        t.push(json!({"id": "w", "name": "Talk", "kind": 2, "parent": "c1", "position": 2}));
        t.push(json!({"id": "c3", "name": "OLD", "kind": 4, "parent": null, "position": 2, "deleted": true}));
        t.push(json!({"id": "z", "name": "z", "kind": 0, "parent": "c3", "position": 0, "deleted": true}));
        assert_eq!(siblings(&t, Some("c1"), false), ["a", "b", "w"]);
        // Put after the voice channel, a text channel still sorts above it.
        let mut d = json!({"items": {}});
        let above: Vec<String> = ["a", "b", "w"].map(String::from).into();
        place(&mut d, &t, "r", Some("c1".into()), &above);
        assert_eq!(d["items"]["r"]["position"], 2);
        assert_eq!(d["items"]["w"]["position"], 3);
        // A voice channel moved up stays below the text ones.
        let mut d = json!({"items": {}});
        place(&mut d, &t, "w", Some("c1".into()), &[]);
        assert_eq!(d["items"], json!({}));
        assert_eq!(landing_place(&t, 0, Some(8), None), None);
        assert_eq!(landing_place(&t, 0, Some(9), None), None);
    }
}
