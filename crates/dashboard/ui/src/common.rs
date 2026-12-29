use crate::sortplan::{plan, Geo, Landing, Plan};
use gloo_net::http::Request;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

/// How long a closing bar, toast or dialog fades out; matches `--dur` in style.css.
pub const OUT: Duration = Duration::from_millis(200);

/// `AnimatedShow` with the fade-out we use everywhere. Leptos starts a hide timer on every rerun while
/// `when` is false and only cancels the last one, so false->false reruns (e.g. a form loading) leave a
/// timer that hides the box again right after it showed. A memo only reruns on a real change.
#[component]
pub fn Fade(#[prop(into)] when: Signal<bool>, children: ChildrenFn) -> impl IntoView {
    let when = Memo::new(move |_| when.get());
    view! { <AnimatedShow when=when show_class="fade-wrap" hide_class="fade-wrap out" hide_delay=OUT>{children()}</AnimatedShow> }
}

/// How long a row takes to open or close; matches `--dur-slow` in style.css.
const GROW: Duration = Duration::from_millis(320);
const GROW_PROPS: [&str; 7] = [
    "height",
    "padding-top",
    "padding-bottom",
    "margin-top",
    "margin-bottom",
    "border-top-width",
    "border-bottom-width",
];
/// What the ease sets on the box only while it runs, and takes off at its end.
const EASE_ONLY: [&str; 6] = [
    "opacity",
    "overflow",
    "box-sizing",
    "transition",
    "flex-shrink",
    "min-height",
];

/// The scroll place of every box that scrolls around `el`, and of the page, read before an ease takes a part out of the
/// layout for a moment to read a size (`put_back` sets them again once the ease's start is drawn). A part taken out of the
/// layout makes the content shorter, and the browser moves a box scrolled near its end up to fit (Firefox at once, at the
/// read): the content stood at its end place before the ease began (the side menu, scrolled to its end, jumped when a
/// section closed). With the place put back, the content moves only as the ease makes it shorter, frame by frame.
fn scroll_places(el: &web_sys::Element) -> Vec<(web_sys::Element, i32, i32)> {
    let mut at = vec![];
    let mut e = el.parent_element();
    while let Some(x) = e {
        if x.scroll_top() != 0 || x.scroll_left() != 0 {
            at.push((x.clone(), x.scroll_top(), x.scroll_left()));
        }
        e = x.parent_element();
    }
    at
}

/// Sets the scroll places that `scroll_places` read. Called when the ease's start is drawn, before its end values are set:
/// at the end values the content can be shorter, and the place would not fit yet.
fn put_back(at: Vec<(web_sys::Element, i32, i32)>) {
    for (x, top, left) in at {
        x.set_scroll_top(top);
        x.set_scroll_left(left);
    }
}

/// Eases an element's box (height, padding, margin, border) and opacity from where it is now to its resting place (`open`) or to
/// nothing, with the approved ease. The last frame is the resting frame: the values it eases to are read from the element itself.
fn ease_box(el: &web_sys::HtmlElement, open: bool, fresh: bool) {
    if open && crate::pageload::waiting() && el.closest("main[data-load]").ok().flatten().is_some() {
        return ease_end(el); // not in view yet: it stands at its place when the page shows
    }
    let Some(w) = web_sys::window() else { return };
    let num = |cs: &web_sys::CssStyleDeclaration, p: &str| {
        cs.get_property_value(p)
            .ok()
            .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let read = |el: &web_sys::HtmlElement| {
        w.get_computed_style(el).ok().flatten().map(|cs| {
            let mut b: Vec<f64> = GROW_PROPS.iter().map(|p| num(&cs, p)).collect();
            if cs.get_property_value("box-sizing").ok().as_deref() == Some("content-box") {
                b[0] += b[1] + b[2] + b[5] + b[6]; // the box is eased as border-box
            }
            (b, num(&cs, "opacity"))
        })
    };
    let st = el.style();
    let set = |b: &[f64], o: f64| {
        for (p, v) in GROW_PROPS.iter().zip(b) {
            let _ = st.set_property(p, &format!("{v}px"));
        }
        let _ = st.set_property("opacity", &o.to_string());
    };
    let places = scroll_places(el);
    let now = if fresh { None } else { read(el) };
    for p in GROW_PROPS.iter().chain(&EASE_ONLY) {
        let _ = st.remove_property(p);
    }
    let Some((rest, rest_o)) = read(el) else {
        return;
    };
    let _ = st.set_property("transition", "none");
    let _ = st.set_property("box-sizing", "border-box");
    // `clip`, not `hidden`: a hidden box holds its children's margins in (they no longer collapse through it) and may shrink
    // below its content in a flex column, so the box eased to another size than its resting one and snapped at the end
    // (the side menu, in a column that scrolls, eased to the room that was left). The box keeps the size the ease gives it.
    let _ = st.set_property("overflow", "clip");
    let _ = st.set_property("flex-shrink", "0");
    let _ = st.set_property("min-height", "0"); // a field's least height (a text box) would stop the ease above nothing
                                                // A closed box keeps its neighbours' margins apart (a flex or grid box does not let them collapse through it, and a flex
                                                // `gap` stays beside it), so its bottom margin takes back the difference to no box at all: the closed state is laid out
                                                // like the box is gone. The difference is read where it shows: the top of the next box, else the height of the host
                                                // (a host of fixed height, like a column that scrolls, does not change its height).
    let mut shut = vec![0.0; 7];
    let contents = |e: &web_sys::Element| {
        w.get_computed_style(e)
            .ok()
            .flatten()
            .and_then(|c| c.get_property_value("display").ok())
            .as_deref()
            == Some("contents")
    };
    let mut host = el.parent_element();
    while let Some(h) = host.clone().filter(|h| contents(h)) {
        host = h.parent_element();
    }
    let mut next = None;
    let mut at: web_sys::Element = el.clone().into();
    loop {
        if let Some(n) = at.next_element_sibling() {
            next = Some(n).filter(|n| !contents(n));
            break;
        }
        match at.parent_element().filter(|p| contents(p)) {
            Some(p) => at = p,
            None => break,
        }
    }
    if let Some(cs) = host.and_then(|h| w.get_computed_style(&h).ok().flatten()) {
        set(&shut, 0.0);
        let place = || match &next {
            Some(n) => n.get_bounding_client_rect().top() / screen_zoom(), // in CSS pixels, like the margin it sets
            None => num(&cs, "height"),
        };
        let with = place();
        let _ = st.set_property("display", "none");
        let without = place();
        let _ = st.remove_property("display");
        shut[4] = without - with;
    }
    let (from, from_o) = now.unwrap_or_else(|| {
        if open {
            (shut.clone(), 0.0)
        } else {
            (rest.clone(), rest_o)
        }
    });
    set(&from, from_o);
    let _ = el.offset_width(); // the start is drawn once, then the box eases
    put_back(places);
    let _ = st.set_property(
        "transition",
        &GROW_PROPS
            .iter()
            .chain(&["opacity"])
            .map(|p| format!("{p} {}ms var(--ease)", GROW.as_millis()))
            .collect::<Vec<_>>()
            .join(","),
    );
    if open {
        set(&rest, rest_o)
    } else {
        set(&shut, 0.0)
    }
}

/// Takes off what `ease_box` set, once the box rests open.
fn ease_end(el: &web_sys::HtmlElement) {
    let st = el.style();
    for p in GROW_PROPS.iter().chain(&EASE_ONLY) {
        let _ = st.remove_property(p);
    }
    note_rest(el);
}

/// Notes a card's resting height at the end of an ease of its own (`ease_loads` skips a card while it eases, and a
/// card whose size does not change at that end gets no new size report).
fn note_rest(el: &web_sys::Element) {
    use wasm_bindgen::JsCast;
    if el.matches("main .card").unwrap_or(false) {
        if let Some(h) = el.dyn_ref::<web_sys::HtmlElement>() {
            let _ = el.set_attribute(REST, &css_height(h).to_string());
        }
    }
}

/// An element's border-box height in the page's own CSS pixels (the app box is zoomed, so its screen rectangle is not).
fn css_height(el: &web_sys::HtmlElement) -> f64 {
    web_sys::window()
        .and_then(|w| w.get_computed_style(el).ok().flatten())
        .map_or(0.0, |cs| {
            let n = |p: &str| {
                cs.get_property_value(p)
                    .ok()
                    .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
                    .unwrap_or(0.0)
            };
            let pad = n("padding-top")
                + n("padding-bottom")
                + n("border-top-width")
                + n("border-bottom-width");
            n("height")
                + if cs.get_property_value("box-sizing").ok().as_deref() == Some("border-box") {
                    0.0
                } else {
                    pad
                }
        })
}

/// Fades in what follows `el` in the page: what style.css hides below a part that still loads (`.wait-below`,
/// `.cards[data-wait]`) shows with a fade when it loads. A page that opens shows all its parts itself (`pageload`).
fn fade_after(el: Option<web_sys::Element>, sib: Option<web_sys::Element>) {
    if !crate::pageload::waiting() {
        enter_after(el, sib, crate::motion::From::Here);
    }
}

/// Moves in `sib` and its next boxes, and those of each box around `el`, up to `main`.
pub(crate) fn enter_after(el: Option<web_sys::Element>, mut sib: Option<web_sys::Element>, from: crate::motion::From) {
    let mut node = el;
    loop {
        while let Some(x) = sib {
            sib = x.next_element_sibling();
            crate::motion::enter(&x, from);
        }
        match node.filter(|n| n.tag_name() != "MAIN" && n.closest("main").ok().flatten().is_some()) {
            Some(n) => {
                sib = n.next_element_sibling();
                node = n.parent_element();
            }
            None => break,
        }
    }
}

/// Where a card notes its last resting height (`ease_loads`).
const REST: &str = "data-rest-h";

/// Eases a card from its last resting height to the height its new content gives it (`ease_loads`). A card that
/// changes again while it eases goes on from where it is to its newest height, and rests only after the last change.
fn ease_card(c: &web_sys::HtmlElement) {
    let st = c.style();
    let Some(was) = c.get_attribute(REST).and_then(|v| v.parse::<f64>().ok()) else {
        return;
    };
    // A card that eases already (a fold or a row of its own, or this ease) is left alone: its end checks the height again.
    if !c.is_connected() || !st.get_property_value("transition").unwrap_or_default().is_empty() {
        return;
    }
    if crate::pageload::waiting() || c.closest(".cards[data-wait]").ok().flatten().is_some() {
        return; // not shown yet: the page or the grid is placed with its new height and fades in
    }
    let now = css_height(c); // its new height: the one its content gives it, read before the next frame is drawn
    if (now - was).abs() < 2.0 {
        return;
    }
    let _ = c.set_attribute("data-card-ease", "0");
    let _ = st.set_property("box-sizing", "border-box");
    let _ = st.set_property("overflow", "clip");
    let _ = st.set_property("flex-shrink", "0");
    let _ = st.set_property("min-height", "0");
    let _ = st.set_property("height", &format!("{was}px"));
    let _ = c.offset_width(); // the old height is drawn once, then the card eases to the new one
    let _ = st.set_property("transition", &format!("height {}ms var(--ease)", GROW.as_millis()));
    let _ = st.set_property("height", &format!("{now}px"));
    card_rest_later(c);
}

/// Lets an eased card rest when its ease ends; a card whose content kept growing meanwhile (a row that eased in, a font)
/// eases on to that height first, so the end is never a step.
fn card_rest_later(c: &web_sys::HtmlElement) {
    let n = c.get_attribute("data-card-ease").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) + 1;
    let _ = c.set_attribute("data-card-ease", &n.to_string());
    let c2 = c.clone();
    set_timeout(
        move || {
            if c2.get_attribute("data-card-ease").as_deref() != Some(n.to_string().as_str()) {
                return; // a later change eases it now
            }
            let st = c2.style();
            let at = st.get_property_value("height").unwrap_or_default();
            let shown = css_height(&c2);
            let _ = st.remove_property("height");
            let now = css_height(&c2);
            if (now - shown).abs() > 1.0 && n < 20 {
                let _ = st.set_property("height", &at);
                let _ = c2.offset_width(); // a new start, then on to the new height
                let _ = st.set_property("height", &format!("{now}px"));
                return card_rest_later(&c2);
            }
            for p in ["height", "overflow", "box-sizing", "transition", "flex-shrink", "min-height"] {
                let _ = st.remove_property(p);
            }
            let _ = c2.remove_attribute("data-card-ease");
            let _ = c2.set_attribute(REST, &css_height(&c2).to_string());
        },
        GROW + Duration::from_millis(50),
    );
}

/// The length of one round of the loading dots (style.css `.working .dots i`, `dot1` to `dot4`).
const DOTS_ROUND_MS: f64 = 2400.0;

/// Sets the loading dots in `e` to the clock (style.css `--dots-at`), so dots drawn again (a part redrawn with new
/// data) go on where the old ones were and never start their round again. All dots on the page move together.
fn keep_pace(e: &web_sys::Element) {
    use wasm_bindgen::JsCast;
    let at = format!("-{:.0}ms", js_sys::Date::now() % DOTS_ROUND_MS);
    let mut all = vec![];
    if e.matches(".dots").unwrap_or(false) {
        all.push(e.clone());
    }
    if let Ok(l) = e.query_selector_all(".dots") {
        all.extend((0..l.length()).filter_map(|i| l.item(i)).filter_map(|n| n.dyn_into::<web_sys::Element>().ok()));
    }
    for d in all {
        if let Some(h) = d.dyn_ref::<web_sys::HtmlElement>() {
            let _ = h.style().set_property("--dots-at", &at);
        }
    }
}

/// What a page shows after it loads comes in as smoothly as the page itself, for every page at once (set up once at
/// start, one observer on the page):
/// - the parts that take the place of the loading line (`Working`) fade in (`motion::enter`), never show at once;
/// - a card whose content changes (a preview or a text fills in, a list grows) eases from its last height to its new
///   one with the shared ease, so the cards below slide instead of jumping. A card that already eases is left alone.
pub fn ease_loads() {
    use wasm_bindgen::{closure::Closure, JsCast};
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    // Each card's last resting height, noted after every layout that changed it.
    let noted = Closure::<dyn Fn(js_sys::Array, web_sys::ResizeObserver)>::new(move |es: js_sys::Array, ro: web_sys::ResizeObserver| {
        for e in es.iter() {
            let Some(el) = e
                .dyn_into::<web_sys::ResizeObserverEntry>()
                .ok()
                .and_then(|e| e.target().dyn_into::<web_sys::HtmlElement>().ok())
            else {
                continue;
            };
            if !el.is_connected() {
                ro.unobserve(&el); // its page is gone
                continue;
            }
            if el
                .style()
                .get_property_value("transition")
                .unwrap_or_default()
                .is_empty()
            {
                let _ = el.set_attribute(REST, &css_height(&el).to_string());
            }
        }
    });
    let Ok(ro) = web_sys::ResizeObserver::new(noted.as_ref().unchecked_ref()) else {
        return;
    };
    noted.forget();
    let watch = move |root: &web_sys::Element| {
        if root.matches("main .card").unwrap_or(false) {
            ro.observe(root);
        }
        if let Ok(l) = root.query_selector_all("main .card") {
            for i in 0..l.length() {
                if let Some(c) = l
                    .item(i)
                    .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
                {
                    ro.observe(&c);
                }
            }
        }
    };
    let changed = Closure::<dyn Fn(js_sys::Array)>::new(move |recs: js_sys::Array| {
        // Where a load ended in this change (`pageload::load_ended`). Only what comes there fades in: a list elsewhere that
        // is read again, or a part drawn again with its sign, is on the page already and must not blink.
        let mut ended: Vec<web_sys::Element> = vec![];
        let mut below: Vec<(Option<web_sys::Element>, Option<web_sys::Element>)> = vec![];
        let mut added: Vec<web_sys::Element> = vec![];
        let mut cards: Vec<web_sys::HtmlElement> = vec![];
        for r in recs.iter() {
            let Ok(r) = r.dyn_into::<web_sys::MutationRecord>() else {
                continue;
            };
            let gone = r.removed_nodes();
            for i in 0..gone.length() {
                if let Some(e) = gone
                    .item(i)
                    .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
                {
                    if let Some(at) = r.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                        if crate::pageload::load_ended(&e, &at) {
                            ended.push(at);
                        }
                    }
                    if e.matches(".wait-below").unwrap_or(false)
                        || e.query_selector(".wait-below").ok().flatten().is_some()
                    {
                        let sib = r.next_sibling().and_then(|n| {
                            n.clone().dyn_into::<web_sys::Element>().ok().or_else(|| {
                                n.dyn_into::<web_sys::CharacterData>().ok().and_then(|c| c.next_element_sibling())
                            })
                        });
                        below.push((r.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()), sib));
                    }
                }
            }
            let new = r.added_nodes();
            for i in 0..new.length() {
                if let Some(e) = new
                    .item(i)
                    .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
                {
                    watch(&e);
                    keep_pace(&e);
                    added.push(e);
                }
            }
            if let Some(c) = r
                .target()
                .and_then(|t| {
                    if t.node_type() == 1 {
                        t.dyn_into::<web_sys::Element>().ok()
                    } else {
                        t.parent_element()
                    }
                })
                .and_then(|t| t.closest("main .card").ok().flatten())
                .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok())
            {
                if !cards.iter().any(|x| x == &c) {
                    cards.push(c);
                }
            }
        }
        for (at, sib) in below {
            fade_after(at, sib);
        }
        if !crate::pageload::waiting() {
            for e in &added {
                if ended.iter().any(|at| at.contains(Some(e)))
                    && e.is_connected()
                    && e.closest("main").ok().flatten().is_some()
                    && !added.iter().any(|o| o != e && o.contains(Some(e)))
                    && e.query_selector(".working").ok().flatten().is_none()
                {
                    crate::motion::enter(e, crate::motion::From::Here);
                }
            }
        }
        for c in cards {
            ease_card(&c);
        }
    });
    // A picture that loads late (a preview, a captcha) changes its card's height with no change to the page's elements.
    let pic = Closure::<dyn Fn(web_sys::Event)>::new(move |e: web_sys::Event| {
        if let Some(c) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .filter(|t| t.tag_name() == "IMG")
            .and_then(|t| t.closest("main .card").ok().flatten())
            .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok())
        {
            ease_card(&c);
        }
    });
    let _ = doc.add_event_listener_with_callback_and_bool("load", pic.as_ref().unchecked_ref(), true);
    pic.forget();
    let Ok(mo) = web_sys::MutationObserver::new(changed.as_ref().unchecked_ref()) else {
        return;
    };
    changed.forget();
    let opts = web_sys::MutationObserverInit::new();
    opts.set_child_list(true);
    opts.set_character_data(true);
    opts.set_subtree(true);
    if let Some(body) = doc.body() {
        let _ = mo.observe_with_options(&body, &opts);
    }
}

/// Every folded part with the fold arrow (`<details>` whose summary holds `FoldArrow`) opens and closes with the same
/// ease as `Grow`: one listener on the page, set up once at start. The details box itself eases between its closed and
/// its open height (the gaps between its parts stay inside it, so nothing outside it moves in a step) and its parts fade.
/// A click keeps the details open while it eases shut, and only then closes it. Dropdowns (no arrow) open at once.
pub fn ease_folds() {
    use wasm_bindgen::{closure::Closure, JsCast};
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let turn = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let on_click = Closure::<dyn Fn(web_sys::MouseEvent)>::new(move |e: web_sys::MouseEvent| {
        if e.default_prevented() {
            return;
        }
        let Some(sum) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest("summary").ok().flatten())
        else {
            return;
        };
        // A control inside the summary (a button, a link, a box) does its own work and does not fold the part.
        if e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest("button, a, input, select, textarea, label").ok().flatten())
            .is_some_and(|c| sum.contains(Some(&c)))
        {
            return;
        }
        let Some(det) = sum
            .parent_element()
            .filter(|d| d.tag_name() == "DETAILS")
            .and_then(|d| d.dyn_into::<web_sys::HtmlElement>().ok())
        else {
            return;
        };
        if sum
            .query_selector(":scope > .fold")
            .ok()
            .flatten()
            .is_none()
        {
            return;
        }
        e.prevent_default();
        let open = !det.has_attribute("open") || det.has_attribute("data-closing");
        let n = turn.get() + 1;
        turn.set(n);
        let parts = |det: &web_sys::HtmlElement| {
            let kids = det.children();
            (0..kids.length())
                .filter_map(|i| kids.item(i))
                .filter(|k| k.tag_name() != "SUMMARY")
                .filter_map(|k| k.dyn_into::<web_sys::HtmlElement>().ok())
                .collect::<Vec<_>>()
        };
        let st = det.style();
        let h = css_height;
        // Where it is now (also in the middle of an ease), then both ends, all read before the next frame is drawn.
        let places = scroll_places(&det);
        let from = h(&det);
        let _ = st.remove_property("height");
        let _ = det.set_attribute("open", "");
        let full = h(&det);
        let _ = det.remove_attribute("open");
        let shut = h(&det);
        let _ = det.set_attribute("open", "");
        let fresh = from <= shut + 0.5;
        if open {
            let _ = det.remove_attribute("data-closing");
        } else {
            let _ = det.set_attribute("data-closing", "");
        }
        let _ = det.set_attribute("data-fold", &n.to_string());
        let ease = format!("{}ms var(--ease)", GROW.as_millis());
        let _ = st.set_property("transition", "none");
        let _ = st.set_property("box-sizing", "border-box");
        let _ = st.set_property("overflow", "clip");
        let _ = st.set_property("height", &format!("{from}px"));
        for k in parts(&det) {
            let ks = k.style();
            if fresh {
                let _ = ks.set_property("opacity", "0");
            }
            let _ = k.offset_width();
            let _ = ks.set_property("transition", &format!("opacity {ease}"));
            let _ = ks.set_property("opacity", if open { "1" } else { "0" });
        }
        let _ = det.offset_width(); // the start is drawn once, then the box eases
        put_back(places);
        let _ = st.set_property("transition", &format!("height {ease}"));
        let _ = st.set_property("height", &format!("{}px", if open { full } else { shut }));
        set_timeout(
            move || {
                if det.get_attribute("data-fold").as_deref() != Some(n.to_string().as_str()) {
                    return; // a later click eases it now
                }
                if !open {
                    let _ = det.remove_attribute("data-closing");
                    let _ = det.remove_attribute("open");
                }
                let st = det.style();
                for p in ["height", "overflow", "box-sizing", "transition"] {
                    let _ = st.remove_property(p);
                }
                for k in parts(&det) {
                    let _ = k.style().remove_property("opacity");
                    let _ = k.style().remove_property("transition");
                }
                note_rest(&det);
            },
            GROW + Duration::from_millis(100),
        );
    });
    let _ = doc.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref());
    on_click.forget();
}

/// Like `Show`, but the content eases open and closed (height and opacity, `ease_box`), so the rows and cards below slide
/// into place instead of jumping. What shows on the first draw shows at once, unless `appear` (a row that came later).
#[component]
pub fn Grow(
    #[prop(into)] when: Signal<bool>,
    #[prop(optional)] appear: bool,
    children: ChildrenFn,
) -> impl IntoView {
    let when = Memo::new(move |_| when.get());
    let shown = RwSignal::new(when.get_untracked());
    let wrap = NodeRef::<leptos::html::Div>::new();
    let turn = StoredValue::new(0u32);
    let each = move |f: &dyn Fn(&web_sys::HtmlElement)| {
        use wasm_bindgen::JsCast;
        let Some(Some(w)) = wrap.try_get_untracked() else {
            return;
        };
        let kids = w.children();
        for i in 0..kids.length() {
            if let Some(el) = kids
                .item(i)
                .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
            {
                f(&el)
            }
        }
    };
    // Eases at the next frame, before it is drawn: new content is built in this tick and must not show at full size first.
    // The end comes from the start of the ease, so a slow frame does not cut it short.
    let go = move |on: bool, fresh: bool| {
        let Some(n) = turn.try_update_value(|t| {
            *t += 1;
            *t
        }) else {
            return;
        };
        request_animation_frame(move || {
            if let Some(Some(w)) = wrap.try_get_untracked() {
                let _ = w.class_list().remove_1("shut");
            }
            each(&|el| ease_box(el, on, fresh));
            set_timeout(
                move || {
                    if turn.try_get_value() == Some(n) {
                        if on {
                            each(&ease_end)
                        } else {
                            shown.try_set(false);
                        }
                    }
                },
                GROW + Duration::from_millis(100),
            );
        });
    };
    Effect::new(move |prev: Option<bool>| {
        let on = when.get();
        match prev {
            None if on && appear => go(true, true),
            Some(p) if p != on => {
                let fresh = on && !shown.get_untracked();
                // New content is built closed (`.easebox.shut`), so it is never drawn at full size before its ease starts.
                if fresh {
                    if let Some(Some(w)) = wrap.try_get_untracked() {
                        let _ = w.class_list().add_1("shut");
                    }
                }
                shown.set(true);
                go(on, fresh)
            }
            _ => {}
        }
        on
    });
    view! { <div class="easebox" class:shut=appear && when.get_untracked() node_ref=wrap><Show when=move || shown.get()>{children()}</Show></div> }
}

/// A list for `For` whose rows come and go with `Grow`: (row, open, appear). A row that leaves stays (closing) at its place
/// until well after its ease ends (a slow frame starts the ease late); a row that comes later eases in (`appear`). Until the first rows come (a list loads empty), rows show at once.
pub fn eased<T: Clone + Send + Sync + 'static, K: PartialEq + Clone + 'static>(
    rows: impl Fn() -> Vec<T> + 'static,
    key: fn(&T) -> K,
) -> ReadSignal<Vec<(T, RwSignal<bool>, bool)>> {
    let (out, set_out) = signal(Vec::<(T, RwSignal<bool>, bool)>::new());
    let first = StoredValue::new(true);
    // The rows' signals belong to the list's owner: an effect run drops what it made in the run before.
    let owner = Owner::current();
    Effect::new(move |_| {
        let new = rows();
        let first = first
            .try_update_value(|f| std::mem::replace(f, *f && new.is_empty()))
            .unwrap_or(false);
        let old = out.get_untracked();
        let mut next: Vec<(T, RwSignal<bool>, bool)> = new
            .into_iter()
            .map(|r| match old.iter().find(|(o, ..)| key(o) == key(&r)) {
                Some((_, s, a)) => {
                    s.try_set(true);
                    (r, *s, *a)
                }
                None => (
                    r,
                    owner
                        .as_ref()
                        .map_or_else(|| RwSignal::new(true), |o| o.with(|| RwSignal::new(true))),
                    !first,
                ),
            })
            .collect();
        // Each run drops only the rows that left in it: a later run's rows still have their whole ease.
        let mut gone = vec![];
        for (i, (r, s, a)) in old.into_iter().enumerate() {
            if !next.iter().any(|(n, ..)| key(n) == key(&r)) {
                if s.try_get_untracked() == Some(true) {
                    gone.push(key(&r));
                }
                s.try_set(false);
                next.insert(i.min(next.len()), (r, s, a));
            }
        }
        set_out.set(next);
        if !gone.is_empty() {
            set_timeout(
                move || {
                    set_out.try_update(|v| {
                        v.retain(|(r, s, _)| {
                            s.try_get_untracked() == Some(true) || !gone.contains(&key(r))
                        })
                    });
                },
                GROW * 3,
            );
        }
    });
    out
}

thread_local! {
    static CSRF: RefCell<String> = const { RefCell::new(String::new()) };
    /// The user ID of the login that token belongs to.
    static USER: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Keeps the login of a `/api/me` answer for every request after it.
pub fn signed_in(me: &Value) {
    let text = |k: &str| me[k].as_str().unwrap_or_default().to_string();
    CSRF.set(text("csrf"));
    USER.set(text("user_id"));
}

/// A login in another tab gave the browser a new session, so the token of this page is old. The
/// same person goes on with the new token (true). Another person gets the page again as their own.
async fn new_login() -> bool {
    let me = async { reply(request("GET", "/api/me").build().map_err(|e| e.to_string())?).await };
    let Ok(me) = me.await else {
        return false;
    };
    if USER.with_borrow(|u| me["user_id"] == u.as_str()) {
        signed_in(&me);
        return true;
    }
    let _ = window().location().reload();
    false
}

/// Sends a request, and once more after [`new_login`].
async fn send(make: impl Fn() -> Result<gloo_net::http::Request, String>) -> Result<Value, String> {
    match reply(make()?).await {
        Err(e) if e == "bad csrf token" && new_login().await => reply(make()?).await,
        r => r,
    }
}

/// The toast of the whole app, for a save that ends as its page is left.
#[derive(Clone, Copy)]
pub struct Kept(pub Msg);

thread_local! {
    /// The toast that says the page shows an older read of the server.
    static OLD_MSG: Cell<Option<Msg>> = const { Cell::new(None) };
    /// The requests of the page whose answers are old: the age and Discord's wait, in seconds.
    static OLD_OF: RefCell<Vec<(String, u64, u64)>> = const { RefCell::new(vec![]) };
    /// The person asked for a new read: Refresh here, or the browser's own.
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

/// An older read is worth a word also when nobody asked for a new one.
const OLD: u64 = 60;

/// The app's own toast for [`say_old`].
pub fn old_toast() -> Msg {
    let msg = Msg::default();
    OLD_MSG.set(Some(msg));
    msg
}

/// Another page, or the same one again: what it shows is not known yet. `asked`: for a new read.
pub fn forget_old(asked: bool) {
    ASKED.set(asked);
    OLD_OF.take();
    if let Some(m) = OLD_MSG.get() {
        m.clear();
    }
}

/// Discord gave no new answer to `url`, so the page shows the server as Brim read it before. `said`:
/// the age of that read and Discord's wait, in seconds (0: Discord is only slow).
fn say_old(url: String, said: &str) {
    let Some((secs, wait)) = said.split_once(' ').and_then(|(a, w)| Some((a.parse().ok()?, w.parse().ok()?))) else { return };
    if secs < OLD && !ASKED.get() {
        return new_answer(&url);
    }
    // Overview asks again by itself: one word is enough, also when the person closed it.
    let known = OLD_OF.with_borrow_mut(|of| {
        let known = of.iter().any(|(u, ..)| *u == url);
        if !known {
            of.push((url, secs, wait));
        }
        known
    });
    if known {
        return;
    }
    // The oldest read of the page, and the longest wait.
    let (secs, wait) = OLD_OF.with_borrow(|of| of.iter().fold((0, 0), |(s, w), o| (s.max(o.1), w.max(o.2))));
    if let Some(m) = OLD_MSG.get() {
        m.note(old_text(secs, wait));
    }
}

fn old_text(secs: u64, wait: u64) -> String {
    let time = |n: u64, minutes: u64| match n {
        1 => "1 second".into(),
        0..120 => format!("{n} seconds"),
        _ => format!("{minutes} minutes"),
    };
    let age = time(secs, secs / 60);
    match wait {
        0 => format!("Discord gives Brim no new answer yet. This page shows the server as it was {age} ago. Refresh in a minute."),
        _ => format!("Discord asks Brim to wait. This page shows the server as it was {age} ago. Refresh in {}.", time(wait, wait.div_ceil(60))),
    }
}

/// A new answer to `url`: the last old one of the page takes the toast away.
fn new_answer(url: &str) {
    let last = OLD_OF.with_borrow_mut(|of| {
        let had = of.len();
        of.retain(|(u, ..)| u != url);
        had > 0 && of.is_empty()
    });
    if let Some(m) = OLD_MSG.get().filter(|_| last) {
        m.clear();
    }
}

/// Where the browser keeps the server opened last.
pub const LAST_GUILD: &str = "last_guild";
/// What the names of the kept drafts of the Setup wizard start with, before the server ID.
pub const SETUP_DRAFT: &str = "setup:";
/// What the browser keeps about a person's servers: the name of each entry, or its start. A choice of looks (motion,
/// colours, folded menu parts) says nothing about them and stays.
const PERSONAL: [&str; 3] = [LAST_GUILD, SETUP_DRAFT, crate::pageload::KEPT];

/// After a logout: no later 401 may send the page to sign-in (that signed the person in again), and the browser drops what
/// it kept about the person's servers (`PERSONAL`).
pub fn signed_out() {
    crate::pageload::forget();
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let names: Vec<String> = (0..s.length().unwrap_or(0)).filter_map(|i| s.key(i).ok().flatten()).collect();
        for k in names.iter().filter(|k| PERSONAL.iter().any(|p| k.starts_with(p))) {
            let _ = s.remove_item(k);
        }
    }
    CSRF.set(String::new());
}

fn request(method: &str, path: &str) -> gloo_net::http::RequestBuilder {
    let csrf = CSRF.with(|c| c.borrow().clone());
    match method {
        "GET" => Request::get(path),
        "PUT" => Request::put(path),
        "DELETE" => Request::delete(path),
        _ => Request::post(path),
    }
    .header("x-csrf-token", &csrf)
}

/// A page that opens waits for the answer (`pageload`).
pub async fn api(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    write_starts(method, path);
    let _page = crate::pageload::Call::new();
    api_quiet(method, path, body).await
}

/// [`api`] for what is not part of the open page (the menu, the bell): no page waits for it. A double press and
/// a late answer to the same address are handled here for every page (`inflight`).
pub async fn api_quiet(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let make = || match &body {
        Some(v) => request(method, path).json(v),
        None => request(method, path).build(),
    };
    let answer = send(|| make().map_err(|e| e.to_string()));
    match (method, &body) {
        ("GET", _) => crate::inflight::newest(path, answer).await,
        // A question sent as a POST: a press never waits for the older answer.
        (_, Some(b)) if crate::inflight::asks(path) => {
            crate::inflight::newest(&format!("{method} {path} {b}"), answer).await
        }
        (_, Some(b)) => crate::inflight::once(format!("{method} {path} {b}"), answer).await,
        (_, None) => crate::inflight::once(format!("{method} {path}"), answer).await,
    }
}

/// A one-click setup that changes nothing the person typed: posts `body` with the config version read
/// just now. A save of this page can still be on its way (a switch clicked just before); then the
/// server answers "config changed" and this reads the version again and tries once more. After the
/// answer it reads the config again into the one config signal (`modules::Cfg::reload`).
pub async fn post_fresh(g: &str, path: &str, mut body: Value) -> Result<Value, String> {
    let mut tries = 0;
    loop {
        let c = api("GET", &format!("/api/guilds/{g}/config"), None).await?;
        body["expected_version"] = c["version"].clone();
        match api("POST", path, Some(body.clone())).await {
            Err(e) if e == "config changed, reload" && tries == 0 => tries += 1,
            r => {
                // A refused setup can have stored a part of its work.
                if r.as_ref().err().is_none_or(|e| e != "step_up_required") {
                    crate::modules::Cfg::reload(g).await;
                }
                return r;
            }
        }
    }
}

/// [`api`] with a file (or other blob) as the raw body, for image uploads.
pub async fn api_file(method: &str, path: &str, file: web_sys::Blob) -> Result<Value, String> {
    write_starts(method, path);
    let _page = crate::pageload::Call::new();
    let make = || request(method, path).body(file.clone());
    send(|| make().map_err(|e| e.to_string())).await
}

async fn reply(req: gloo_net::http::Request) -> Result<Value, String> {
    // Logout itself may meet a dead session: that 401 must not send the person to sign-in again.
    let url = req.url();
    let own = !url.contains("/auth/");
    let resp = req.send().await.map_err(|e| {
        format!("Could not reach the dashboard server. Check your connection and try again. ({e})")
    })?;
    let (ok, status, status_text) = (resp.ok(), resp.status(), resp.status_text());
    match resp.headers().get("x-brim-known") {
        Some(said) => say_old(url, &said),
        None => new_answer(&url),
    }
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    // A signed-in page whose session ended (expired, idle, deleted): back to sign-in and then to this
    // page, not an error under a shell that no longer works. Signed out, CSRF is empty and the page
    // (landing, appeal, verify) handles the 401 itself.
    if status == 401 && own && CSRF.with(|c| !c.borrow().is_empty()) {
        if let Some(w) = web_sys::window() {
            let hash = w.location().hash().unwrap_or_default();
            let _ = w.location().set_href(&format!(
                "/auth/login?next=/{}",
                js_sys::encode_uri_component(&hash)
            ));
        }
    }
    if ok {
        Ok(v)
    } else {
        // A proxy error or a too-large body (413) comes as plain text, not as our JSON error.
        Err(v["error"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| format!("The server answered {status} {status_text}.")))
    }
}

/// What the one [`Dialog`] asks; `input` turns it into a text prompt with that start value.
#[derive(Clone)]
pub struct Ask {
    title: String,
    text: String,
    /// Short facts under the text, one on each line.
    lines: Vec<String>,
    yes: String,
    danger: bool,
    input: Option<String>,
    /// A second answer next to the confirm button; `yes` is then given [`ALT`].
    alt: String,
}

/// What `yes` is given when the dialog's second button was pressed.
pub const ALT: &str = "\u{0}alt";

impl Ask {
    pub fn new(title: impl Into<String>) -> Self {
        Ask {
            title: title.into(),
            text: String::new(),
            lines: vec![],
            yes: "Confirm".into(),
            danger: false,
            input: None,
            alt: String::new(),
        }
    }
    pub fn alt(mut self, t: impl Into<String>) -> Self {
        self.alt = t.into();
        self
    }
    pub fn text(mut self, t: impl Into<String>) -> Self {
        self.text = t.into();
        self
    }
    pub fn lines(mut self, l: Vec<String>) -> Self {
        self.lines = l;
        self
    }
    pub fn yes(mut self, t: impl Into<String>) -> Self {
        self.yes = t.into();
        self
    }
    /// A red confirm button, for what deletes or takes something away.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn input(mut self, start: impl Into<String>) -> Self {
        self.input = Some(start.into());
        self
    }
}

type OnYes = Box<dyn FnOnce(String)>;
/// Runs the action again; it is given the 2FA prompt's toast.
type Retry = Box<dyn FnOnce(Msg)>;
/// The dialog's question and the 2FA prompt's open state.
type Ui = (RwSignal<Option<Ask>>, RwSignal<bool>);

thread_local! {
    /// The dialog and 2FA prompt signals, owned by `App` so they outlive every page.
    static UI: std::cell::Cell<Option<Ui>> = const { std::cell::Cell::new(None) };
    static ON_YES: RefCell<Option<OnYes>> = const { RefCell::new(None) };
    /// What had focus when the dialog opened: focused again on close, so a request started from
    /// the confirm button knows its trigger.
    static TRIGGER: RefCell<Option<web_sys::HtmlElement>> = const { RefCell::new(None) };
    /// The action whose request needed 2FA; run again once the code is verified (see [`run_resumable`]).
    static RETRY: RefCell<Option<Retry>> = const { RefCell::new(None) };
    /// See [`active`].
    static LAST: RefCell<Option<web_sys::HtmlElement>> = const { RefCell::new(None) };
    /// Set while that click runs, so its confirm dialog is not asked a second time.
    static SKIP_ASK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn ui() -> Ui {
    UI.with(|u| match u.get() {
        Some(x) => x,
        None => {
            let x = (RwSignal::new(None), RwSignal::new(false));
            u.set(Some(x));
            watch_clicks();
            x
        }
    })
}

/// The control the current click landed on. Safari does not focus a clicked button, so
/// `document.activeElement` cannot say which control asked; a capture listener records it, and it
/// is cleared once the click is handled, so a request not started by a click retries nothing.
fn active() -> Option<web_sys::HtmlElement> {
    LAST.with_borrow(Clone::clone)
}

fn watch_clicks() {
    use wasm_bindgen::{closure::Closure, JsCast};
    let on = Closure::<dyn Fn(web_sys::Event)>::new(|e: web_sys::Event| {
        let hit = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest("button, input, a, select").ok().flatten())
            .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok());
        LAST.set(hit);
        set_timeout(|| LAST.set(None), Duration::ZERO);
    });
    if let Some(w) = web_sys::window() {
        let _ =
            w.add_event_listener_with_callback_and_bool("click", on.as_ref().unchecked_ref(), true);
    }
    on.forget(); // lives as long as the page
}

/// Asks in the dashboard's own dialog, then runs `yes` with the typed text (empty without `input`).
pub fn ask(a: Ask, yes: impl FnOnce(String) + 'static) {
    if SKIP_ASK.get() {
        return yes(a.input.unwrap_or_default());
    }
    TRIGGER.set(active());
    ON_YES.set(Some(Box::new(yes)));
    ui().0.set(Some(a));
}

/// The 2FA prompt's open state, shared by every page; pass it to [`run_act`] and friends.
pub fn step_up() -> RwSignal<bool> {
    ui().1
}

/// The control the click landed on, clicked again after the code (the handler builds its request again).
fn click_again(trigger: Option<web_sys::HtmlElement>) -> Option<Retry> {
    let el = trigger?;
    Some(Box::new(move |msg: Msg| {
        // A control rebuilt meanwhile is a new element: the old one is no longer in the page.
        if !el.is_connected() {
            return msg.err(
                "Verified, but the button you pressed is no longer on the page. Press it again.",
            );
        }
        SKIP_ASK.set(true);
        el.click();
        SKIP_ASK.set(false);
    }))
}

fn close_dialog(yes: Option<String>) {
    ui().0.set(None);
    let f = ON_YES.take();
    let t = TRIGGER.take();
    if let Some(t) = &t {
        let _ = t.focus();
    }
    if let (Some(f), Some(v)) = (f, yes) {
        // The answer acts for the control that opened the dialog, not for the dialog's own button.
        LAST.set(t);
        f(v);
        LAST.set(None);
    }
}

/// The one confirm dialog, mounted in `App` over every page.
#[component]
pub fn Dialog() -> impl IntoView {
    let cur = ui().0;
    let text = RwSignal::new(String::new());
    // Leaving the page drops the question: its answer would read the old page's disposed signals.
    let _ = window_event_listener(leptos::ev::hashchange, |_| close_dialog(None));
    Effect::new(move || {
        if let Some(a) = cur.get() {
            text.set(a.input.unwrap_or_default())
        }
    });
    view! {
        <Fade when=Signal::derive(move || cur.with(Option::is_some))>
            {move || cur.get().map(|a| {
                let r = NodeRef::new();
                focus_on_open(r);
                let yes = move || close_dialog(Some(text.get_untracked()));
                view! { <div class="modal top" node_ref=r role="dialog" aria-modal="true" aria-label=a.title.clone() on:keydown=move |e| dialog_keys(&e, || close_dialog(None))>
                    <div class="card ask">
                        {crate::icons::icon(if a.input.is_some() { "edit" } else { "warning" })}
                        <h2>{a.title.clone()}</h2>
                        {(!a.text.is_empty()).then(|| view! { <p class="muted">{a.text.clone()}</p> })}
                        {(!a.lines.is_empty()).then(|| view! { <ul class="muted">{a.lines.iter().map(|l| view! { <li>{l.clone()}</li> }).collect_view()}</ul> })}
                        {a.input.is_some().then(|| view! { <input aria-label=a.title.clone() prop:value=text on:input=move |e| text.set(event_target_value(&e)) on:keydown=move |e| if is_enter(&e) { e.prevent_default(); yes() } /> })}
                        <div class="acts">
                            <button class="ghost" on:click=move |_| close_dialog(None)>"Cancel"</button>
                            {(!a.alt.is_empty()).then(|| view! { <button class="ghost" on:click=move |_| close_dialog(Some(ALT.into()))>{a.alt.clone()}</button> })}
                            {(!a.yes.is_empty()).then(|| view! { <button class:danger=a.danger on:click=move |_| yes()>{a.yes.clone()}</button> })}
                        </div>
                    </div>
                </div> }
            })}
        </Fade>
    }
}

/// Saves `href` (a data: URL) as the file `name`.
pub fn download(name: &str, href: &str) {
    let Some(a) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.create_element("a").ok())
    else {
        return;
    };
    let _ = a.set_attribute("href", href);
    let _ = a.set_attribute("download", name);
    if let Ok(a) = wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(a) {
        a.click()
    }
}

pub fn csv(v: &Value) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

pub fn from_csv(s: &str) -> Value {
    json!(s
        .split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>())
}

/// A secret QR code, blurred until "Show QR code" (in its middle) is pressed; "Hide QR code" under it
/// blurs it again. The one QR part of the 2FA setup and the Rescue Key.
#[component]
pub fn QrReveal(
    svg: Signal<String>,
    shown: RwSignal<bool>,
) -> impl IntoView {
    view! {
        <div class="qrbox">
            <div class="qr" class:blur=move || !shown.get() inner_html=move || svg.get()></div>
            <Show when=move || !shown.get()><button class="ghost" on:click=move |_| shown.set(true)>"Show QR code"</button></Show>
        </div>
        <Show when=move || shown.get()><button class="ghost" on:click=move |_| shown.set(false)>"Hide QR code"</button></Show>
    }
}

/// Asks for a TOTP code (or enrollment) when a request was refused with `step_up_required`. One
/// copy lives in `App`; after a good code the control that needed it is clicked again.
#[component]
pub fn StepUp(enrolled: ReadSignal<bool>) -> impl IntoView {
    let need = step_up();
    let (code, set_code) = signal(String::new());
    let (dm_code, set_dm_code) = signal(String::new());
    let (err, set_err) = signal(String::new());
    let (qr, set_qr) = signal(String::new());
    let (secret, set_secret) = signal(String::new());
    let (qr_shown, key_shown) = (RwSignal::new(false), RwSignal::new(false));
    let busy = RwSignal::new(false);
    // Lost authenticator: 1 = Rescue Key step, 2 = the new authenticator step (`/api/totp/reset`).
    let reset = RwSignal::new(0u8);
    let (rkey, rcode) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let note = RwSignal::new(String::new());
    let msg = Msg::default();
    // A resume must not run an earlier page's action on the page opened since.
    let _ = window_event_listener(leptos::ev::hashchange, |_| drop(RETRY.take()));
    let show_qr = move |v: &Value| {
        let svg = qrcode::QrCode::new(v["uri"].as_str().unwrap_or("")).map(|q| {
            q.render::<qrcode::render::svg::Color>()
                .min_dimensions(200, 200)
                .build()
        });
        set_qr.set(svg.unwrap_or_default());
        qr_shown.set(false);
        key_shown.set(false);
        set_secret.set(v["secret"].as_str().unwrap_or("").to_string());
    };
    let enroll = move |_| {
        spawn_local(async move {
            match api("POST", "/api/totp/enroll", None).await {
                Ok(v) => show_qr(&v),
                Err(e) => set_err.set(e),
            }
        })
    };
    let leave_reset = move || {
        reset.set(0);
        rkey.set(String::new());
        rcode.set(String::new());
        set_qr.set(String::new());
        set_secret.set(String::new());
        set_dm_code.set(String::new());
        set_err.set(String::new());
        set_code.set(String::new());
    };
    let close = move || {
        need.set(false);
        leave_reset();
        note.set(String::new());
        RETRY.take();
    };
    let reset_start = move || {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let body = json!({"key": rkey.get_untracked().trim(), "code": rcode.get_untracked().trim()});
        spawn_local(async move {
            let r = api("POST", "/api/totp/reset", Some(body)).await;
            busy.set(false);
            // Back or Close was pressed while the answer was on its way.
            if !need.get_untracked() || reset.get_untracked() != 1 {
                return;
            }
            match r {
                Ok(v) => {
                    show_qr(&v);
                    set_err.set(String::new());
                    set_code.set(String::new());
                    reset.set(2);
                }
                Err(e) => set_err.set(e),
            }
        })
    };
    let reset_confirm = move || {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let body = json!({"code": code.get_untracked().trim()});
        spawn_local(async move {
            let r = api("POST", "/api/totp/reset/confirm", Some(body)).await;
            busy.set(false);
            if !need.get_untracked() || reset.get_untracked() != 2 {
                return;
            }
            match r {
                Ok(_) => {
                    leave_reset();
                    note.set("Your dashboard 2FA is reset. Enter the next code from the new Brim entry to continue.".into());
                }
                Err(e) => set_err.set(e),
            }
        })
    };
    let access = use_context::<Access>();
    let verify = move || {
        match reset.get_untracked() {
            1 => return reset_start(),
            2 => return reset_confirm(),
            _ => {}
        }
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        // The step-up counts for the server page it was opened on, and only there.
        // The Commands page has no server in its address: it saves to the server whose access
        // it shows, so the code counts for that one (not for a server another tab opened).
        let shown = || {
            access?
                .pages
                .with_untracked(|p| p["guild"].as_str().map(str::to_string))
        };
        let page = crate::hash().into_iter().next();
        let guild = if page.as_deref() == Some("commands") {
            shown()
        } else {
            page
        }
        .filter(|g| g.bytes().all(|b| b.is_ascii_digit()));
        spawn_local(async move {
            let r = api(
                "POST",
                "/api/totp/verify",
                Some(json!({"code": code.get_untracked(), "dm_code": dm_code.get_untracked(), "guild": guild})),
            )
            .await;
            busy.set(false);
            match r {
                Ok(_) => {
                    let again = RETRY.take();
                    close();
                    match again {
                        Some(f) => f(msg),
                        // Opened by hand (Confirm 2FA in the menu): nothing was waiting.
                        None => msg.done("Verified."),
                    }
                }
                Err(e) => set_err.set(e),
            }
        })
    };
    view! {
        <Fade when=need>
            {move || { let r = NodeRef::new(); focus_on_open(r); view! {
            <div class="modal top" node_ref=r role="dialog" aria-modal="true" aria-label="Confirm it's you" on:keydown=move |e| dialog_keys(&e, close)>
                <div class="card ask">
                    {move || if err.with(String::is_empty) { crate::icons::icon("fingerprint").into_any() } else { view! { <Pose pose=Brim::Stop /> }.into_any() }}
                    <h2>{move || if reset.get() == 0 { "Confirm it's you" } else { "Reset your dashboard 2FA" }}</h2>
                    {move || match reset.get() {
                        0 => view! { <p class="muted">"This needs the code from the Brim entry in your authenticator app, not from Brim Rescue."</p> }.into_any(),
                        1 => view! {
                            <p class="muted">"Use the Rescue Key of a server where you hold the Owner level, with the code of its Brim Rescue entry. Your 2FA stays as it is until the new authenticator works."</p>
                            <input type="password" placeholder="Rescue Key" aria-label="Rescue Key" autocomplete="off" spellcheck="false" prop:value=rkey on:input=move |e| rkey.set(event_target_value(&e)) />
                            <input class="code" placeholder="123456" inputmode="numeric" aria-label="Brim Rescue code" autocomplete="one-time-code" prop:value=rcode on:input=move |e| rcode.set(event_target_value(&e)) on:keydown=move |e| if is_enter(&e) { e.prevent_default(); verify() } />
                        }.into_any(),
                        _ => ().into_any(),
                    }}
                    <Show when=move || reset.get() == 0 && !enrolled.get()><button class="ghost" on:click=enroll>"Set up authenticator"</button></Show>
                    <Show when=move || !qr.get().is_empty()>
                        <p class="info">{move || if reset.get() == 2 { "Scan this QR code with your authenticator app, then enter a code from the new Brim entry below. The QR code is valid for 10 minutes." } else { "Scan this QR code with your authenticator app, then enter a code below." }}</p>
                        <QrReveal svg=qr.into() shown=qr_shown />
                        <p class="muted">"Can't scan? Enter this key manually: " <code class:blur=move || !key_shown.get()>{move || secret.get()}</code>
                            " " <button class="ghost" on:click=move |_| key_shown.update(|v| *v = !*v)>{move || if key_shown.get() { "Hide key" } else { "Show key" }}</button></p>
                        <Show when=move || reset.get() == 0>
                            <p class="info">"Brim also sent you a code in Discord DMs. Enter it here to confirm the setup."</p>
                            <input placeholder="Discord DM code" aria-label="code from Discord DM" autocomplete="off" prop:value=dm_code on:input=move |e| set_dm_code.set(event_target_value(&e)) />
                        </Show>
                    </Show>
                    <Show when=move || !note.with(String::is_empty)><p class="info">{move || note.get()}</p></Show>
                    <Show when=move || reset.get() != 1><input class="code" placeholder="123456" inputmode="numeric" aria-label="authenticator code" autocomplete="one-time-code" prop:value=code on:input=move |e| set_code.set(event_target_value(&e)) on:keydown=move |e| if is_enter(&e) { e.prevent_default(); verify() } /></Show>
                    <Show when=move || reset.get() == 0 && enrolled.get() && qr.with(String::is_empty)>
                        <p class="muted">"Lost your authenticator? "<button class="link info" on:click=move |_| { set_err.set(String::new()); note.set(String::new()); reset.set(1) }>"Reset it with a Rescue Key"</button></p>
                    </Show>
                    <p class="err">{move || err.get()}</p>
                    <div class="acts">
                        {move || if reset.get() == 0 {
                            view! { <button class="ghost" on:click=move |_| close()>"Cancel"</button> }.into_any()
                        } else {
                            view! { <button class="ghost" on:click=move |_| leave_reset()>"Back"</button> }.into_any()
                        }}
                        <button prop:disabled=busy on:click=move |_| verify()>{move || if busy.get() { view! { <Working /> }.into_any() } else { match reset.get() { 1 => "Continue", 2 => "Reset 2FA", _ => "Verify and continue" }.into_any() }}</button>
                    </div>
                </div>
            </div> } }}
        </Fade>
        <Toast msg />
    }
}

/// Page header: where the page is ("Module › Page"; the server's name for a page in no module) over the page's name as
/// the big title. A global page gives its own title in `big`, under `page`. `module` is the module's name and link;
/// `help` adds a "?" that opens the page's "How it works".
#[component]
pub fn Head(
    guild: String,
    page: String,
    #[prop(optional)] big: Option<String>,
    #[prop(optional_no_strip)] module: Option<(String, String)>,
    // A detail page's parent page ("Filters", link): "Module › Parent › Page".
    #[prop(optional_no_strip)] up: Option<(String, String)>,
    #[prop(optional_no_strip)] help: Option<&'static [&'static str]>,
    // Brim beside the title on wide screens: the page's kind (security, logs, keys), see `page_pose` in main.rs.
    #[prop(optional_no_strip)] pose: Option<Brim>,
    // One line that says what the page is about.
    #[prop(optional_no_strip)] lead: Option<Signal<String>>,
) -> impl IntoView {
    let guilds = expect_context::<ReadSignal<Vec<Value>>>();
    let alone = big.is_none() && module.is_none() && up.is_none();
    let title = big.unwrap_or_else(|| page.clone());
    // The line keeps its place while the server list loads.
    let above = move || {
        if !alone {
            return page.clone();
        }
        guilds
            .get()
            .iter()
            .find(|g| g["id"] == guild.as_str())
            .and_then(|g| g["name"].as_str().map(String::from))
            .unwrap_or_else(|| "\u{a0}".into())
    };
    let link = |(name, href): (String, String)| view! { <a href=href>{name}</a><span class="sep" aria-hidden="true">" › "</span> };
    let crumb = (module.map(link), up.map(link));
    view! {
        <div class="head">
            {pose.map(|pose| view! { <Pose pose class="pose-head" /> })}
            {help.map(|steps| view! { <HelpPanel steps /> })}
            <small>{crumb}{above}</small>
            <h1>{title}</h1>
            {lead.map(|t| view! { <p class="lead">{t}</p> })}
        </div>
    }
}

/// One tab row for every page: links (route tabs, `href` set) or buttons (tabs held in page state).
/// The look is fixed by the owner (quiet row, orange underline on the open tab); it lives in `.tabs` in style.css.
#[derive(Clone)]
pub struct Tab {
    pub key: &'static str,
    pub label: &'static str,
    pub href: Option<String>,
    pub icon: Option<&'static str>,
    /// Set on a page this user may only read: greyed, with this tip ([`Access::only`]).
    pub read_only: Option<String>,
}

impl Tab {
    pub fn state(key: &'static str, label: &'static str) -> Self {
        Self {
            key,
            label,
            href: None,
            icon: None,
            read_only: None,
        }
    }
    pub fn link(key: &'static str, label: &'static str, href: String) -> Self {
        Self {
            key,
            label,
            href: Some(href),
            icon: None,
            read_only: None,
        }
    }
    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn read_only(mut self, tip: Option<String>) -> Self {
        self.read_only = tip;
        self
    }
}

/// `active` is the open tab's key. A state tab calls `on_pick` with its key; a route tab is a plain link.
/// `row`: a name for a second tab row on the same page, so each row slides from its own last place.
#[component]
pub fn PageTabs(
    tabs: Vec<Tab>,
    #[prop(into)] active: Signal<String>,
    #[prop(optional, into)] on_pick: Option<Callback<&'static str>>,
) -> impl IntoView {
    let row = NodeRef::<leptos::html::Div>::new();
    // A tab press drops the edits under the row, so it asks first (guard.rs).
    let under = crate::guard::mark();
    // The orange underline slides to the open tab (translateX for its place, its real width for its length, style.css
    // `.tabs::after`) and the content below fades in (opacity only).
    // The row stays while its tabs switch (main.rs router); a row built new puts its underline in place with no motion.
    let at = StoredValue::new(None::<(f64, f64)>);
    let go = move |fade: bool| {
        use wasm_bindgen::JsCast;
        let Some(row) = row.try_get_untracked().flatten() else {
            return;
        };
        let row: &web_sys::HtmlElement = row.unchecked_ref();
        let Ok(Some(on)) = row.query_selector(".on") else {
            let _ = row.remove_attribute("data-slide");
            return;
        };
        let on: web_sys::HtmlElement = on.unchecked_into();
        // The line is as wide as the tab's text, not its padding.
        let pad = |side: &str| {
            web_sys::window()
                .and_then(|win| win.get_computed_style(&on).ok().flatten())
                .and_then(|cs| cs.get_property_value(side).ok())
                .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        let (pl, pr) = (pad("padding-left"), pad("padding-right"));
        let x = f64::from(on.offset_left()) + pl;
        let w = (f64::from(on.offset_width()) - pl - pr).max(1.0);
        // A row of many tabs scrolls on a phone: the open tab comes into view.
        let (seen, left) = (f64::from(row.client_width()), f64::from(row.scroll_left()));
        if x < left || x + w > left + seen {
            row.set_scroll_left((x - (seen - w) / 2.0).max(0.0) as i32);
        }
        let Some(from) = at.try_update_value(|a| a.replace((x, w))) else {
            return;
        };
        let first = from.is_none();
        let st = row.style();
        if first {
            let _ = row.set_attribute("data-still", "");
        }
        if let Some((fx, fw)) = from {
            let _ = st.set_property("--tx", &format!("{fx}px"));
            let _ = st.set_property("--tw", &fw.to_string());
            let _ = row.offset_width(); // the old place is drawn once, then the new one slides in
        }
        let _ = st.set_property("--tx", &format!("{x}px"));
        let _ = st.set_property("--tw", &w.to_string());
        let _ = row.set_attribute("data-slide", "");
        if first {
            let _ = row.offset_width();
            let _ = row.remove_attribute("data-still");
        }
        if fade && !first && from != Some((x, w)) {
            let mut next = row.next_element_sibling();
            while let Some(el) = next {
                crate::motion::enter(&el, crate::motion::From::Here);
                next = el.next_element_sibling();
            }
        }
    };

    Effect::new(move |_| {
        active.track();
        request_animation_frame(move || go(true));
    });
    // The first measure can come before the font is in, and a font or a window size can change a tab later: measure again then.
    Effect::new(move |_| {
        use wasm_bindgen::{closure::Closure, JsCast};
        let Some(row) = row.get() else { return };
        let cb = Closure::<dyn Fn()>::new(move || go(false));
        let Ok(ro) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) else {
            return;
        };
        ro.observe(&row);
        let tabs = row.children();
        for i in 0..tabs.length() {
            if let Some(t) = tabs.item(i) {
                ro.observe(&t);
            }
        }
        let keep = StoredValue::new_local((ro, cb));
        on_cleanup(move || keep.with_value(|(ro, _)| ro.disconnect()));
    });
    view! {
        <div class="tabs" node_ref=row>
            {tabs.into_iter().map(|t| {
                let (key, ico) = (t.key, t.icon.map(crate::icons::icon));
                let on = move || active.get() == key;
                let ro = t.read_only.is_some();
                match t.href {
                    Some(h) => view! { <a class:on=on class:ro=ro title=t.read_only aria-current=move || on().then_some("page") href=h>{ico}{t.label}</a> }.into_any(),
                    None => view! { <button class:on=on aria-pressed=move || on().to_string() on:click=move |_| if let Some(f) = on_pick { crate::guard::tab(under, active.get_untracked() == key, move || f.run(key)) }>{ico}{t.label}</button> }.into_any(),
                }
            }).collect_view()}
        </div>
    }
}

/// The header's "?" and the side panel it opens with the page's "How it works" steps.
#[component]
fn HelpPanel(steps: &'static [&'static str]) -> impl IntoView {
    let open = RwSignal::new(false);
    let close_btn = NodeRef::<leptos::html::Button>::new();
    let q_btn = NodeRef::<leptos::html::Button>::new();
    // Focus goes back to the "?" when the panel closes (read with try_, the page may be gone).
    let close = move || {
        open.set(false);
        request_animation_frame(move || {
            if let Some(Some(b)) = q_btn.try_get_untracked() {
                let _ = b.focus();
            }
        });
    };
    let show = move |_| {
        open.set(true);
        // Focus moves into the panel once it is drawn; the page may be gone by then (pitfalls/signal-read-after-the-page-is-gone.md).
        request_animation_frame(move || {
            if let Some(Some(b)) = close_btn.try_get_untracked() {
                let _ = b.focus();
            }
        });
    };
    view! {
        <button class="ghost helpq" aria-label="How this page works" title="How it works" aria-expanded=move || open.get().to_string() node_ref=q_btn on:click=show>"?"</button>
        <Show when=move || open.get()>
            <div class="helpback" on:click=move |_| close()></div>
            <aside class="helppanel" tabindex="-1" role="dialog" aria-modal="true" aria-label="How it works" on:keydown=move |e| dialog_keys(&e, close)>
                <div class="row"><h2>"How it works"</h2><span class="sp"></span><button class="ghost" node_ref=close_btn on:click=move |_| close()>"Close"</button></div>
                <ol>{steps.iter().map(|s| view! { <li>{*s}</li> }).collect_view()}</ol>
            </aside>
        </Show>
    }
}

/// A write that the server refuses can mean that the thing changed meanwhile: then `read` runs, so the page
/// shows it. The good answer reads in its own branch. Not for the 2FA question, which sends the write again, and
/// not when the page of `msg` is gone: `read` would then stop the app.
pub async fn or_read(
    write: impl std::future::Future<Output = Result<Value, String>>,
    msg: Msg,
    read: impl FnOnce(),
) -> Result<Value, String> {
    let r = write.await;
    if r.as_ref().is_err_and(|e| e != "step_up_required") && !msg.text_disposed() {
        read()
    }
    r
}

/// Runs a request, routing `step_up_required` to the prompt and other errors to `msg`.
pub fn run_act(
    fut: impl std::future::Future<Output = Result<Value, String>> + 'static,
    msg: Msg,
    need: RwSignal<bool>,
    ok: impl FnOnce(Value) + 'static,
) {
    run(fut, msg, need, ok, false, None)
}

/// [`run_act`] for a request started after an await (no click to repeat) or by a control that is
/// gone or rebuilt meanwhile: after a good 2FA code, `make` builds the same request again and it is sent.
pub fn run_resumable<F: std::future::Future<Output = Result<Value, String>> + 'static>(
    make: impl Fn() -> F + 'static,
    msg: Msg,
    need: RwSignal<bool>,
    ok: impl FnOnce(Value) + 'static,
) {
    resumable(make, msg, need, Box::new(ok), false)
}

/// [`run_resumable`] for a settings save, whose refusal stays up like [`run_change`].
pub fn run_change_resumable<F: std::future::Future<Output = Result<Value, String>> + 'static>(
    make: impl Fn() -> F + 'static,
    msg: Msg,
    need: RwSignal<bool>,
    ok: impl FnOnce(Value) + 'static,
) {
    resumable(make, msg, need, Box::new(ok), true)
}

fn resumable<F: std::future::Future<Output = Result<Value, String>> + 'static>(
    make: impl Fn() -> F + 'static,
    msg: Msg,
    need: RwSignal<bool>,
    ok: Box<dyn FnOnce(Value)>,
    stay: bool,
) {
    let fut = make();
    // `ok` runs once: it moves into the resume only when this try was refused for 2FA.
    let ok = std::rc::Rc::new(std::cell::Cell::new(Some(ok)));
    let (ok1, ok2) = (ok.clone(), ok);
    let again = move |_: Msg| {
        if let Some(f) = ok2.take() {
            resumable(make, msg, need, f, stay)
        }
    };
    run(
        fut,
        msg,
        need,
        move |v| {
            if let Some(f) = ok1.take() {
                f(v)
            }
        },
        stay,
        Some(Box::new(again)),
    )
}

/// [`run_act`] for a settings save: a refused save (an invalid choice) stays up until it is fixed.
pub fn run_change(
    fut: impl std::future::Future<Output = Result<Value, String>> + 'static,
    msg: Msg,
    need: RwSignal<bool>,
    ok: impl FnOnce(Value) + 'static,
) {
    run(fut, msg, need, ok, true, None)
}

fn run(
    fut: impl std::future::Future<Output = Result<Value, String>> + 'static,
    msg: Msg,
    need: RwSignal<bool>,
    ok: impl FnOnce(Value) + 'static,
    stay: bool,
    again: Option<Retry>,
) {
    let (trigger, page) = (active(), crate::hash());
    spawn_local(async move {
        let r = fut.await;
        // The page that started this may be gone, and reading its signals would panic.
        if msg.text.is_disposed() {
            return;
        }
        match r {
            Ok(v) => ok(v),
            // Refused after the user opened another page: no prompt, and nothing resumes there.
            Err(e) if e == "step_up_required" && crate::hash() != page => {}
            Err(e) if e == "step_up_required" => {
                // Nothing to repeat (sent after an await, not on run_resumable): say so, never a bare "Verified."
                let fallback = || -> Retry {
                    Box::new(|msg: Msg| msg.err("Verified. Press the button again to finish."))
                };
                RETRY.set(Some(
                    again
                        .or_else(|| click_again(trigger))
                        .unwrap_or_else(fallback),
                ));
                need.set(true)
            }
            Err(e) => {
                // A server error's code must stay readable to be copied (text from main.rs `ApiError::Internal`).
                let keep = stay
                    || e.starts_with("Server error, code ")
                    || (e.ends_with(')') && e.contains(" (code "));
                msg.refused(e);
                msg.stay.set(keep)
            }
        }
    });
}

/// A toast's text, whether it reports a failure, and whether it stays until clicked or replaced.
#[derive(Clone, Copy, Default)]
pub struct Msg {
    text: RwSignal<String>,
    bad: RwSignal<bool>,
    /// A word of care that is no failure: the strip is yellow.
    notice: RwSignal<bool>,
    stay: RwSignal<bool>,
    /// Shown big, green and centred: "Saved!", "Imported!", "Done. ..." (owner decision 2026-11-13).
    big: RwSignal<bool>,
    /// The error is the answer to an action: a good read leaves it.
    action: RwSignal<bool>,
}

impl Msg {
    pub fn ok(self, t: impl Into<String>) {
        self.big.set(false);
        self.bad.set(false);
        self.notice.set(false);
        self.stay.set(false);
        self.text.set(t.into())
    }
    /// Something to know that is no failure: it stays until clicked or replaced.
    pub fn note(self, t: impl Into<String>) {
        self.ok(t);
        self.notice.set(true);
        self.stay.set(true)
    }
    /// A finished save or fix: the big green toast.
    pub fn done(self, t: impl Into<String>) {
        self.ok(t);
        self.big.set(true)
    }
    /// A failure or a warning: it stays until clicked or replaced, so it can be read and acted on.
    pub fn err(self, e: impl Into<String>) {
        self.action.set(false);
        self.big.set(false);
        self.bad.set(true);
        self.notice.set(false);
        self.stay.set(true);
        self.text.set(e.into())
    }
    /// The server refused an action: [`Msg::err`] that the read after it does not take away. The next write does
    /// ([`write_starts`]).
    pub fn refused(self, e: impl Into<String>) {
        self.err(e);
        self.action.set(true);
        REFUSED.with_borrow_mut(|r| r.push(self));
    }
    pub fn clear(self) {
        self.text.set(String::new())
    }
    /// After a good read of a list: the error of an earlier read goes, but what an action just said stays to
    /// be read.
    pub fn clear_error(self) {
        if self.bad.try_get_untracked() == Some(true) && self.action.try_get_untracked() == Some(false) {
            self.clear()
        }
    }
    pub fn get(self) -> String {
        self.text.get()
    }
    /// Whether the page that owns this toast is gone; reading its signals would panic then.
    pub fn text_disposed(self) -> bool {
        self.text.is_disposed()
    }
}

thread_local! {
    /// The toasts that got a refusal since the last write.
    static REFUSED: RefCell<Vec<Msg>> = const { RefCell::new(vec![]) };
}

/// A request is about to go. When it changes something, the refusals of the writes before it go: after a good
/// answer they would read as its answer, and no page has to remember that.
fn write_starts(method: &str, path: &str) {
    // A question sent as a POST changes nothing, and the page sends some of them by itself.
    let asks = crate::inflight::asks(path) || path.ends_with("-preview") || path.ends_with("/batch");
    if method == "GET" || asks {
        return;
    }
    for m in REFUSED.take() {
        // Not when the toast says another thing by now, or its page is gone.
        if m.bad.try_get_untracked() == Some(true) && m.action.try_get_untracked() == Some(true) {
            m.clear();
        }
    }
}

/// Shows a failed read of a page's data: in its place while there is none yet, else as a toast above the data that stays.
pub fn read_failed<T: Send + Sync + 'static>(
    e: String,
    data: RwSignal<Option<T>>,
    failed: RwSignal<Option<String>>,
    msg: Msg,
) {
    match data.try_with_untracked(Option::is_none) {
        Some(true) => failed.set(Some(e)),
        Some(false) => msg.err(e),
        None => {}
    }
}

/// Takes away the error of a failed read after a good one. Only a set one is written: a write of None
/// over None still notifies, and the list that reads `failed` was then built again, with its open editor.
pub fn read_ok(failed: RwSignal<Option<String>>) {
    if failed.try_with_untracked(|f| f.is_some()) == Some(true) {
        failed.set(None);
    }
}

/// How long a short toast stays up before it closes itself; matches the `.life` strip in style.css.
const TOAST_LIFE: Duration = Duration::from_secs(3);

/// A longer text gets more time to read: [`TOAST_LIFE`] plus 50 ms per character past 60.
fn toast_life(text: &str) -> Duration {
    TOAST_LIFE + Duration::from_millis(50 * text.chars().count().saturating_sub(60) as u64)
}

/// Message that closes itself after [`TOAST_LIFE`] (or on click), with a strip along the bottom (red
/// for failures, yellow for a notice); keeps its last text while it fades out.
#[component]
pub fn Toast(msg: Msg) -> impl IntoView {
    let text = Memo::new(move |prev: Option<&String>| {
        let m = msg.get();
        if m.is_empty() {
            prev.cloned().unwrap_or_default()
        } else {
            m
        }
    });
    let saved = msg.big;
    // Counts messages, so the strip restarts on each one and stays drawn while the toast fades out.
    let life = Memo::new(move |n: Option<&u32>| {
        let n = n.copied().unwrap_or(0);
        if msg.get().is_empty() {
            n
        } else {
            n + 1
        }
    });
    // Each message restarts the timer; a plain cell (not StoredValue) since it may fire after unmount.
    let shown = std::rc::Rc::new(std::cell::Cell::new(0u32));
    Effect::new(move || {
        if msg.get().is_empty() {
            return;
        }
        shown.set(shown.get() + 1);
        let (mine, shown) = (shown.get(), shown.clone());
        let life = msg.text.with_untracked(|t| toast_life(t));
        // replay: none, it closes a message
        set_timeout(
            move || {
                if shown.get() == mine && msg.stay.try_get_untracked() == Some(false) {
                    msg.clear()
                }
            },
            life,
        );
    });
    view! { <Fade when=Signal::derive(move || !msg.get().is_empty())><p class="toast" class:bad=move || msg.bad.get() class:notice=move || msg.notice.get() class:saved=move || saved.get() role=move || if msg.bad.get() { "alert" } else { "status" } title=move || msg.stay.get().then_some("Click to close") on:click=move |_| msg.clear()>{move || saved.get().then(|| view! { <Pose pose=Brim::ThumbsUp /> })}{move || text.get()}{move || { life.track(); view! { <span class="life" class:stay=move || msg.stay.get() style=move || format!("animation-duration:{}ms", text.with(|t| toast_life(t).as_millis()))></span> } }}</p></Fade> }
}

/// Runs a save, recording the new version.
pub fn run_save(
    fut: impl std::future::Future<Output = Result<Value, String>> + 'static,
    version: RwSignal<i64>,
    msg: Msg,
    need: RwSignal<bool>,
) {
    run_change(fut, msg, need, move |v| {
        version.set(v["version"].as_i64().unwrap_or(0));
        // A rollback names the numbers it moved into their range.
        let clamped: Vec<&str> = v["clamped"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let moved = if clamped.is_empty() {
            String::new()
        } else {
            format!(" Moved into the allowed range: {}.", clamped.join(", "))
        };
        // A rollback to before an ownership change keeps what the change paused.
        let held: Vec<&str> = v["held"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let held = if held.is_empty() {
            String::new()
        } else {
            format!(" The version is from before the ownership change, so {}. Use Keep on Overview for those.", held.join(", "))
        };
        msg.done(format!("Saved!{moved}{held}"));
    });
}

fn focusables(root: &web_sys::Element) -> Vec<web_sys::HtmlElement> {
    use wasm_bindgen::JsCast;
    let Ok(l) = root.query_selector_all(
        "button:not([disabled]), input:not([disabled]), select, textarea, a[href]",
    ) else {
        return vec![];
    };
    (0..l.length())
        .filter_map(|i| l.item(i)?.dyn_into().ok())
        .collect()
}

/// Enter that is not confirming an IME composition (CJK input), which must never submit.
pub fn is_enter(e: &web_sys::KeyboardEvent) -> bool {
    e.key() == "Enter" && !e.is_composing() && e.key_code() != 229
}

/// Escape closes a dialog and Tab cycles inside it; `e` is the dialog's own keydown.
pub fn dialog_keys(e: &leptos::ev::KeyboardEvent, close: impl FnOnce()) {
    use wasm_bindgen::JsCast;
    if e.key() == "Escape" {
        return close();
    }
    if e.key() != "Tab" {
        return;
    }
    let Some(root) = e
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let list = focusables(&root);
    let (Some(first), Some(last)) = (list.first(), list.last()) else {
        return;
    };
    let active = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element());
    let on = |el: &web_sys::HtmlElement| active.as_ref().is_some_and(|a| a.is_same_node(Some(el)));
    let to = if e.shift_key() && on(first) {
        last
    } else if !e.shift_key() && on(last) {
        first
    } else {
        return;
    };
    e.prevent_default();
    let _ = to.focus();
}

/// Moves focus into a dialog once it is on the page.
pub fn focus_on_open(r: NodeRef<leptos::html::Div>) {
    Effect::new(move || {
        if let Some(d) = r.get() {
            if let Some(f) = focusables(&d).first() {
                let _ = f.focus();
            }
        }
    });
}

/// The one dialog frame: the dimmed page, `role="dialog"`, focus moves in when it opens, Escape closes it and Tab stays
/// inside. The card goes inside.
#[component]
pub fn Modal(
    #[prop(into)] label: Signal<String>,
    #[prop(into)] close: Callback<()>,
    children: Children,
) -> impl IntoView {
    let r = NodeRef::<leptos::html::Div>::new();
    focus_on_open(r);
    view! { <div class="modal" node_ref=r role="dialog" aria-modal="true" aria-label=move || label.get() on:keydown=move |e| dialog_keys(&e, move || close.run(()))>{children()}</div> }
}

/// The server's per-page access (`full`, `read` or `hidden`) and the bot commands the user lacks,
/// for the last server opened. Only a hint: the API and the bot check every call.
#[derive(Clone, Copy)]
pub struct Access {
    pub pages: RwSignal<Value>,
    /// Bumped after a permit save so the access is fetched again.
    pub tick: RwSignal<u32>,
}

/// Why no page of a server opens, from its access answer: the answer failed, Brim is not in the server
/// yet (just invited), or Brim did not come.
pub fn blocked(a: &Value) -> Option<&'static str> {
    ["failed", "waiting", "gone"].into_iter().find(|k| a[*k] == true)
}

impl Access {
    /// Unknown pages and a not yet loaded answer count as `full`; the server still refuses. A user with
    /// no level on this server sees no page. A failed answer
    /// (`failed`) hides every page and button until a retry loads it.
    pub fn of(&self, page: &str) -> String {
        self.pages.with(|p| {
            if p["level"] == "none" || p["failed"] == true {
                "hidden"
            } else {
                p["pages"][page.split('/').next().unwrap_or(page)]
                    .as_str()
                    .unwrap_or("full")
            }
            .to_string()
        })
    }
    /// For a page this user may only read: who may change it ("Trusted Admins and up"), from the
    /// server's `needs` (`access::need`, the same rule that greys the page).
    pub fn need(&self, page: &str) -> Option<&'static str> {
        let key = page.split('/').next().unwrap_or(page);
        self.pages
            .with(|p| p["needs"][key].as_str().map(level_name))
    }
    /// For a protection section this user may only turn on: who may turn it off or make it weaker,
    /// from the server's `weaker` (`access::weaker`, the bar the save checks).
    pub fn weaker(&self, section: &str) -> Option<&'static str> {
        self.pages
            .with(|p| p["weaker"][section].as_str().map(level_name))
    }
    /// "Only Trusted Admins and up can change this.", for a greyed link, tab, switch or note.
    pub fn only(&self, page: &str) -> Option<String> {
        self.need(page).map(|w| format!("Only {w} can change this."))
    }
    /// The user's level as a rank (viewer 1 .. owner 4) for buttons on pages everyone may open.
    /// Unknown counts as owner; the server still refuses.
    pub fn rank(&self) -> u8 {
        self.pages.with(|p| match p["level"].as_str() {
            Some("none") => 0,
            _ if p["failed"] == true => 0,
            Some("viewer") => 1,
            Some("editor") => 2,
            Some("admin") => 3,
            _ => 4,
        })
    }
}

/// Who a level is, as a greyed control names it. `level` is the server's level name or a rank
/// ("editor" or 2, "admin" or 3, "owner" or 4).
pub fn level_name(level: &str) -> &'static str {
    match level {
        "editor" | "2" => "staff with the Dashboard Edit permit and up",
        "admin" | "3" => "Trusted Admins and up",
        _ => "the Owner and Extra Owners",
    }
}

/// Copies text and says whether the browser allowed it; it refuses without focus or permission.
pub async fn copy_text(text: &str) -> bool {
    let Some(w) = web_sys::window() else {
        return false;
    };
    wasm_bindgen_futures::JsFuture::from(w.navigator().clipboard().write_text(text))
        .await
        .is_ok()
}

/// The label of a Copy button: before, after a copy, after a refused copy.
pub fn copy_label(state: Option<bool>) -> &'static str {
    match state {
        None => "Copy",
        Some(true) => "Copied!",
        Some(false) => "Copy failed, select and copy by hand",
    }
}

/// Whether text or a control of the page sits under the window point (x, y), seen from `skip` (the info icon itself does not count).
fn text_at(x: f64, y: f64, skip: &web_sys::Element) -> bool {
    use wasm_bindgen::JsCast;
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return false };
    let Some(el) = doc.element_from_point(x as f32, y as f32) else { return false };
    if skip.contains(Some(&el)) {
        return false;
    }
    if el.closest("button,input,select,textarea,a,svg,img,canvas,code,.chip,.tip,.sw").ok().flatten().is_some() {
        return true;
    }
    let kids = el.child_nodes();
    (0..kids.length()).filter_map(|i| kids.item(i)).filter(|n| n.node_type() == web_sys::Node::TEXT_NODE && n.text_content().is_some_and(|s| !s.trim().is_empty())).any(|n| {
        let Ok(r) = doc.create_range() else { return false };
        let _ = r.select_node_contents(&n);
        let Some(list) = r.get_client_rects() else { return false };
        (0..list.length()).filter_map(|i| list.get(i)).filter_map(|d| d.dyn_into::<web_sys::DomRect>().ok()).any(|d| x >= d.left() && x <= d.right() && y >= d.top() && y <= d.bottom())
    })
}

/// Places the hover card (`.bubble`) of the hovered or focused element, the one rule for every info icon:
/// beside it on the same line (right, else left) when that space holds no text or control; else centred
/// over it (below it inside a settings row, so it never covers its own label), below it when the header would cover it. It always stays inside the page area (or the dialog
/// card), never under the sidebar or past the screen.
pub fn place_bubble(e: &web_sys::Event) {
    use wasm_bindgen::JsCast;
    let Some(t) = e
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let Some(b) = t
        .query_selector(".bubble")
        .ok()
        .flatten()
        .and_then(|b| b.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    // The slide of the card is off while it is read (it would show the place the slide starts from).
    // It goes off before the old place is cleared: a tap sends mouseenter and focus at once, and the
    // second call read the card in the middle of the slide that the first call started.
    let _ = b.style().set_property("transition", "opacity var(--dur) var(--ease)");
    for c in ["below", "right", "left"] {
        let _ = t.class_list().remove_1(c);
    }
    let _ = b.style().set_property("--dx", "0px");
    let r = b.get_bounding_client_rect();
    let win = web_sys::window();
    let w = win.as_ref().and_then(|w| w.inner_width().ok()).and_then(|x| x.as_f64()).unwrap_or(r.right());
    let vh = win.as_ref().and_then(|w| w.inner_height().ok()).and_then(|x| x.as_f64()).unwrap_or(f64::MAX);
    // Inside a dialog card (which scrolls, so it clips) the card is the edge; else the page area.
    let card = t.closest(".modal .card").ok().flatten();
    let (lo, hi) = card
        .clone()
        .or_else(|| t.closest("main").ok().flatten())
        .map_or((0.0, w), |m| {
            let m = m.get_bounding_client_rect();
            (m.left(), m.right().min(w))
        });
    let top = card.map_or(88.0, |c| c.get_bounding_client_rect().top());
    // Beside the icon (the card is wider there, so its text takes fewer lines): put the class on, read
    // where the card really stands and count the probe points over text. A side is kept when no text
    // is under the middle of the card (the first and last probe rows may touch a neighbour line); else the card goes above.
    let mut placed = false;
    // Inside a settings row the card never goes beside the icon: that is the row's own label and switch.
    let in_row = t.closest(".row").ok().flatten().is_some();
    for side in if in_row { &[][..] } else { &["right", "left"][..] } {
        let side = *side;
        let _ = t.class_list().add_1(side);
        let c = b.get_bounding_client_rect();
        let (x0, y0, bw, bh) = (c.left(), c.top(), c.width(), c.height());
        placed = x0 >= lo && x0 + bw <= hi && y0 >= top && y0 + bh <= vh
            && (0..4).all(|c| (1..4).all(|k| !text_at(x0 + bw * (c as f64 + 0.5) / 4.0, y0 + 2.0 + (bh - 4.0) * k as f64 / 4.0, &t)));
        if placed {
            break;
        }
        let _ = t.class_list().remove_1(side);
    }
    let _ = b.style().remove_property("transition");
    if placed {
        return;
    }
    let dx = if r.left() < lo + 8.0 {
        lo + 8.0 - r.left()
    } else if r.right() > hi - 8.0 {
        hi - 8.0 - r.right()
    } else {
        0.0
    };
    let _ = b
        .style()
        .set_property("--dx", &format!("{}px", dx / screen_zoom()));
    // Above or below: the side with less text under the card (above when equal, below when the header covers above).
    let i = t.get_bounding_client_rect();
    let gap = 12.0 * screen_zoom();
    let covered = |y0: f64| {
        (0..4).flat_map(|c| (0..4).map(move |k| (c, k))).filter(|&(c, k)| text_at(r.left() + dx + r.width() * (c as f64 + 0.5) / 4.0, y0 + r.height() * (k as f64 + 0.5) / 4.0, &t)).count()
    };
    let above = i.top() - gap - r.height();
    let below = i.bottom() + gap;
    // Inside a settings row the card goes below: above it would sit on the row's own label.
    if above < top || (below + r.height() <= vh && (in_row || covered(below) < covered(above))) {
        let _ = t.class_list().add_1("below");
    }
}

/// Info icon (or another `icon`) with a hover card (also on keyboard focus and tap) that explains a setting in plain words.
#[component]
pub fn Tip(
    #[prop(into)] text: Signal<String>,
    #[prop(default = "info")] icon: &'static str,
) -> impl IntoView {
    let place = |e: &web_sys::Event| place_bubble(e);
    view! { <span class="tip" tabindex="0" role="note" aria-label=text on:mouseenter=move |e| place(&e) on:focus=move |e| place(&e)>{crate::icons::icon(icon)}<span class="bubble" aria-hidden="true">{text}</span></span> }
}

/// A label with its info icon tied to the last word, so the icon never wraps alone onto its own line.
pub fn tied(label: String, tip: Option<impl IntoView + 'static>) -> impl IntoView {
    let (head, last) = match label.rsplit_once(' ') {
        Some((h, l)) => (format!("{h} "), l.to_string()),
        None => (String::new(), label),
    };
    view! { {head}<span class="lw">{last}{tip}</span> }
}

/// Made-up words the [`Working`] animation shows (the owner's fun-words.md).
const FUN_WORDS: [&str; 32] = [
    "Flibbertigibbeting",
    "Hyperspacing",
    "Hocus-pocusing",
    "Topsy-turvying",
    "Gobbledygooking",
    "Jiggery-pokerying",
    "Mumbo-jumboing",
    "Abracadabraing",
    "Jamboreeing",
    "Fandangoing",
    "Helter-skeltering",
    "Hokey-pokeying",
    "Hurly-burlying",
    "Whatchamacalliting",
    "Lollapaloozing",
    "Balderdashing",
    "Malarkeying",
    "Hullaballooing",
    "Shindigging",
    "Hootenannying",
    "Sock-hopping",
    "Shenaniganing",
    "Tomfoolering",
    "Razzmatazzing",
    "Higgledy-piggledying",
    "Hanky-pankying",
    "Skullduggering",
    "Snollygostering",
    "Brouhahaing",
    "Kerfuffling",
    "Rigmaroling",
    "Willy-nillying",
];

/// Page state kept in the address after "?" (`#/<server>/cases?q=ann&kind=ban`), so a reload or a shared link
/// opens the same filter or tab. Read when the page opens; written without a page change or history entry.
fn url_pairs() -> Vec<(String, String)> {
    let h = web_sys::window().and_then(|w| w.location().hash().ok()).unwrap_or_default();
    let Some((_, q)) = h.split_once('?') else { return Vec::new() };
    let dec = |t: &str| js_sys::decode_uri_component(t).ok().and_then(|s| s.as_string()).unwrap_or_default();
    q.split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (dec(k), dec(v)))
        .collect()
}

fn url_put(key: &str, val: &str) {
    let Some(w) = web_sys::window() else { return };
    let h = w.location().hash().unwrap_or_default();
    let (base, _) = h.split_once('?').unwrap_or((h.as_str(), ""));
    let mut pairs = url_pairs();
    pairs.retain(|(k, _)| k != key);
    if !val.is_empty() {
        pairs.push((key.to_string(), val.to_string()));
    }
    let enc = |t: &str| String::from(js_sys::encode_uri_component(t));
    let q = pairs.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&");
    let url = if q.is_empty() { base.to_string() } else { format!("{base}?{q}") };
    let _ = w.history().and_then(|hs| hs.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url)));
}

/// A text signal (a search box, a filter) that starts from the address and writes back to it. The default is not written.
pub fn url_text(key: &'static str, default: &str) -> RwSignal<String> {
    let start = url_pairs().into_iter().find(|(k, _)| k == key).map_or_else(|| default.to_string(), |(_, v)| v);
    let sig = RwSignal::new(start);
    let default = default.to_string();
    Effect::new(move |_| {
        let v = sig.get();
        url_put(key, if v == default { "" } else { &v });
    });
    sig
}

/// The open tab of a page, kept in the address; only keys in `allowed` count.
pub fn url_tab(key: &'static str, allowed: &[&'static str], default: &'static str) -> RwSignal<&'static str> {
    let start = url_pairs()
        .into_iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| allowed.iter().copied().find(|a| *a == v))
        .unwrap_or(default);
    let sig = RwSignal::new(start);
    Effect::new(move |_| {
        let v = sig.get();
        url_put(key, if v == default { "" } else { v });
    });
    sig
}

/// A button's text that turns into the working sign while its action runs (the one loading sign).
pub fn busy_label(
    busy: impl Fn() -> bool + Send + Sync + 'static,
    label: &'static str,
) -> impl IntoView {
    move || {
        if busy() {
            view! { <Working /> }.into_any()
        } else {
            label.into_any()
        }
    }
}

/// Sets `busy` now and clears it when `fut` answers (ok, refusal or 2FA prompt): pass the result to
/// [`run_act`] and show `disabled=busy` with [`busy_label`], so a slow request cannot be sent twice.
pub fn guard<T>(
    busy: RwSignal<bool>,
    fut: impl std::future::Future<Output = T>,
) -> impl std::future::Future<Output = T> {
    busy.set(true);
    async move {
        let r = fut.await;
        busy.try_set(false);
        r
    }
}

/// For a read that can start again with another address (a page, a filter, an item): only the newest answer counts.
/// Two reads of the same address need nothing, [`api`] does that.
#[derive(Clone, Copy)]
pub struct Newest(StoredValue<u32>);

impl Newest {
    pub fn new() -> Self {
        Newest(StoredValue::new(0))
    }
    /// A read starts. After each await ask the result: false when a newer read started or the page is gone.
    pub fn start(self) -> impl Fn() -> bool + Copy + Send + Sync + 'static {
        self.drop_older();
        let mine = self.0.try_get_value();
        move || mine.is_some() && self.0.try_get_value() == mine
    }
    /// The answers on their way count no more: what they were asked for is closed.
    pub fn drop_older(self) {
        self.0.try_update_value(|n| *n += 1);
    }
}

/// Starts `fut` at once and gives its result when awaited: for requests that do not need each other.
pub(crate) fn start<T: 'static>(
    fut: impl std::future::Future<Output = T> + 'static,
) -> impl std::future::Future<Output = T> {
    let out = std::rc::Rc::new(std::cell::Cell::new(None));
    let set = out.clone();
    let done = wasm_bindgen_futures::future_to_promise(async move {
        set.set(Some(fut.await));
        Ok(wasm_bindgen::JsValue::UNDEFINED)
    });
    async move {
        let _ = wasm_bindgen_futures::JsFuture::from(done).await;
        out.take().expect("set before the promise ends")
    }
}

/// "Working" animation: four dots in the logo colours that swap corners, and a fun word that
/// changes every 4 s (2 s changed too fast, owner decision 2026-11-18).
#[component]
pub fn Working() -> impl IntoView {
    let pick =
        || FUN_WORDS[(js_sys::Math::random() * FUN_WORDS.len() as f64) as usize % FUN_WORDS.len()];
    let word = RwSignal::new(pick());
    // A plain interval: setting a disposed signal does nothing, and the handle stops it on unmount.
    // replay: none, the word of the loading sign
    if let Ok(h) = set_interval_with_handle(move || word.set(pick()), Duration::from_secs(4)) {
        on_cleanup(move || h.clear());
    }
    view! { <span class="working"><span class="dots" aria-hidden="true"><i></i><i></i><i></i><i></i></span><span class="word">{move || format!("{}...", word.get())}</span></span> }
}

thread_local! {
    static LIMITS: ArcRwSignal<Value> = {
        let s = ArcRwSignal::new(Value::Null);
        #[cfg(target_arch = "wasm32")]
        {
            let s = s.clone();
            leptos::task::spawn_local(async move {
                // A failure sets "no limits" (not null), so a page that waits for them does not wait forever.
                s.set(api_quiet("GET", "/api/limits", None).await.unwrap_or_else(|_| serde_json::json!({})))
            });
        }
        s
    };
}

/// The list limits have loaded (and start to load on the first call). A server page waits for them, so a counter
/// ("3" and then "3 / 10") does not grow after the page shows.
pub fn limits_loaded() -> bool {
    LIMITS.with(|s| s.with(|v| !v.is_null()))
}

/// A "+" list's limit from the server (`/api/limits`): None until it has loaded.
pub fn limit(key: &str) -> Option<usize> {
    LIMITS.with(|s| s.with(|v| v[key].as_u64().map(|n| n as usize)))
}

/// Room for one more item. True while the limit loads: the server still refuses past it.
pub fn room(n: usize, key: &str) -> bool {
    limit(key).is_none_or(|max| n < max)
}

/// The list counter shown next to its "+": "3 / 10", or "3" while the limit loads.
#[component]
pub fn Count(#[prop(into)] n: Signal<usize>, key: &'static str) -> impl IntoView {
    view! { <span class="count">{move || match limit(key) { Some(max) => format!("{} / {max}", n.get()), None => n.get().to_string() }}</span> }
}

/// The one add button (design rule "Add button"): a green pill with a circle plus and a text naming the thing
/// ("Add new permit"). `class` only places it (e.g. `addf` in the message preview). Events and `attr:`
/// attributes on it (`on:click`, `attr:disabled`, `attr:aria-label`) go to the button. CI fails on a button
/// whose text starts with "+" outside this component (tools/ui-sizes.mjs).
#[component]
pub fn AddButton(label: &'static str, #[prop(optional)] class: &'static str) -> impl IntoView {
    view! { <button class=format!("add {class}")><span class="plus" aria-hidden="true">"+"</span>{label}</button> }
}

/// The one "back to the list" button of a screen inside a page (a crumb cannot name it: it has no address).
#[component]
pub fn Back(#[prop(into)] label: String, #[prop(into)] on_back: Callback<()>) -> impl IntoView {
    view! { <button class="ghost back" on:click=move |_| on_back.run(())>{crate::icons::icon("arrow_left")}{label}</button> }
}

/// The one arrow of a part that folds open and shut (design system, "Fold arrow"): down when closed, up when open, turning
/// with the shared ease (it follows the Motion setting). Inside a summary it follows its details element by itself; a
/// button that folds a part gives `open`. An arrow to the right is only for a row that opens a page.
#[component]
pub fn FoldArrow(#[prop(optional, into)] open: Option<Signal<bool>>) -> impl IntoView {
    view! { <span class="fold" class:open=move || open.is_some_and(|o| o.get()) aria-hidden="true">{crate::icons::icon("dropdown")}</span> }
}

/// The row that opens and closes a group (Default messages areas, saved message categories): a card row with
/// an optional icon and line, the count and the arrow. Other attributes (`on:keydown`, `attr:...`) go to the button.
#[component]
pub fn HubRow(
    #[prop(into)] label: String,
    n: usize,
    #[prop(into)] open: Signal<bool>,
    #[prop(into)] flip: Callback<()>,
    #[prop(optional)] line: Option<&'static str>,
    #[prop(optional)] ico: Option<&'static str>,
) -> impl IntoView {
    view! { <button class="card hub" class:sub=ico.is_none() class:on=open aria-expanded=move || open.get().to_string() on:click=move |_| flip.run(())>
        {ico.map(|i| view! { <span class="ico">{crate::icons::icon(i)}</span> })}
        <span class="txt"><b>{label}</b>{line.map(|l| view! { <span class="muted">{l}</span> })}</span>
        <span class="chip">{n.to_string()}</span>
        <FoldArrow open />
    </button> }
}

/// What a drag keeps while a row is held: the pointer's start (y and page scroll), the rows of the list as they stood
/// then, which of them is held (`d`, with `u` rows after it that move along) and what the others do now.
struct Run {
    y0: i32,
    s0: f64,
    els: Vec<web_sys::HtmlElement>,
    geo: Vec<Geo>,
    d: usize,
    u: usize,
    pitch: f64,
    plan: Option<Plan>,
    lifted: bool,
    /// How far (px) the pointer must move before the row lifts, so a click on a row that holds buttons still clicks.
    slop: i32,
    /// The drop line (one element on the page) and the number of the plan it shows.
    line: Option<web_sys::HtmlElement>,
    gen: std::rc::Rc<std::cell::Cell<u32>>,
}

/// How long rows make room, the held row glides in and rows settle (ms). Eased out hard (`--quint`) so it starts fast and lands softly.
const DRAG_MS: u32 = 220;

/// The drag of a sortable row (design rule "Sortable list"): the row follows the pointer, lifted above the others,
/// the rows between it and its place move aside in 150 ms, an orange outline shows where it lands, and on release it
/// glides into that place before the order changes. One `Sorter` serves the rows of a page; only one is held at a
/// time. A row is an element with `data-i` (its key); a root with `data-sort` makes the rows of nested lists
/// count as one list, a row with `data-b="n"` carries the next `n` rows along, `data-nodrop` is never a place.
#[derive(Clone, Copy)]
pub struct Sorter {
    st: StoredValue<Option<Run>, LocalStorage>,
    last_y: StoredValue<i32, LocalStorage>,
    scrolling: StoredValue<bool, LocalStorage>,
    drop: Callback<Landing>,
}

impl Sorter {
    pub fn new(drop: Callback<Landing>) -> Self {
        Self {
            st: StoredValue::new_local(None),
            last_y: StoredValue::new_local(0),
            scrolling: StoredValue::new_local(false),
            drop,
        }
    }

    /// The pointer went down on `row`; it lifts after the pointer moved `slop` px.
    pub fn down(&self, e: &web_sys::PointerEvent, row: &web_sys::HtmlElement, slop: i32) {
        use wasm_bindgen::JsCast;
        let (root, sel) = match row.closest("[data-sort]").ok().flatten() {
            Some(r) => (Some(r), "[data-i]"),
            None => (row.parent_element(), ":scope > [data-i]"),
        };
        let Some(list) = root.and_then(|r| r.query_selector_all(sel).ok()) else {
            return;
        };
        let (scroll, mut els, mut geo, mut parents) = (
            window().scroll_y().unwrap_or(0.0),
            Vec::new(),
            Vec::new(),
            Vec::<web_sys::Element>::new(),
        );
        for n in 0..list.length() {
            let Some(el) = list
                .item(n)
                .and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok())
            else {
                continue;
            };
            let Some(k) = el.get_attribute("data-i").and_then(|v| v.parse().ok()) else {
                continue;
            };
            let r = el.get_bounding_client_rect();
            let parent = el.parent_element();
            let parent = parents
                .iter()
                .position(|p| Some(p) == parent.as_ref())
                .unwrap_or_else(|| {
                    parents.extend(parent);
                    parents.len() - 1
                });
            geo.push(Geo {
                k,
                top: r.top() + scroll,
                h: r.height(),
                block: el.get_attribute("data-b").and_then(|v| v.parse().ok()),
                fixed: el.has_attribute("data-nodrop"),
                parent,
            });
            els.push(el);
        }
        let Some(d) = els.iter().position(|x| x == row) else {
            return;
        };
        let u = match geo[d].block {
            Some(b) => b.min(els.len() - 1 - d),
            None => 0,
        };
        // The room the row leaves: its height (with the rows it carries) and the gap after it, or before it if it is last.
        let (first, last) = (
            row.get_bounding_client_rect(),
            els[d + u].get_bounding_client_rect(),
        );
        let gap = els[d + u]
            .next_element_sibling()
            .map(|s| s.get_bounding_client_rect().top() - last.bottom())
            .or_else(|| {
                row.previous_element_sibling()
                    .map(|s| first.top() - s.get_bounding_client_rect().bottom())
            })
            .unwrap_or(0.0)
            .max(0.0);
        let pitch = last.bottom() - first.top() + gap;
        self.st.set_value(Some(Run {
            y0: e.client_y(),
            s0: scroll,
            els,
            geo,
            d,
            u,
            pitch,
            plan: None,
            lifted: false,
            slop,
            line: None,
            gen: Default::default(),
        }));
        self.scrolling.set_value(false);
        if slop == 0 {
            self.capture(e);
        }
    }

    fn capture(&self, e: &web_sys::PointerEvent) {
        use wasm_bindgen::JsCast;
        if let Some(t) = e
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        {
            let _ = t.set_pointer_capture(e.pointer_id());
        }
    }

    pub fn moved(&self, e: &web_sys::PointerEvent) {
        let Some((y0, lifted, slop)) = self
            .st
            .with_value(|r| r.as_ref().map(|r| (r.y0, r.lifted, r.slop)))
        else {
            return;
        };
        if !lifted && (e.client_y() - y0).abs() < slop {
            return;
        }
        if !lifted {
            // The row lifts where the pointer is now, so it does not jump by the slop.
            self.st.update_value(|r| {
                if let Some(r) = r {
                    r.y0 = e.client_y();
                    r.s0 = window().scroll_y().unwrap_or(0.0)
                }
            });
            if slop > 0 {
                self.capture(e);
            }
        }
        self.last_y.set_value(e.client_y());
        self.apply(e.client_y());
        // Near the top or bottom edge the page scrolls while the row is held.
        if !self.scrolling.get_value() {
            self.scrolling.set_value(true);
            self.autoscroll();
        }
    }

    /// The row follows the pointer at height `y`; the rows between it and its place move aside.
    fn apply(&self, y: i32) {
        self.st.update_value(|run| {
            let Some(r) = run else { return };
            r.lifted = true;
            let (top, h) = (
                r.geo[r.d].top,
                r.geo[r.d + r.u].top + r.geo[r.d + r.u].h - r.geo[r.d].top,
            );
            let dy = f64::from(y - r.y0) + window().scroll_y().unwrap_or(0.0) - r.s0;
            // The row stays inside its list: past the ends it would make the page longer and the scroll would not stop.
            let first = r.geo.iter().map(|g| g.top).fold(f64::MAX, f64::min);
            let end = r.geo.iter().map(|g| g.top + g.h).fold(f64::MIN, f64::max);
            let dy = dy.clamp(first - top, (end - top - h).max(first - top));
            for el in &r.els[r.d..=r.d + r.u] {
                let s = el.style();
                let _ = s.set_property("translate", &px(dy));
                let _ = s.set_property("pointer-events", "none");
                let _ = s.set_property("position", "relative");
                let _ = s.set_property("z-index", "5");
            }
            let _ = r.els[r.d].class_list().add_1("moving");
            // The place is read from the positions at the start, not from what is under the pointer, because the rows that make room move.
            let Some(p) = plan(&r.geo, r.d, r.pitch, top + dy + h / 2.0) else {
                return;
            };
            if r.plan
                .as_ref()
                .is_some_and(|o| o.landing == p.landing && o.stay == p.stay)
            {
                return;
            }
            // The outline fades out where it is, then fades in at the place the row will land (in the room the other rows
            // made). It is one element on the page, so it never moves with a row.
            let n = r.gen.get() + 1;
            r.gen.set(n);
            let line = r.line.get_or_insert_with(|| {
                let el = document()
                    .create_element("div")
                    .ok()
                    .and_then(|e| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(e).ok())
                    .expect("div");
                el.set_class_name("droplin");
                if let Some(b) = document().body() {
                    let _ = b.append_child(&el);
                }
                el
            });
            let _ = line.class_list().remove_1("on");
            if !p.stay {
                // The outline has the size and width of the held row, where it will land.
                let rect = r.els[r.d].get_bounding_client_rect();
                let (x, w) = (
                    rect.left() + window().scroll_x().unwrap_or(0.0),
                    rect.width(),
                );
                let (y, oh) = (p.top, h);
                let (line, gen) = (line.clone(), r.gen.clone());
                set_timeout(
                    move || {
                        if gen.get() == n {
                            let s = line.style();
                            let _ = s.set_property("left", &format!("{x}px"));
                            let _ = s.set_property("width", &format!("{w}px"));
                            let _ = s.set_property("top", &format!("{y}px"));
                            let _ = s.set_property("height", &format!("{oh}px"));
                            let _ = line.class_list().add_1("on");
                        }
                    },
                    Duration::from_millis(100),
                );
            }
            for (i, el) in r
                .els
                .iter()
                .enumerate()
                .filter(|(i, _)| *i < r.d || *i > r.d + r.u)
            {
                let _ = el
                    .style()
                    .set_property("transition", &format!("translate {DRAG_MS}ms var(--quint)"));
                let _ = el.style().set_property("will-change", "translate");
                let _ = el.style().set_property("translate", &px(p.shift[i]));
            }
            r.plan = Some(p);
        });
    }

    /// While a row is held the page scrolls when the pointer is within 64 px of the top or bottom edge, faster the
    /// closer it is. It stops when the drag ends.
    fn autoscroll(&self) {
        let me = *self;
        request_animation_frame(move || {
            if me.scrolling.is_disposed() {
                return;
            }
            let y = f64::from(me.last_y.get_value());
            let h = window()
                .inner_height()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let depth = if y < 64.0 {
                (64.0 - y) / 64.0
            } else if y > h - 64.0 {
                -(y - (h - 64.0)) / 64.0
            } else {
                0.0
            };
            if me.st.with_value(Option::is_none) || depth == 0.0 {
                me.scrolling.set_value(false);
                return;
            }
            window()
                .scroll_by_with_x_and_y(0.0, -(2.0 + 14.0 * depth.abs().min(1.0)) * depth.signum());
            me.apply(me.last_y.get_value());
            me.autoscroll();
        });
    }

    fn reset(run: &Run) {
        if let Some(l) = &run.line {
            l.remove();
        }
        for el in &run.els {
            for k in [
                "translate",
                "pointer-events",
                "position",
                "z-index",
                "transition",
                "will-change",
            ] {
                let _ = el.style().remove_property(k);
            }
            let _ = el.class_list().remove_1("moving");
        }
    }

    /// Let go: the row glides to the place that was made room for, then the order changes (no jump).
    pub fn up(&self) {
        let Some(run) = self.st.try_update_value(Option::take).flatten() else {
            return;
        };
        if !run.lifted {
            return;
        }
        let moved = run.plan.as_ref().filter(|p| !p.stay).cloned();
        let slot = moved.as_ref().map_or(0.0, |p| p.top - run.geo[run.d].top);
        for el in &run.els[run.d..=run.d + run.u] {
            // It glides into its place and shrinks to its size in the same 150 ms.
            let _ = el.style().set_property(
                "transition",
                &format!("translate {DRAG_MS}ms var(--quint), scale {DRAG_MS}ms var(--quint), box-shadow {DRAG_MS}ms var(--quint)"),
            );
            let _ = el.style().set_property("translate", &px(slot));
        }
        let _ = run.els[run.d].class_list().remove_1("moving");
        // The line fades out while the row glides in.
        run.gen.set(run.gen.get() + 1);
        if let Some(l) = &run.line {
            let _ = l.class_list().remove_1("on");
        }
        let drop = self.drop;
        // replay: none, the end of a drag
        set_timeout(
            move || {
                // Rows with `data-key` glide from where they stand to where the new page puts them, so a
                // layout that differs a little from the plan (an empty list's hint goes) does not jump.
                let scroll = window().scroll_y().unwrap_or(0.0);
                let seen: Vec<(String, f64)> = run
                    .els
                    .iter()
                    .filter_map(|el| {
                        Some((
                            el.get_attribute("data-key")?,
                            el.get_bounding_client_rect().top() + scroll,
                        ))
                    })
                    .collect();
                // The rows stay as they are until the page draws the new order (it may wait for the
                // server), so nothing snaps back in between.
                match moved {
                    Some(p) => {
                        // For a moment the new rows take their look at once (a selected row must not fade in again).
                        if let Some(b) = document().body() {
                            let _ = b.class_list().add_1("dropped");
                            set_timeout(
                                move || {
                                    let _ = b.class_list().remove_1("dropped");
                                },
                                Duration::from_millis(500),
                            );
                        }
                        drop.run(p.landing);
                        hold(run, seen);
                    }
                    None => Self::reset(&run),
                }
            },
            Duration::from_millis(u64::from(DRAG_MS)),
        );
    }

    pub fn cancel(&self) {
        if let Some(run) = self.st.try_update_value(Option::take).flatten() {
            Self::reset(&run);
        }
    }
}

/// Waits (up to about 0.8 s) for the page to draw the new order, and settles the rows in the same task, before
/// anything is painted; if the page never does, the rows go back to their own places.
fn hold(run: Run, seen: Vec<(String, f64)>) {
    use wasm_bindgen::{closure::Closure, JsCast};
    let run = std::rc::Rc::new(run);
    let seen = std::rc::Rc::new(seen);
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let (r2, s2, d2) = (run.clone(), seen.clone(), done.clone());
    let cb = Closure::<dyn FnMut(js_sys::Array, web_sys::MutationObserver)>::new(
        move |_: js_sys::Array, obs: web_sys::MutationObserver| {
            obs.disconnect();
            if !d2.replace(true) {
                Sorter::reset(&r2);
                settle(&s2);
            }
        },
    );
    let Ok(obs) = web_sys::MutationObserver::new(cb.as_ref().unchecked_ref()) else {
        return Sorter::reset(&run);
    };
    cb.forget();
    let Some(body) = document().body() else {
        return Sorter::reset(&run);
    };
    let opts = web_sys::MutationObserverInit::new();
    opts.set_child_list(true);
    opts.set_subtree(true);
    let _ = obs.observe_with_options(&body, &opts);
    set_timeout(
        move || {
            obs.disconnect();
            if !done.replace(true) {
                Sorter::reset(&run);
            }
        },
        Duration::from_millis(800),
    );
}

/// Moves each row of `seen` (key, top before) from its old place to its new one in 150 ms.
fn settle(seen: &[(String, f64)]) {
    use wasm_bindgen::JsCast;
    let mut moved = Vec::new();
    for (key, was) in seen {
        let Some(el) = document()
            .query_selector(&format!("[data-key=\"{key}\"]"))
            .ok()
            .flatten()
            .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
        else {
            continue;
        };
        let by = was - (el.get_bounding_client_rect().top() + window().scroll_y().unwrap_or(0.0));
        if by.abs() > 0.5 {
            let _ = el.style().set_property("translate", &px(by));
            moved.push(el);
        }
    }
    if moved.is_empty() {
        return;
    }
    request_animation_frame(move || {
        for el in moved {
            let _ = el
                .style()
                .set_property("transition", &format!("translate {DRAG_MS}ms var(--quint)"));
            let _ = el.style().set_property("translate", "0 0");
            set_timeout(
                move || {
                    let _ = el.style().remove_property("translate");
                    let _ = el.style().remove_property("transition");
                },
                Duration::from_millis(170),
            );
        }
    });
}

fn px(dy: f64) -> String {
    format!("0 calc({dy}px / var(--z))")
}

/// The three grey lines on a sortable row. Mouse, finger and pen drag from these lines (see `Sorter`). A row is the
/// `[data-i]` ancestor of the lines.
#[component]
pub fn Grip(sorter: Sorter) -> impl IntoView {
    use wasm_bindgen::JsCast;
    view! { <span class="grip touch-grip" aria-hidden="true" title="Drag to move"
    // No native drag from the lines: the row is moved by the pointer events below.
    on:mousedown=|e| e.prevent_default()
    on:pointerdown=move |e| {
        if e.pointer_type() == "mouse" && e.button() != 0 { return }
        e.prevent_default();
        let row = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()).and_then(|g| g.closest("[data-i]").ok().flatten()).and_then(|r| r.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(row) = row { sorter.down(&e, &row, 0) }
    }
    on:pointermove=move |e| sorter.moved(&e)
    on:pointerup=move |_| sorter.up()
    on:pointercancel=move |_| sorter.cancel()>
    {crate::icons::icon("menu")}</span> }
}

/// Which column each card goes to (design rule "Cards grid"). First each card, in list order, goes to the column that
/// is shortest so far (ties: the left one), so the most used cards stand on top. Then, while moving one card to
/// another column or swapping two cards between columns makes the tallest column shorter, that is done; the first
/// card of each column (the first cards of the list) stays. The page is
/// as short as these steps can make it; inside a column the cards keep the list order. `heights` include the gap
/// under each card.
pub fn place(heights: &[f64], cols: usize) -> Vec<usize> {
    let n = cols.max(1);
    let mut sums = vec![0.0; n];
    let mut at: Vec<usize> = heights
        .iter()
        .map(|h| {
            let c = (0..n).fold(0, |b, i| if sums[i] < sums[b] - 0.5 { i } else { b });
            sums[c] += h;
            c
        })
        .collect();
    let top = |s: &[f64]| s.iter().cloned().fold(0.0, f64::max);
    // Each step makes the tallest column at least 1 px shorter, so this ends.
    'better: loop {
        let now = top(&sums);
        // The first card of each column stays where the list order put it, so the most used cards head the columns.
        for i in n..heights.len() {
            for c in 0..n {
                if c == at[i] {
                    continue;
                }
                let mut s = sums.clone();
                s[at[i]] -= heights[i];
                s[c] += heights[i];
                if top(&s) < now - 1.0 {
                    (sums, at[i]) = (s, c);
                    continue 'better;
                }
                for j in n..heights.len() {
                    if at[j] != c {
                        continue;
                    }
                    let mut s = sums.clone();
                    s[at[i]] += heights[j] - heights[i];
                    s[c] += heights[i] - heights[j];
                    if top(&s) < now - 1.0 {
                        (at[j], at[i], sums) = (at[i], c, s);
                        continue 'better;
                    }
                }
            }
        }
        return at;
    }
}

/// The settings cards grid (design rule "Cards grid"). The style sheet says how many columns the window has
/// (`--cols` on `.cards`: 1 on a phone, 2 from 900 px, 3 and 4 on very wide screens). The cards start in list order
/// in the first column, hidden, then go to their columns by `place`, from the heights they really have, once no card
/// shows a loading sign (at most 2 s). They are placed again only when the grid's width changes: once the grid
/// shows, a card that grows stays in its column, so nothing jumps. One column keeps the list order.
#[component]
pub fn Cards(cards: Vec<AnyView>) -> impl IntoView {
    use wasm_bindgen::JsCast;
    let root = NodeRef::<leptos::html::Div>::new();
    let touched = StoredValue::new(false);
    let width = StoredValue::new(0.0f64);
    // When the grid first had a size: it waits for its loading parts from then, at most WAIT_MS.
    let since = StoredValue::new(None::<f64>);
    const WAIT_MS: f64 = 2000.0;
    let lay = move || {
        let Some(Some(root)) = root.try_get_untracked() else { return };
        // A grid on a tab that is not open has no size; it is placed when it shows (its width changes then).
        if root.get_bounding_client_rect().width() < 1.0 {
            return;
        }
        // A card that still loads (a message preview, a list) grows when its content comes, and the grid would then
        // move whole cards to other columns. So the grid stays hidden until no card shows `Working` any more, at most
        // WAIT_MS, and is placed once with the heights the cards keep. Its size change when the content comes
        // places it (the observer below), and a timer places it at WAIT_MS.
        if root.has_attribute("data-wait") {
            let now = js_sys::Date::now();
            let start = since.get_value().unwrap_or(now);
            since.set_value(Some(start));
            if now - start < WAIT_MS && root.query_selector(".col .working").ok().flatten().is_some() {
                return;
            }
        }
        let Some(win) = web_sys::window() else { return };
        let cols: Vec<web_sys::Element> =
            (0..root.children().length()).filter_map(|i| root.children().item(i)).filter(|e| e.class_list().contains("col")).collect();
        let Some(first) = cols.first() else { return };
        let mut cards: Vec<web_sys::HtmlElement> = cols
            .iter()
            .flat_map(|c| (0..c.children().length()).filter_map(|i| c.children().item(i)).collect::<Vec<_>>())
            .filter_map(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
            .collect();
        for (i, c) in cards.iter().enumerate() {
            if c.get_attribute("data-i").is_none() {
                let _ = c.set_attribute("data-i", &i.to_string());
            }
        }
        cards.sort_by_key(|c| c.get_attribute("data-i").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0));
        let style = |e: &web_sys::Element, k: &str| win.get_computed_style(e).ok().flatten().and_then(|s| s.get_property_value(k).ok()).unwrap_or_default();
        let n = style(&root, "--cols").trim().parse::<usize>().unwrap_or(1).clamp(1, cols.len());
        let gap = style(first, "row-gap").trim_end_matches("px").parse::<f64>().unwrap_or(0.0);
        let heights: Vec<f64> = cards.iter().map(|c| c.get_bounding_client_rect().height() + gap).collect();
        let at = place(&heights, n);
        // A card already in its place is not moved: moving an element in the page ends its running ease at once.
        let mut last: Vec<Option<web_sys::Element>> = vec![None; cols.len()];
        for (c, &k) in cards.iter().zip(&at) {
            let placed = c.parent_element().as_ref() == Some(&cols[k]) && c.previous_element_sibling() == last[k];
            if !placed {
                let _ = match &last[k] {
                    Some(l) => l.after_with_node_1(c),
                    None => cols[k].prepend_with_node_1(c),
                };
            }
            last[k] = Some(c.clone().into());
        }
        let _ = root.set_attribute("data-placed", "");
        // The width it is placed at: only a new width places it again (the observer's first answer is no new width).
        width.set_value(root.get_bounding_client_rect().width());
        // Once the grid shows, a card that grows stays in its column (a preview image that came late moved cards
        // after the page showed). Only a new window width places the cards again.
        if root.has_attribute("data-wait") {
            // In a page that still opens the grid is not in view yet: a part that comes late still finds its best place.
            touched.set_value(!crate::pageload::waiting());
            let _ = root.remove_attribute("data-wait");
            if !crate::pageload::waiting() {
                crate::motion::enter(&root, crate::motion::From::Here); // the placed grid fades in, it never shows at once
            }
            fade_after(root.parent_element(), root.next_element_sibling());
        }
    };
    Effect::new(move |_| {
        use wasm_bindgen::closure::Closure;
        let Some(el) = root.get() else { return };
        request_animation_frame(lay);
        // The end of the wait for loading parts. Only a grid that still waits is placed here: after that a card that
        // grows stays in its column once the person uses the cards (the observer below).
        // replay: none, it places the cards at the latest now
        set_timeout(
            move || {
                if matches!(root.try_get_untracked(), Some(Some(r)) if r.has_attribute("data-wait")) {
                    lay();
                }
            },
            Duration::from_millis(WAIT_MS as u64 + 50),
        );
        let cb = Closure::<dyn Fn()>::new(move || {
            let Some(Some(r)) = root.try_get_untracked() else { return };
            let w = r.get_bounding_client_rect().width();
            if (w - width.get_value()).abs() > 0.5 {
                width.set_value(w);
                touched.set_value(false);
            } else if touched.get_value() || !(crate::pageload::waiting() || r.has_attribute("data-wait")) {
                return;
            }
            lay();
        });
        let Ok(ro) = web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) else { return };
        ro.observe(&el);
        if let Some(col) = el.first_element_child() {
            for i in 0..col.children().length() {
                if let Some(c) = col.children().item(i) {
                    ro.observe(&c);
                }
            }
        }
        let keep = StoredValue::new_local((ro, cb));
        on_cleanup(move || keep.with_value(|(ro, _)| ro.disconnect()));
    });
    view! { <div class="cards" data-wait="" node_ref=root on:pointerdown=move |_| touched.set_value(true) on:keydown=move |_| touched.set_value(true) on:input=move |_| touched.set_value(true)><div class="col">{cards}</div><div class="col"></div><div class="col"></div><div class="col"></div><p class="cards-wait"><Working /></p></div> }
}

/// An empty "+" list: what to do first, and the add button that makes the first item.
#[component]
pub fn Empty(
    title: &'static str,
    hint: &'static str,
    label: &'static str,
    #[prop(into)] add: Callback<()>,
    #[prop(optional, into)] disabled: Signal<bool>,
) -> impl IntoView {
    view! { <div class="card empty pointing">
        <Pose pose=Brim::PointingRight />
        <div>
            <h3>{title}</h3>
            <p class="muted">{hint}</p>
            <AddButton label attr:disabled=disabled on:click=move |_| add.run(()) />
        </div>
    </div> }
}

#[cfg(test)]
mod tests {
    use leptos::prelude::*;

    #[test]
    fn an_old_read_names_its_age_and_the_wait() {
        assert_eq!(
            super::old_text(24, 42),
            "Discord asks Brim to wait. This page shows the server as it was 24 seconds ago. Refresh in 42 seconds."
        );
        assert!(super::old_text(1, 1).ends_with("as it was 1 second ago. Refresh in 1 second."));
        assert!(super::old_text(179, 121).ends_with("as it was 2 minutes ago. Refresh in 3 minutes."));
        let slow = super::old_text(70, 0);
        assert!(slow.starts_with("Discord gives Brim no new answer yet.") && slow.ends_with("Refresh in a minute."));
    }

    #[test]
    fn plural_count_headings() {
        let got: Vec<String> = ["case_edit", "kick", "purge", "verify", "sanitize", "unquarantine"].iter().map(|w| super::plural(w)).collect();
        assert_eq!(got, ["Case edits", "Kicks", "Purges", "Verifies", "Sanitizes", "Unquarantines"]);
    }
    use super::place;

    #[test]
    fn a_read_of_the_list_keeps_what_an_action_said() {
        let msg = super::Msg::default();
        msg.ok("Appeal denied.");
        msg.clear_error();
        assert_eq!(msg.text.get_untracked(), "Appeal denied.");
        msg.err("The list could not be read.");
        msg.clear_error();
        assert_eq!(msg.text.get_untracked(), "");
        // The page reads again after a refusal, and that read is good.
        msg.refused("This appeal was decided already.");
        msg.clear_error();
        assert_eq!(msg.text.get_untracked(), "This appeal was decided already.");
        msg.err("The list could not be read.");
        msg.clear_error();
        assert_eq!(msg.text.get_untracked(), "");
    }

    #[test]
    fn a_new_write_takes_the_old_refusal_away() {
        let (msg, other) = (super::Msg::default(), super::Msg::default());
        msg.refused("The name is taken.");
        super::write_starts("GET", "/api/guilds/1/categories");
        super::write_starts("POST", "/api/guilds/1/messages/preview");
        assert_eq!(msg.text.get_untracked(), "The name is taken.");
        super::write_starts("POST", "/api/guilds/1/categories");
        assert_eq!(msg.text.get_untracked(), "");
        // Only a refusal goes: what a write said after it and a failed read stay.
        msg.refused("The name is taken.");
        msg.ok("Added.");
        other.err("The list could not be read.");
        super::write_starts("PUT", "/api/guilds/1/categories");
        assert_eq!(msg.text.get_untracked(), "Added.");
        assert_eq!(other.text.get_untracked(), "The list could not be read.");
    }

    #[test]
    fn a_good_read_after_a_good_read_draws_nothing_again() {
        let failed = RwSignal::new(None::<String>);
        let draws = Memo::new(move |n: Option<&u32>| {
            failed.track();
            n.map_or(1, |n| n + 1)
        });
        assert_eq!(draws.get_untracked(), 1);
        super::read_ok(failed);
        assert_eq!(draws.get_untracked(), 1);
        failed.set(Some("lost".into()));
        assert_eq!(draws.get_untracked(), 2);
        super::read_ok(failed);
        assert_eq!((draws.get_untracked(), failed.get_untracked()), (3, None));
    }

    #[test]
    fn a_failed_read_keeps_the_data_on_the_page() {
        let (data, failed, msg) = (RwSignal::new(None::<u8>), RwSignal::new(None::<String>), super::Msg::default());
        super::read_failed("lost".into(), data, failed, msg);
        assert_eq!((failed.get_untracked().as_deref(), msg.text.get_untracked().as_str()), (Some("lost"), ""));
        failed.set(None);
        data.set(Some(1));
        super::read_failed("lost".into(), data, failed, msg);
        assert_eq!((failed.get_untracked(), msg.text.get_untracked().as_str()), (None, "lost"));
    }

    fn tallest(h: &[f64], at: &[usize], n: usize) -> f64 {
        (0..n).map(|c| h.iter().zip(at).filter(|(_, &k)| k == c).map(|(x, _)| x).sum::<f64>()).fold(0.0, f64::max)
    }

    #[test]
    fn cards_make_the_page_as_short_as_they_can() {
        assert_eq!(place(&[], 2), Vec::<usize>::new());
        assert_eq!(place(&[5.0], 2), vec![0]); // one card: left column
        assert_eq!(place(&[3.0, 3.0, 3.0], 1), vec![0, 0, 0]); // one column keeps the list order
        assert_eq!(place(&[3.0, 3.0], 2), vec![0, 1]);
        // A tall card on the right: the next cards fill the left column under the first one (the Tickets page).
        assert_eq!(place(&[2.0, 10.0, 2.0, 2.0], 2), vec![0, 1, 0, 0]);
        assert_eq!(place(&[4.0, 4.0, 4.0], 3), vec![0, 1, 2]);
        // Ties keep the left column.
        assert_eq!(place(&[2.0, 2.0, 1.0], 2), vec![0, 1, 0]);
        // A tall last card: in list order alone the left column gets 70; a swap makes it 60 (the Auto Mod page).
        let h = [10.0, 30.0, 30.0, 10.0, 30.0];
        assert_eq!(tallest(&h, &place(&h, 2), 2), 60.0);
        // The first card stays on top of the left column even when a swap with it would make the page shorter.
        assert_eq!(place(&[30.0, 10.0, 10.0, 40.0], 2)[0], 0);
    }
}

/// The screen scale (`--z` in style.css): window coordinates are real pixels, lengths set in CSS are zoomed ones.
pub fn screen_zoom() -> f64 {
    zoom_value().unwrap_or(1.0)
}

fn zoom_value() -> Option<f64> {
    let w = web_sys::window()?;
    let root = w.document()?.document_element()?;
    let v = w
        .get_computed_style(&root)
        .ok()??
        .get_property_value("--z")
        .ok()?;
    v.trim().parse().ok()
}

/// Brim's poses (design system "Brim poses"; files in assets/mascot/poses, 384 px on the long side).
/// Each pose has one meaning, so a pose is used only for its state.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Brim {
    OnGuard,
    Stop,
    PointingLeft,
    PointingRight,
    ThumbsUp,
    AsleepOnDuty,
    LookingCloser,
    Shrug,
    Waving,
    Alarm,
    HoldingAKey,
    Peeking,
}

impl Brim {
    pub const ALL: [Brim; 12] = [
        Brim::OnGuard,
        Brim::Stop,
        Brim::PointingLeft,
        Brim::PointingRight,
        Brim::ThumbsUp,
        Brim::AsleepOnDuty,
        Brim::LookingCloser,
        Brim::Shrug,
        Brim::Waving,
        Brim::Alarm,
        Brim::HoldingAKey,
        Brim::Peeking,
    ];
    /// The pose's name and the one place it is used (the style page #/ui lists them).
    pub fn rule(self) -> (&'static str, &'static str) {
        match self {
            Brim::OnGuard => (
                "On Guard",
                "Security pages: Anti-nuke and the panic pages, and a setup that did all.",
            ),
            Brim::Stop => (
                "Stop",
                "No access to a page, a wrong 2FA code, and a closed or failed appeal page.",
            ),
            Brim::PointingLeft => (
                "Pointing Left",
                "A setup that waits for the person, pointing at the thing to do.",
            ),
            Brim::PointingRight => (
                "Pointing Right",
                "An empty list, pointing at the button that adds the first item.",
            ),
            Brim::ThumbsUp => ("Thumbs Up", "Saved, an appeal sent, or nothing to appeal."),
            Brim::AsleepOnDuty => (
                "Asleep On Duty",
                "Only while Brim is offline or restarting for an update.",
            ),
            Brim::LookingCloser => (
                "Looking Closer",
                "A setup that runs, search with no hits, the log pages and the dashboard log.",
            ),
            Brim::Shrug => (
                "Shrug",
                "A page or module that does not exist, or appeals that are off.",
            ),
            Brim::Waving => (
                "Waving",
                "A welcome: the server list when there is no server yet.",
            ),
            Brim::Alarm => ("Alarm", "A raid or anti-nuke alert, such as panic mode on."),
            Brim::HoldingAKey => ("Holding A Key", "Rescue Key and Secure my account."),
            Brim::Peeking => ("Peeking", "The bottom of the dashboard menu."),
        }
    }
    /// (file name without .webp, width, height): the size keeps the space while the picture loads.
    pub fn file(self) -> (&'static str, u32, u32) {
        match self {
            Brim::OnGuard => ("on-guard", 384, 316),
            Brim::Stop => ("stop", 384, 316),
            Brim::PointingLeft => ("pointing-left", 384, 312),
            Brim::PointingRight => ("pointing-right", 384, 295),
            Brim::ThumbsUp => ("thumbs-up", 384, 302),
            Brim::AsleepOnDuty => ("asleep-on-duty", 384, 325),
            Brim::LookingCloser => ("looking-closer", 384, 296),
            Brim::Shrug => ("shrug", 384, 364),
            Brim::Waving => ("waving", 384, 310),
            Brim::Alarm => ("alarm", 384, 355),
            Brim::HoldingAKey => ("holding-a-key", 384, 294),
            Brim::Peeking => ("peeking", 384, 212),
        }
    }
}

/// Brim in a pose, beside the state it belongs to. Decoration only: the text next to it says everything,
/// so screen readers skip it. The class sets the height (`--pose` in style.css); the width follows.
#[component]
pub fn Pose(
    #[prop(into)] pose: Signal<Brim>,
    #[prop(optional)] class: &'static str,
) -> impl IntoView {
    let file = move || pose.get().file();
    view! { <img class=format!("pose {class}") src=move || format!("/poses/{}.webp", file().0) alt="" aria-hidden="true" width=move || file().1 height=move || file().2 decoding="async" /> }
}

#[cfg(test)]
mod pose_tests {
    use super::Brim;

    #[test]
    fn every_pose_has_its_file_at_its_size() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../assets/mascot/poses");
        for p in Brim::ALL {
            let (name, w, h) = p.file();
            let b = std::fs::read(format!("{dir}/{name}.webp"))
                .unwrap_or_else(|_| panic!("{name}.webp is missing"));
            // VP8X header: canvas width-1 and height-1 as 24-bit little endian at bytes 24 and 27.
            assert_eq!(&b[12..16], b"VP8X", "{name}");
            let n = |i: usize| (b[i] as u32 | (b[i + 1] as u32) << 8 | (b[i + 2] as u32) << 16) + 1;
            assert_eq!((n(24), n(27)), (w, h), "{name}");
        }
        assert_eq!(
            std::fs::read_dir(dir).unwrap().count(),
            Brim::ALL.len(),
            "a pose file has no Brim variant"
        );
    }
}

/// A number with its word, singular for 1: "1 change", "2 changes".
pub fn count(n: u64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A stored word as a label: the first letter big, `_` as a space ("role_create" shows as "Role create").
pub fn sentence(w: &str) -> String {
    let w = w.replace('_', " ");
    let mut c = w.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// A stored word as a count heading: `sentence`, then the plural ("case_edit" is "Case edits",
/// "verify" is "Verifies").
pub fn plural(w: &str) -> String {
    let w = sentence(w);
    let consonant_y = w.ends_with('y') && !w[..w.len() - 1].ends_with(['a', 'e', 'i', 'o', 'u']);
    if consonant_y {
        format!("{}ies", &w[..w.len() - 1])
    } else if w.ends_with(['s', 'x']) || w.ends_with("ch") || w.ends_with("sh") {
        format!("{w}es")
    } else {
        format!("{w}s")
    }
}

/// The one close or remove cross. It is a flex box that centres the icon on both axes (class `button.close`, see style.css), so it cannot turn into an oval or sit low. Every close and remove button in the dashboard uses it.
#[component]
pub fn CloseButton(#[prop(into)] label: String, #[prop(optional, into)] disabled: Signal<bool>, #[prop(optional)] class: &'static str) -> impl IntoView {
    view! { <button class=format!("close {class}") title=label.clone() aria-label=label disabled=move || disabled.get()>{crate::icons::icon("close")}</button> }
}

/// The name of settings version `v` in the History rows: its time to the second, for example
/// `2026-12-13 15:19:42`. The server writes it (`name` of each row); the number is for the routes.
pub(crate) fn version_name(rows: &[Value], v: i64) -> String {
    rows.iter()
        .find(|r| r["version"].as_i64() == Some(v))
        .and_then(|r| r["name"].as_str())
        .map_or_else(|| format!("v{v}"), String::from)
}

/// How a list shows a person's ID. A negative ID is the code a kept entry holds after the
/// person asked to delete their data: it names no one, so it shows as a deleted member.
pub(crate) fn shown_id(id: &str) -> String {
    if id.starts_with('-') {
        "Deleted member (data deleted on request)".into()
    } else {
        id.into()
    }
}

/// The one mark of a row menu or a row's settings button: three standing dots. Every page uses this and draws no dots of its own (tools/ui-sizes.mjs).
pub const MENU_DOTS: &str = "⋮";
