//! The one colour picker of the dashboard. `ColorField` is the box every colour setting shows
//! (a swatch and the value); a click opens `ColorBody` in a popup. The embed editor opens the same
//! `ColorBody` from the embed's edge. Saved colours are one list for every place. No system dialog.

use leptos::{ev, portal::Portal, prelude::*};
use std::cell::RefCell;
use wasm_bindgen::JsCast;

/// Brim's own colours, the first row of every picker.
pub const PRESETS: [u32; 9] = [
    0xFFA36C, 0xFF6F91, 0x9B7BFF, 0x4FC3F7, 0x0d9df8, 0x00db5f, 0xff9900, 0xff2445, 0xa1a1a1,
];
const SAVED_MAX: usize = 20;

/// Hue 0..360, saturation and value 0..1, as the colour square shows them.
pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> u32 {
    let f = |n: f64| {
        let k = (n + h / 60.0) % 6.0;
        (255.0 * (v - v * s * k.min(4.0 - k).clamp(0.0, 1.0))).round() as u32
    };
    (f(5.0) << 16) | (f(3.0) << 8) | f(1.0)
}

fn parts(c: u32) -> (f64, f64, f64) {
    (
        (c >> 16 & 255) as f64 / 255.0,
        (c >> 8 & 255) as f64 / 255.0,
        (c & 255) as f64 / 255.0,
    )
}

fn hue(r: f64, g: f64, b: f64, mx: f64, d: f64) -> f64 {
    let h = if d == 0.0 {
        0.0
    } else if mx == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h * 60.0
}

pub fn rgb_to_hsv(c: u32) -> (f64, f64, f64) {
    let (r, g, b) = parts(c);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let d = mx - mn;
    (hue(r, g, b, mx, d), if mx == 0.0 { 0.0 } else { d / mx }, mx)
}

/// Hue 0..360, saturation and lightness 0..1.
pub fn rgb_to_hsl(c: u32) -> (f64, f64, f64) {
    let (r, g, b) = parts(c);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let (d, l) = (mx - mn, (mx + mn) / 2.0);
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    (hue(r, g, b, mx, d), s, l)
}

pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> u32 {
    let a = s * l.min(1.0 - l);
    let f = |n: f64| {
        let k = (n + h / 30.0) % 12.0;
        (255.0 * (l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0))).round() as u32
    };
    (f(0.0) << 16) | (f(8.0) << 8) | f(4.0)
}

/// The three ways a colour is shown and typed.
#[derive(Clone, Copy, PartialEq)]
pub enum Form {
    Hex,
    Rgb,
    Hsl,
}

pub fn show(c: u32, form: Form) -> String {
    match form {
        Form::Hex => format!("#{c:06X}"),
        Form::Rgb => format!("{}, {}, {}", c >> 16 & 255, c >> 8 & 255, c & 255),
        Form::Hsl => {
            let (h, s, l) = rgb_to_hsl(c);
            format!("{}, {}%, {}%", h.round() as u32 % 360, (s * 100.0).round(), (l * 100.0).round())
        }
    }
}

/// Reads a colour typed or pasted in any of the forms: `#0D9DF8`, `0d9df8`, `#0df`,
/// `13, 157, 248`, `rgb(13 157 248)`, `hsl(201, 94%, 51%)`.
pub fn parse(s: &str) -> Option<u32> {
    let t = s.trim().to_ascii_lowercase();
    let numbers = |t: &str| -> Option<[f64; 3]> {
        let n: Vec<f64> = t
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .filter(|x| !x.is_empty())
            .map(|x| x.parse().ok())
            .collect::<Option<_>>()?;
        <[f64; 3]>::try_from(n).ok()
    };
    // The box shows HSL with no "hsl" before it: the "%" tells it from RGB.
    if t.starts_with("hsl") || t.contains('%') && !t.starts_with("rgb") {
        let [h, s, l] = numbers(&t)?;
        return (s <= 100.0 && l <= 100.0).then(|| hsl_to_rgb(h % 360.0, s / 100.0, l / 100.0));
    }
    if t.starts_with("rgb") || t.contains(',') || t.contains(' ') {
        let n = numbers(&t)?;
        return n.iter().all(|x| *x <= 255.0).then(|| {
            ((n[0].round() as u32) << 16) | ((n[1].round() as u32) << 8) | n[2].round() as u32
        });
    }
    let h = t.trim_start_matches('#');
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match h.len() {
        6 => u32::from_str_radix(h, 16).ok(),
        3 => {
            let v = u32::from_str_radix(h, 16).ok()?;
            let e = |s: u32| (v >> s & 15) * 17;
            Some((e(8) << 16) | (e(4) << 8) | e(0))
        }
        _ => None,
    }
}

// The saved colours: one list per person for each server, kept on the server and shared by every
// picker. It loads when a picker first opens on a server; a change is sent at once.
#[derive(Clone)]
struct Saved {
    guild: String,
    list: ArcRwSignal<Vec<u32>>,
    /// False when the server did not give the list (the person may not save colours here).
    can: ArcRwSignal<bool>,
}

thread_local! {
    static SAVED: RefCell<Option<Saved>> = const { RefCell::new(None) };
}

/// The server in the address, on a page of a server.
fn guild() -> String {
    crate::hash().into_iter().next().filter(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit())).unwrap_or_default()
}

fn saved() -> Saved {
    let g = guild();
    let fresh = SAVED.with(|s| s.borrow().as_ref().is_none_or(|x| x.guild != g));
    if fresh {
        let s = Saved { guild: g.clone(), list: ArcRwSignal::new(vec![]), can: ArcRwSignal::new(false) };
        SAVED.with(|c| *c.borrow_mut() = Some(s.clone()));
        if !g.is_empty() {
            let s2 = s.clone();
            leptos::task::spawn_local(async move {
                if let Ok(v) = crate::common::api("GET", &format!("/api/guilds/{g}/saved-colours"), None).await {
                    s2.list.set(v.as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as u32)).collect()).unwrap_or_default());
                    s2.can.set(true);
                }
            });
        }
    }
    SAVED.with(|s| s.borrow().clone()).unwrap_or_else(|| Saved { guild: String::new(), list: ArcRwSignal::new(vec![]), can: ArcRwSignal::new(false) })
}

/// Sends the list. A refusal puts the server's own list back.
fn keep(s: &Saved) {
    let (g, list, can) = (s.guild.clone(), s.list.clone(), s.can.clone());
    let body = serde_json::json!({ "colours": list.get_untracked() });
    leptos::task::spawn_local(async move {
        match crate::common::api("PUT", &format!("/api/guilds/{g}/saved-colours"), Some(body)).await {
            Ok(_) => {}
            Err(_) => {
                if let Ok(v) = crate::common::api("GET", &format!("/api/guilds/{g}/saved-colours"), None).await {
                    list.set(v.as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as u32)).collect()).unwrap_or_default());
                } else {
                    can.set(false);
                }
            }
        }
    });
}

fn store() -> Option<web_sys::Storage> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten())
}

/// The form a person chose (Hex, RGB or HSL) is remembered in this browser.
const FORM_KEY: &str = "brim.colour_form";

thread_local! {
    static FORM: ArcRwSignal<Form> = ArcRwSignal::new(
        match store().and_then(|s| s.get_item(FORM_KEY).ok().flatten()).as_deref() {
            Some("rgb") => Form::Rgb,
            Some("hsl") => Form::Hsl,
            _ => Form::Hex,
        },
    );
}

/// The form now chosen: every colour box and every picker follows it at once.
fn form_signal() -> RwSignal<Form> {
    FORM.with(|f| f.clone().into())
}

fn choose_form(f: Form, key: &str) {
    form_signal().set(f);
    if let Some(s) = store() {
        let _ = s.set_item(FORM_KEY, key);
    }
}

/// The popup's content. `value` is the colour now (None: no colour); `set` writes a new one at
/// once. `default` is Brim's premade colour of this field: the Reset button, and a cleared box, put
/// it back. `none` adds the "no colour" dot, for fields that may have no colour.
#[component]
pub fn ColorBody(
    value: Signal<Option<u32>>,
    set: Callback<Option<u32>>,
    default: Option<u32>,
    #[prop(optional)] none: bool,
) -> impl IntoView {
    let hsv = RwSignal::new(rgb_to_hsv(value.get_untracked().unwrap_or(crate::embeds::EMBED_COLOUR)));
    // A colour set from outside (a preset, Reset) moves the square and the bar too.
    Effect::new(move |_| {
        if let Some(c) = value.get() {
            if hsv_to_rgb(hsv.get_untracked().0, hsv.get_untracked().1, hsv.get_untracked().2) != c {
                hsv.set(rgb_to_hsv(c));
            }
        }
    });
    let form = form_signal();
    let store_now = saved();
    let list_sig: RwSignal<Vec<u32>> = store_now.list.clone().into();
    let can_save: RwSignal<bool> = store_now.can.clone().into();
    let store_now = StoredValue::new(store_now);
    let text = move || value.get().map_or(String::new(), |c| show(c, form.get()));
    let pick = move |c: Option<u32>| set.run(c);
    let from_sv = move |e: &ev::PointerEvent| {
        let Some(t) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
        let r = t.get_bounding_client_rect();
        let s = ((e.client_x() as f64 - r.left()) / r.width()).clamp(0.0, 1.0);
        let v = 1.0 - ((e.client_y() as f64 - r.top()) / r.height()).clamp(0.0, 1.0);
        hsv.update(|x| (x.1, x.2) = (s, v));
        let (h, s, v) = hsv.get_untracked();
        pick(Some(hsv_to_rgb(h, s, v)));
    };
    let is_saved = move || value.get().is_some_and(|c| list_sig.with(|l| l.contains(&c)));
    let toggle_saved = move |_| {
        let Some(c) = value.get_untracked() else { return };
        list_sig.update(|l| {
            if let Some(i) = l.iter().position(|x| *x == c) {
                l.remove(i);
            } else if l.len() < SAVED_MAX {
                l.push(c);
            }
        });
        keep(&store_now.get_value());
    };
    let full = move || !is_saved() && list_sig.with(|l| l.len() >= SAVED_MAX);
    let swatch = move |c: Option<u32>| {
        let name = c.map_or("No colour".to_string(), |c| format!("#{c:06X}"));
        view! {
            <button class:none=c.is_none() class:on=move || value.get() == c title=name.clone() aria-label=name
                style=c.map(|c| format!("background:#{c:06x}")) on:click=move |_| pick(c)></button>
        }
    };
    let reset = move || pick(default);
    let changed = move || default.is_some() && value.get() != default || default.is_none() && value.get().is_some();
    let form_btn = move |f: Form, name: &'static str, key: &'static str| {
        view! { <button class:on=move || form.get() == f on:click=move |_| choose_form(f, key)>{name}</button> }
    };
    view! {
        <div class="sv" style=move || format!("--h:{}", hsv.get().0) on:pointerdown=move |e| { if let Some(t) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) { let _ = t.set_pointer_capture(e.pointer_id()); } from_sv(&e) }
            on:pointermove=move |e| if e.buttons() & 1 == 1 { from_sv(&e) }>
            <i style=move || { let (_, s, v) = hsv.get(); format!("left:{}%;top:{}%", s * 100.0, (1.0 - v) * 100.0) }></i></div>
        <input type="range" class="hue" min="0" max="359" aria-label="hue" prop:value=move || hsv.get().0.round().to_string()
            on:input=move |e| { let h = event_target_value(&e).parse().unwrap_or(0.0); hsv.update(|x| x.0 = h); let (h, s, v) = hsv.get_untracked(); pick(Some(hsv_to_rgb(h, s, v))) } />
        <div class="cform"><div class="seg" role="group" aria-label="colour form">{form_btn(Form::Hex, "Hex", "hex")}{form_btn(Form::Rgb, "RGB", "rgb")}{form_btn(Form::Hsl, "HSL", "hsl")}</div>
            <span class="sp"></span>
            <button class="ghost" disabled=move || !changed() title="Back to Brim's colour" on:click=move |_| reset()>"Reset"</button></div>
        <div class="hexrow"><i class:none=move || value.get().is_none() style=move || value.get().map(|c| format!("background:#{c:06X}"))></i>
            <input aria-label="colour value" placeholder=move || default.map_or("No colour".to_string(), |c| show(c, form.get())) prop:value=text
                on:change=move |e| {
                    let v = event_target_value(&e);
                    if v.trim().is_empty() { reset(); return }
                    match parse(&v) {
                        Some(c) => pick(Some(c)),
                        // Not a colour: the box shows the colour it had.
                        None => if let Some(t) = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) { t.set_value(&text()) },
                    }
                } /></div>
        <div class="sw10">{PRESETS.map(|c| swatch(Some(c))).collect_view()}{none.then(|| swatch(None))}</div>
        <Show when=move || can_save.get()>
        <small class="cs-head">"Saved"<span class="sp"></span>
            <Show when=move || value.get().is_some()><button class="ghost" disabled=full title=move || full().then(|| format!("{SAVED_MAX} colours are saved: remove one first")) on:click=toggle_saved>{move || if is_saved() { "Remove" } else { "Save" }}</button></Show></small>
        {move || if list_sig.with(Vec::is_empty) {
            view! { <p class="muted small">"Press Save to keep a colour here, for every colour box."</p> }.into_any()
        } else {
            view! { <div class="sw10">{list_sig.get().into_iter().map(|c| swatch(Some(c))).collect_view()}</div> }.into_any()
        }}
        </Show>
    }
}

/// The colour box of a setting: the swatch and the value; a click opens the picker.
#[component]
pub fn ColorField(
    value: Signal<Option<u32>>,
    set: Callback<Option<u32>>,
    default: Option<u32>,
    #[prop(optional)] none: bool,
    #[prop(optional, into)] disabled: Signal<bool>,
    #[prop(optional, into)] label: String,
) -> impl IntoView {
    let open = RwSignal::new(None::<(f64, f64)>);
    // Escape closes the popup. The listener goes when the box goes.
    let esc = leptos::leptos_dom::helpers::window_event_listener(ev::keydown, move |e: ev::KeyboardEvent| {
        if e.key() == "Escape" && open.try_get_untracked().flatten().is_some() {
            open.try_set(None);
        }
    });
    on_cleanup(move || esc.remove());
    let on_click = move |e: ev::MouseEvent| {
        let Some(t) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
        let r = t.get_bounding_client_rect();
        open.set(Some(crate::msgparts::place(r.left(), r.bottom())));
    };
    let form = form_signal();
    let shown = move || value.get().map_or("No colour".to_string(), |c| show(c, form.get()));
    view! {
        <button class="cfield" aria-label=label disabled=move || disabled.get() on:click=on_click>
            <i class:none=move || value.get().is_none() style=move || value.get().map(|c| format!("background:#{c:06X}"))></i>
            <span>{shown}</span>
        </button>
        {move || open.get().map(|(left, top)| {
            let el = NodeRef::<leptos::html::Div>::new();
            Effect::new(move |_| { value.track(); crate::msgparts::fit(el) });
            view! {
                <Portal>
                    <div class="popbg" on:click=move |_| open.set(None)></div>
                    <div node_ref=el class="pop cpop" role="dialog" style=format!("left:{left}px;top:{top}px")>
                        <ColorBody value set default none />
                    </div>
                </Portal>
            }
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_form() {
        for t in ["#0D9DF8", "0d9df8", "13, 157, 248", "rgb(13 157 248)", "RGB(13,157,248)"] {
            assert_eq!(parse(t), Some(0x0d9df8), "{t}");
        }
        assert_eq!(parse("#0df"), Some(0x00ddff));
        assert_eq!(parse("hsl(0, 100%, 50%)"), Some(0xff0000));
        assert_eq!(parse("300, 1, 1"), None);
        assert_eq!(parse("#12345"), None);
        assert_eq!(parse("red"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn forms_round_trip() {
        for c in [0x0d9df8, 0xff0000, 0x000000, 0xffffff, 0x646566, 0x32cf7e] {
            let (h, s, l) = rgb_to_hsl(c);
            let back = hsl_to_rgb(h, s, l);
            assert_eq!(back, c, "{c:06x}");
            assert_eq!(parse(&show(c, Form::Rgb)), Some(c));
            assert_eq!(parse(&show(c, Form::Hex)), Some(c));
            // The HSL text is rounded to whole numbers, so only the colour of the same text comes back.
            assert_eq!(parse(&show(c, Form::Hsl)).map(|b| show(b, Form::Hsl)), Some(show(c, Form::Hsl)));
        }
    }
}
