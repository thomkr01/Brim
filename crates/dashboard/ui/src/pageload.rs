//! One load for a whole page: while a page opens, grey outlines stand where its parts come, and all its parts show
//! together once the last one is there. Every page opens through this one part (`begin` and `hide`, called by the
//! router in `main.rs`); no page does anything for it.
//!
//! - The page is built hidden (`main[data-load]` in `style.css`). What is known at once stays in view: the page head,
//!   and the tab row on a tab click (`data-keep`).
//! - The page is done when every request it sent has its answer (`Call`, held by `common::api`), it shows no loading
//!   sign, and its pictures are in. A failed request is an answer too. After `MAX_MS` the page shows what it has, and
//!   a part that is still not there keeps its own `Working` sign.
//! - The outlines are the page's own shape from its last visit (`trace`: places and sizes only, no text), kept in the
//!   browser per page until the logout (`common::signed_out`). A page with no kept shape gets plain cards (`plain`).
//! - Only opening a page starts it. A poll, a filter or a save after that never brings the outlines back.
//! - The Refresh button builds the open page anew (`begin_again`): the page as it was stays in view until the new one
//!   is there, then the new one stands in its place at once, with no outlines and no fade.

use crate::{common::screen_zoom, motion};
use leptos::prelude::*;
use std::{cell::RefCell, time::Duration};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, Node};

/// The longest a page waits for its parts.
const MAX_MS: f64 = 5000.0;
/// The longest a page that has all else waits for its pictures.
const PICTURES_MS: f64 = 600.0;
/// A page that is done sooner shows no outlines; matches the delay of `.outlines` in style.css (`--dur-fast`).
const QUICK_MS: f64 = 120.0;
/// The most parts one shape keeps, and how far down it goes (in window heights).
const MOST: usize = 220;
const DEPTH: f64 = 1.5;

#[derive(Default)]
struct Load {
    /// One number per page opened: what belongs to an earlier page does not count.
    turn: u32,
    open: bool,
    /// The page area is hidden for it (`hide`).
    hidden: bool,
    calls: u32,
    start: f64,
    /// Since when all but the pictures is there.
    ready: Option<f64>,
    key: String,
    side: Option<motion::From>,
    /// The page as it was, in view until the page built anew is there (`begin_again`).
    old: Option<Element>,
}

thread_local! { static LOAD: RefCell<Load> = RefCell::new(Load::default()); }

/// The time since the app started, in ms: the clock of the computer can be set back, this one can not.
fn now() -> f64 {
    web_sys::window().and_then(|w| w.performance()).map_or(0.0, |p| p.now())
}

/// A page is opening and still hidden: parts take their place at once, with no ease of their own.
pub fn waiting() -> bool {
    LOAD.with(|l| l.borrow().open)
}

/// One request of the page that is opening; the page waits until it is dropped.
pub struct Call(Option<u32>);

impl Call {
    pub fn new() -> Self {
        Call(LOAD.with(|l| {
            let mut l = l.borrow_mut();
            l.open.then(|| {
                l.calls += 1;
                l.turn
            })
        }))
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        LOAD.with(|l| {
            let mut l = l.borrow_mut();
            if self.0 == Some(l.turn) {
                l.calls = l.calls.saturating_sub(1);
            }
        });
    }
}

/// Runs `f` 400 ms after a change, so a request does not go out per key. For a page that opens nothing has changed yet:
/// `f` runs at once and the page waits for it.
pub fn after_change(f: impl FnOnce() + 'static) {
    let page = Call::new();
    let wait = if waiting() { 0 } else { 400 };
    // replay: none, it waits for the end of typing
    set_timeout(
        move || {
            f();
            drop(page);
        },
        Duration::from_millis(wait),
    );
}

fn all(root: &Element, sel: &str) -> Vec<Element> {
    root.query_selector_all(sel)
        .map(|l| (0..l.length()).filter_map(|i| l.item(i)?.dyn_into().ok()).collect())
        .unwrap_or_default()
}

/// The page an address opens, so one page has one shape on every server. Only plain words of the address stay: an id or a
/// name in it is left out.
fn page_key(route: &[String]) -> String {
    let server = route.first().is_some_and(|g| g.bytes().all(|b| b.is_ascii_digit()));
    let parts: Vec<&str> = route
        .iter()
        .skip(usize::from(server))
        .take(3)
        .map(|p| if p.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') { p } else { "*" })
        .collect();
    format!("{}/{}", if server { "server" } else { "brim" }, parts.join("/"))
}

/// Whether the browser loaded the app again on the person's Refresh.
fn reloaded() -> bool {
    let p = web_sys::window().and_then(|w| w.performance());
    p.is_some_and(|p| p.navigation().type_() == web_sys::PerformanceNavigation::TYPE_RELOAD)
}

/// A page opens: call it before the router builds the page at `route`, so every request of the page counts. The front
/// page is not a page of the app and shows at once.
pub fn begin(route: &[String]) {
    thread_local!(static RELOAD: std::cell::Cell<bool> = std::cell::Cell::new(reloaded()));
    // The browser's own Refresh asks for the first page only.
    crate::common::forget_old(RELOAD.replace(false));
    drop_old();
    LOAD.with(|l| {
        let mut l = l.borrow_mut();
        let open = route.first().is_none_or(|p| p != "front");
        *l = Load { turn: l.turn + 1, open, start: now(), key: page_key(route), ..Load::default() };
    });
}

/// The open page is built anew: like `begin`, but a copy of `main` as it is now stands in its place until then.
pub fn begin_again(main: &HtmlElement, route: &[String]) {
    begin(route);
    let Some(copy) = main.clone_node_with_deep(true).ok().and_then(|n| n.dyn_into::<HtmlElement>().ok()) else { return };
    // What a person typed or picked is no part of a copy.
    const FIELDS: &str = "input, select, textarea";
    for (from, to) in all(main, FIELDS).iter().zip(all(&copy, FIELDS)) {
        // Without its name: a choice of the new page would clear the one shown in the copy.
        let _ = to.remove_attribute("name");
        for p in ["value", "checked"] {
            if let Ok(v) = js_sys::Reflect::get(from, &p.into()) {
                if !v.is_undefined() && from.get_attribute("type").as_deref() != Some("file") {
                    let _ = js_sys::Reflect::set(&to, &p.into(), &v);
                }
            }
        }
    }
    for (k, v) in [("data-old", ""), ("inert", ""), ("aria-hidden", "true")] {
        let _ = copy.set_attribute(k, v);
    }
    if main.after_with_node_1(&copy).is_ok() {
        // The new page is laid out in the same width, hidden over the copy (style.css, `main[data-old]`).
        let width = web_sys::window().and_then(|w| w.get_computed_style(main).ok()??.get_property_value("width").ok());
        let _ = main.style().set_property("width", &width.unwrap_or_default());
        LOAD.with(|l| l.borrow_mut().old = Some(copy.into()));
    }
}

/// Takes the copy of `begin_again` away and gives the page area its place back. True when there was one.
fn drop_old() -> bool {
    let Some(old) = LOAD.with(|l| l.borrow_mut().old.take()) else { return false };
    if let Some(main) = old.previous_element_sibling().and_then(|m| m.dyn_into::<HtmlElement>().ok()) {
        let _ = main.style().remove_property("width");
    }
    old.remove();
    true
}

/// Hides the page area `main` until the page that `begin` opened is there. Call it before the next frame is drawn.
/// `side`: where a page that is there at once comes in from.
pub fn hide(main: &Element, side: impl FnOnce() -> Option<motion::From> + 'static) {
    let turn = LOAD.with(|l| {
        let mut l = l.borrow_mut();
        (l.open && !std::mem::replace(&mut l.hidden, true)).then_some(l.turn)
    });
    let Some(turn) = turn else { return };
    let _ = main.set_attribute("data-load", "");
    let _ = main.set_attribute("aria-busy", "true");
    let main = main.clone();
    // The router has built the new page by the next frame, before it is drawn.
    request_animation_frame(move || {
        let from = side();
        if !current(turn) {
            return;
        }
        if LOAD.with(|l| l.borrow().old.is_some()) {
            return check(main, turn, false); // the page as it was stands there: no head and no outlines
        }
        LOAD.with(|l| l.borrow_mut().side = from);
        keep(&main);
        draw(&main);
        // After the outlines took their place from it: its move shifts it for a moment.
        if let (Some(from), true) = (from, main.query_selector("[data-keep]").ok().flatten().is_some()) {
            // All that stays in view moves in as one: the head, a banner below it and the tab row.
            let mut part = main.query_selector(":scope > .head").ok().flatten();
            while let Some(e) = part {
                let last = e.has_attribute("data-keep") || e.query_selector("[data-keep]").ok().flatten().is_some();
                motion::enter(&e, from);
                part = e.next_element_sibling().filter(|_| !last);
            }
        }
        check(main, turn, false);
    });
}

fn current(turn: u32) -> bool {
    LOAD.with(|l| {
        let l = l.borrow();
        l.open && l.turn == turn
    })
}

/// Marks what stays in view: the row of the tab that is open, else the page head. A page that still waits for its
/// access has a head for now only, so it all waits.
fn keep(main: &Element) {
    for e in all(main, "[data-keep]") {
        let _ = e.remove_attribute("data-keep");
    }
    if main.query_selector(":scope > [data-gate]").ok().flatten().is_some() {
        return;
    }
    let here = web_sys::window().and_then(|w| w.location().hash().ok()).unwrap_or_default();
    let row = all(main, ".tabs > a[href]")
        .into_iter()
        .find(|a| a.get_attribute("href").as_deref() == Some(here.as_str()))
        .and_then(|a| a.parent_element());
    let head = main.query_selector(":scope > .head").ok().flatten();
    if let Some(e) = row.or(head) {
        let _ = e.set_attribute("data-keep", "");
    }
}

fn text(e: &Element) -> String {
    e.text_content().unwrap_or_default().split_whitespace().collect()
}

/// The loading lines (`Working`) in `e`, itself included. One inside a button tells of work, not of a load.
fn lines(e: &Element) -> Vec<Element> {
    const LINE: &str = ".working:has(> .word)";
    let own = e.matches(LINE).unwrap_or(false).then(|| e.clone());
    own.into_iter().chain(all(e, LINE)).filter(|w| w.closest("button").ok().flatten().is_none()).collect()
}

/// The part `gone`, taken out of `from`, held only a loading line: a load ended there. A part with more in it is a
/// redraw, and the sign of a button is the end of a save.
pub fn load_ended(gone: &Element, from: &Element) -> bool {
    let l = lines(gone);
    !l.is_empty() && from.closest("button").ok().flatten().is_none() && text(gone) == l.iter().map(text).collect::<String>()
}

/// A sign that a part of the page is not there yet: a placeholder, a grid that is not placed, or a loading line that
/// stands alone. One beside a text ("Waiting for the updater") tells of work, not of a load.
fn signs(main: &Element) -> bool {
    // A part of a tab that is not open has no place on the page, so nobody waits for it.
    let placed = |e: &Element| e.get_client_rects().length() > 0;
    all(main, ".skel, .cards[data-wait]").iter().any(placed)
        || lines(main).iter().any(|w| placed(w) && w.parent_element().is_some_and(|p| text(&p) == text(w)))
}

fn pictures(main: &Element) -> bool {
    all(main, "img:not([loading=lazy])")
        .iter()
        .any(|i| js_sys::Reflect::get(i, &"complete".into()).is_ok_and(|c| c.is_falsy()))
}

/// Looks at the page in every frame. It is done when two frames in a row find nothing open: an answer can draw a part
/// that sends the next request.
fn check(main: Element, turn: u32, before: bool) {
    if !current(turn) {
        return;
    }
    if !main.is_connected() {
        drop_old();
        return LOAD.with(|l| l.borrow_mut().open = false); // signed out, or the front page opened
    }
    let at = now();
    let (calls, start) = LOAD.with(|l| (l.borrow().calls, l.borrow().start));
    let there = calls == 0 && !signs(&main);
    let since = LOAD.with(|l| {
        let mut l = l.borrow_mut();
        l.ready = if there { l.ready.or(Some(at)) } else { None };
        l.ready
    });
    let done = there && (!pictures(&main) || since.is_some_and(|s| at - s > PICTURES_MS));
    if (done && before) || at - start > MAX_MS {
        return show(&main, turn, done);
    }
    request_animation_frame(move || check(main, turn, done));
}

/// Shows the page: its parts fade in together where the outlines stood. A page built anew takes the place of its copy.
fn show(main: &Element, turn: u32, done: bool) {
    let (key, side, quick) = LOAD.with(|l| {
        let mut l = l.borrow_mut();
        l.open = false;
        (l.key.clone(), l.side, now() - l.start < QUICK_MS)
    });
    let from = if quick { side.unwrap_or(motion::From::Here) } else { motion::From::Here };
    let kept = main.query_selector("[data-keep]").ok().flatten();
    let _ = main.remove_attribute("data-load");
    let _ = main.remove_attribute("aria-busy");
    let again = drop_old();
    let first = match &kept {
        Some(k) => {
            let _ = k.remove_attribute("data-keep");
            k.next_element_sibling()
        }
        None => main.first_element_child().and_then(|o| o.next_element_sibling()),
    };
    if !again {
        crate::common::enter_after(kept, first, from);
    }
    if let Some(o) = outlines(main) {
        let _ = o.class_list().add_1("gone");
    }
    // After the fade: the outlines go, and the page's shape is kept for its next visit.
    let main = main.clone();
    set_timeout(
        move || {
            if LOAD.with(|l| l.borrow().turn != turn) || !main.is_connected() {
                return;
            }
            if let Some(o) = outlines(&main) {
                o.set_inner_html("");
                if done {
                    store(&main, &key, &trace(&main, &o));
                }
            }
        },
        Duration::from_millis(400),
    );
}

fn outlines(main: &Element) -> Option<Element> {
    main.query_selector(":scope > .outlines").ok().flatten()
}

/// One part of a page's shape, in the page's own CSS pixels from the top left of the page area.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Part {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// `c` a card, `t` a line of text, `b` a control or a picture, `o` a round one.
    kind: char,
}

/// What the name of every kept shape starts with.
pub const KEPT: &str = "outline:";

/// At a logout: a page that just showed keeps no shape any more (`common::signed_out` drops the kept ones).
pub fn forget() {
    drop_old();
    LOAD.with(|l| {
        let mut l = l.borrow_mut();
        *l = Load { turn: l.turn + 1, ..Load::default() };
    });
}

/// The kept shapes: phone and desktop pages differ, so each has its own.
fn store_key(key: &str) -> Option<(web_sys::Storage, String)> {
    let w = web_sys::window()?;
    let phone = w.match_media("(max-width:900px)").ok()??.matches();
    Some((w.local_storage().ok()??, format!("{KEPT}{}:{key}", if phone { "phone" } else { "wide" })))
}

fn write(width: i32, parts: &[Part]) -> String {
    let parts: Vec<String> = parts.iter().map(|p| format!("{}{},{},{},{}", p.kind, p.x, p.y, p.w, p.h)).collect();
    format!("{width}|{}", parts.join(";"))
}

/// A kept shape for a page area `width` wide now; none when the text is not one.
fn read(text: &str, width: i32) -> Option<Vec<Part>> {
    let (was, parts) = text.split_once('|')?;
    let was = was.parse::<i32>().ok().filter(|w| *w > 0)?;
    let fit = |n: i32| (f64::from(n) * f64::from(width) / f64::from(was)).round() as i32;
    let parts = parts
        .split(';')
        .map(|p| {
            let kind = p.chars().next().filter(|k| "ctbo".contains(*k))?;
            let n: Vec<i32> = p[1..].split(',').map(|n| n.parse().ok()).collect::<Option<_>>()?;
            let [x, y, w, h] = n[..] else { return None };
            Some(Part { x: fit(x), y, w: if kind == 'o' { w } else { fit(w) }, h, kind })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(parts).filter(|p| !p.is_empty())
}

fn store(main: &Element, key: &str, parts: &[Part]) {
    if let (Some((s, k)), false) = (store_key(key), parts.is_empty()) {
        // A full store only means plain cards the next time.
        let _ = s.set_item(&k, &write(width(main), parts));
    }
}

fn width(main: &Element) -> i32 {
    outlines(main).map_or(0, |o| o.client_width())
}

/// Cards for a page with no kept shape: a title and three lines each, in as many columns as fit.
fn plain(width: i32) -> Vec<Part> {
    const GAP: i32 = 24;
    const PAD: i32 = 20;
    const LINE: i32 = 32;
    let cols = (width / 440).clamp(1, 2);
    let w = (width - GAP * (cols - 1)) / cols;
    let h = PAD * 2 + LINE * 4;
    (0..3 * cols)
        .flat_map(|i| {
            let (x, y) = ((i % cols) * (w + GAP), (i / cols) * (h + GAP));
            let line = move |n: i32, part: i32| Part { x: x + PAD, y: y + PAD + n * LINE, w: (w - PAD * 2) * part / 10, h: 16, kind: 't' };
            [Part { x, y, w, h, kind: 'c' }, line(0, 4), line(1, 9), line(2, 8), line(3, 6)]
        })
        .collect()
}

/// Draws the outlines of the page below what stays in view.
fn draw(main: &Element) {
    let Some(o) = outlines(main) else { return };
    let z = screen_zoom();
    let top = o.get_bounding_client_rect().top();
    let from = main
        .query_selector("[data-keep]")
        .ok()
        .flatten()
        .map_or(0, |k| ((k.get_bounding_client_rect().bottom() - top) / z).round() as i32);
    let w = width(main);
    let kept = LOAD
        .with(|l| store_key(&l.borrow().key))
        .and_then(|(s, k)| s.get_item(&k).ok().flatten())
        .and_then(|t| read(&t, w))
        .unwrap_or_else(|| plain(w).into_iter().map(|p| Part { y: p.y + from + 24, ..p }).collect());
    let layer = |cards: bool| {
        kept.iter()
            .filter(|p| (p.kind == 'c') == cards && p.y >= from)
            .map(|p| format!("<i class=\"{}\" style=\"left:{}px;top:{}px;width:{}px;height:{}px\"></i>", p.kind, p.x, p.y, p.w, p.h))
            .collect::<String>()
    };
    let _ = o.class_list().remove_1("gone");
    o.set_inner_html(&format!("<div>{}</div><div class=\"parts\">{}</div>", layer(true), layer(false)));
    // The fade starts anew for this page.
    let _ = o.dyn_ref::<HtmlElement>().map(|o| {
        let _ = o.style().set_property("animation", "none");
        let _ = o.offset_width();
        let _ = o.style().remove_property("animation");
    });
}

/// The shape of the page as it stands: its cards, its lines of text, its controls and pictures.
fn trace(main: &Element, o: &Element) -> Vec<Part> {
    let Some(win) = web_sys::window() else { return vec![] };
    let Some(range) = win.document().and_then(|d| d.create_range().ok()) else { return vec![] };
    let z = screen_zoom();
    let at = o.get_bounding_client_rect();
    let deep = win.inner_height().ok().and_then(|h| h.as_f64()).unwrap_or(900.0) / z * DEPTH;
    let part = |r: &web_sys::DomRect, kind: char| {
        let n = |v: f64| (v / z).round() as i32;
        Part { x: n(r.left() - at.left()), y: n(r.top() - at.top()), w: n(r.width()), h: n(r.height()), kind }
    };
    let css = |e: &Element| win.get_computed_style(e).ok().flatten();
    // The outlines carry the card colour themselves (style.css), so a card is known by it.
    let card = css(o).and_then(|c| c.get_property_value("background-color").ok()).unwrap_or_default();
    let mut out: Vec<Part> = vec![];
    let mut todo: Vec<Node> = vec![main.clone().into()];
    while let Some(n) = todo.pop() {
        if out.len() >= MOST {
            break;
        }
        let Some(e) = n.dyn_ref::<Element>() else {
            if n.node_type() == Node::TEXT_NODE && !n.text_content().unwrap_or_default().trim().is_empty() {
                let _ = range.select_node_contents(&n);
                for r in range.get_client_rects().into_iter().flat_map(|l| (0..l.length()).filter_map(move |i| l.item(i))) {
                    let p = part(&r, 't');
                    // A bar is a little lower than its line, by the same room above and below.
                    let room = p.h / 6;
                    let p = Part { y: p.y + room, h: p.h - 2 * room, ..p };
                    // Pieces of one line (a link, a bold word) make one bar.
                    match out.last_mut().filter(|l| l.kind == 't' && l.y == p.y && l.h == p.h && (0..=8).contains(&(p.x - l.x - l.w))) {
                        Some(l) => l.w = p.x + p.w - l.x,
                        None if p.w > 3 && p.h > 3 => out.push(p),
                        None => {}
                    }
                }
            }
            continue;
        };
        if e.matches(".outlines, main > .modal, .bubble, details:not([open]) > :not(summary)").unwrap_or(true) {
            continue;
        }
        let Some(cs) = css(e) else { continue };
        let is = |p: &str, v: &str| cs.get_property_value(p).is_ok_and(|x| x == v);
        if is("display", "none") || is("visibility", "hidden") || is("opacity", "0") || is("position", "fixed") {
            continue;
        }
        let r = e.get_bounding_client_rect();
        let p = part(&r, 'b');
        if !is("display", "contents") {
            if f64::from(p.y) > deep {
                continue;
            }
            if e.matches("button, input, select, textarea, img, svg, canvas, .i, .chip, .ring").unwrap_or(false) {
                let round = (p.w - p.h).abs() <= 1 && is("border-top-left-radius", "50%");
                if p.w > 3 && p.h > 3 {
                    out.push(Part { kind: if round { 'o' } else { 'b' }, ..p });
                }
                continue;
            }
            // A box with its own edge (a warning) stands out like a card.
            let edge = !is("background-color", "rgba(0, 0, 0, 0)") && !is("border-top-width", "0px");
            if (edge || is("background-color", &card)) && p.h > 0 {
                out.push(Part { kind: 'c', ..p });
            }
        }
        let kids = e.child_nodes();
        todo.extend((0..kids.length()).rev().filter_map(|i| kids.item(i)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_page_has_one_shape_on_every_server() {
        let key = |p: &str| page_key(&p.split('/').map(String::from).collect::<Vec<_>>());
        assert_eq!(key("100000000000000001/tickets"), key("200000000000000002/tickets"));
        assert_eq!(key("1/cases/12"), "server/cases/*");
        assert_eq!(key("update"), "brim/update");
        assert_eq!(key("1/embeds/My name"), "server/embeds/*");
        assert_ne!(key("1/cases"), key("1/cases/12"));
        assert_ne!(key("1"), page_key(&[]));
    }

    #[test]
    fn a_kept_shape_reads_back_and_fits_another_width() {
        let parts = vec![
            Part { x: 0, y: 100, w: 500, h: 80, kind: 'c' },
            Part { x: 20, y: 120, w: 40, h: 40, kind: 'o' },
        ];
        let text = write(1000, &parts);
        assert_eq!(read(&text, 1000), Some(parts));
        let half = read(&text, 500).unwrap();
        assert_eq!((half[0].w, half[0].h), (250, 80));
        assert_eq!((half[1].x, half[1].w), (10, 40)); // a round part stays round
        for bad in ["", "1000|", "0|c1,2,3,4", "1000|x1,2,3,4", "1000|c1,2,3", "1000|c1,2,3,\"><b>"] {
            assert_eq!(read(bad, 1000), None, "{bad}");
        }
    }

    #[test]
    fn plain_cards_stay_inside_the_page() {
        for w in [300, 390, 900, 1200, 1600] {
            assert!(plain(w).iter().all(|p| p.x >= 0 && p.x + p.w <= w), "{w}");
        }
    }

    /// Every request of the web app goes through `common::api` or `api_file`, which the page waits for, or through
    /// `api_quiet`, for what is not part of the page (the menu, the bell). A request sent another way would let its
    /// part come after the page showed.
    #[test]
    fn a_page_waits_for_every_request() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = vec![];
        for f in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|f| !f.ends_with("common.rs") && !f.ends_with("pageload.rs")) {
            let src = std::fs::read_to_string(&f).unwrap();
            for (n, line) in src.lines().enumerate() {
                // The picker's own emoji list, read when the picker opens.
                if line.contains("http::Request::") && !line.contains("/emoji.json") {
                    bad.push(format!("{}:{}", f.display(), n + 1));
                }
            }
        }
        assert!(bad.is_empty(), "requests a page does not wait for: {bad:?}");
    }
}
