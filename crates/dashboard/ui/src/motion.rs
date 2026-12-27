//! Motion: the person's Motion setting and the one way a part of the page moves in.
//!
//! The setting is kept in this browser (`localStorage` key `motion`): On, Off or Follow system
//! (the start value). `apply` writes it on the page root as `data-motion`, and one block in
//! `style.css` (Motion) stops every animation and transition when it is Off, or when it is Follow
//! system and the device asks for less motion. No other rule or code decides on motion; the test
//! below fails when one does.

use leptos::prelude::*;
use wasm_bindgen::JsCast;

const KEY: &str = "motion";

/// The three values, in the order the account menu shows them.
pub(crate) const CHOICES: [(&str, &str); 3] =
    [("on", "On"), ("off", "Off"), ("system", "Follow system")];

fn storage() -> Option<web_sys::Storage> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten())
}

/// The stored value; anything else is Follow system.
pub(crate) fn stored() -> &'static str {
    let v = storage().and_then(|s| s.get_item(KEY).ok().flatten());
    match v.as_deref() {
        Some("on") => "on",
        Some("off") => "off",
        _ => "system",
    }
}

/// Puts the setting on the page root, where the Motion block of `style.css` reads it.
pub(crate) fn apply() {
    if let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        let _ = root.set_attribute("data-motion", stored());
    }
}

fn store(v: &str) {
    if let Some(s) = storage() {
        let _ = if v == "system" {
            s.remove_item(KEY)
        } else {
            s.set_item(KEY, v)
        };
    }
    apply();
}

/// The Motion row of the account menu.
#[component]
pub fn MotionPick() -> impl IntoView {
    let now = RwSignal::new(stored());
    view! {
        <p class="muted small">"Motion"</p>
        <span class="seg motion" role="group" aria-label="motion">
            {CHOICES.iter().map(|&(v, label)| view! {
                <button class:on=move || now.get() == v aria-pressed=move || (now.get() == v).to_string() on:click=move |_| { store(v); now.set(v) }>{label}</button>
            }).collect_view()}
        </span>
    }
}

/// How a scroll that the page makes moves: smooth, unless the setting stops motion.
pub(crate) fn scroll_behavior() -> web_sys::ScrollBehavior {
    let less = || {
        web_sys::window()
            .and_then(|w| {
                w.match_media("(prefers-reduced-motion: reduce)")
                    .ok()
                    .flatten()
            })
            .is_some_and(|m| m.matches())
    };
    match stored() {
        "off" => web_sys::ScrollBehavior::Auto,
        "system" if less() => web_sys::ScrollBehavior::Auto,
        _ => web_sys::ScrollBehavior::Smooth,
    }
}

/// Where a part comes in from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum From {
    /// In place: it only fades in (a tab's content).
    Here,
    /// From a little below, moving up (a menu item below the open one).
    Below,
    /// From a little above, moving down.
    Above,
}

thread_local! { static FLIP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// Moves `el` in: it fades in, from where `from` says (style.css `.mv-a`, `.mv-b`; translate and
/// opacity only). Two classes take turns, so a new move starts even while the last one runs.
/// A wrapper with no box of its own (`display:contents`: `Grow`, `Fade`) can not fade, so its parts do.
pub(crate) fn enter(el: &web_sys::Element, from: From) {
    let style = web_sys::window().and_then(|w| w.get_computed_style(el).ok().flatten());
    if style.is_some_and(|s| s.get_property_value("display").is_ok_and(|d| d == "contents")) {
        let kids = el.children();
        for kid in (0..kids.length()).filter_map(|i| kids.item(i)) {
            enter(&kid, from);
        }
        return;
    }
    let c = el.class_list();
    let _ = c.remove_2("mv-a", "mv-b");
    if let Some(h) = el.dyn_ref::<web_sys::HtmlElement>() {
        let y = match from {
            From::Here => "0px",
            From::Below => "24px",
            From::Above => "-24px",
        };
        let _ = h.style().set_property("--mv-y", y);
        let _ = h.offset_width(); // the class goes off for one layout, so the animation starts again
    }
    let flip = FLIP.with(|f| f.replace(!f.get()));
    let _ = c.add_1(if flip { "mv-a" } else { "mv-b" });
}

/// An animation with the keyframes `name` runs on `el` now.
fn runs(el: &web_sys::Element, name: &str) -> bool {
    let get = |o: &wasm_bindgen::JsValue, k: &str| js_sys::Reflect::get(o, &k.into()).unwrap_or_default();
    let all = get(el, "getAnimations").dyn_into::<js_sys::Function>().and_then(|f| f.call0(el));
    all.is_ok_and(|all| {
        js_sys::Array::from(&all)
            .iter()
            .any(|a| get(&a, "animationName") == name && get(&a, "playState") == "running")
    })
}

/// Set up once at start: a move that ended takes its class with it. A browser starts the animation of a class anew when
/// the part is moved in the page or shown again, so every row below a new row faded in again.
pub(crate) fn play_once() {
    use wasm_bindgen::closure::Closure;
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let ended = Closure::<dyn Fn(web_sys::Event)>::new(|e: web_sys::Event| {
        // The keyframes have the name of their class.
        let name = js_sys::Reflect::get(&e, &"animationName".into()).ok().and_then(|n| n.as_string());
        let part = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok());
        if let (Some(name @ ("mv-a" | "mv-b")), Some(part)) = (name.as_deref(), part) {
            // This can be the end of a first move while the next one runs with the same class: that one needs it.
            if !runs(&part, name) {
                let _ = part.class_list().remove_1(name);
            }
        }
    });
    for on in ["animationend", "animationcancel"] {
        let _ = doc.add_event_listener_with_callback(on, ended.as_ref().unchecked_ref());
    }
    ended.forget();
}

/// The side the new page comes in from, by the place of the menu item opened now (`to`) against
/// the one open before (`from`). `None`: no move (a first page, another server, the same item).
pub(crate) fn menu_side(from: Option<(&str, usize)>, to: Option<(&str, usize)>) -> Option<From> {
    let ((g0, i0), (g1, i1)) = (from?, to?);
    if g0 != g1 || i0 == i1 {
        return None;
    }
    Some(if i1 > i0 { From::Below } else { From::Above })
}

/// The place of the open side menu item among all menu links, or `None` when no item is open.
pub(crate) fn open_item() -> Option<usize> {
    let links = web_sys::window()?
        .document()?
        .query_selector_all("nav a")
        .ok()?;
    (0..links.length())
        .find(|&i| {
            links
                .item(i)
                .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
                .is_some_and(|e| e.class_list().contains("on") && !e.class_list().contains("srv"))
        })
        .map(|i| i as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_side_follows_the_item_place() {
        assert_eq!(menu_side(Some(("1", 2)), Some(("1", 5))), Some(From::Below));
        assert_eq!(menu_side(Some(("1", 5)), Some(("1", 2))), Some(From::Above));
        assert_eq!(menu_side(Some(("1", 2)), Some(("1", 2))), None);
        assert_eq!(menu_side(Some(("1", 2)), Some(("2", 5))), None);
        assert_eq!(menu_side(None, Some(("1", 5))), None);
        assert_eq!(menu_side(Some(("1", 2)), None), None);
    }

    /// The Motion block of style.css, from its heading comment to the next blank line.
    fn motion_block(css: &str) -> &str {
        let at = css
            .find("/* Motion (")
            .expect("style.css has the Motion block");
        let rest = &css[at..];
        &rest[..rest.find("\n\n").unwrap_or(rest.len())]
    }

    /// One switch rules all motion: no rule outside the Motion block asks the device about motion
    /// or forces an animation or transition past the switch with `!important`, and no code moves
    /// a part with the Web Animations API or a smooth scroll.
    #[test]
    fn all_motion_goes_through_the_one_switch() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let style = read("style.css");
        let outside = style.replacen(motion_block(&style), "", 1);
        let mut bad = vec![];
        for (file, css) in [
            ("style.css", outside),
            ("design/bundle.css", read("design/bundle.css")),
        ] {
            for (n, line) in css.lines().enumerate() {
                let l = line.replace(' ', "");
                let asks = l.contains("prefers-reduced-motion");
                // A stop (`transition:none !important`) is allowed; forcing a movement past the switch is not.
                let forced = l.split(';').any(|d| {
                    (d.contains("animation") || d.contains("transition"))
                        && d.contains("!important")
                        && !d.contains(":none!important")
                });
                if asks || forced {
                    bad.push(format!("{file}:{}: {}", n + 1, line.trim()));
                }
            }
        }
        let mut files: Vec<_> = std::fs::read_dir(dir.join("src"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for f in files
            .iter()
            .filter(|f| f.extension().is_some_and(|e| e == "rs") && !f.ends_with("motion.rs"))
        {
            let src = std::fs::read_to_string(f).unwrap();
            for (n, line) in src.lines().enumerate() {
                if line.contains(".animate(")
                    || line.contains("ScrollBehavior::Smooth")
                    || line.contains("prefers-reduced-motion")
                {
                    bad.push(format!("{}:{}: {}", f.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "motion outside the one Motion switch (style.css Motion block):\n{}",
            bad.join("\n")
        );
    }

    /// Every part that folds opens and closes with the one shared ease: a `<details>` fold through
    /// `common::ease_folds`, any other fold arrow through `Grow` (pitfalls/shared-fade-and-grow.md). A fold of its own
    /// (a class that hides the part, a CSS grid that slides) opened hard or eased in another way.
    #[test]
    fn every_fold_uses_the_shared_ease() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files: Vec<_> = std::fs::read_dir(dir.join("src")).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        let mut bad = vec![];
        for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "rs") && !f.ends_with("common.rs")) {
            let src = std::fs::read_to_string(f).unwrap();
            let lines: Vec<&str> = src.lines().collect();
            for (n, line) in lines.iter().enumerate() {
                // A fold arrow that a signal turns (not a `<details>`): its part comes in a `Grow` within the next lines.
                if line.contains("FoldArrow open=") && !lines[n..(n + 6).min(lines.len())].iter().any(|l| l.contains("Grow when=")) {
                    bad.push(format!("{}:{}: {}", f.display(), n + 1, line.trim()));
                }
                if line.contains("class=\"cond\"") {
                    bad.push(format!("{}:{}: {}", f.display(), n + 1, line.trim()));
                }
            }
        }
        let style = std::fs::read_to_string(dir.join("style.css")).unwrap();
        if !style.contains(".easebox.shut > * { position:absolute !important;") {
            bad.push("style.css: a closed Grow box must be out of the flow (a flex gap beside it moved the rows below)".into());
        }
        assert!(bad.is_empty(), "a fold outside the shared ease:\n{}", bad.join("\n"));
    }

    /// The shared ease reads a size with a part taken out of the layout for a moment (`display:none`, a closed
    /// `<details>`). Firefox moves a box scrolled near its end at that read, so the side menu jumped when a section
    /// closed. Each such read comes after `common::scroll_places` and before `common::put_back`, which sets the scroll
    /// place again once the ease's start is drawn.
    #[test]
    fn a_size_read_keeps_the_scroll_place() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let src = std::fs::read_to_string(dir.join("src/common.rs")).unwrap();
        let lines: Vec<&str> = src.lines().collect();
        let mut bad = vec![];
        for (n, line) in lines.iter().enumerate() {
            let next = &lines[n + 1..(n + 3).min(lines.len())];
            let reads = next.iter().any(|l| l.contains("place()") || l.contains("h(&") || l.contains("css_height("));
            let out = line.contains("set_property(\"display\", \"none\")") || line.contains("remove_attribute(\"open\")");
            if !(out && reads) {
                continue;
            }
            // The nearest function start above and below the read.
            let fn_at = |l: &&str| l.starts_with("fn ") || l.starts_with("pub fn ") || l.starts_with("pub(crate) fn ");
            let top = lines[..n].iter().rposition(fn_at).unwrap_or(0);
            let end = lines[n..].iter().position(fn_at).map_or(lines.len(), |i| n + i);
            let before = lines[top..n].iter().any(|l| l.contains("scroll_places("));
            let after = lines[n..end].iter().any(|l| l.contains("put_back("));
            if !(before && after) {
                bad.push(format!("common.rs:{}: {}", n + 1, line.trim()));
            }
        }
        assert!(bad.is_empty(), "a size read with no scroll_places before it and put_back after it:\n{}", bad.join("\n"));
    }
}
