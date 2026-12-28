//! The one leave guard: a page with unsaved edits registers itself with [`guard`], and leaving it
//! (another page, the page's own Back button, a closed tab) asks to save, discard or stay.
//! A window or a card with its own Cancel is an [`Editor`]: it asks before it closes too.
use crate::common::{ask, Ask, ALT};
use leptos::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

struct G {
    id: usize,
    /// A window or card inside a page: opening another item in its place drops it.
    inner: Cell<bool>,
    /// Set for edits that only their own button may send: leaving cannot save them.
    unsent: RefCell<Option<Unsent>>,
    dirty: Box<dyn Fn() -> bool>,
    /// True while a save runs.
    busy: Box<dyn Fn() -> bool>,
    /// What must be fixed before the edits can be saved.
    problem: Box<dyn Fn() -> Option<String>>,
    save: Box<dyn Fn()>,
    /// What leaving changes, one fact on each line of the question.
    lines: RefCell<Option<Lines>>,
    /// Drops what the browser keeps of the edits.
    discard: RefCell<Option<Act>>,
    /// Offered instead of Save changes while there is a problem: (button, what it does).
    fix: RefCell<Option<(&'static str, Act)>>,
}

type Lines = Box<dyn Fn() -> Vec<String>>;
type Act = Box<dyn Fn()>;

/// The question for what leaving cannot save, asked while `when` holds.
struct Unsent {
    title: &'static str,
    text: &'static str,
    when: Box<dyn Fn() -> bool>,
}

/// What a page can add to its guard.
pub struct Guarded(Rc<G>);

impl Guarded {
    pub fn lines(self, f: impl Fn() -> Vec<String> + 'static) -> Self {
        *self.0.lines.borrow_mut() = Some(Box::new(f));
        self
    }
    pub fn discard(self, f: impl Fn() + 'static) -> Self {
        *self.0.discard.borrow_mut() = Some(Box::new(f));
        self
    }
    pub fn fix(self, button: &'static str, f: impl Fn() + 'static) -> Self {
        *self.0.fix.borrow_mut() = Some((button, Box::new(f)));
        self
    }
    /// Sending cannot be undone, so the question offers no send: discard the text or stay.
    pub fn unsent(self) -> Self {
        self.unsent_as(
            "Not sent yet",
            "What you typed is not sent. Discard it?",
            || true,
        )
    }
    /// [`Guarded::unsent`] in its own words and only while `when` holds, such as a new item that
    /// its Save would post.
    pub fn unsent_as(
        self,
        title: &'static str,
        text: &'static str,
        when: impl Fn() -> bool + 'static,
    ) -> Self {
        *self.0.unsent.borrow_mut() = Some(Unsent {
            title,
            text,
            when: Box::new(when),
        });
        self
    }
    /// For a window or card with its own Cancel: close it through the handle.
    pub fn editor(self) -> Editor {
        self.0.inner.set(true);
        Editor(self.0.id)
    }
}

/// One editor's guard. Close it, or open something else in its place, only through [`Editor::close`].
#[derive(Clone, Copy)]
pub struct Editor(usize);

impl Editor {
    /// Runs `then` at once when this editor has no change; else asks first. Other edits stay.
    pub fn close(self, then: impl FnOnce() + 'static) {
        let mut live = dirty();
        live.retain(|g| g.id == self.0);
        ask_first(live, false, then);
    }
}

thread_local! {
    static LIVE: RefCell<Vec<(usize, Rc<G>)>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<usize> = const { Cell::new(0) };
    /// Set when the answer was "leave": the next page change goes through.
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

/// Guards the page's edits until the page goes. `save` starts the page's own save, which shows its
/// own errors; the guard leaves once `dirty` is off, or stays if the save did not take.
pub fn guard(
    dirty: impl Fn() -> bool + 'static,
    busy: impl Fn() -> bool + 'static,
    problem: impl Fn() -> Option<String> + 'static,
    save: impl Fn() + 'static,
) -> Guarded {
    let id = NEXT.get();
    NEXT.set(id + 1);
    let g = Rc::new(G {
        id,
        inner: Cell::new(false),
        unsent: RefCell::new(None),
        dirty: Box::new(dirty),
        busy: Box::new(busy),
        problem: Box::new(problem),
        save: Box::new(save),
        lines: RefCell::new(None),
        discard: RefCell::new(None),
        fix: RefCell::new(None),
    });
    let out = Guarded(g.clone());
    LIVE.with_borrow_mut(|l| l.push((id, g.clone())));
    // A closed or reloaded tab: the browser asks itself. The listener goes with the page.
    let handle = window_event_listener(leptos::ev::beforeunload, move |e| {
        if (g.dirty)() {
            e.prevent_default()
        }
    });
    on_cleanup(move || {
        LIVE.with_borrow_mut(|l| l.retain(|(i, _)| *i != id));
        handle.remove();
    });
    out
}

fn dirty() -> Vec<Rc<G>> {
    LIVE.with_borrow(|l| {
        l.iter()
            .filter(|(_, g)| (g.dirty)())
            .map(|(_, g)| g.clone())
            .collect()
    })
}

/// Runs `then` at once when nothing is unsaved; else asks first: Save changes, Discard changes or Cancel.
pub fn leave(then: impl FnOnce() + 'static) {
    ask_first(dirty(), true, then);
}

/// [`leave`] for what stays on the same page, such as another item: it asks for the page's open
/// editors only.
pub fn leave_editors(then: impl FnOnce() + 'static) {
    let mut live = dirty();
    live.retain(|g| g.inner.get());
    ask_first(live, false, then);
}

/// Taken where a tab row is built: the guards made after it belong to what is under the row.
pub fn mark() -> usize {
    NEXT.get()
}

/// A press on a tab of the row with `mark`: asks for what is under the row, which the press
/// builds anew. A press on the open tab (`same`) does nothing while something there is unsaved.
pub fn tab(mark: usize, same: bool, then: impl FnOnce() + 'static) {
    let mut live = dirty();
    live.retain(|g| g.id >= mark);
    if !same || live.is_empty() {
        ask_first(live, false, then)
    }
}

/// `page`: the whole page is left, so a save that leaves more to save asks again.
fn ask_first(live: Vec<Rc<G>>, page: bool, then: impl FnOnce() + 'static) {
    if live.is_empty() {
        return then();
    }
    let stuck = live
        .iter()
        .find_map(|g| (g.problem)().map(|p| (p, g.clone())));
    let fix = stuck
        .as_ref()
        .and_then(|(_, g)| g.fix.borrow().as_ref().map(|f| f.0));
    let lines = live
        .iter()
        .flat_map(|g| g.lines.borrow().as_ref().map(|f| f()).unwrap_or_default())
        .collect();
    // Nothing here can be saved: the question is Discard or Cancel, in the first one's words.
    let only_unsent = live
        .iter()
        .all(|g| unsent(g))
        .then(|| live[0].unsent.borrow().as_ref().map(|u| (u.title, u.text)))
        .flatten();
    let a = Ask::new(only_unsent.map_or("Unsaved changes", |u| u.0)).lines(lines);
    let a = match &stuck {
        _ if only_unsent.is_some() => a.text(only_unsent.map_or("", |u| u.1)).yes(""),
        Some((p, _)) => match fix {
            Some(button) => a.text(format!("{p} Or discard your changes.")).yes(button),
            None => a
                .text(format!(
                    "{p} Fix that first, then save. Or discard your changes."
                ))
                .yes(""),
        },
        None => a
            .text("Save your changes before you leave, or discard them.")
            .yes("Save changes"),
    };
    let discard = if only_unsent.is_some() {
        "Discard"
    } else {
        "Discard changes"
    };
    ask(a.alt(discard), move |answer| {
        if answer == ALT {
            for g in &live {
                if let Some(f) = g.discard.borrow().as_ref() {
                    f()
                }
            }
            return then();
        }
        if let Some((_, g)) = &stuck {
            if let Some((_, f)) = g.fix.borrow().as_ref() {
                f()
            }
            return;
        }
        for g in live.iter().filter(|g| !unsent(g)) {
            (g.save)();
        }
        settle(live, page, Box::new(then), 0);
    });
}

fn unsent(g: &G) -> bool {
    g.unsent.borrow().as_ref().is_some_and(|u| (u.when)())
}

/// Waits for the saves to end (up to 10 s), then leaves if nothing is left to save. A save that
/// did not start (a question, a 2FA code) or failed keeps the person on the page.
fn settle(live: Vec<Rc<G>>, page: bool, then: Box<dyn FnOnce()>, tries: u8) {
    set_timeout(
        move || {
            if tries < 100 && live.iter().any(|g| (g.busy)()) {
                return settle(live, page, then, tries + 1);
            }
            if !live.iter().any(|g| (g.dirty)()) {
                // A window's Save can put its change on the page, still to be saved.
                if page {
                    leave(then)
                } else {
                    then()
                }
            }
        },
        Duration::from_millis(100),
    );
}

/// For the router: true when a page change must wait for the answer. The address bar is put back
/// at once; the page it asked for opens after Save changes or Discard changes.
pub fn hold(e: &web_sys::HashChangeEvent) -> bool {
    if OPEN.replace(false) || dirty().is_empty() {
        return false;
    }
    let w = web_sys::window().unwrap();
    let _ = w.history().and_then(|h| {
        h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&e.old_url()))
    });
    let to = e
        .new_url()
        .split_once('#')
        .map_or(String::new(), |(_, h)| h.to_string());
    // After this event's other listeners: the dialog closes itself on a page change.
    set_timeout(
        move || {
            leave(move || {
                OPEN.set(true);
                let _ = web_sys::window().unwrap().location().set_hash(&to);
            })
        },
        Duration::ZERO,
    );
    true
}
