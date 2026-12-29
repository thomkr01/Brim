//! Message Builder: a list of saved messages, and a builder with Message, Preview and Send tabs.
//! A message is text, up to 10 embeds and up to 5 rows of link buttons or select menus; it is typed
//! on the message itself, the bot posts it and later edits it in place.
use crate::common::*;
use crate::msgparts::{chips, chips_md, Dest, Parts, Sub};
use leptos::{ev, portal::Portal, prelude::*, task::spawn_local};
use serde_json::{json, Value};
use wasm_bindgen::JsCast;

/// The string at a JSON pointer ("" when missing).
fn get_str(c: &Value, ptr: &str) -> String {
    c.pointer(ptr)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Writes `v` at `ptr`, making the objects on the way; empty removes the key, and an object it
/// leaves empty inside an embed (author, footer, image, thumbnail), since Discord rejects "".
fn put(root: &mut Value, ptr: &str, v: String) {
    let Some((parent, key)) = ptr.rsplit_once('/') else {
        return;
    };
    let mut cur = &mut *root;
    for seg in parent.split('/').skip(1) {
        cur = match (seg.parse::<usize>(), cur.is_array()) {
            (Ok(i), true) => match cur.get_mut(i) {
                Some(c) => c,
                None => return,
            },
            _ => {
                // A stored embed may hold `"image": "url"`; indexing a string by key panics.
                if !cur.is_object() {
                    *cur = json!({});
                }
                if !cur[seg].is_object() && !cur[seg].is_array() {
                    cur[seg] = json!({});
                }
                &mut cur[seg]
            }
        };
    }
    if !v.is_empty() {
        // Typed JSON can put text or a number where an object belongs: then nothing is written.
        if let Some(o) = cur.as_object_mut() {
            o.insert(key.into(), json!(v));
        }
        return;
    }
    if let Some(o) = cur.as_object_mut() {
        o.remove(key);
    }
    if let Some((gp, pk)) = parent.rsplit_once('/') {
        let emptied = root
            .pointer(parent)
            .and_then(Value::as_object)
            .is_some_and(|o| o.is_empty());
        if emptied && !gp.is_empty() && pk.parse::<usize>().is_err() {
            if let Some(o) = root.pointer_mut(gp).and_then(Value::as_object_mut) {
                o.remove(pk);
            }
        }
    }
}

fn blank() -> Value {
    json!({"id": null, "name": "", "channel": null, "pings": "none", "webhook": null, "body": {"content": "", "embeds": [{"color": EMBED_COLOUR}], "components": []}})
}

/// An embed with nothing but a colour is left out on save, so a text-only message stays text only.
fn has_content(e: &Value) -> bool {
    e.as_object()
        .is_some_and(|o| o.keys().any(|k| k != "color"))
}

fn body_to_save(c: &Value) -> Value {
    let mut b = c["body"].clone();
    if let Some(a) = b["embeds"].as_array_mut() {
        a.retain(has_content);
    }
    b
}

/// The preview of the editor's own message: each embed knows its place in the editor (`_i`, as
/// colour-only embeds are left out) and the preview marks its parts as click-to-edit.
fn editable(c: &Value, mut msg: Value) -> Value {
    let kept = c["body"]["embeds"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, e)| has_content(e))
        .map(|(i, _)| i);
    for (e, i) in msg["embeds"].as_array_mut().into_iter().flatten().zip(kept) {
        e["_i"] = json!(i);
    }
    msg["_edit"] = json!(true);
    msg
}

/// The message `body` cut to what Brim sends of it, by the rule of the server (`c["sent"]`,
/// `botmsg::as_sent`): the preview never shows a part that nobody gets.
fn as_sent(c: &Value, mut body: Value) -> Value {
    let Some(embeds) = body["embeds"].as_array_mut().filter(|e| !e.is_empty()) else {
        return body;
    };
    let Some(part) = c["sent"].as_str() else {
        return body;
    };
    match part {
        "text" => {
            embeds.clear();
            return body;
        }
        "one" => embeds.truncate(1),
        _ => {}
    }
    body["content"] = json!("");
    body
}

/// The line above the editor when the message has a part that Brim does not send.
pub fn not_sent(c: &Value) -> Option<&'static str> {
    let part = c["sent"].as_str()?;
    let text = c["body"]["content"].as_str().is_some_and(|t| !t.trim().is_empty());
    let n = c["body"]["embeds"].as_array().map_or(0, Vec::len);
    match part {
        "one" if n > 0 && (text || n > 1) => Some("Brim sends only the first embed of this message, so the rest is not in the preview."),
        "text" if n > 0 => Some("Brim sends only the text of this message, so the embeds are not in the preview."),
        "embeds" if n > 0 && text => Some("Brim sends only the embeds of this message, so the text above them is not in the preview."),
        _ => None,
    }
}

/// `msg` with the buttons Brim adds itself (`c["added"]`, rows as Discord takes them), marked so
/// the preview draws them as not editable.
pub(crate) fn with_added(c: &Value, mut msg: Value) -> Value {
    let mut rows = msg["components"].as_array().cloned().unwrap_or_default();
    for mut r in c["added"].as_array().cloned().unwrap_or_default() {
        for b in r["components"].as_array_mut().into_iter().flatten() {
            b["added"] = json!(true);
        }
        rows.push(r);
    }
    msg["components"] = json!(rows);
    msg
}

/// The one notice for parts Brim adds when it posts (`c["added"]`): none when it adds nothing.
/// Shown in the editor and beside the preview, with the same words.
pub fn added_notice(c: &Value) -> Option<AnyView> {
    // A panel built from the live settings: Brim adds its controls, the preview does not draw them.
    if c["added"] == "panel" {
        return Some(view! { <p class="added-note">{crate::icons::icon("info")}<span><b>"Brim adds the controls itself."</b></span></p> }.into_any());
    }
    let any = c["added"]
        .as_array()?
        .iter()
        .any(|r| r["components"].as_array().is_some_and(|b| !b.is_empty()));
    any.then(|| view! { <p class="added-note">{crate::icons::icon("info")}<span><b>"Brim adds the buttons itself."</b></span></p> }.into_any())
}

/// The editor on the left and the message preview on the right, as members see it, both open.
/// One shared layout for every place that has a message; on a phone the editor comes first and
/// the preview below it. A message nobody may change shows the preview alone.
pub fn split(
    edit: RwSignal<Option<bool>>,
    message: impl Fn() -> AnyView + Copy + Send + Sync + 'static,
    preview: impl Fn() -> AnyView + Copy + Send + Sync + 'static,
) -> AnyView {
    view! {
        <div class="msplit" class:two=move || edit.get() == Some(true)>
            {move || (edit.get() == Some(true)).then(|| view! {
                <div class="mside">
                    {message()}
                </div>
            })}
            <div class="mview">{preview()}</div>
        </div>
    }
    .into_any()
}

/// The preview card is this wide (px) or more: the phone preview sits beside the desktop one.
const BOTH_WIDTH: i32 = 940;

/// What a save compares: the parts the user edits.
fn snapshot(c: &Value) -> Value {
    json!([c["name"], c["body"], c["channel"], c["pings"], c["webhook"]])
}

/// Takes a save's answer into the message on screen and returns what is now stored: the message as it was sent. What
/// was typed while the save ran stays, and counts as unsaved.
fn saved(now: &mut Value, sent: &Value, answer: &Value) -> Value {
    for k in ["id", "missing", "missing_answer", "version"] {
        now[k] = answer[k].clone();
    }
    let mut stored = sent.clone();
    // The buttons as stored: an answer taken from a saved message carries its copy.
    let buttons = &answer["components"];
    if buttons.is_array() && sent["body"].is_object() {
        stored["body"]["components"] = buttons.clone();
        if now["body"].is_object() && now["body"]["components"] == sent["body"]["components"] {
            now["body"]["components"] = buttons.clone();
        }
    }
    snapshot(&stored)
}

fn https(u: &str) -> bool {
    u.strip_prefix("https://")
        .is_some_and(|r| !r.trim().is_empty())
}

/// Toolbar wraps: (label, name, open, close, shortcut key, needs Shift). Keys follow Discord and Word.
const WRAPS: [(&str, &str, &str, &str, &str, bool); 6] = [
    ("B", "Bold", "**", "**", "b", false),
    ("I", "Italic", "*", "*", "i", false),
    ("U", "Underline", "__", "__", "u", false),
    ("S", "Strikethrough", "~~", "~~", "x", true),
    ("▒", "Spoiler", "||", "||", "p", true),
    ("</>", "Code", "`", "`", "e", false),
];
const LINES: [(&str, &str, &str); 4] = [
    ("H", "Heading", "## "),
    ("❝", "Quote", "> "),
    ("•", "List", "- "),
    ("ˢ", "Small text", "-# "),
];

pub(crate) fn exec(cmd: &str, v: &str) {
    if let Ok(d) = document().dyn_into::<web_sys::HtmlDocument>() {
        let _ = d.exec_command_with_show_ui_and_value(cmd, false, v);
    }
}

/// The focused text box of the message that renders markdown (`data-md`).
/// Draws the box as its text says now, keeping the selection (not only the caret) where it was.
fn draw_now(e: &web_sys::Element) {
    let html = chips_md(&serialize(e));
    if same_html(&e.inner_html(), &html) {
        return;
    }
    let (a, f) = match window().get_selection().ok().flatten() {
        Some(sel) => (
            sel.anchor_node().and_then(|n| pos_at(e, &n, sel.anchor_offset())),
            sel.focus_node().and_then(|n| pos_at(e, &n, sel.focus_offset())),
        ),
        None => (None, None),
    };
    e.set_inner_html(&html);
    // The same direction too: a shift-arrow after the draw goes on from the end the person moves.
    if let (Some(a), Some(f), Some(sel)) = (a, f, window().get_selection().ok().flatten()) {
        let ((n, o), (m, q)) = (place(e, a), place(e, f));
        let _ = sel.set_base_and_extent(&n, o, &m, q);
    }
}

/// The text box with the focus, drawn up to date first: the draw after typing waits for the next
/// frame, and a format key that came before it would meet a box that is not drawn yet.
fn live_box() -> Option<web_sys::HtmlElement> {
    let b = md_box()?;
    draw_now(&b);
    Some(b)
}

fn md_box() -> Option<web_sys::HtmlElement> {
    document()
        .active_element()
        .filter(|e| e.has_attribute("data-md"))
        .and_then(|e| e.dyn_into().ok())
}

/// Mac keyboards use Cmd where others use Ctrl.
fn is_mac() -> bool {
    window()
        .navigator()
        .platform()
        .is_ok_and(|p| p.contains("Mac"))
}

/// A toolbar tooltip with the shortcut in the user's own key names.
fn tip(name: &str, key: &str, shift: bool) -> String {
    let m = if is_mac() { "Cmd" } else { "Ctrl" };
    let s = if shift { "+Shift" } else { "" };
    format!("{name} ({m}{s}+{})", key.to_uppercase())
}

/// With a selection: puts the pair `o`…`c` round it, or takes the pair off when the selection is
/// already inside one (the marks are not shown, so this is how a format is taken off). Spaces at
/// the edges stay outside, as Discord needs. With no selection: puts in the pair, the caret
/// between the marks.
fn wrap_sel(o: &str, c: &str) {
    let (Some(root), Some(sel)) = (live_box(), window().get_selection().ok().flatten()) else {
        return;
    };
    if sel.is_collapsed() {
        exec("insertText", &format!("{o}{c}"));
        for _ in 0..c.chars().count() {
            let _ = sel.modify("move", "backward", "character");
        }
        return;
    }
    let (Some(a), Some(f)) = (
        sel.anchor_node().and_then(|n| pos_at(&root, &n, sel.anchor_offset())),
        sel.focus_node().and_then(|n| pos_at(&root, &n, sel.focus_offset())),
    ) else {
        return;
    };
    let chars: Vec<char> = serialize(&root).chars().collect();
    let (mut s, mut e) = (a.min(f).min(chars.len()), a.max(f).min(chars.len()));
    while s < e && chars[s].is_whitespace() {
        s += 1;
    }
    while e > s && chars[e - 1].is_whitespace() {
        e -= 1;
    }
    if s >= e {
        return;
    }
    let text = |r: std::ops::Range<usize>| chars[r].iter().collect::<String>();
    let (ol, cl) = (o.chars().count(), c.chars().count());
    let (before, inner, after) = (text(0..s), text(s..e), text(e..chars.len()));
    let n = e - s;
    // `*` inside `**bold**` is not an italic mark: only a run of one or three stars is one.
    let stars = |t: &str, back: bool| if back { t.chars().rev().take_while(|&c| c == '*').count() } else { t.chars().take_while(|&c| c == '*').count() };
    let single = o != "*" || matches!((stars(&before, true), stars(&after, false)), (1, 1) | (3, 3));
    let (new, from, len) = if single && before.ends_with(o) && after.starts_with(c) {
        (format!("{}{inner}{}", &before[..before.len() - o.len()], &after[c.len()..]), s - ol, n)
    } else if (o != "*" || matches!(stars(&inner, false), 1 | 3)) && inner.starts_with(o) && inner.ends_with(c) && n > ol + cl {
        (format!("{before}{}{after}", &inner[o.len()..inner.len() - c.len()]), s, n - ol - cl)
    } else {
        (format!("{before}{o}{inner}{c}{after}"), s + ol, n)
    };
    root.set_inner_html(&chips_md(&new));
    set_range(&root, from, from + len);
    if let Ok(ev) = web_sys::Event::new("input") {
        let _ = root.dispatch_event(&ev);
    }
}

/// Puts `p` at the start of the line with the cursor.
fn line_sel(p: &str) {
    let (Some(_), Some(sel)) = (live_box(), window().get_selection().ok().flatten()) else {
        return;
    };
    let _ = sel.collapse_to_start();
    let _ = sel.modify("move", "backward", "lineboundary");
    exec("insertText", p);
}

/// The selected stretch as message text: a variable or emoji chip in it keeps its `{name}`.
fn selected_text(range: &web_sys::Range) -> String {
    let (Ok(d), Ok(f)) = (document().create_element("div"), range.clone_contents()) else {
        return String::from(range.to_string());
    };
    let _ = d.append_child(&f);
    serialize(&d)
}

fn link() {
    let (Some(el), Some(sel)) = (live_box(), window().get_selection().ok().flatten()) else {
        return;
    };
    // The dialog takes the focus, so the selection is kept and put back before the link goes in.
    let Ok(range) = sel.get_range_at(0) else {
        return;
    };
    let t = selected_text(&range);
    ask(
        Ask::new("Add a link")
            .text("Only https:// links. Members see the text, a click opens the link.")
            .input("https://")
            .yes("Add link"),
        move |url| {
            if !https(&url) {
                return;
            }
            let _ = el.focus();
            if let Some(sel) = window().get_selection().ok().flatten() {
                let _ = sel.remove_all_ranges();
                let _ = sel.add_range(&range);
            }
            let root = md_box();
            let at = root.as_ref().and_then(|r| caret_pos(r)).unwrap_or(0);
            let empty = t.is_empty();
            exec("insertText", &format!("[{t}]({url})"));
            if let (true, Some(root)) = (empty, root) {
                request_animation_frame(move || set_caret(&root, at + 1));
            }
        },
    )
}

fn on_key(e: ev::KeyboardEvent) {
    // Alt is left alone: AltGr (Ctrl+Alt) types characters on many keyboards.
    if !(e.ctrl_key() || e.meta_key()) || e.alt_key() {
        return;
    }
    let k = e.key().to_lowercase();
    if k == "k" {
        e.prevent_default();
        return link();
    }
    if let Some(&(.., o, c, _, _)) = WRAPS.iter().find(|w| w.4 == k && w.5 == e.shift_key()) {
        e.prevent_default();
        wrap_sel(o, c);
    }
}

/// `[](https://…)`, a link slot with no text, as the bare link.
fn bare_links(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find("[](http") {
        out += &rest[..i];
        let t = &rest[i + 3..];
        match t.find(')').filter(|&n| https(&t[..n]) && !t[..n].contains(char::is_whitespace)) {
            Some(n) => {
                out += &t[..n];
                rest = &t[n + 1..];
                // Text right after the link must not become part of the address.
                if rest.chars().next().is_some_and(|c| !c.is_whitespace()) {
                    out.push(' ');
                }
            }
            None => {
                out += "[](";
                rest = t;
            }
        }
    }
    out + rest
}

/// A click on an emoji picture puts the caret before or after it (a picture cannot hold the caret, and
/// without this a click at the start of a line left the caret outside the box, so typing did nothing).
fn caret_by_picture(e: &ev::MouseEvent) {
    let Some(pic) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|t| t.closest(".vemo").ok().flatten())
    else {
        return;
    };
    let after = f64::from(e.client_x()) > pic.get_bounding_client_rect().x() + pic.get_bounding_client_rect().width() / 2.0;
    if let (Ok(r), Some(sel)) = (document().create_range(), window().get_selection().ok().flatten()) {
        if if after { r.set_start_after(&pic) } else { r.set_start_before(&pic) }.is_ok() {
            r.collapse_with_to_start(true);
            let _ = sel.remove_all_ranges();
            let _ = sel.add_range(&r);
        }
    }
}

/// Whether the box already shows `want`. The browser reads some of it back differently from how it was
/// written (`&quot;` becomes `"`, and each emoji picture has ids with a new number every time), so a
/// plain compare would redraw on every key and drop a selection saved a moment before.
fn same_html(have: &str, want: &str) -> bool {
    fn norm(s: &str) -> String {
        let cs: Vec<char> = s.replace("&quot;", "\"").chars().collect();
        let mut out = String::with_capacity(cs.len());
        let mut i = 0;
        while i < cs.len() {
            out.push(cs[i]);
            // An id or a `#id` of a picture: `t<name><number>-…`, without the number.
            if matches!(cs[i], '"' | '#') && cs.get(i + 1) == Some(&'t') {
                let mut j = i + 1;
                while j < cs.len() && (cs[j].is_ascii_alphanumeric() || cs[j] == '_') {
                    j += 1;
                }
                if cs.get(j) == Some(&'-') {
                    let mut k = j;
                    while k > i + 2 && cs[k - 1].is_ascii_digit() {
                        k -= 1;
                    }
                    out.extend(&cs[i + 1..k]);
                    i = j;
                    continue;
                }
            }
            i += 1;
        }
        out
    }
    have == want || norm(have) == norm(want)
}

/// A text box's content back to text: line breaks and chips (`data-tok`) become text again.
fn serialize(el: &web_sys::Element) -> String {
    let Some(c) = el
        .clone_node_with_deep(true)
        .ok()
        .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
    else {
        return String::new();
    };
    let each = |sel: &str, f: &dyn Fn(&web_sys::Element)| {
        if let Ok(l) = c.query_selector_all(sel) {
            for i in 0..l.length() {
                if let Some(e) = l.item(i).and_then(|n| n.dyn_into().ok()) {
                    f(&e)
                }
            }
        }
    };
    each("[data-tok]", &|e| {
        let _ = e.replace_with_with_str_1(&e.get_attribute("data-tok").unwrap_or_default());
    });
    each("br", &|e| e.set_text_content(Some("\n")));
    // A browser may wrap a new line in a <div>.
    each("div", &|e| {
        if e.previous_sibling().is_some() {
            let _ = e.insert_adjacent_text("afterbegin", "\n");
        }
    });
    // A browser types a space next to a chip or a collapsed mark as a no-break space; the text is a plain space.
    let t = c.text_content().unwrap_or_default().replace('\u{a0}', " ");
    // A browser ends a box with a line break that only shows the last line; it is not text. A line
    // break the author typed at the end stays, and `chips` draws one more after it.
    match t.strip_suffix('\n') {
        Some(r) => r.to_string(),
        None => t,
    }
}

fn cursor_to_end(e: &web_sys::Element) {
    if let (Ok(r), Some(sel)) = (
        document().create_range(),
        window().get_selection().ok().flatten(),
    ) {
        let _ = r.select_node_contents(e);
        r.collapse_with_to_start(false);
        let _ = sel.remove_all_ranges();
        let _ = sel.add_range(&r);
    }
}

/// How many characters a node adds to the box's text (what `serialize` reads): a chip its token, a
/// line break one.
fn units(n: &web_sys::Node) -> usize {
    if n.node_type() == web_sys::Node::TEXT_NODE {
        return n.text_content().map_or(0, |t| t.chars().count());
    }
    let Some(e) = n.dyn_ref::<web_sys::Element>() else {
        return 0;
    };
    if let Some(t) = e.get_attribute("data-tok") {
        return t.chars().count();
    }
    if e.tag_name() == "BR" {
        return 1;
    }
    let (mut sum, mut c) = (0, n.first_child());
    while let Some(k) = c {
        sum += units(&k);
        c = k.next_sibling();
    }
    sum
}

/// How many characters of the box's text come before `off` in `at`.
fn pos_at(root: &web_sys::Element, at: &web_sys::Node, off: u32) -> Option<usize> {
    if !root.contains(Some(at)) {
        return None;
    }
    let mut n = at.clone();
    let mut acc = if n.node_type() == web_sys::Node::TEXT_NODE {
        // The offset counts UTF-16 units; the box's text counts characters.
        let t: Vec<u16> = n.text_content().unwrap_or_default().encode_utf16().collect();
        String::from_utf16_lossy(&t[..(off as usize).min(t.len())]).chars().count()
    } else {
        let (mut sum, mut c) = (0, n.first_child());
        for _ in 0..off {
            let Some(k) = c else { break };
            sum += units(&k);
            c = k.next_sibling();
        }
        sum
    };
    // Add everything before this node, going up to the box.
    while !n.is_same_node(Some(root.as_ref())) {
        let mut p = n.previous_sibling();
        while let Some(k) = p {
            acc += units(&k);
            p = k.previous_sibling();
        }
        n = n.parent_node()?;
    }
    Some(acc)
}

/// The caret as a character count from the start of the box's text, None when it is not in the box.
fn caret_pos(root: &web_sys::Element) -> Option<usize> {
    let sel = window().get_selection().ok().flatten()?;
    pos_at(root, &sel.anchor_node()?, sel.anchor_offset())
}

/// The node and offset that stand for `rem` characters into the box's text.
fn place(root: &web_sys::Element, mut rem: usize) -> (web_sys::Node, u32) {
    fn walk(node: &web_sys::Node, rem: &mut usize) -> Option<(web_sys::Node, u32)> {
        let (mut c, mut i) = (node.first_child(), 0u32);
        while let Some(k) = c {
            if k.node_type() == web_sys::Node::TEXT_NODE {
                let t = k.text_content().unwrap_or_default();
                let n = t.chars().count();
                if *rem <= n {
                    let cut: String = t.chars().take(*rem).collect();
                    return Some((k, cut.encode_utf16().count() as u32));
                }
                *rem -= n;
            } else if k.dyn_ref::<web_sys::Element>().is_some_and(|e| {
                e.has_attribute("data-tok") || e.tag_name() == "BR"
            }) {
                let n = units(&k);
                if *rem < n {
                    return Some((node.clone(), i));
                }
                *rem -= n;
            } else if let Some(r) = walk(&k, rem) {
                return Some(r);
            }
            c = k.next_sibling();
            i += 1;
        }
        None
    }
    let (n, o) = walk(root, &mut rem).unwrap_or_else(|| {
        let n = root.child_nodes().length();
        (root.clone().into(), n)
    });
    off_mark(n, o)
}

/// Puts the caret `rem` characters into the box's text (after a redraw).
fn set_caret(root: &web_sys::Element, rem: usize) {
    set_range(root, rem, rem);
}

/// Selects from `a` to `b` characters into the box's text.
fn set_range(root: &web_sys::Element, a: usize, b: usize) {
    let ((n, o), (m, q)) = (place(root, a), place(root, b));
    if let (Ok(r), Some(sel)) = (document().create_range(), window().get_selection().ok().flatten()) {
        let _ = r.set_start(&n, o);
        let _ = r.set_end(&m, q);
        let _ = sel.remove_all_ranges();
        let _ = sel.add_range(&r);
    }
}

/// A caret at the edge of a mark (`**`) goes out of it: after the closing mark it is after the
/// formatted part (what is typed next is not bold), after the opening mark it is in front of the
/// text inside. Typed into a collapsed mark, a character would be hidden.
fn off_mark(n: web_sys::Node, o: u32) -> (web_sys::Node, u32) {
    let index = |k: &web_sys::Node| {
        let (mut i, mut p) = (0, k.previous_sibling());
        while let Some(q) = p {
            i += 1;
            p = q.previous_sibling();
        }
        i
    };
    let mark = n
        .parent_element()
        .filter(|m| n.node_type() == web_sys::Node::TEXT_NODE && m.class_list().contains("mk"));
    let Some(mk) = mark else { return (n, o) };
    let len = n.text_content().map_or(0, |t| t.encode_utf16().count() as u32);
    let (mk, Some(wrap)) = (mk.clone(), mk.parent_node()) else { return (n, o) };
    let Some(up) = wrap.parent_node() else { return (n, o) };
    if o == len {
        if mk.next_sibling().is_none() {
            return (up, index(&wrap) + 1);
        }
        return match mk.next_sibling() {
            Some(t) if t.node_type() == web_sys::Node::TEXT_NODE => (t, 0),
            _ => (wrap, index(&mk) + 1),
        };
    }
    if o == 0 {
        if mk.previous_sibling().is_none() {
            return (up, index(&wrap));
        }
        return match mk.previous_sibling() {
            Some(t) if t.node_type() == web_sys::Node::TEXT_NODE => {
                let l = t.text_content().map_or(0, |x| x.encode_utf16().count() as u32);
                (t, l)
            }
            _ => (wrap, index(&mk)),
        };
    }
    (n, o)
}

/// The steps back and forward through the message: the body as it was before each burst of edits.
#[derive(Default)]
struct Hist {
    past: Vec<Value>,
    future: Vec<Value>,
    last: Value,
    at: f64,
}

/// One text part of the message, typed in place (contenteditable). It is only redrawn while it does
/// not have the focus, so typing never moves the cursor.
#[component]
fn Ed(
    cur: RwSignal<Value>,
    #[prop(into)] ptr: String,
    ph: &'static str,
    max: usize,
    #[prop(optional)] multi: bool,
    #[prop(optional)] md: bool,
    #[prop(optional)] req: bool,
    /// Text Brim does not fill in (menu names): `{` types a plain brace.
    #[prop(optional)]
    novars: bool,
    /// A menu answer: member variables are allowed.
    #[prop(optional)]
    answer: bool,
) -> impl IntoView {
    let el = NodeRef::<leptos::html::Div>::new();
    let at = ptr.clone();
    let p = StoredValue::new(ptr);
    let parts = use_context::<Parts>();
    let seen = StoredValue::new(0u32);
    let val = Memo::new(move |_| cur.with(|c| get_str(c, &p.read_value())));
    Effect::new(move |_| {
        let v = val.get();
        if let Some(p) = parts {
            p.roles.track(); // role chips show the role's name
        }
        // An undo or redo step draws the focused box too, as typing never does.
        let step = parts.map_or(0, |p| p.redraw.get());
        let forced = step != seen.get_value();
        seen.set_value(step);
        let Some(e) = el.get() else { return };
        let focused = document()
            .active_element()
            .is_some_and(|a| a.is_same_node(Some(&e)));
        let html = if md { chips_md(&v) } else { chips(&v) };
        if (forced || !focused) && e.inner_html() != html {
            e.set_inner_html(&html);
            if focused {
                cursor_to_end(&e);
            }
        }
    });
    // A box that renders markdown draws bold, italic and the rest as it is typed. It is drawn again
    // (the caret put back) after each change, but not while a keyboard is still composing a word.
    let composing = StoredValue::new(false);
    let redraw = move || {
        if let Some(e) = el.get_untracked() {
            draw_now(&e);
        }
    };
    let input = move |_| {
        let Some(e) = el.get() else { return };
        let v = serialize(&e);
        if v.is_empty() {
            e.set_inner_html(""); // leaves no <br>, so the grey name shows again
        }
        cur.update(|c| put(c, &p.read_value(), v));
        if md && !composing.get_value() {
            request_animation_frame(redraw);
        }
    };
    let key = move |e: ev::KeyboardEvent| {
        if let (Some(p), "{", false) = (parts, e.key().as_str(), novars) {
            p.on_brace();
        }
        if crate::common::is_enter(&e) {
            e.prevent_default();
            if multi {
                exec("insertLineBreak", "");
            }
        }
    };
    // Pasted text comes in as plain text, never as another page's HTML. A pasted link becomes a
    // slot (`[text](link)`): the text is the selection, or empty with the caret in its place.
    let paste = move |e: ev::ClipboardEvent| {
        e.prevent_default();
        let t = e
            .clipboard_data()
            .and_then(|d| d.get_data("text/plain").ok())
            .unwrap_or_default();
        if let (true, true, Some(root)) = (md, https(t.trim()) && !t.trim().contains(char::is_whitespace), el.get_untracked()) {
            let shown = window()
                .get_selection()
                .ok()
                .flatten()
                .and_then(|s| s.get_range_at(0).ok())
                .map(|r| selected_text(&r))
                .unwrap_or_default();
            let at = caret_pos(&root).unwrap_or(0).min(serialize(&root).chars().count());
            exec("insertText", &format!("[{shown}]({})", t.trim()));
            if shown.is_empty() {
                request_animation_frame(move || set_caret(&root, at + 1));
            }
            return;
        }
        exec(
            "insertText",
            &if multi {
                t
            } else {
                t.replace(['\r', '\n'], " ")
            },
        );
    };
    // A slot whose text stayed empty is the bare link, as it is sent.
    let leave = move |ev: ev::FocusEvent| {
        let Some(e) = el.get_untracked() else { return };
        // A dialog or popup that takes the focus keeps the box as it is: its saved selection would break.
        let to_dialog = ev
            .related_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .is_some_and(|t| t.closest("[role=dialog]").ok().flatten().is_some());
        if to_dialog {
            return;
        }
        let v = serialize(&e);
        let bare = bare_links(&v);
        if bare != v {
            e.set_inner_html(&chips_md(&bare));
            cur.update(|c| put(c, &p.read_value(), bare));
        }
    };
    let over = move || val.with(|v| v.chars().count() > max);
    let title = move || over().then(|| format!("Longer than {max} characters"));
    view! {
        <div node_ref=el class="ed" contenteditable="true" spellcheck="false" role="textbox" aria-label=ph data-ph=ph data-ptr=at
            aria-multiline=multi.to_string() data-md=md.then_some("") data-answer=answer.then_some("")
            class:need=move || over() || (req && val.with(|v| v.trim().is_empty())) title=title
            on:input=input on:keydown=key on:paste=paste
            on:focusout=leave
            on:compositionstart=move |_| composing.set_value(true)
            on:compositionend=move |_| { composing.set_value(false); if md { request_animation_frame(redraw) } }
            on:click=move |e| {
                caret_by_picture(&e);
                if let (Some(p), Some(d)) = (parts, el.get()) { p.chip_click(d.unchecked_into(), &e) }
            }></div>
    }
}

/// Discord's "is this link safe" step, for every link a click opens in the preview.
fn open_link(url: String) {
    // A typed `javascript:` link would run with the dashboard's session.
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    let text = format!("This link goes to {url}");
    ask(
        Ask::new("Open this link?").text(text).yes("Open link"),
        move |_| {
            let _ = window().open_with_url_and_target_and_features(&url, "_blank", "noopener");
        },
    )
}

/// The ready-made buttons a server's config offers: (action, what it does).
/// The steps of a chain (2 to 10): each a private answer (text), a Show info or a giveaway entry,
/// moved with the shared grip.
#[component]
fn ChainSteps(cur: RwSignal<Value>, at: String, parts: Parts) -> impl IntoView {
    let at = StoredValue::new(at);
    let steps = move || cur.with(|c| c.pointer(&at.get_value()).and_then(Value::as_array).cloned().unwrap_or_default());
    let edit = move |f: &dyn Fn(&mut Vec<Value>)| cur.update(|c| if let Some(a) = c.pointer_mut(&at.get_value()).and_then(Value::as_array_mut) { f(a) });
    let count = Memo::new(move |_| steps().len());
    let reorder = move |(from, to): (usize, usize)| {
        edit(&|a| if from != to && from < a.len() && to < a.len() { let o = a.remove(from); a.insert(to, o); })
    };
    let sorter = Sorter::new(Callback::new(move |l: crate::sortplan::Landing| reorder(l.pair())));
    let action = move |i: usize| steps().get(i).map(|x| get_str(x, "/action")).unwrap_or_default();
    let choices = move || parts.ready.get().into_iter().filter(|(k, _)| k == "answer" || k.starts_with("info:") || k.starts_with("giveaway")).collect::<Vec<_>>();
    view! {
        <div class="opts">
            {move || (0..count.get()).map(|i| view! {
                <div class="row fo" data-i=i.to_string()>
                    <Grip sorter />
                    <select aria-label="what this step does" on:change=move |e| {
                        let v = event_target_value(&e);
                        edit(&|a| { let keep = get_str(&a[i], "/answer/content"); a[i] = if v == "answer" { json!({"action": v, "answer": {"content": keep}}) } else { json!({"action": v}) } })
                    }>
                        {move || { let now = action(i); let mut list = choices();
                            if !list.iter().any(|(k, _)| *k == now) { list.push((now.clone(), "The saved choice (not offered right now)".into())) }
                            list.into_iter().map(|(k, n)| { let sel = k == now; view! { <option value=k selected=sel>{n}</option> } }).collect_view() }}
                    </select>
                    <Show when=move || action(i) == "answer">
                        <input aria-label="what this step says" maxlength="2000" placeholder="Answer"
                            class:need=move || steps().get(i).is_some_and(lacks_answer)
                            prop:value=move || steps().get(i).map(|x| get_str(x, "/answer/content")).unwrap_or_default()
                            on:input=move |e| { let t = event_target_value(&e); edit(&|a| a[i]["answer"] = json!({"content": t})) } />
                    </Show>
                    <crate::common::CloseButton label="remove this step" disabled={move || count.get() <= 2} on:click=move |_| edit(&|a| { a.remove(i); }) />
                </div>
            }).collect_view()}
            <div class="row"><AddButton label="Add a step" attr:disabled=move || { count.get() >= 10 } on:click=move |_| edit(&|a| a.push(json!({"action": "answer", "answer": {"content": ""}})))/>
                <span class="muted small">{move || format!("{} / 10", count.get())}</span></div>
        </div>
    }
}

/// What a saved button points at when the server no longer has it, or `None` for a kind that may
/// only be turned off (a ticket type, the rules).
fn gone_text(action: &str) -> Option<&'static str> {
    match action.split_once(':')?.0 {
        "form" => Some("This form does not exist."),
        "giveaway" => Some("This giveaway is not running or does not exist."),
        "giveaway_plan" => Some("This planned giveaway does not exist."),
        _ => None,
    }
}

fn ready_buttons(config: &Value) -> Vec<(String, String)> {
    let tickets = &config["tickets"];
    let mut list: Vec<(String, String)> = tickets["panels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| tickets["enabled"] == true && p["enabled"] != false)
        .filter_map(|p| {
            Some((
                format!("ticket:{}", p["id"].as_str()?),
                format!("Open a ticket: {}", p["name"].as_str().unwrap_or("")),
            ))
        })
        .collect();
    let v = &config["verification"];
    if v["enabled"] == true && v["mode"] == "Button" {
        list.push(("rules".into(), "I accept the rules".into()));
    }
    list
}

/// Clicks in the preview act as in Discord: links and buttons ask first, spoilers open.
fn preview_click(e: ev::MouseEvent) {
    let Some(t) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    if let Some(s) = t.closest(".spoiler").ok().flatten() {
        let _ = s.class_list().add_1("rev");
        return;
    }
    let url = t
        .closest("[data-url], a[href]")
        .ok()
        .flatten()
        .and_then(|a| {
            a.get_attribute("data-url")
                .or_else(|| a.get_attribute("href"))
        });
    if let Some(url) = url {
        e.prevent_default();
        open_link(url);
    }
}

/// Click-to-edit: a click on a part of the preview (marked `data-p` or `data-b`) opens the editor
/// on that part, the same text box or button popup the editor has. Links in the text, spoilers and
/// menus keep working as in Discord. Returns true when the click was taken.
fn preview_edit(e: &ev::MouseEvent, ed: Editor) -> bool {
    let Some(t) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return false;
    };
    let near = |s: &str| t.closest(s).ok().flatten();
    if ed.edit.get_untracked().is_none()
        || near(".spoiler, a[href], .dmenu, [data-dismiss]").is_some()
    {
        return false;
    }
    let Some(sel) = near("[data-p]")
        .and_then(|p| p.get_attribute("data-p"))
        .map(|k| ("data-ptr", k))
        .or_else(|| {
            near("[data-b]")
                .and_then(|b| b.get_attribute("data-b"))
                .map(|k| ("data-b", k))
        })
        .filter(|(_, k)| {
            k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/:_-".contains(&b))
        })
        .map(|(a, k)| format!(".live [{a}=\"{k}\"]"))
    else {
        return false;
    };
    e.prevent_default();
    ed.json_view.set(false);
    ed.pop.set(None);
    ed.edit.set(Some(true));
    request_animation_frame(move || {
        let Some(el) = document().query_selector(&sel).ok().flatten() else {
            return;
        };
        let o = web_sys::ScrollIntoViewOptions::new();
        o.set_behavior(crate::motion::scroll_behavior());
        o.set_block(web_sys::ScrollLogicalPosition::Center);
        el.scroll_into_view_with_scroll_into_view_options(&o);
        match el.dyn_into::<web_sys::HtmlElement>() {
            Ok(h) if h.tag_name() == "BUTTON" => h.click(),
            Ok(h) => {
                let _ = h.focus();
                cursor_to_end(&h);
            }
            Err(_) => {}
        }
    });
    true
}

/// The preview's menus act as in Discord: a click opens one, a pick shows its answer only to the
/// member, Dismiss message hides it again.
/// In the preview's open answer `(row, place)`, a place from here on is a button, not a menu option.
const ANSWER_BUTTON: usize = 100;

fn preview_menu(e: ev::MouseEvent, answer: RwSignal<Option<(usize, usize)>>) {
    let Some(t) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let near = |s: &str| t.closest(s).ok().flatten();
    // An answer button: its answer is the place after the 5 menu options a row can hold (100+).
    if let Some((r, b)) = near("[data-ans]")
        .and_then(|a| a.get_attribute("data-ans"))
        .and_then(|v| Some((v.split_once(':')?.0.parse().ok()?, v.split_once(':')?.1.parse::<usize>().ok()?)))
    {
        answer.set(Some((r, ANSWER_BUTTON + b)));
    } else if let Some(o) = near("[data-opt]") {
        let v = o.get_attribute("data-opt").unwrap_or_default();
        if let Some((r, o)) = v
            .split_once(':')
            .and_then(|(r, o)| Some((r.parse().ok()?, o.parse().ok()?)))
        {
            answer.set(Some((r, o)));
        }
        if let Some(m) = near(".dmenu") {
            let _ = m.class_list().remove_1("open");
        }
    } else if near("[data-dismiss]").is_some() {
        answer.set(None);
    } else if let Some(m) = near(".dmenu") {
        let _ = m.class_list().toggle("open");
    } else {
        preview_click(e)
    }
}

/// Whether an answer button, or a step of a chain, says something: typed text or an embed, or a
/// saved message.
fn says(b: &Value) -> bool {
    let text = b["answer"]["content"].as_str().is_some_and(|t| !t.trim().is_empty());
    text || b["answer"]["embeds"][0].is_object() || b["answer_from"].is_number()
}

/// Whether a button misses a private answer: its own, or one of a step of its chain.
fn lacks_answer(b: &Value) -> bool {
    let steps = b["actions"].as_array().into_iter().flatten();
    std::iter::once(b).chain(steps).any(|s| s["action"] == "answer" && !says(s))
}

/// The private answer the preview shows for the button `b` of row `r`: its own text and embed, or a
/// line when it takes them from a saved message (copied when the message is sent).
fn shown_answer(c: &Value, r: usize, b: usize) -> Option<Value> {
    let b = c.pointer(&format!("/body/components/{r}/components/{b}"))?;
    if b["action"] != "answer" {
        return None;
    }
    if b["answer_from"].is_number() {
        // The copy taken at the last save; none yet before the first save.
        if b["answer_copy"].is_object() {
            return Some(json!({"content": b["answer_copy"]["content"], "embeds": b["answer_copy"]["embeds"]}));
        }
        return Some(json!({"content": "The answer is a copy of a custom message, taken when you save this message."}));
    }
    Some(b["answer"].clone())
}

/// A change to a list inside the message (a menu's options).
type EditList = Box<dyn FnOnce(&mut Vec<Value>)>;

/// Which popup is open: an image or link slot (embed, slot), the colour (embed), the footer time
/// (embed), a button (row, button), a menu option's answer (row, option).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Pop {
    Slot(usize, usize),
    Color(usize),
    Time(usize),
    Button(usize, usize),
    Answer(usize, usize),
    /// The private answer of an answer button (row, button).
    Said(usize, usize),
}

/// (key, JSON pointer inside an embed, title, is an image).
const SLOTS: [(&str, &str, &str, bool); 6] = [
    ("thumb", "/thumbnail/url", "Thumbnail (top right)", true),
    ("image", "/image/url", "Large image", true),
    ("author_icon", "/author/icon_url", "Author icon", true),
    ("footer_icon", "/footer/icon_url", "Footer icon", true),
    ("author_url", "/author/url", "Author link", false),
    ("title_url", "/url", "Title link", false),
];

fn slot_ptr(k: usize, s: usize) -> String {
    format!("/body/embeds/{k}{}", SLOTS[s].1)
}

/// Days in a month (1..=12), leap years included, as a calendar shows them.
fn days_in(y: i32, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 = Monday for the 1st of a month (Sakamoto's method).
fn first_weekday(y: i32, m: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let sun0 = (y + y / 4 - y / 100 + y / 400 + T[m as usize - 1] + 1).rem_euclid(7);
    ((sun0 + 6) % 7) as u32
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A real month: weekdays, ‹ › to browse, and only the days that month has.
#[component]
pub(crate) fn Cal(
    ym: RwSignal<(i32, u32)>,
    #[prop(into)] picked: Signal<Option<(i32, u32, u32)>>,
    pick: impl Fn(u32) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let step = move |d: i32| {
        ym.update(|(y, m)| {
            let n = *y * 12 + *m as i32 - 1 + d;
            *y = n.div_euclid(12);
            *m = n.rem_euclid(12) as u32 + 1;
        })
    };
    view! {
        <div class="mo"><button class="ghost" aria-label="Previous month" on:click=move |_| step(-1)>"‹"</button>
            <b>{move || { let (y, m) = ym.get(); format!("{} {y}", MONTHS[m as usize - 1]) }}</b>
            <button class="ghost" aria-label="Next month" on:click=move |_| step(1)>"›"</button></div>
        <div class="cal">
            {["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].map(|d| view! { <b>{d}</b> }).collect_view()}
            {move || { let (y, m) = ym.get(); (0..first_weekday(y, m)).map(|_| view! { <span></span> }).collect_view() }}
            {move || { let (y, m) = ym.get(); (1..=days_in(y, m)).map(|d| view! {
                <button class:on=move || picked.get() == Some((y, m, d)) on:click=move |_| pick(d)>{d}</button> }).collect_view() }}
        </div>
    }
}

/// The colour of a new embed: Brim's blue, the Reset colour of the embed picker.
pub const EMBED_COLOUR: u32 = 0x0d9df8;

/// The popups' content. Each writes straight into the message.
fn pop_body(
    cur: RwSignal<Value>,
    pop: RwSignal<Option<(Pop, f64, f64)>>,
    p: Pop,
    parts: Parts,
) -> AnyView {
    let close = move || pop.set(None);
    let head = move |icon: &'static str, title: String| {
        view! {
            <h3>{crate::icons::icon(icon)}{title}<span class="sp"></span><crate::common::CloseButton label="Close" on:click=move |_| close() /></h3>
        }
    };
    match p {
        Pop::Slot(k, s) => {
            let (_, _, title, img) = SLOTS[s];
            let ptr = slot_ptr(k, s);
            let v = RwSignal::new(cur.with_untracked(|c| get_str(c, &ptr)));
            let had = !v.get_untracked().is_empty();
            let ptr = StoredValue::new(ptr);
            let done = move || {
                let x = v.get_untracked().trim().to_string();
                if x.is_empty() || https(&x) {
                    cur.update(|c| put(c, &ptr.read_value(), x));
                    close();
                }
            };
            view! {
                {head(if img { "image" } else { "link" }, title.into())}
                <input placeholder="https://" aria-label=title prop:value=move || v.get() class:need=move || v.with(|x| !x.trim().is_empty() && !https(x.trim()))
                    on:input=move |e| v.set(event_target_value(&e)) on:keydown=move |e: ev::KeyboardEvent| if crate::common::is_enter(&e) { done() } />
                <p class="muted small">{if img { "A link to a PNG, JPG, GIF or WebP image." } else { "Where a click on it goes." }}" Must start with https://"</p>
                <div class="row">
                    {had.then(|| view! { <button class="ghost" on:click=move |_| { cur.update(|c| put(c, &ptr.read_value(), String::new())); close() }>"Remove"</button> })}
                    <span class="sp"></span><button on:click=move |_| done()>"Done"</button>
                </div>
            }.into_any()
        }
        Pop::Button(r, b) => {
            let ptr = move |f: &str| format!("/body/components/{r}/components/{b}/{f}");
            let get = move |f: &'static str| move || cur.with(|c| get_str(c, &ptr(f)));
            let remove = move || {
                cur.update(|c| {
                    if let Some(rows) = c["body"]["components"].as_array_mut() {
                        if let Some(bs) = rows
                            .get_mut(r)
                            .and_then(|x| x.get_mut("components"))
                            .and_then(Value::as_array_mut)
                        {
                            if b < bs.len() {
                                bs.remove(b);
                            }
                            if bs.is_empty() {
                                rows.remove(r);
                            }
                        }
                    }
                });
                close()
            };
            let action = move || get("action")();
            // Sets what the button does; the link or the action goes, so only one is saved.
            let set_action = move |a: String| {
                let name = parts
                    .ready
                    .with_untracked(|l| l.iter().find(|(k, _)| *k == a).map(|(_, n)| n.clone()));
                cur.update(|c| {
                    let Some(o) = c
                        .pointer_mut(ptr("").trim_end_matches('/'))
                        .and_then(Value::as_object_mut)
                    else {
                        return;
                    };
                    // Only an answer button keeps an answer, and only a chain its steps.
                    if a != "answer" {
                        o.remove("answer");
                        o.remove("answer_from");
                        o.remove("count");
                    }
                    if a != "chain" {
                        o.remove("actions");
                    } else {
                        o.entry("actions").or_insert(json!([
                            {"action": "answer", "answer": {"content": ""}},
                            {"action": "answer", "answer": {"content": ""}}
                        ]));
                    }
                    if a.is_empty() {
                        o.remove("action");
                        o.insert("style".into(), json!(5));
                        o.insert("url".into(), json!(""));
                        return;
                    }
                    o.remove("url");
                    o.insert("style".into(), json!(if a == "rules" { 3 } else { 1 }));
                    if o.get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .is_empty()
                    {
                        // "Open a ticket: Help" gives the label "Help".
                        let label = name.unwrap_or_default();
                        let label = label.split_once(": ").map_or(label.as_str(), |(_, n)| n);
                        o.insert("label".into(), json!(label));
                    }
                    o.insert("action".into(), json!(a));
                })
            };
            view! {
                {head("link", "Button".into())}
                <div class="row"><label>"Does"</label><select aria-label="what the button does" on:change=move |e| set_action(event_target_value(&e))>
                    <option value="" prop:selected=move || action().is_empty()>"Opens a link"</option>
                    {move || { let now = action(); let mut list = parts.ready.get();
                        // A choice the server no longer offers stays visible, so the popup shows what is saved.
                        if !now.is_empty() && !list.iter().any(|(k, _)| *k == now) { list.push((now.clone(), if parts.known.get() { gone_text(&now).unwrap_or("The saved choice (not offered right now)") } else { "The saved choice (not offered right now)" }.into())) }
                        list.into_iter().map(|(k, n)| { let sel = k == now; view! { <option value=k selected=sel>{n}</option> } }).collect_view() }}
                </select></div>
                {move || { let now = action(); (parts.known.get() && !parts.ready.get().iter().any(|(k, _)| *k == now)).then(|| gone_text(&now)).flatten().map(|t| view! { <p class="err small">{t}" Brim greys the button out on copies sent in the last 30 days. Pick another thing for it to do, or remove it."</p> }) }}
                <Show when=move || action() == "chain"><ChainSteps cur at=ptr("actions") parts /></Show>
                <div class="row"><label>"Label"</label><input maxlength="80" aria-label="button label" class:need=move || get("label")().trim().is_empty()
                    prop:value=get("label") on:input=move |e| { let v = event_target_value(&e); cur.update(|c| put(c, &ptr("label"), v)) } /></div>
                <Show when=move || action().is_empty()>
                <div class="row"><label>"Link"</label><input placeholder="https://" aria-label="button link" class:need=move || !https(&get("url")())
                    prop:value=get("url") on:input=move |e| { let v = event_target_value(&e).trim().to_string(); cur.update(|c| put(c, &ptr("url"), v)) } /></div>
                </Show>
                <div class="row"><label>"Emoji"</label><button class="ghost eslot" aria-label="button emoji" on:click=move |e| parts.open(Sub::Emoji(Dest::Button(r, b)), e.current_target().and_then(|t| t.dyn_into().ok()).as_ref())>
                    {move || crate::msgparts::face(cur.with(|c| c.pointer(&ptr("emoji")).cloned()))}</button></div>
                <Show when=move || action() == "answer">
                    <div class="row"><label>"Count"</label><label class="check"><input type="checkbox" aria-label="count who pressed this button"
                        prop:checked=move || cur.with(|c| c.pointer(&ptr("count")).is_some_and(|v| v == true))
                        on:change=move |e| { let on = event_target_checked(&e); cur.update(|c| if let Some(o) = c.pointer_mut(ptr("").trim_end_matches('/')).and_then(Value::as_object_mut) { if on { o.insert("count".into(), json!(true)); } else { o.remove("count"); } }) } />" One press for each member. A second press takes it back."</label></div>
                    <div class="row"><label>"Answer"</label>
                    <button class="ans ghost" class:need=move || cur.with(|c| !says(&c["body"]["components"][r]["components"][b])) on:click=move |_| pop.update(|p| if let Some((q, _, _)) = p { *q = Pop::Said(r, b) })>{crate::icons::icon("message")}"Edit the answer"</button></div>
                </Show>
                <p class="muted small">{move || match action().as_str() {
                    "" => "A click opens the link.",
                    "rules" => "A click gives the member the verification roles. A member who must solve a captcha is sent to the Verify button instead, and a quarantined member stays quarantined.",
                    "answer" => "A click gives the member a reply that only they can see. It does not work in a DM copy.",
                    "chain" => "A click runs the steps in order and gives one private reply with what each step said. It stops at a step that is refused, and says why. A step that fails for a reason that passes by itself is tried again, up to 3 times. A form, a ticket and the rules button open a pop-up or answer on their own, so they are not steps. It does not work in a DM copy.",
                    a if a.starts_with("info:") => "A click shows this info to the member who pressed, in a reply only they can see. It shows only that member's own data. You set which kinds are on, and the period, under Advanced on the Bot settings page. It does not work in a DM copy.",
                    a if a.starts_with("form:") => "A click opens the form, with the same checks as the form's own panel. It does not work in a DM copy.",
                    a if a.starts_with("giveaway_plan:") => "A click enters the giveaway of this plan that runs now, with the same entry rules. When none runs, the member is told when the next one starts. It does not work in a DM copy.",
                    a if a.starts_with("giveaway:") => "A click enters this giveaway, with the same entry rules, also from another channel. It does not work in a DM copy.",
                    _ => "A click opens a ticket of this type, with the same checks as the ticket panel. It does not work in a DM copy.",
                }}</p>
                <p class="muted small">"Only Trusted Admins and above can add or change what a button does."</p>
                <div class="row"><button class="ghost" on:click=move |_| remove()>"Remove"</button><span class="sp"></span><button on:click=move |_| close()>"Done"</button></div>
            }.into_any()
        }
        Pop::Answer(r, o) => {
            let ptr = format!("/body/components/{r}/components/0/options/{o}/answer");
            view! {
                {head("message", "Answer".into())}
                <p class="muted small">"Brim sends this to the member who picked the option, as a reply only they can see. Links, emojis and variables such as {member} work."</p>
                <div class="tools">{crate::msgparts::tool_buttons(parts)}</div>
                <div class="live ansbox md" on:keydown=on_key><Ed cur ptr ph="Answer" max=2000 multi=true md=true req=true answer=true /></div>
                <div class="row"><span class="sp"></span><button on:click=move |_| close()>"Done"</button></div>
            }.into_any()
        }
        Pop::Said(r, b) => {
            let at = move |f: &str| format!("/body/components/{r}/components/{b}/{f}");
            let from = move || cur.with(|c| c.pointer(&at("answer_from")).and_then(Value::as_i64));
            let embedded = move || cur.with(|c| c.pointer(&at("answer/embeds/0")).is_some());
            let set = move |f: &dyn Fn(&mut serde_json::Map<String, Value>)| {
                cur.update(|c| {
                    if let Some(o) = c.pointer_mut(&at("")[..at("").len() - 1]).and_then(Value::as_object_mut) {
                        f(o)
                    }
                })
            };
            // Typed here (text and an embed) or a copy of a saved message: one at a time.
            let source = move |v: String| {
                set(&|o| match v.parse::<i64>() {
                    Ok(id) => {
                        o.remove("answer");
                        o.remove("answer_copy");
                        o.insert("answer_from".into(), json!(id));
                    }
                    Err(_) => {
                        o.remove("answer_from");
                        o.remove("answer_copy");
                        o.entry("answer").or_insert(json!({"content": ""}));
                    }
                })
            };
            let embed = move |on: bool| {
                set(&|o| {
                    if let Some(a) = o.get_mut("answer").and_then(Value::as_object_mut) {
                        if on {
                            a.insert("embeds".into(), json!([{"color": EMBED_COLOUR}]));
                        } else {
                            a.remove("embeds");
                        }
                    }
                })
            };
            view! {
                {head("message", "Answer".into())}
                <p class="muted small">"Brim sends this to the member who pressed the button, as a reply only they can see. Links, emojis and variables such as {member} work."</p>
                <div class="row"><label>"Take it from"</label><select aria-label="where the answer comes from" on:change=move |e| source(event_target_value(&e))>
                    <option value="" prop:selected=move || from().is_none()>"Typed here"</option>
                    {move || { let now = from().map(|f| f.to_string()); let mut list = parts.saved.get();
                        if let Some(n) = now.as_ref().filter(|n| !list.iter().any(|(k, _)| k == *n)) { list.push((n.clone(), "The custom message (not found)".into())) }
                        list.into_iter().map(|(k, n)| { let sel = now.as_ref() == Some(&k); view! { <option value=k selected=sel>{format!("A copy of {n}")}</option> } }).collect_view() }}
                </select></div>
                <Show when=move || from().is_none() fallback=move || view! { <p class="muted small">{move || match cur.with(|c| c.pointer(&at("answer_copy/at")).and_then(Value::as_i64)) {
                    Some(t) => format!("Taken from that custom message on {}. Save this message again to take its new text.", crate::discord::time(t, "D")),
                    None => "Brim takes the text and embeds of that custom message when you save this message. Later changes to it count only after you save this message again.".to_string(),
                }}</p> }>
                    <div class="tools">{crate::msgparts::tool_buttons(parts)}</div>
                    <div class="live ansbox md" on:keydown=on_key><Ed cur ptr=at("answer/content") ph="Answer" max=2000 multi=true md=true answer=true /></div>
                    <Show when=embedded fallback=move || view! { <div class="row"><button class="ghost" on:click=move |_| embed(true)>"Add an embed"</button></div> }>
                        <div class="live ansbox"><b><Ed cur ptr=at("answer/embeds/0/title") ph="Embed title" max=256 answer=true /></b></div>
                        <div class="live ansbox md" on:keydown=on_key><Ed cur ptr=at("answer/embeds/0/description") ph="Embed text" max=4096 multi=true md=true answer=true /></div>
                        <div class="row"><button class="ghost" on:click=move |_| embed(false)>"Remove the embed"</button></div>
                    </Show>
                </Show>
                <div class="row"><span class="sp"></span><button on:click=move |_| close()>"Done"</button></div>
            }.into_any()
        }
        Pop::Color(k) => {
            let at = format!("/body/embeds/{k}/color");
            let value = Signal::derive(move || cur.with(|c| c.pointer(&at).and_then(Value::as_u64).map(|x| x as u32)));
            let set = Callback::new(move |c: Option<u32>| {
                // The embed may be gone, or not an object in typed JSON.
                cur.update(|v| {
                    if let Some(o) = v.pointer_mut(&format!("/body/embeds/{k}")).and_then(Value::as_object_mut) {
                        match c {
                            Some(c) => o.insert("color".into(), json!(c)),
                            None => o.remove("color"),
                        };
                    }
                })
            });
            // No title and no close button: a click outside, or Escape, closes it.
            view! { <crate::colorpick::ColorBody value set default=Some(EMBED_COLOUR) none=true /> }.into_any()
        }
        Pop::Time(k) => {
            let tptr = StoredValue::new(format!("/body/embeds/{k}/timestamp"));
            let t = move || cur.with(|c| get_str(c, &tptr.read_value()));
            let set = move |v: String| cur.update(|c| put(c, &tptr.read_value(), v));
            let kind = move || match t().as_str() {
                "" => "none",
                "now" => "now",
                x if x.starts_with('+') => "after",
                _ => "fixed",
            };
            // The date shown and picked, in the browser's time zone.
            let d = js_sys::Date::new_0();
            if kind() == "fixed" {
                d.set_time(js_sys::Date::parse(&t()));
            }
            let ym = RwSignal::new((d.get_full_year() as i32, d.get_month() + 1));
            let day = RwSignal::new((d.get_full_year() as i32, d.get_month() + 1, d.get_date()));
            let hm = RwSignal::new(format!("{:02}:{:02}", d.get_hours(), d.get_minutes()));
            let write_fixed = move || {
                let (y, m, dd) = day.get_untracked();
                let (h, mi) = hm
                    .get_untracked()
                    .split_once(':')
                    .map_or((18, 0), |(h, m)| {
                        (h.parse().unwrap_or(18), m.parse().unwrap_or(0))
                    });
                let at = js_sys::Date::new_with_year_month_day_hr_min(
                    y as u32,
                    m as i32 - 1,
                    dd as i32,
                    h,
                    mi,
                );
                set(String::from(at.to_iso_string()));
            };
            let after = RwSignal::new(
                t().strip_prefix('+')
                    .and_then(|n| n.parse::<i64>().ok())
                    .unwrap_or(7200),
            );
            let unit = RwSignal::new(if after.get_untracked() % 86_400 == 0 {
                86_400
            } else if after.get_untracked() % 3600 == 0 {
                3600
            } else {
                60
            });
            let write_after = move || {
                let n =
                    (after.get_untracked() / unit.get_untracked()).max(1) * unit.get_untracked();
                set(format!("+{}", n.min(365 * 86_400)));
            };
            let seg = [
                ("none", "None"),
                ("now", "When sent"),
                ("fixed", "Date and time"),
                ("after", "After sending"),
            ];
            view! {
                {head("calendar", "Time in the footer".into())}
                <div class="seg wrap">{seg.map(|(key, l)| view! { <button class:on=move || kind() == key on:click=move |_| match key {
                    "none" => set(String::new()), "now" => set("now".into()), "fixed" => write_fixed(), _ => write_after() }>{l}</button> }).collect_view()}</div>
                {move || match kind() {
                    "now" => view! { <p class="muted small">"Shows the moment Brim posts it. Each member sees it in their own time zone."</p> }.into_any(),
                    "fixed" => view! {
                        <Cal ym picked=Signal::derive(move || Some(day.get())) pick=move |d| { let (y, m) = ym.get_untracked(); day.set((y, m, d)); write_fixed() } />
                        <div class="row"><span class="muted small">"Time"</span><input class="hm" maxlength="5" aria-label="time" prop:value=move || hm.get()
                            class:need=move || !valid_hm(&hm.get()) on:input=move |e| { hm.set(event_target_value(&e)); if valid_hm(&hm.get_untracked()) { write_fixed() } } /></div>
                        <p class="muted small">"In your time zone. Each member sees it in their own."</p>
                    }.into_any(),
                    "after" => view! {
                        <div class="row"><input class="num" type="number" min="1" aria-label="how long after" prop:value=move || (after.get() / unit.get()).to_string()
                            on:input=move |e| { after.set(event_target_value(&e).parse::<i64>().unwrap_or(1) * unit.get_untracked()); write_after() } />
                            <select aria-label="unit" on:change=move |e| { let n = after.get_untracked() / unit.get_untracked(); unit.set(event_target_value(&e).parse().unwrap_or(3600)); after.set(n * unit.get_untracked()); write_after() }>
                                {[(60, "minutes"), (3600, "hours"), (86_400, "days")].map(|(v, l)| view! { <option value=v.to_string() prop:selected=move || unit.get() == v>{l}</option> }).collect_view()}
                            </select></div>
                        <p class="muted small">"Counted from when Brim posts it. Good for “starts in 2 hours”. At most a year."</p>
                    }.into_any(),
                    _ => ().into_any(),
                }}
            }.into_any()
        }
    }
}

pub(crate) fn valid_hm(s: &str) -> bool {
    s.split_once(':').is_some_and(|(h, m)| {
        h.len() == 2
            && m.len() == 2
            && h.parse::<u32>().is_ok_and(|h| h < 24)
            && m.parse::<u32>().is_ok_and(|m| m < 60)
    })
}

/// The message editor: the Message and Preview tabs and their popups, on `cur["body"]`. The Message
/// Builder and the Bot messages page share it.
#[derive(Clone, Copy)]
pub(crate) struct Editor {
    pub cur: RwSignal<Value>,
    pub pop: RwSignal<Option<(Pop, f64, f64)>>,
    pub json_view: RwSignal<bool>,
    jtext: RwSignal<String>,
    pub jerr: RwSignal<Option<String>>,
    phone: RwSignal<bool>,
    /// The preview's open menu answer: (row, option).
    pub answer: RwSignal<Option<(usize, usize)>>,
    pub parts: Parts,
    hist: StoredValue<Hist>,
    /// A built-in bot message: no buttons, menus or embed times (Brim adds its own buttons).
    plain: bool,
    /// None: this message cannot be edited. Some(open): the editor is open (Edit message opens it).
    pub edit: RwSignal<Option<bool>>,
}

impl Editor {
    pub fn new(cur: RwSignal<Value>, g: StoredValue<String>, plain: bool) -> Self {
        let pop = RwSignal::new(None::<(Pop, f64, f64)>);
        let (json_view, jtext, jerr) = (
            RwSignal::new(false),
            RwSignal::new(String::new()),
            RwSignal::new(None::<String>),
        );
        let phone = RwSignal::new(false);
        let parts = Parts::new(cur, g);
        provide_context(parts);
        // Escape closes the top popup, wherever the focus is (often still in the text box).
        let esc_key = window_event_listener(ev::keydown, move |e| {
            if e.key() != "Escape" {
                return;
            }
            if parts.sub.get_untracked().is_some() {
                parts.close()
            } else {
                pop.set(None)
            }
        });
        on_cleanup(move || esc_key.remove());
        let hist = StoredValue::new(Hist::default());
        // Every change of the body is a step; edits less than 0.7 s apart are one step.
        Effect::new(move |_| {
            let b = cur.with(|c| c["body"].clone());
            hist.update_value(|h| {
                if h.last.is_null() {
                    h.last = b;
                } else if h.last != b {
                    let now = js_sys::Date::now();
                    if now - h.at > 700.0 {
                        let before = std::mem::replace(&mut h.last, b);
                        h.past.push(before);
                        h.past.drain(..h.past.len().saturating_sub(100));
                    } else {
                        h.last = b;
                    }
                    h.at = now;
                    h.future.clear();
                }
            });
        });
        // The preview's open menu answer: (row, option).
        let answer = RwSignal::new(None::<(usize, usize)>);
        let ed = Editor {
            cur,
            pop,
            json_view,
            jtext,
            jerr,
            phone,
            answer,
            parts,
            hist,
            plain,
            edit: RwSignal::new(None),
        };
        // Undo and redo in a message text box, from the keys or from the browser's own menu.
        // Also with no focus (a box that undo just removed had it).
        let in_box = || {
            document().active_element().is_none_or(|a| {
                a.get_attribute("contenteditable").as_deref() == Some("true")
                    || (a.tag_name() == "BODY"
                        && document()
                            .query_selector(".live .ed")
                            .ok()
                            .flatten()
                            .is_some())
            })
        };
        let keys = window_event_listener(ev::keydown, move |e| {
            let k = e.key().to_lowercase();
            if !(e.ctrl_key() || e.meta_key()) || e.alt_key() || e.is_composing() || !in_box() {
                return;
            }
            match (k.as_str(), e.shift_key()) {
                ("z", false) => ed.step(true),
                ("z", true) | ("y", false) => ed.step(false),
                _ => return,
            }
            e.prevent_default();
        });
        let menu = window_event_listener(ev::beforeinput, move |e| {
            let undo = match e.input_type().as_str() {
                "historyUndo" => true,
                "historyRedo" => false,
                _ => return,
            };
            if in_box() {
                e.prevent_default();
                ed.step(undo);
            }
        });
        on_cleanup(move || {
            keys.remove();
            menu.remove()
        });
        ed
    }

    /// One step back (`undo`) or forward through the message, whatever changed it.
    fn step(self, undo: bool) {
        let to = self.hist.try_update_value(|h| {
            let (from, to) = if undo {
                (&mut h.past, &mut h.future)
            } else {
                (&mut h.future, &mut h.past)
            };
            let t = from.pop()?;
            to.push(std::mem::replace(&mut h.last, t.clone()));
            h.at = 0.0;
            Some(t)
        });
        if let Some(Some(t)) = to {
            self.cur.update(|c| c["body"] = t);
            self.parts.redraw.update(|n| *n += 1);
        }
    }

    /// Closes the editor's popups and goes back to the visual view, for a newly opened message.
    pub fn reset(self) {
        self.json_view.set(false);
        self.pop.set(None);
        self.parts.sub.set(None);
        self.answer.set(None);
        let b = self.cur.with_untracked(|c| c["body"].clone());
        self.hist.set_value(Hist {
            last: b,
            ..Hist::default()
        });
    }

    /// (Message tab, Preview tab, the popup layer).
    #[allow(clippy::type_complexity)]
    pub fn views(
        self,
    ) -> (
        impl Fn() -> AnyView + Copy + Send + Sync + 'static,
        impl Fn() -> AnyView + Copy + Send + Sync + 'static,
        impl Fn() -> Option<AnyView> + Copy + Send + Sync + 'static,
    ) {
        let Editor {
            cur,
            pop,
            json_view,
            jtext,
            jerr,
            phone,
            answer,
            parts,
            plain,
            edit,
            ..
        } = self;
        // Opens a popup under the control that was clicked (where it was clicked, for an embed's tall edge).
        let open_pop = move |e: ev::MouseEvent, p: Pop| {
            e.stop_propagation();
            let Some(t) = e
                .current_target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            else {
                return;
            };
            let r = t.get_bounding_client_rect();
            let y = if r.height() > 60.0 {
                e.client_y() as f64
            } else {
                r.bottom()
            };
            let (left, top) = crate::msgparts::place(r.left(), y);
            pop.set(Some((p, left, top)));
        };
        // The message's structure; the editor is rebuilt only when it changes, never per key typed.
        // Per embed: whether it has a thumbnail, and each field's inline flag. Then the buttons per row.
        let shape = Memo::new(move |_| {
            cur.with(|c| {
                let embeds: Vec<(bool, Vec<bool>)> = c["body"]["embeds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| {
                        (
                            e.pointer("/thumbnail/url")
                                .and_then(Value::as_str)
                                .is_some_and(|u| !u.is_empty()),
                            e["fields"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|f| f["inline"] == true)
                                .collect(),
                        )
                    })
                    .collect();
                // (is a menu, buttons or menu options)
                let rows: Vec<(bool, usize)> = c["body"]["components"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| match r.pointer("/components/0") {
                        Some(m) if m["type"] == 3 => {
                            (true, m["options"].as_array().map_or(0, Vec::len))
                        }
                        _ => (false, r["components"].as_array().map_or(0, Vec::len)),
                    })
                    .collect();
                (embeds, rows)
            })
        });
        let edit_embed = move |k: usize, f: Box<dyn FnOnce(&mut Value)>| {
            cur.update(|c| {
                // Typed JSON can hold a number where an embed belongs; indexing that by key panics.
                if let Some(e) = c["body"]["embeds"].get_mut(k).filter(|e| e.is_object()) {
                    f(e)
                }
            })
        };
        let slot = move |k: usize, s: usize, cls: &'static str| {
            let (_, _, title, img) = SLOTS[s];
            let url = move || cur.with(|c| get_str(c, &slot_ptr(k, s)));
            if !img {
                return view! { <button class="lnk ib" class:set=move || !url().is_empty() title=title aria-label=title on:click=move |e| open_pop(e, Pop::Slot(k, s))>{crate::icons::icon("link")}</button> }.into_any();
            }
            view! {
            <button class=move || if url().is_empty() { format!("slot {cls}") } else { "slotbtn".into() } class:need=move || { let u = url(); !u.is_empty() && !https(&u) }
                title=title aria-label=title on:click=move |e| open_pop(e, Pop::Slot(k, s))>
                {move || { let u = url(); if https(&u) { view! { <img class=cls src=u alt="" /> }.into_any() } else { crate::icons::icon("image") } }}
            </button>
        }.into_any()
        };
        let field = move |k: usize, i: usize, span: usize| {
            let fp = move |x: &str| format!("/body/embeds/{k}/fields/{i}/{x}");
            let mv = move |d: isize| {
                edit_embed(
                    k,
                    Box::new(move |e| {
                        if let Some(a) = e["fields"].as_array_mut() {
                            let j = i as isize + d;
                            if j >= 0 && (j as usize) < a.len() {
                                a.swap(i, j as usize)
                            }
                        }
                    }),
                )
            };
            view! {
                <div class="blk fbox" style=format!("grid-column:span {span}")>
                    <div class="fctl">
                        <button class="ghost ib" title="Move up" aria-label="Move field up" on:click=move |_| mv(-1)>{crate::icons::icon("arrow_up")}</button>
                        <button class="ghost ib" title="Move down" aria-label="Move field down" on:click=move |_| mv(1)>{crate::icons::icon("arrow_down")}</button>
                        <label><input type="checkbox" aria-label=format!("Inline: embed {}, field {}", k + 1, i + 1) prop:checked=move || cur.with(|c| c.pointer(&fp("inline")) == Some(&json!(true)))
                            on:change=move |e| { let v = event_target_checked(&e); edit_embed(k, Box::new(move |em| {
                                if let Some(f) = em.pointer_mut(&format!("/fields/{i}")).and_then(Value::as_object_mut) { f.insert("inline".into(), json!(v)); }
                            }));
                            // The new layout rebuilds the fields, so the focus goes back to this tick box.
                            request_animation_frame(move || {
                                let sel = format!("[aria-label=\"Inline: embed {}, field {}\"]", k + 1, i + 1);
                                if let Some(e) = document().query_selector(&sel).ok().flatten().and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) { let _ = e.focus(); }
                            }) } />"Inline"</label>
                        <span class="sp"></span>
                        <crate::common::CloseButton label="Remove field" on:click=move |_| edit_embed(k, Box::new(move |e| {
                            if let Some(a) = e["fields"].as_array_mut() { a.remove(i); if a.is_empty() { e.as_object_mut().map(|o| o.remove("fields")); } } })) />
                    </div>
                    <b><Ed cur ptr=fp("name") ph="Field name" max=256 md=true req=true /></b>
                    <div class="md"><Ed cur ptr=fp("value") ph="Field value" max=1024 multi=true md=true req=true /></div>
                </div>
            }
        };
        let embed_view = move |k: usize, thumb: bool, inline: Vec<bool>, many: bool| {
            let ep = move |x: &str| format!("/body/embeds/{k}{x}");
            let color = move || {
                cur.with(|c| {
                    c.pointer(&ep("/color"))
                        .and_then(Value::as_u64)
                        .map_or("#1e1f22".into(), |c| format!("#{c:06x}"))
                })
            };
            let ts = move || cur.with(|c| get_str(c, &ep("/timestamp")));
            let nf = inline.len();
            view! {
                <div class="embed th" style=move || format!("border-left-color:{}", color())>
                    <button class="edge" title="Change colour" aria-label="Change embed colour" on:click=move |e| open_pop(e, Pop::Color(k))></button>
                    {many.then(|| view! { <crate::common::CloseButton label="Remove embed" class="x" on:click=move |_| { pop.set(None); cur.update(|c| { if let Some(a) = c["body"]["embeds"].as_array_mut() { a.remove(k); } }) } /> })}
                    <span class="thumbslot">{slot(k, 0, "thumbimg")}</span>
                    <small class="author blk">{slot(k, 2, "ico")}{slot(k, 4, "")}<b><Ed cur ptr=ep("/author/name") ph="Author name" max=256 /></b></small>
                    <b class="blk ttl">{slot(k, 5, "")}<Ed cur ptr=ep("/title") ph="Title" max=256 md=true /></b>
                    <div class="md"><Ed cur ptr=ep("/description") ph="Description" max=4096 multi=true md=true /></div>
                    {(nf > 0).then(|| view! { <div class="fields">{crate::discord::field_rows(&inline, thumb).into_iter().flat_map(|r| { let span = 12 / r.len(); r.into_iter().map(move |i| field(k, i, span)) }).collect_view()}</div> })}
                    <AddButton label="Add field" class="addf" attr:disabled={nf >= 25} on:click=move |_| edit_embed(k, Box::new(|e| {
                        let f = json!({"name": "", "value": "", "inline": true});
                        match e["fields"].as_array_mut() { Some(a) => a.push(f), None => { e.as_object_mut().map(|o| o.insert("fields".into(), json!([f]))); } } })) />
                    <div class="imgslot">{slot(k, 1, "bigimg")}</div>
                    <small class="muted author blk foot">{slot(k, 3, "ico")}<Ed cur ptr=ep("/footer/text") ph="Footer text" max=2048 />{(!plain).then(|| view! { <span class="dotsep">"•"</span>
                        <button class="tsbtn" class:set=move || !ts().is_empty() on:click=move |e| open_pop(e, Pop::Time(k))>{crate::icons::icon("calendar")}
                            {move || { let t = ts(); match t.as_str() { "" => "Add time".to_string(), "now" => "When sent".to_string(), _ => crate::discord::stamp(&t) } }}</button> })}</small>
                </div>
            }
        };
        let remove_row = move |r: usize| {
            pop.set(None);
            cur.update(|c| {
                if let Some(a) = c["body"]["components"].as_array_mut() {
                    if r < a.len() {
                        a.remove(r);
                    }
                }
            })
        };
        let menu_live = move |r: usize, n: usize| {
            let base = format!("/body/components/{r}/components/0");
            let op = move |o: usize, f: &str| {
                format!("/body/components/{r}/components/0/options/{o}/{f}")
            };
            let opts = move |f: EditList| {
                pop.set(None);
                cur.update(|c| {
                    if let Some(a) = c
                        .pointer_mut(&format!("/body/components/{r}/components/0/options"))
                        .and_then(Value::as_array_mut)
                    {
                        f(a)
                    }
                })
            };
            view! {
                <div class="dmenu edit">
                    <div class="dsel"><Ed cur ptr=format!("{base}/placeholder") ph="Text on the closed menu (optional)" max=150 novars=true /><span class="caret">"⌄"</span>
                        <crate::common::CloseButton label="Remove menu" on:click=move |_| remove_row(r) /></div>
                    {(0..n).map(|o| view! {
                        <div class="dopt">
                            <button class="eslot" title="Emoji" aria-label=format!("Emoji for option {}", o + 1) on:click=move |e| parts.open(Sub::Emoji(Dest::Opt(r, o)), e.current_target().and_then(|t| t.dyn_into().ok()).as_ref())>
                                {move || crate::msgparts::face(cur.with(|c| c.pointer(&op(o, "emoji")).cloned()))}</button>
                            <div class="otext"><b><Ed cur ptr=op(o, "label") ph="Option name" max=100 req=true novars=true /></b>
                                <small><Ed cur ptr=op(o, "description") ph="Description (optional)" max=100 novars=true /></small></div>
                            <span class="fctl">
                                <button class="ghost ib" title="Move up" aria-label="Move option up" on:click=move |_| opts(Box::new(move |a| if o > 0 { a.swap(o, o - 1) }))>{crate::icons::icon("arrow_up")}</button>
                                <button class="ghost ib" title="Move down" aria-label="Move option down" on:click=move |_| opts(Box::new(move |a| if o + 1 < a.len() { a.swap(o, o + 1) }))>{crate::icons::icon("arrow_down")}</button>
                                <crate::common::CloseButton label="Remove option" on:click=move |_| opts(Box::new(move |a| { if o < a.len() { a.remove(o); } })) />
                            </span>
                            <button class="ans ghost" class:need=move || cur.with(|c| get_str(c, &op(o, "answer")).trim().is_empty()) on:click=move |e| open_pop(e, Pop::Answer(r, o))>{crate::icons::icon("message")}"Answer"</button>
                        </div>
                    }).collect_view()}
                    {(n < 25).then(|| view! { <AddButton label="Add option" class="addf" on:click=move |_| opts(Box::new(|a| a.push(json!({"label": "", "answer": ""})))) /> })}
                </div>
            }
        };
        let buttons_live = move |rows: Vec<(bool, usize)>| {
            rows.into_iter().enumerate().map(|(r, (is_menu, n))| if is_menu { menu_live(r, n).into_any() } else { view! {
            <div class="drow">
                {(0..n).map(|b| {
                    let get = move |f: &str| cur.with(|c| get_str(c, &format!("/body/components/{r}/components/{b}/{f}")));
                    let emo = move || cur.with(|c| c.pointer(&format!("/body/components/{r}/components/{b}/emoji")).cloned()).filter(|e| !e.is_null());
                    let ready = move || !get("action").is_empty();
                    let style = move || cur.with(|c| c.pointer(&format!("/body/components/{r}/components/{b}/style")).and_then(Value::as_u64));
                    view! { <button class="dbtn link-b" data-b=format!("{r}:{b}") class:primary=move || style() == Some(1) class:success=move || style() == Some(3) class:need=move || get("label").trim().is_empty() || (!ready() && !https(&get("url"))) || cur.with(|c| lacks_answer(&c["body"]["components"][r]["components"][b])) on:click=move |e| open_pop(e, Pop::Button(r, b))>
                        {move || emo().map(|e| crate::msgparts::face(Some(e)))}
                        {move || { let l = get("label"); if l.is_empty() { "Button".to_string() } else { l } }}{move || (!ready()).then_some(" ↗")}</button> }
                }).collect_view()}
                {(n < 5).then(|| view! { <AddButton label="Add button" class="addf inl" on:click=move |_| cur.update(|c| { if let Some(a) = c.pointer_mut(&format!("/body/components/{r}/components")).and_then(Value::as_array_mut) { a.push(json!({"type": 2, "style": 5, "label": "", "url": ""})) } }) /> })}
                <crate::common::CloseButton label="Remove button row" on:click=move |_| remove_row(r) />
            </div>
        }.into_any() }).collect_view()
        };
        // A part that Brim does not send is not offered. An older copy that has one still shows it.
        let sent = Memo::new(move |_| cur.with(|c| c["sent"].as_str().map(String::from)));
        // The box stays while the message is open: removing it under the person who empties it stops
        // the page.
        let above = Memo::new(move |was: Option<&(Value, bool)>| {
            cur.with(|c| {
                let show = matches!(c["sent"].as_str(), None | Some("text"))
                    || !get_str(c, "/body/content").trim().is_empty()
                    || was.is_some_and(|(key, on)| *on && *key == c["key"]);
                (c["key"].clone(), show)
            })
        });
        let message_live = move || {
            let sent = sent.get();
            let (embeds, brows) = shape.get();
            let (ne, nr) = (embeds.len(), brows.len());
            let text_only = sent.as_deref() == Some("text");
            let one = sent.as_deref() == Some("one");
            let hint = match (text_only || one, ne) {
                (true, 0) => String::new(),
                (true, _) => "Click the embed's coloured edge to change its colour · grey squares are images you can add".into(),
                _ => format!("{ne} / 10 embeds · click an embed's coloured edge to change its colour · grey squares are images you can add"),
            };
            // Read inside their own nodes: a read here would draw the whole message, and its text
            // boxes, again on every key.
            let sender = move || cur.with(|c| crate::discord::sender(&c["webhook"]));
            view! {
                <div class="dmsg live">
                    <img class="avatar" src=move || sender().1 alt="" />
                    <div>
                        <b>{move || sender().0}" "</b><span class="chip">"APP"</span>
                        {move || above.get().1.then(|| view! { <Ed cur ptr="/body/content" ph=if text_only { "Text of the message" } else { "Text above the embeds (optional)" } max=2000 multi=true md=true /> })}
                        {embeds.into_iter().enumerate().map(|(k, (thumb, inl))| embed_view(k, thumb, inl, true)).collect_view()}
                        {buttons_live(brows)}
                    </div>
                </div>
                <div class="addembed">
                    {(!text_only && (!one || ne == 0)).then(|| view! { <AddButton label="Add embed" attr:disabled={ne >= 10} on:click=move |_| cur.update(|c| match c["body"]["embeds"].as_array_mut() { Some(a) => a.push(json!({"color": EMBED_COLOUR})), None => c["body"]["embeds"] = json!([{"color": EMBED_COLOUR}]) }) /> })}
                    {(!plain).then(|| view! {
                    <AddButton label="Add button row" attr:disabled={nr >= 5} on:click=move |_| cur.update(|c| { let r = json!({"type": 1, "components": [{"type": 2, "style": 5, "label": "", "url": ""}]}); match c["body"]["components"].as_array_mut() { Some(a) => a.push(r), None => c["body"]["components"] = json!([r]) } }) />
                    <AddButton label="Add menu" attr:disabled={nr >= 5} on:click=move |_| cur.update(|c| { let r = json!({"type": 1, "components": [{"type": 3, "options": [{"label": "", "answer": ""}]}]}); match c["body"]["components"].as_array_mut() { Some(a) => a.push(r), None => c["body"]["components"] = json!([r]) } }) />
                    })}
                    <span class="muted small">{hint}</span>
                </div>
            }
        };
        let to_json = move || {
            jtext.set(
                serde_json::to_string_pretty(&cur.with_untracked(|c| c["body"].clone()))
                    .unwrap_or_default(),
            );
            jerr.set(None);
            json_view.set(true);
        };
        let marks = RwSignal::new(false);
        let message_tab = move || {
            view! {
                <div class="card mcard" class:marks=move || marks.get() on:keydown=on_key>
                    <div class="pvtop"><h2>"Message"</h2><span class="sp"></span>
                        <div class="seg" role="group" aria-label="editor view">
                            <button class:on=move || !json_view.get() on:click=move |_| json_view.set(false)>"Visual"</button>
                            <button class:on=move || json_view.get() on:click=move |_| to_json()>"JSON"</button>
                        </div>
                        <Tip text="Type straight into the message. Grey names show what can be filled. Grey squares are images you can add, the link icons add a link to the author or title. Tick Inline to put a field next to the one before it, as Discord does. Type { or press { } for variables Brim fills in when it sends. JSON is for advanced users and is checked when you save." />
                    </div>
                    {crate::msgparts::placeholder_hint()}
                    {move || if json_view.get() { view! {
                        <textarea class="json" spellcheck="false" aria-label="message JSON" class:need=move || jerr.with(Option::is_some) prop:value=move || jtext.get()
                            on:input=move |e| { let v = event_target_value(&e); jtext.set(v.clone()); match serde_json::from_str::<Value>(&v) {
                                Ok(b) if b.is_object() => { cur.update(|c| c["body"] = b); jerr.set(None) }
                                Ok(_) => jerr.set(Some("The message must be an object: { ... }".into())),
                                Err(e) => jerr.set(Some(format!("Not valid JSON: {e}"))),
                            } }></textarea>
                        {move || match jerr.get() { Some(e) => view! { <p class="err small">{e}</p> }.into_any(), None => view! { <p class="muted small">"Text, embeds and link buttons, as Discord's JSON. Saving checks every key and Discord's limits and says what is wrong."</p> }.into_any() }}
                    }.into_any() } else { view! {
                        <div class="tools">
                            {WRAPS.map(|(l, name, o, c, k, sh)| { let t = tip(name, k, sh); view! { <button class="ghost" title=t.clone() aria-label=t on:mousedown=move |e| { e.prevent_default(); wrap_sel(o, c) }>{l}</button> } }).collect_view()}
                            <button class="ghost ib" title=tip("Link", "k", false) aria-label=tip("Link", "k", false) on:mousedown=|e| { e.prevent_default(); link() }>{crate::icons::icon("link")}</button>
                            {LINES.map(|(l, tip, p)| view! { <button class="ghost" title=tip aria-label=tip on:mousedown=move |e| { e.prevent_default(); line_sel(p) }>{l}</button> }).collect_view()}
                            {crate::msgparts::tool_buttons(parts)}
                            <button class="ghost" class:on=move || marks.get() title="Show or hide the ** marks" aria-label="Toggle Markdown" aria-pressed=move || marks.get().to_string() on:mousedown=move |e| { e.prevent_default(); marks.update(|m| *m = !*m) }>"Toggle Markdown"</button>
                        </div>
                        {message_live}
                    }.into_any() }}
                </div>
            }
        };
        let preview_tab = move || {
            // Wide enough for both: the phone preview sits beside the desktop one and the toggle goes.
            let card = NodeRef::<leptos::html::Div>::new();
            let both = RwSignal::new(false);
            let measure = move || {
                if let Some(c) = card.try_get_untracked().flatten() {
                    both.set(c.client_width() >= BOTH_WIDTH)
                }
            };
            Effect::new(move |_| {
                edit.track();
                request_animation_frame(measure);
            });
            let resize = window_event_listener(ev::resize, move |_| measure());
            on_cleanup(move || resize.remove());
            let pane = move |phone: bool, note: bool| {
                view! {
                    <div class="pvwrap" class:phone=phone class:can=move || edit.get().is_some()
                        on:click=move |e| if !preview_edit(&e, self) { preview_menu(e, answer) }>
                        {move || cur.with(|c| { let mut m = with_added(c, editable(c, crate::msgparts::examples(&as_sent(c, body_to_save(c))))); m["_as"] = c["webhook"].clone(); crate::discord::bot(&m) })}
                        {move || note.then(|| cur.with(added_notice))}
                        {move || match pop.get() { Some((Pop::Said(r, b), _, _)) => Some((r, ANSWER_BUTTON + b)), _ => answer.get() }.and_then(|(r, o)| cur.with(|c| if o >= ANSWER_BUTTON { shown_answer(c, r, o - ANSWER_BUTTON) } else {
                                c.pointer(&format!("/body/components/{r}/components/0/options/{o}/answer")).cloned().map(|a| json!({"content": a}))
                            }))
                            .map(|a| crate::discord::bot(&json!({"content": crate::msgparts::examples(&a["content"]), "embeds": crate::msgparts::examples(&a["embeds"]), "flags": 64})))}
                    </div>
                }
            };
            view! {
                <div node_ref=card class="card mcard pvcard" class:jsonv=move || json_view.get()>
                    <div class="pvtop"><h2>"As members see it"</h2><span class="sp"></span>
                        {move || (!both.get()).then(|| view! { <div class="seg" role="group" aria-label="preview width">
                            <button class:on=move || !phone.get() on:click=move |_| phone.set(false)>"Desktop"</button>
                            <button class:on=move || phone.get() on:click=move |_| phone.set(true)>"Phone"</button>
                        </div> })}
                    </div>
                    <p class="muted small pvnote">"Click a part to edit it. Links in the text, menus and spoilers work here. Variables show example values."</p>
                    <div class="pvbody" class:pvboth=move || both.get()>
                        {move || { let ph = !both.get() && phone.get(); pane(ph, true) }}
                        {move || both.get().then(|| view! { <div class="pvside">{pane(true, false)}</div> })}
                    </div>
                </div>
            }
        };
        let pop_view = move || {
            pop.get().map(|(p, left, top)| {
            let el = NodeRef::<leptos::html::Div>::new();
            Effect::new(move |_| {
                cur.track(); // a choice inside the popup can make it taller
                crate::msgparts::fit(el)
            });
            let cls = match p { Pop::Color(_) => "pop cpop", _ => "pop slotpop" };
            view! {
                <Portal>
                    <div class="popbg" on:click=move |_| pop.set(None)></div>
                    <div node_ref=el class=cls role="dialog" style=format!("left:{left}px;top:{top}px")>
                        {pop_body(cur, pop, p, parts)}
                    </div>
                </Portal>
            }
        })
        };
        (
            move || message_tab().into_any(),
            move || preview_tab().into_any(),
            move || pop_view().map(IntoAny::into_any),
        )
    }
}

#[component]
pub fn Embeds(
    guild: String,
    /// A message id from the link (Overview and the Automation tab link here): opened once the list loads.
    #[prop(optional)]
    open_id: String,
    /// The tab to open that message on: "automate" (from the Automation tab), else Send.
    #[prop(optional)]
    open_tab: String,
) -> impl IntoView {
    let g = StoredValue::new(guild);
    let pending = StoredValue::new(open_id);
    let rows = RwSignal::new(Vec::<Value>::new());
    let cats = RwSignal::new(Vec::<Value>::new());
    // The channel picker's list ({channels, can_create}) and this message's Sent log.
    let chans = RwSignal::new(json!({"channels": []}));
    let sends = RwSignal::new(Vec::<Value>::new());
    let picking = RwSignal::new(false);
    // Counts opened messages, so a reply that comes back after another one opened is not written into it.
    let opened = StoredValue::new(0u32);
    // A send or edit on its way: its buttons wait, so a double click does not post twice.
    // The save that runs (None = Save, Some(0) = Send, Some(id) = edit that copy), so only its button shows the working sign.
    let busy = RwSignal::new(None::<Option<i64>>);
    // false: the list of messages; true: the builder for `cur`.
    let open = RwSignal::new(false);
    let tab = RwSignal::new("message");
    let q = RwSignal::new(String::new());
    let (cur, msg) = (RwSignal::new(blank()), Msg::default());
    let orig = RwSignal::new(snapshot(&blank()));
    let dirty = Memo::new(move |_| orig.with(|o| !crate::same::same_draft(&cur.with(snapshot), o)));
    let ed = Editor::new(cur, g, false);
    ed.edit.set(Some(true));
    let Editor {
        pop,
        json_view,
        jerr,
        answer,
        parts,
        ..
    } = ed;
    let (message_tab, preview_tab, pop_view) = ed.views();
    let base = move || format!("/api/guilds/{}/embeds", g.get_value());
    let (failed, loaded) = (RwSignal::new(None::<String>), StoredValue::new(false));
    let load = move || {
        if g.is_disposed() {
            return;
        }
        spawn_local(async move {
            match api("GET", &base(), None).await {
                Ok(v) => {
                    crate::common::read_ok(failed);
                    loaded.try_set_value(true);
                    rows.set(v.as_array().cloned().unwrap_or_default())
                }
                // A failed first load is no empty list: only the error shows.
                Err(e) if loaded.try_get_value() == Some(false) => {
                    failed.try_set(Some(e));
                }
                Err(e) => msg.err(e),
            }
        });
        // The server's own categories (`msgcats.rs`).
        spawn_local(async move {
            let url = format!("/api/guilds/{}/message-categories", g.get_value());
            match api("GET", &url, None).await {
                Ok(v) => cats.set(v.as_array().cloned().unwrap_or_default()),
                Err(e) => msg.err(e),
            }
        })
    };
    load();
    spawn_local(async move {
        match api(
            "GET",
            &format!("/api/guilds/{}/discord", g.get_value()),
            None,
        )
        .await
        {
            Err(e) => msg.err(format!("{}: {e}", crate::form::NAMES_FAILED)),
            Ok(v) => parts.roles.set(
                v["roles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| r["name"] != "@everyone" && r["managed"] != true)
                    .map(|r| {
                        (
                            r["id"].as_str().unwrap_or("").to_string(),
                            format!("@{}", r["name"].as_str().unwrap_or("?")),
                        )
                    })
                    .collect(),
            ),
        }
    });
    let no_buttons = "The ready-made buttons and their choices could not be loaded. Reload the page";
    // The ready-made buttons: one per ticket type that is on, and "I accept the rules" only while
    // verification gives its roles on a click (with a captcha on, the button is not offered).
    let load_ready = move || spawn_local(async move {
        let c = match api(
            "GET",
            &format!("/api/guilds/{}/config", g.get_value()),
            None,
        )
        .await
        {
            Ok(c) => c,
            Err(e) => return msg.err(format!("{no_buttons}: {e}")),
        };
        if parts.ready.is_disposed() {
            return;
        }
        let targets = format!("/api/guilds/{}/embeds/targets", g.get_value());
        // A button that does something is a Trusted Admin's to add, save and send.
        if !matches!(c["level"].as_str(), Some("admin" | "owner")) {
            return;
        }
        let mut list = vec![
            ("answer".to_string(), "Private answer".to_string()),
            ("chain".to_string(), "Several steps".to_string()),
        ];
        list.extend(ready_buttons(&c["config"]));
        // Show info: the kinds the server has not turned off in Advanced.
        let on = c["config"]["misc"]["info_kinds"].as_array().cloned();
        for (k, n) in [("about", "About Brim"), ("server", "Server info"), ("me", "My info"), ("numbers", "Protection numbers"), ("banner", "Protection banner"), ("commands", "Commands I can use"), ("ping", "Bot ping and uptime")] {
            if on.as_ref().is_none_or(|l| l.iter().any(|x| x == n)) {
                list.push((format!("info:{k}"), format!("Show info: {n}")));
            }
        }
        // Read again, the whole list stays until the new one is here: a short one says that forms are gone.
        if !parts.known.get_untracked() {
            parts.ready.set(list.clone());
        }
        let t = match api("GET", &targets, None).await {
            Ok(t) => t,
            Err(e) => return msg.err(format!("{no_buttons}: {e}")),
        };
        if parts.ready.is_disposed() {
            return;
        }
        let names = |k: &str| -> Vec<(i64, String)> {
            t[k].as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| Some((x["id"].as_i64()?, x["name"].as_str()?.to_string())))
                .collect()
        };
        for (k, kind, label) in [
            ("forms", "form", "Open a form"),
            ("giveaways", "giveaway", "Enter a giveaway"),
            ("plans", "giveaway_plan", "Enter a planned giveaway"),
        ] {
            list.extend(
                names(k)
                    .into_iter()
                    .map(|(id, n)| (format!("{kind}:{id}"), format!("{label}: {n}"))),
            );
        }
        parts.ready.set(list);
        parts.known.set(true);
        parts
            .saved
            .set(names("messages").into_iter().map(|(i, n)| (i.to_string(), n)).collect());
    });
    load_ready();
    crate::modules::on_new_config(load_ready);
    let load_chans = move || {
        spawn_local(async move {
            match api("GET", &format!("{}/channels", base()), None).await {
                Ok(mut v) => {
                    v["loaded"] = json!(true);
                    chans.set(v)
                }
                Err(e) => msg.err(e),
            }
        })
    };
    load_chans();
    let load_sends = move |id: Value| {
        if g.is_disposed() {
            return;
        }
        spawn_local(async move {
            let v = match id.as_i64() {
                Some(n) => api("GET", &format!("{}/{n}/sends", base()), None).await,
                None => Ok(Value::Null),
            };
            // Another message may be open by now.
            if cur.try_with_untracked(|c| c["id"] == id) == Some(true) {
                match v {
                    Ok(v) => sends.set(v.as_array().cloned().unwrap_or_default()),
                    Err(e) => msg.err(format!("The Sent log could not be loaded: {e}")),
                }
            }
        })
    };
    let show = move |m: Value| {
        msg.clear();
        let mut m = m;
        if !m["body"]["components"].is_array() {
            m["body"]["components"] = json!([]);
        }
        orig.set(snapshot(&m));
        cur.set(m);
        tab.set("message");
        ed.edit.set(Some(true));
        ed.reset();
        picking.set(false);
        sends.set(vec![]);
        opened.update_value(|n| *n += 1);
        load_sends(cur.with_untracked(|c| c["id"].clone()));
        open.set(true);
    };
    Effect::new(move |_| {
        let id = pending.get_value();
        if id.is_empty() {
            return;
        }
        let found = rows.with(|r| {
            r.iter()
                .find(|m| m["id"].as_i64().is_some_and(|n| n.to_string() == id))
                .cloned()
        });
        if let Some(m) = found {
            pending.set_value(String::new());
            show(m);
            tab.set(if open_tab == "automate" { "automate" } else { "send" });
        }
    });
    // Saves the draft; then `Some(0)` sends a new copy and `Some(send)` puts it into that copy from the Sent log.
    let save = move |post: Option<i64>| {
        if busy.get_untracked().is_some() {
            return;
        }
        // The JSON view keeps the last valid body: saving now would drop what was typed.
        if let Some(e) = jerr.get_untracked().filter(|_| json_view.get_untracked()) {
            return msg.err(format!("Not saved: the JSON has an error. {e}"));
        }
        // Every save: two quick clicks on a new message would insert it twice.
        busy.set(Some(post));
        let n = opened.get_value();
        let same = move || opened.try_get_value() == Some(n);
        // Read now: the page can be gone when the first answer comes, and the copy is still sent then.
        let base = base();
        spawn_local(async move {
            let c = cur.get_untracked();
            let r = async {
                let v = api("POST", &base, Some(json!({"id": c["id"], "name": c["name"], "body": body_to_save(&c), "channel": c["channel"], "pings": c["pings"].as_str().unwrap_or("none"), "webhook": c["webhook"]}))).await?;
                if same() {
                    let mut stored = Value::Null;
                    cur.update(|now| stored = saved(now, &c, &v));
                    orig.set(stored);
                }
                let id = v["id"].clone();
                // Discord answers 0 x 0 for a picture it could not load: said as an error, since
                // the slot shows nothing in Discord although the preview shows it.
                let done = match post {
                    Some(0) => {
                        let r = api("POST", &format!("{base}/{id}/post"), Some(json!({}))).await?;
                        if same() {
                            cur.update(|c| { c["message"] = r["message"].clone(); c["message_channel"] = r["message_channel"].clone(); });
                        }
                        load_sends(id.clone());
                        if let Some(w) = r["warning"].as_str() {
                            return Err(format!("Sent, but {}{}", w[..1].to_lowercase(), &w[1..]));
                        }
                        "Sent. The new copy is in the Sent log.".to_string()
                    }
                    Some(send) => {
                        let r = api("POST", &format!("{base}/{id}/sends/{send}/edit"), Some(json!({}))).await;
                        // Also after a refusal: a copy that Brim found gone leaves the log.
                        load_sends(id.clone());
                        let r = r?;
                        if let Some(w) = r["warning"].as_str() {
                            return Err(format!("Edited, but {}{}", w[..1].to_lowercase(), &w[1..]));
                        }
                        "That copy now shows this version.".to_string()
                    }
                    None => return Ok(if v["missing"].is_string() { "Saved. Not ready to send yet.".into() } else { "Saved.".into() }),
                };
                Ok::<_, String>(done)
            }.await;
            if busy.try_set(None).is_some() {
                return;
            }
            match r {
                Ok(t) => msg.ok(t),
                Err(e) => msg.refused(e),
            }
            load();
        })
    };
    let remove = move |id: i64, name: String| {
        ask(
            Ask::new(format!("Delete “{name}”?"))
                .text("The copies in its Sent log are deleted in Discord too.")
                .yes("Delete")
                .danger(),
            move |_| {
                spawn_local(async move {
                    match api("POST", &format!("{}/{id}/delete", base()), Some(json!({}))).await {
                        Ok(v) => {
                            // Another message can be open by now: it stays, with what was typed.
                            if cur.try_with_untracked(|c| c["id"] == id) == Some(true) {
                                open.set(false);
                            }
                            match v["left"].as_u64().unwrap_or(0) {
                                0 => msg.ok("Deleted."),
                                n => msg.err(format!("Deleted. {n} posted copies stay in Discord: Brim cannot reach their channel. Delete them in Discord.")),
                            }
                            load()
                        }
                        Err(e) => {
                            msg.refused(e);
                            load()
                        }
                    }
                })
            },
        )
    };
    let duplicate = move |m: Value| {
        spawn_local(async move {
            let name = format!("{} (copy)", m["name"].as_str().unwrap_or(""));
            let name: String = name.chars().take(100).collect();
            match api(
                "POST",
                &base(),
                Some(json!({"name": name, "body": m["body"], "channel": m["channel"]})),
            )
            .await
            {
                Ok(_) if m["pings"].as_str().is_some_and(|p| p != "none") => {
                    msg.ok(format!("Made “{name}”. Pings are off in the copy."))
                }
                Ok(_) => msg.ok(format!("Made “{name}”.")),
                Err(e) => msg.refused(e),
            }
            load()
        })
    };
    let back = move || {
        crate::guard::leave(move || {
            open.set(false);
            load()
        })
    };
    crate::guard::guard(
        move || {
            open.get()
                && (dirty.try_get().unwrap_or(false)
                    || json_view.get() && jerr.with(Option::is_some))
        },
        move || busy.try_get().unwrap_or(None).is_some(),
        move || {
            jerr.get()
                .filter(|_| json_view.get())
                .map(|e| format!("The JSON has an error. {e}"))
        },
        move || save(None),
    );
    // Sent log delete: Brim deletes that copy in Discord, then its row goes.
    let del_sent = move |send: i64| {
        ask(
            Ask::new("Delete this copy?")
                .text("Brim deletes it in Discord and removes it from the Sent log. The custom message stays.")
                .yes("Delete")
                .danger(),
            move |_| {
                let id = cur.with_untracked(|c| c["id"].clone());
                spawn_local(async move {
                    match api("POST", &format!("{}/{id}/sends/{send}/delete", base()), Some(json!({}))).await {
                        Ok(v) => {
                            // It was the newest copy: the header's Sent mark goes with it.
                            if v["unsent"] == true {
                                cur.try_update(|c| {
                                    if c["id"] == id {
                                        c["message"] = Value::Null;
                                    }
                                });
                            }
                            msg.ok(v["done"].as_str().unwrap_or("Copy deleted."))
                        }
                        Err(e) => msg.refused(e),
                    }
                    load_sends(id);
                })
            },
        )
    };
    let jump = move |channel: &str, m: &str| {
        format!(
            "https://discord.com/channels/{}/{channel}/{m}",
            g.get_value()
        )
    };
    let chan_name = move |id: &str| {
        chans
            .with(|v| {
                v["channels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|c| c["id"] == id)
                    .map(|c| format!("#{}", c["name"].as_str().unwrap_or("?")))
                    // Still loading, or just made and not in the list yet: not "deleted".
                    .or_else(|| (v["loaded"] == true).then(|| "a deleted channel".into()))
            })
            .unwrap_or_else(|| "#…".into())
    };
    // Only what a message does is shown, each icon with a card that says what it means.
    let states = move |m: &Value| {
        let sent = m["message"].is_string();
        let u = m["uses"].clone();
        let uses = move |k: &str| u[k] == true;
        let missing = m["missing"].as_str().map(|w| {
            format!("Not ready: {w} It is saved, but it cannot be sent until this is fixed.")
        });
        view! {
            <span class="states">
                {sent.then(|| view! { <Tip text="Sent: Brim has posted this message. The Send tab shows where." icon="send" /> })}
                {uses("scheduled").then(|| view! { <Tip text="Scheduled: a schedule on the Automation tab posts it." icon="clock" /> })}
                {uses("answers").then(|| view! { <Tip text="Answers members: a trigger on the Automation tab answers members with it." icon="message" /> })}
                {uses("dms").then(|| view! { <Tip text="Sends DMs: a trigger answers members with it by DM." icon="mail" /> })}
                {uses("sticky").then(|| view! { <Tip text="Sticky message: it stays the last message in a channel. The Automation tab shows where." icon="pin" /> })}
                {uses("issue").then(|| view! { <span class="dot need" aria-hidden="true"></span><Tip text="Needs a look: a schedule, trigger or sticky has a problem. Open Automation to see it." icon="warning" /> })}
                {missing.map(|w| view! { <span class="chip need">"Not ready"</span><Tip text=w icon="warning" /> })}
            </span>
        }
    };
    // One message row; `msgcats::Grouped` puts it in its category and makes it sortable.
    let row = Callback::new(move |m: Value| {
        let n = rows.with_untracked(Vec::len);
        let color = format!(
            "#{:06x}",
            m["body"]["embeds"][0]["color"].as_u64().unwrap_or(0x4e5058)
        );
        let (id, name) = (
            m["id"].as_i64().unwrap_or(0),
            m["name"].as_str().unwrap_or("").to_string(),
        );
        let (m1, m2, n2) = (m.clone(), m.clone(), name.clone());
        view! {
            <div class="card mrow">
                <span class="sw8" style=format!("background:{color}")></span>
                <button class="nm" on:click=move |_| show(m1.clone())><b>{name}</b></button>
                {states(&m)}
                <span class="acts">
                    <button class="ghost ib" title="Duplicate" aria-label="Duplicate" disabled={n >= 100} on:click=move |_| duplicate(m2.clone())>{crate::icons::icon("copy")}</button>
                    <button class="ghost ib" title="Delete" aria-label="Delete" on:click=move |_| remove(id, n2.clone())>{crate::icons::icon("trash")}</button>
                </span>
            </div>
        }.into_any()
    });
    let changed = Callback::new(move |_| load());
    // Only an empty list or not redraws the list, so a move keeps the open categories and focus.
    let any = Memo::new(move |_| rows.with(|r| !r.is_empty()));
    let list = move || {
        if let Some(e) = failed.get() {
            return view! { <p class="err">{e}</p> }.into_any();
        }
        let n = move || rows.with(Vec::len);
        let any = any.get();
        view! {
            <div class="intro"><p>"Build a message once, then let Brim post it. Edit it later and the posted copy changes too."</p><Count n=Signal::derive(n) key="messages" /></div>
            {any.then(|| view! { <div class="listtop">
                <input type="search" placeholder="Search messages" aria-label="search messages" prop:value=move || q.get() on:input=move |e| q.set(event_target_value(&e)) />
                {crate::msgcats::tools(g, rows, cats, changed, msg)}
                <AddButton label="Add new message" attr:disabled=move || !room(n(), "messages") on:click=move |_| show(blank()) />
            </div> })}
            {(!any).then(|| view! { <Empty title="No messages yet" hint="Build your first message: a welcome, the rules or an announcement." label="Add new message" add=move || show(blank()) /> })}
            <crate::msgcats::Grouped guild=g rows cats q row changed msg />
        }
        .into_any()
    };
    let access = expect_context::<Access>();
    let send_tab = move || {
        let need = move || cur.with(|c| c["channel"].is_null());
        let why = move || {
            cur.with(|c| {
                if c["channel"].is_null() {
                    Some("Choose a channel first.".to_string())
                } else if c["webhook"].is_object()
                    && c["webhook"]["name"]
                        .as_str()
                        .is_none_or(|n| n.trim().is_empty())
                {
                    Some("Give the webhook a name first.".to_string())
                } else {
                    c["missing"].as_str().map(|w| format!("Not ready: {w}"))
                }
            })
        };
        // A memo: the fields are made once, so an upload keeps running while the message changes.
        let hooked = Memo::new(move |_| cur.with(|c| !c["webhook"].is_null()));
        view! {
            <div class="card send">
                // Where, Channel and Send as side by side (one line where the width allows).
                <div class="sendto">
                <div class="row"><label>"Where"</label>
                    <div class="seg" role="group" aria-label="where">
                        <button class="on">"Channel"</button>
                        <button disabled=true title="A DM only goes to the member who triggered a rule. It comes with trigger answers.">"DM"</button>
                    </div>
                    <Tip text="Send posts in a channel. A DM only goes to the member who triggered a rule, so DM is switched on in trigger answers, not here." icon="info" />
                </div>
                <div class="row"><label>"Channel"</label>
                    <button class="ghost chbtn" class:need=need aria-haspopup="dialog" on:click=move |_| picking.set(true)>
                        {move || cur.with(|c| c["channel"].as_str().map(chan_name)).unwrap_or_else(|| "Choose channel...".into())}
                    </button>
                </div>
                <div class="row"><label>"Send as"</label>
                    <div class="seg" role="group" aria-label="send as">
                        <button class:on=move || cur.with(|c| c["webhook"].is_null()) disabled=move || access.rank() < 3 on:click=move |_| cur.update(|c| c["webhook"] = Value::Null)>"Brim"</button>
                        <button class:on=move || cur.with(|c| !c["webhook"].is_null()) disabled=move || access.rank() < 3 on:click=move |_| cur.update(|c| if c["webhook"].is_null() { c["webhook"] = json!({"name": "", "avatar": null}) })>"Webhook"</button>
                    </div>
                    <Tip text=Signal::derive(move || if access.rank() < 3 { "Only the Owner, Extra Owners and Trusted Admins can send as a webhook, or change or send a message that does.".to_string() } else { "Webhook: the message shows the name and picture you choose (Discord still marks it APP). Brim makes one webhook per channel and needs Manage Webhooks there.".to_string() }) icon="info" />
                </div>
                </div>
                {move || hooked.get().then(|| webhook_fields(cur, msg, g.get_value()))}
                <div class="row"><label>"Pings"</label>
                    <div class="seg" role="group" aria-label="pings">
                        {[("none", "No pings"), ("named", "Users and roles it names"), ("all", "Also @everyone and @here")].map(|(k, l)| view! {
                            <button class:on=move || cur.with(|c| c["pings"].as_str().unwrap_or("none") == k)
                                disabled=move || access.rank() < 3
                                on:click=move |_| cur.update(|c| c["pings"] = json!(k))>{l}</button>
                        }).collect_view()}
                    </div>
                    <Tip text=Signal::derive(move || if access.rank() < 3 { "Only the Owner, Extra Owners and Trusted Admins can switch pings on, or change a message that pings.".to_string() } else { "Off by default. \"Users and roles it names\" pings the members and roles written in the text (not in embeds). Variables never add a ping.".to_string() }) icon="info" />
                </div>
                {move || why().map(|w| view! { <p class="err">{w}</p> })}
                <div class="row">
                    <button on:click=move |_| save(Some(0)) disabled=move || why().is_some() || busy.get().is_some()>{busy_label(move || busy.get() == Some(Some(0)), "Send")}</button>
                    <span class="muted small">"Each send posts a new copy. Edit a copy from the Sent log."</span>
                </div>
            </div>
            <div class="card sentlog">
                <h2>"Sent log"</h2>
                {move || {
                    let rows = sends.get();
                    if rows.is_empty() {
                        return view! { <p class="muted">"Not sent yet. Each send shows here, the last 100 are kept."</p> }.into_any();
                    }
                    view! { <ul>{rows.into_iter().map(|r| {
                        let ch = r["channel"].as_str().unwrap_or("").to_string();
                        let sid = r["id"].as_i64().filter(|&i| i > 0);
                        let link = r["posted"].as_str().map(|m| jump(&ch, m));
                        let at = crate::discord::time(r["at"].as_i64().unwrap_or(0), "f");
                        let edited = r["edited"].as_i64().map(|e| format!(" Edited {}.", crate::discord::time(e, "f")));
                        // Its webhook was deleted in Discord: only that webhook could edit it.
                        let gone = r["hook_gone"].is_object().then(|| format!(
                            "Brim's webhook for this copy was deleted in Discord on {}, so it can no longer be edited. Send a new copy, then delete this one with its trash button.",
                            crate::discord::time(r["hook_gone"]["at"].as_i64().unwrap_or(0), "f")
                        ));
                        // Presses of its buttons that count: "Join: 12, Maybe: 3".
                        let counted = r["presses"].as_array().filter(|p| !p.is_empty()).map(|p| format!("Presses: {}", p.iter().map(|x| format!("{}: {}", x["label"].as_str().unwrap_or("Button"), x["n"])).collect::<Vec<_>>().join(", ")));
                        // A trigger answer sent by DM: only the member sees it; it is not edited.
                        let dm = r["dm_user"].as_str().map(String::from);
                        let editable = gone.is_none() && dm.is_none();
                        let place = match &dm {
                            Some(u) => format!(" by DM to member {u}"),
                            None => format!(" in {}", chan_name(&ch)),
                        };
                        let link = if dm.is_some() { None } else { link };
                        // Send again where this copy was, with the message's own settings (the
                        // normal send, so its rights and waits apply). A deleted channel: pick one.
                        let again = gone.is_some().then(|| {
                            let deleted = chan_name(&ch) == "a deleted channel";
                            let ch2 = ch.clone();
                            if deleted {
                                view! { <div class="err small">"That channel was deleted: pick a new channel under Send, then click Send."</div> }.into_any()
                            } else {
                                view! { <button class="ghost" disabled=move || why().is_some() || busy.get().is_some() on:click=move |_| {
                                    if cur.with_untracked(|c| c["channel"].as_str() != Some(ch2.as_str())) {
                                        cur.update(|c| c["channel"] = json!(ch2.clone()));
                                    }
                                    save(Some(0))
                                }>"Send again here"</button> }.into_any()
                            }
                        });
                        view! { <li>
                            <div><b>{at}</b>{place}<div class="muted small">{r["detail"].as_str().unwrap_or("").to_string()}{edited}</div>{counted.map(|t| view! { <div class="small">{t}</div> })}{gone.map(|g| view! { <div class="err small">{g}</div> })}{r["warning"].as_str().map(|w| view! { <div class="warn small">{w.to_string()}</div> })}{again}</div>
                            <span class="sp"></span>
                            {link.clone().map(|u| view! { <a class="btn ghost" href=u target="_blank" rel="noopener">"Jump"</a> })}
                            <button class="ghost" disabled=move || !editable || link.is_none() || sid.is_none() || why().is_some() || busy.get().is_some() on:click=move |_| save(sid)>{busy_label(move || sid.is_some() && busy.get() == Some(sid), "Edit message")}</button>
                            {sid.map(|s| view! { <button class="danger ib" aria-label="delete this copy" title="Delete this copy" disabled=move || busy.get().is_some() on:click=move |_| del_sent(s)>{crate::icons::icon("trash")}</button> })}
                        </li> }
                    }).collect_view()}</ul> }.into_any()
                }}
            </div>
            {move || picking.get().then(|| channel_picker(chans, cur, picking, msg, load_chans, format!("{}/channels", base())))}
        }
    };
    let rule_target = RwSignal::new(None::<RwSignal<Value>>);
    let rule_picking = RwSignal::new(false);
    let automate_tab = move || {
        let access = expect_context::<Access>();
        let picker = move |r: RwSignal<Value>| {
            rule_target.set(Some(r));
            rule_picking.set(true)
        };
        view! {
            {crate::msgrules::automate_tab(
                base(),
                cur,
                dirty,
                Signal::derive(move || access.rank()),
                chan_name,
                picker,
                msg,
            )}
            // Sticky is automated sending too, so it sits here with schedules and triggers.
            {crate::msgsticky::sticky_tab(
                base(),
                cur,
                dirty,
                Signal::derive(move || access.rank()),
                chan_name,
                picker,
                msg,
            )}
            {crate::msgtags::tag_tab(base(), cur, dirty, Signal::derive(move || access.rank()), msg)}
            {move || rule_picking.get().then(|| rule_target.get().map(|r| channel_picker(chans, r, rule_picking, msg, load_chans, format!("{}/channels", base()))))}
        }
    };
    let builder = move || {
        view! {
            <div class="mbhead">
                <crate::common::Back label="Custom messages" on_back=move |_| back() />
                <input class="name" placeholder="Name this message" maxlength="100" aria-label="message name" class:need=move || cur.with(|c| c["name"].as_str().unwrap_or("").trim().is_empty())
                    prop:value=move || cur.with(|c| c["name"].as_str().unwrap_or("").to_string()) on:input=move |e| { let v = event_target_value(&e); cur.update(|c| c["name"] = json!(v)) } />
                {move || cur.with(|c| states(c))}
                <Show when=move || cur.with(|c| c["id"].is_i64())>
                    <button class="ghost ib" title="Delete" aria-label="Delete" on:click=move |_| { let c = cur.get_untracked(); remove(c["id"].as_i64().unwrap_or(0), c["name"].as_str().unwrap_or("").to_string()) }>{crate::icons::icon("trash")}</button>
                </Show>
            </div>
            <PageTabs tabs=vec![Tab::state("message", "Message").icon("edit"), Tab::state("automate", "Automation").icon("clock"), Tab::state("send", "Send").icon("send")]
                active=Signal::derive(move || tab.get().to_string())
                on_pick=Callback::new(move |k| { pop.set(None); parts.sub.set(None); answer.set(None); tab.set(k) }) />
            {move || match tab.get() {
                "send" => send_tab().into_any(),
                "automate" => automate_tab().into_any(),
                _ => split(ed.edit, message_tab, preview_tab),
            }}
            {pop_view}
            {crate::msgparts::sub_view(parts)}
            <Show when=move || dirty.get() || (json_view.get() && jerr.with(Option::is_some))>
                <div class="bar"><b>"Unsaved changes"</b>
                    <button class="ghost" on:click=move |_| { let o = orig.get_untracked(); cur.update(|c| { c["name"] = o[0].clone(); c["body"] = o[1].clone(); c["channel"] = o[2].clone(); c["pings"] = o[3].clone(); c["webhook"] = o[4].clone(); }); jerr.set(None); json_view.set(false) }>"Cancel"</button>
                    <button disabled=move || busy.get().is_some() on:click=move |_| save(None)>{busy_label(move || busy.get() == Some(None), "Save")}</button></div>
            </Show>
        }
    };
    view! {
        {move || if open.get() { builder().into_any() } else { list().into_any() }}
        <Toast msg />
    }
}

/// An upload served by this dashboard (plain http in a local setup).
fn own_media(u: &str) -> bool {
    web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .is_some_and(|o| {
            u.strip_prefix(o.as_str())
                .is_some_and(|r| r.starts_with("/media/"))
        })
}

/// "Send as" a webhook: its name, and a picture from an https link or an upload.
fn webhook_fields(cur: RwSignal<Value>, msg: Msg, guild: String) -> impl IntoView {
    let file = NodeRef::<leptos::html::Input>::new();
    let busy = RwSignal::new(false);
    // Only Trusted Admins and up change "Send as"; the save refuses it for others too.
    let low = expect_context::<Access>().rank() < 3;
    let url = StoredValue::new(format!("/api/guilds/{guild}/embeds/media"));
    let upload = move |_| {
        let Some(f) = file
            .get_untracked()
            .and_then(|i| i.files())
            .and_then(|l| l.get(0))
        else {
            return;
        };
        if !matches!(
            f.type_().as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            return msg.err("Only PNG, JPEG, GIF and WebP pictures can be used.");
        }
        if f.size() > 1024.0 * 1024.0 {
            return msg.err("The picture is larger than 1 MB.");
        }
        busy.set(true);
        let u = url.get_value();
        spawn_local(async move {
            let r = api_file("PUT", &u, f.into()).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(v) => cur.update(|c| c["webhook"]["avatar"] = v["url"].clone()),
                Err(e) => msg.err(e),
            }
            if let Some(i) = file.try_get_untracked().flatten() {
                i.set_value("")
            }
        })
    };
    let name = move || cur.with(|c| c["webhook"]["name"].as_str().unwrap_or("").to_string());
    let avatar = move || cur.with(|c| c["webhook"]["avatar"].as_str().unwrap_or("").to_string());
    view! {
        <div class="hookf">
            <div class="row"><label>"Name"</label>
                <input aria-label="webhook name" maxlength="80" prop:disabled=low class:need=move || name().trim().is_empty() prop:value=name on:input=move |e| { let v = event_target_value(&e); cur.update(|c| c["webhook"]["name"] = json!(v)) } />
            </div>
            <div class="row"><label>"Picture"</label>
                {move || { let a = avatar(); (https(&a) || own_media(&a)).then(|| view! { <img class="hookav" src=a alt="" /> }) }}
                <input aria-label="webhook picture link" prop:disabled=low placeholder="https://… or upload" class:need=move || { let a = avatar(); !a.is_empty() && !https(&a) && !own_media(&a) } prop:value=avatar on:input=move |e| { let v = event_target_value(&e); cur.update(|c| c["webhook"]["avatar"] = if v.trim().is_empty() { Value::Null } else { json!(v) }) } />
                <input type="file" accept="image/png,image/jpeg,image/gif,image/webp" aria-label="webhook picture file" node_ref=file on:change=upload prop:disabled=move || low || busy.get() />
            </div>
            <p class="muted small">"Empty picture: Discord's default picture for webhooks. Uploads: PNG, JPEG, GIF or WebP up to 1 MB, cut to 512 × 512."</p>
        </div>
    }
}

/// The channel picker: a card over the blurred page, channels grouped by category in server order,
/// the ones Brim cannot post in greyed with the reason, and "+ New channel" for TA and up.
fn channel_picker(
    chans: RwSignal<Value>,
    cur: RwSignal<Value>,
    picking: RwSignal<bool>,
    msg: Msg,
    reload: impl Fn() + Copy + Send + Sync + 'static,
    url: String,
) -> impl IntoView {
    use crate::icons::icon;
    let q = RwSignal::new(String::new());
    let adding = RwSignal::new(false);
    let (name, parent, staff) = (
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new(false),
    );
    let url = StoredValue::new(url);
    let pick = move |id: String| {
        cur.update(|c| c["channel"] = json!(id));
        picking.set(false)
    };
    let cats = move || {
        chans.with(|v| {
            v["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["kind"] == "category")
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let groups = move || {
        let q = q.get().trim().to_lowercase();
        let hit = |c: &Value| {
            q.is_empty()
                || c["id"] == q.as_str()
                || c["name"]
                    .as_str()
                    .is_some_and(|n| n.to_lowercase().contains(&q))
        };
        let mut heads: Vec<(Option<Value>, Vec<Value>)> = vec![(None, vec![])];
        heads.extend(cats().into_iter().map(|c| (Some(c), vec![])));
        chans.with(|v| {
            for c in v["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["kind"] != "category" && hit(c))
            {
                let i = heads
                    .iter()
                    .position(|(h, _)| h.as_ref().is_some_and(|h| h["id"] == c["parent"]))
                    .unwrap_or(0);
                heads[i].1.push(c.clone());
            }
        });
        heads.retain(|(_, l)| !l.is_empty());
        heads
    };
    let row = move |c: Value| {
        let id = c["id"].as_str().unwrap_or("").to_string();
        let why = c["why"].as_str().map(str::to_string);
        let on = cur.with_untracked(|v| v["channel"] == id.as_str());
        let ico = if c["kind"] == "announcement" {
            "announcement"
        } else {
            "channel_text"
        };
        let off = why.is_some();
        view! {
            <button class="chrow" class:on=on disabled=off on:click=move |_| pick(id.clone())>
                {icon(ico)}<span class="nm">{c["name"].as_str().unwrap_or("?").to_string()}</span>
                {why.map(|w| view! { <span class="muted small">{w}</span> })}
            </button>
        }
    };
    let busy = RwSignal::new(false);
    let create = move || {
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            return msg.err("Type a name for the channel.");
        }
        let p = parent.get_untracked();
        let p = (!p.is_empty()).then_some(p);
        let body = json!({"name": n, "parent": p, "staff_only": staff.get_untracked()});
        let u = url.get_value();
        run_act(
            or_read(guard(busy, async move { api("POST", &u, Some(body)).await }), msg, reload),
            msg,
            step_up(),
            move |v| {
                msg.ok("Channel made.");
                if let Some(id) = v["id"].as_str() {
                    name.try_set(String::new());
                    // Shown at once; the reload then brings its real place and post check.
                    let made =
                        json!({"id": id, "name": n, "kind": "text", "parent": p, "why": null});
                    chans.update(|c| {
                        if let Some(a) = c["channels"].as_array_mut() {
                            a.push(made)
                        }
                    });
                    pick(id.to_string())
                }
                reload();
            },
        )
    };
    // A new channel typed and not made yet asks before the window closes.
    let window = crate::guard::guard(
        move || {
            adding.try_get_untracked() == Some(true)
                && name.try_with_untracked(|n| !n.trim().is_empty()) == Some(true)
        },
        move || busy.try_get_untracked() == Some(true),
        || None,
        create,
    )
    .discard(move || {
        name.try_set(String::new());
        adding.try_set(false);
    })
    .editor();
    let shut = move || window.close(move || picking.set(false));
    view! {
        <crate::common::Modal label="Choose a channel" close=Callback::new(move |_| shut())>
            <div class="card chpick">
                <h2>{icon("channel_text")}"Choose a channel"</h2>
                <input aria-label="search channels" placeholder="Search a name or paste an ID" prop:value=q on:input=move |e| q.set(event_target_value(&e)) />
                <div class="chlist">
                    {move || {
                        let g = groups();
                        if g.is_empty() {
                            return view! { <p class="muted">"No channel matches."</p> }.into_any();
                        }
                        g.into_iter().map(|(h, list)| view! {
                            {h.map(|h| view! { <div class="chcat">{icon("category")}{h["name"].as_str().unwrap_or("?").to_uppercase()}</div> })}
                            {list.into_iter().map(row).collect_view()}
                        }).collect_view().into_any()
                    }}
                </div>
                <Show when=move || chans.with(|v| v["can_create"] == true)>
                    <Show when=move || adding.get() fallback=move || view! { <AddButton label="Add new channel" on:click=move |_| adding.set(true) /> }>
                        <div class="chnew">
                            <div class="row"><label>"Name"</label><input aria-label="new channel name" maxlength="100" prop:value=name on:input=move |e| name.set(event_target_value(&e)) /></div>
                            <div class="row"><label>"Category"</label>
                                <crate::form::ListPick items=Signal::derive(move || cats().into_iter().map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["name"].as_str().unwrap_or("?").to_string())).collect()) get=parent set=Callback::new(move |v| parent.set(v)) none="No category" label="new channel category" />
                            </div>
                            <div class="row"><label>"Who can see it"</label>
                                <div class="seg" role="group" aria-label="who can see the new channel">
                                    <button class:on=move || !staff.get() on:click=move |_| staff.set(false)>"Everyone"</button>
                                    <button class:on=move || staff.get() on:click=move |_| staff.set(true)>"Only staff"</button>
                                </div>
                            </div>
                            <p class="muted small">"Made with Channel Setup's rules. Needs your 2FA code."</p>
                            <div class="acts"><button class="ghost" on:click=move |_| window.close(move || { name.set(String::new()); adding.set(false) })>"Cancel"</button><button disabled=move || busy.get() on:click=move |_| create()>{busy_label(move || busy.get(), "Make channel")}</button></div>
                        </div>
                    </Show>
                </Show>
                <div class="acts"><button class="ghost" on:click=move |_| shut()>"Close"</button></div>
            </div>
        </crate::common::Modal>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_empty_private_answer_is_marked_also_as_a_step() {
        let empty = serde_json::json!({"action": "answer", "answer": {"content": " "}});
        let typed = serde_json::json!({"action": "answer", "answer": {"content": "Hi"}});
        assert!(super::lacks_answer(&empty) && !super::lacks_answer(&typed));
        let chain = |last| serde_json::json!({"action": "chain", "actions": [typed, last]});
        assert!(super::lacks_answer(&chain(empty)));
        assert!(!super::lacks_answer(&chain(serde_json::json!({"action": "giveaway:1"}))));
    }

    use super::*;

    /// A save stores what was sent: text typed while it ran stays on screen and counts as unsaved.
    #[test]
    fn text_typed_during_a_save_stays_unsaved() {
        let sent = json!({"name": "a", "body": {"content": "one", "components": [1]}});
        let mut now = json!({"name": "a", "body": {"content": "one two", "components": [1]}});
        let stored = saved(&mut now, &sent, &json!({"id": 7, "components": [2]}));
        assert_eq!(stored[1], json!({"content": "one", "components": [2]}));
        assert_eq!(now["body"], json!({"content": "one two", "components": [2]}));
        assert_eq!(now["id"], 7);
    }

    /// The preview follows `botmsg::as_sent`: a log is its first embed, any other message is whole.
    #[test]
    fn the_preview_shows_what_brim_sends() {
        let body = json!({"content": "above", "embeds": [{"title": "a"}, {"title": "b"}]});
        let with = |sent: Value| json!({"body": body, "sent": sent});
        let shown = |sent: Value| as_sent(&with(sent), body.clone());
        assert_eq!(shown(Value::Null), body);
        assert_eq!(shown(json!("one")), json!({"content": "", "embeds": [{"title": "a"}]}));
        assert_eq!(shown(json!("embeds"))["embeds"].as_array().unwrap().len(), 2);
        assert_eq!(shown(json!("text")), json!({"content": "above", "embeds": []}));
        assert!(not_sent(&with(json!("text"))).is_some());
        assert!(not_sent(&with(Value::Null)).is_none());
        assert!(not_sent(&with(json!("one"))).is_some() && not_sent(&with(json!("embeds"))).is_some());
        let text = json!({"body": {"content": "only text", "embeds": []}, "sent": "one"});
        assert_eq!(as_sent(&text, text["body"].clone()), text["body"]);
        assert!(not_sent(&text).is_none());
    }

    #[test]
    fn a_box_with_the_same_picture_and_quote_is_the_same_html() {
        let a = "<span id=\"temoji12-a\">x</span> say &quot;hi&quot; <use href=\"#temoji12-a\"/>";
        let b = "<span id=\"temoji13-a\">x</span> say \"hi\" <use href=\"#temoji13-a\"/>";
        assert!(same_html(a, b));
        assert!(!same_html(a, "<span id=\"temoji13-b\">x</span> say \"hi\" <use href=\"#temoji13-a\"/>"));
    }

    #[test]
    fn an_empty_link_slot_becomes_the_bare_link_and_keeps_the_next_word_apart() {
        assert_eq!(bare_links("a [](https://x.com) b"), "a https://x.com b");
        assert_eq!(bare_links("[](https://a.com)foo"), "https://a.com foo");
        assert_eq!(bare_links("[t](https://a.com)"), "[t](https://a.com)");
    }

    #[test]
    fn ready_buttons_follow_the_config() {
        let panels =
            json!([{"id": "help", "name": "Help"}, {"id": "old", "name": "Old", "enabled": false}]);
        let on = json!({"tickets": {"enabled": true, "panels": panels}, "verification": {"enabled": true, "mode": "Button"}});
        assert_eq!(
            ready_buttons(&on),
            [
                ("ticket:help".to_string(), "Open a ticket: Help".to_string()),
                ("rules".to_string(), "I accept the rules".to_string())
            ]
        );
        // Tickets off: no ticket button. A captcha, verification off or no mode saved (the default is a captcha): no rules button.
        for v in [
            json!({"enabled": true, "mode": "Captcha"}),
            json!({"enabled": false, "mode": "Button"}),
            json!({"enabled": true}),
        ] {
            assert!(ready_buttons(
                &json!({"tickets": {"enabled": false, "panels": panels}, "verification": v})
            )
            .is_empty());
        }
    }

    #[test]
    fn put_makes_and_prunes() {
        let mut c = json!({"body": {"embeds": [{}]}});
        put(&mut c, "/body/embeds/0/author/name", "a".into());
        assert_eq!(c["body"]["embeds"][0], json!({"author": {"name": "a"}}));
        put(&mut c, "/body/embeds/0/author/name", String::new());
        put(&mut c, "/body/embeds/0/title", String::new());
        assert_eq!(c["body"]["embeds"][0], json!({}));
        let mut c = json!({"body": {"embeds": [{"image": "x"}]}});
        put(&mut c, "/body/embeds/0/image/url", "u".into());
        assert_eq!(c["body"]["embeds"][0], json!({"image": {"url": "u"}}));
        // An index that is not there changes nothing; emptied text never removes the body.
        put(&mut c, "/body/embeds/3/title", "t".into());
        assert_eq!(c["body"]["embeds"].as_array().unwrap().len(), 1);
        let mut c = json!({"body": {"content": "x"}});
        put(&mut c, "/body/content", String::new());
        assert_eq!(c, json!({"body": {}}));
    }

    #[test]
    fn colour_only_embeds_are_left_out() {
        let c = json!({"body": {"content": "hi", "embeds": [{"color": 1}, {"color": 1, "title": "t"}]}});
        assert_eq!(
            body_to_save(&c),
            json!({"content": "hi", "embeds": [{"color": 1, "title": "t"}]})
        );
    }

    #[test]
    fn colours_and_calendar() {
        for c in [0x0d9df8, 0xff2445, 0x000000, 0xffffff, 0x9b7bff] {
            let (h, s, v) = crate::colorpick::rgb_to_hsv(c);
            assert_eq!(crate::colorpick::hsv_to_rgb(h, s, v), c, "{c:06x}");
        }
        assert_eq!(days_in(2026, 2), 28);
        assert_eq!(days_in(2028, 2), 29);
        assert_eq!(days_in(2100, 2), 28);
        assert_eq!(days_in(2000, 2), 29);
        assert_eq!(days_in(2026, 11), 30);
        // 1 November 2026 is a Sunday, 1 January 2024 a Monday.
        assert_eq!(first_weekday(2026, 11), 6);
        assert_eq!(first_weekday(2024, 1), 0);
        assert!(valid_hm("09:05") && !valid_hm("24:00") && !valid_hm("9:5"));
        assert!(https("https://a") && !https("https://") && !https("http://a"));
    }
}
