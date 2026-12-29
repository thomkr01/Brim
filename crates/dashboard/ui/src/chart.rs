//! `Chart`: bars, a line or a ring for the stats pages (server page and bot owner page). Drawn as inline
//! SVG, no library. One series is one bar per step; several series stack, the biggest at the
//! bottom. Each kind has its own plain chart colour (`kind_colour`), the same in every chart. A
//! hover label per bar, a fixed height so nothing moves when data arrives, and no animation.
use crate::common::Working;
use crate::stat_cards::Graph;
use leptos::prelude::*;
use serde_json::Value;

/// Kinds drawn at most (one colour each); the smaller ones join "Other", in grey.
const MAX_SERIES: usize = COLOURS;
/// Chart colours `.chart .c0` to `.c6` in `style.css`; `OTHER` is the quiet grey of "Other".
const COLOURS: usize = 7;
const OTHER: usize = 7;
/// Kinds with a colour of their own, so the common ones look the same in every chart.
const FIXED: [(&str, usize); 6] = [
    ("ban", 1),
    ("softban", 2),
    ("kick", 4),
    ("timeout", 3),
    ("warn", 0),
    ("quarantine", 5),
];

/// What a chart draws: the start of the first bar (unix seconds), the step (`hour`, `day`, `week`
/// or `month`) and each series by name with one number per bar.
#[derive(Clone, PartialEq, Default)]
pub struct ChartData {
    pub from: f64,
    pub step: String,
    pub series: Vec<(String, Vec<i64>)>,
}

impl ChartData {
    /// From the answer of the stats API: the series whose name `keep` accepts (a topic is a kind
    /// prefix, such as `giveaway_`; a split by cause keeps all). Levels (members, servers) are not
    /// bars and are left out.
    pub fn from_api(v: &Value, keep: impl Fn(&str) -> bool) -> Self {
        Self::pick(v, keep, false)
    }

    /// Every series added into one named `name` (a card shown as a sum).
    pub fn summed(mut self, name: &str) -> Self {
        let n = self.series.iter().map(|(_, p)| p.len()).max().unwrap_or(0);
        let mut all = vec![0; n];
        for (_, p) in &self.series {
            for (i, v) in p.iter().enumerate() {
                all[i] += v;
            }
        }
        self.series = if n == 0 {
            vec![]
        } else {
            vec![(name.to_string(), all)]
        };
        self
    }

    /// The levels of the answer (members now, servers now), for a line.
    pub fn from_levels(v: &Value, keep: impl Fn(&str) -> bool) -> Self {
        Self::pick(v, keep, true)
    }

    fn pick(v: &Value, keep: impl Fn(&str) -> bool, levels: bool) -> Self {
        let series = v["kinds"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, c)| (c["gauge"] == true) == levels && keep(k))
            .map(|(k, c)| {
                let pts = c["series"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| n.as_i64().unwrap_or(0))
                    .collect();
                (k.clone(), pts)
            })
            .collect();
        ChartData {
            from: v["from"].as_f64().unwrap_or(0.0),
            step: v["step"].as_str().unwrap_or("day").to_string(),
            series,
        }
    }
}

/// The name of a kind or cause as the dashboard writes it: a system or page name it already has
/// (`join_raid` is "Join Raid", `catch` is "Golden Channel", `discord_automod` is "Discord
/// built-in AutoMod"), else the words of the key (`raid_caught` reads "Raid caught").
pub fn display_name(k: &str) -> String {
    // A cause with `_heat` is the heat part of a system: `automod_heat` is "Auto Mod heat".
    if let Some(sys) = k.strip_suffix("_heat").filter(|s| !s.is_empty()) {
        return format!("{} heat", display_name(sys));
    }
    let flat = |s: &str| s.replace('_', "");
    if let Some((_, t, _, _)) = crate::pages::SYSTEMS
        .iter()
        .find(|(s, ..)| flat(s) == flat(k))
    {
        return t.to_string();
    }
    // An action is named like the others (Ban, Kick), not like its page ("Quarantined").
    if k == "quarantine" {
        return crate::common::sentence(k);
    }
    let page = crate::title(k);
    if page == k.replace('_', " ") {
        crate::common::sentence(k)
    } else {
        page
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The label of bar `i`. Days, weeks and months are UTC (a count day is a UTC day); an hour shows
/// in the viewer's own time.
fn bar_label(from: f64, step: &str, i: usize) -> String {
    let at = |ms: f64| js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let day = |d: &js_sys::Date| {
        format!(
            "{} {}",
            d.get_utc_date(),
            MONTHS[d.get_utc_month() as usize % 12]
        )
    };
    let ms = from * 1000.0;
    match step {
        "hour" => {
            let d = at(ms + i as f64 * 3_600_000.0);
            format!(
                "{} {}, {:02}:{:02}",
                d.get_date(),
                MONTHS[d.get_month() as usize % 12],
                d.get_hours(),
                d.get_minutes()
            )
        }
        "week" => {
            let a = at(ms + i as f64 * 7.0 * 86_400_000.0);
            let b = at(ms + (i as f64 * 7.0 + 6.0) * 86_400_000.0);
            format!("{} to {}", day(&a), day(&b))
        }
        "month" => {
            let d = at(ms);
            d.set_utc_month(d.get_utc_month() + i as u32);
            format!(
                "{} {}",
                MONTHS[d.get_utc_month() as usize % 12],
                d.get_utc_full_year()
            )
        }
        _ => day(&at(ms + i as f64 * 86_400_000.0)),
    }
}

/// The scale top: the smallest of 4, 6, 8, 10, 12, 16, 20, 30, 40, 60, 80, then 1, 1.5, 2, 3, 4, 6
/// and 8 times a power of ten from 100, that holds `max`. Every half is a whole number, and the
/// highest bar fills at least two thirds of the height.
fn nice(max: i64) -> i64 {
    const SMALL: [i64; 11] = [4, 6, 8, 10, 12, 16, 20, 30, 40, 60, 80];
    if let Some(t) = SMALL.into_iter().find(|t| *t >= max) {
        return t;
    }
    let mut p = 100;
    loop {
        for m in [2, 3, 4, 6, 8, 10, 15, 20, 30, 40, 60, 80] {
            // m is in tenths of p: 10 is 1 times p, 15 is 1.5 times p
            if p * m / 10 >= max {
                return p * m / 10;
            }
        }
        p *= 10;
    }
}

fn short(n: i64) -> String {
    match n {
        n if n >= 1_000_000 && n % 1_000_000 == 0 => format!("{}M", n / 1_000_000),
        n if n >= 1_000 && n % 1_000 == 0 => format!("{}k", n / 1_000),
        n => n.to_string(),
    }
}

/// The series to draw: biggest first, the small ones joined into "Other".
fn ranked(series: &[(String, Vec<i64>)]) -> Vec<(String, Vec<i64>)> {
    let mut s: Vec<_> = series
        .iter()
        .filter(|(_, p)| p.iter().any(|n| *n != 0))
        .cloned()
        .collect();
    s.sort_by_key(|(_, p)| std::cmp::Reverse(p.iter().sum::<i64>()));
    if s.len() > MAX_SERIES {
        let rest = s.split_off(MAX_SERIES);
        let n = rest.iter().map(|(_, p)| p.len()).max().unwrap_or(0);
        let mut other = vec![0; n];
        for (_, p) in &rest {
            for (i, v) in p.iter().enumerate() {
                other[i] += v;
            }
        }
        s.push(("Other".into(), other));
    }
    s
}

/// The colour of each series: a kind keeps its colour (a fixed one, else from its name), and
/// moves to the next free colour only when another kind in the same chart has it. "Other" is grey.
fn colours(names: &[&str]) -> Vec<usize> {
    let hash = |n: &str| {
        n.bytes()
            .fold(7usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))
            % COLOURS
    };
    let mut out = vec![OTHER; names.len()];
    let mut used = [false; COLOURS];
    // Fixed kinds first, then the rest in order.
    for fixed in [true, false] {
        for (i, n) in names.iter().enumerate().filter(|(_, n)| **n != "Other") {
            let f = FIXED.iter().find(|(k, _)| k == n).map(|(_, c)| *c);
            if f.is_some() != fixed {
                continue;
            }
            let mut c = f.unwrap_or_else(|| hash(n));
            for _ in 0..COLOURS {
                if !used[c] {
                    break;
                }
                c = (c + 1) % COLOURS;
            }
            used[c] = true;
            out[i] = c;
        }
    }
    out
}

fn colour_class(c: usize) -> String {
    if c == OTHER {
        "cother".into()
    } else {
        format!("c{c}")
    }
}

#[component]
pub fn Chart(
    #[prop(into)] data: Signal<ChartData>,
    /// Shows the loading sign over the (empty) graph.
    #[prop(into, optional)]
    loading: Signal<bool>,
    /// Bars (the default), a line, or a ring of the totals.
    #[prop(optional)]
    graph: Graph,
) -> impl IntoView {
    if graph == Graph::Pie {
        return view! { <Ring data loading /> }.into_any();
    }
    let hover = RwSignal::new(None::<usize>);
    let series = Memo::new(move |_| data.with(|d| ranked(&d.series)));
    let bars = move || {
        data.with(|d| {
            d.series
                .iter()
                .map(|(_, p)| p.len())
                .max()
                .unwrap_or(0)
                .max(1)
        })
    };
    let top = move || series.with(|s| nice(scale_max(s, graph == Graph::Line)));
    let empty = move || series.with(|s| s.is_empty());
    let colour =
        move || series.with(|s| colours(&s.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>()));
    let drawn = {
        move || {
            let (n, top) = (bars(), top() as f64);
            let cs = colour();
            if graph == Graph::Line {
                return series.with(|s| {
                    s.iter()
                        .enumerate()
                        .map(|(i, (_, p))| view! { <polyline class=colour_class(cs[i]) points=line_points(p, n, top) /> }.into_any())
                        .collect::<Vec<_>>()
                });
            }
            let mut out = vec![];
            for j in 0..n {
                let mut base = 0.0;
                series.with(|s| {
                    for (i, (_, p)) in s.iter().enumerate() {
                        let v = p.get(j).copied().unwrap_or(0);
                        if v <= 0 {
                            continue;
                        }
                        let h = v as f64 / top * 100.0;
                        out.push(view! { <rect class=colour_class(cs[i]) x=format!("{}", j * 10 + 1) y=format!("{:.2}", 100.0 - base - h) width="8" height=format!("{h:.2}") /> }.into_any());
                        base += h;
                    }
                });
            }
            out
        }
    };
    let tip = move || {
        let i = hover.get()?;
        let d = data.get();
        let cs = colour();
        let rows: Vec<(usize, String, i64)> = series.with(|s| {
            let mut r: Vec<_> = s
                .iter()
                .enumerate()
                .map(|(n, (name, p))| (cs[n], name.clone(), p.get(i).copied().unwrap_or(0)))
                .filter(|r| r.2 != 0)
                .collect();
            r.reverse();
            r
        });
        // A line is not stacked: each row stands alone, so there is no total.
        let total: i64 = rows.iter().map(|r| r.2).sum();
        let lined = graph == Graph::Line;
        let n = bars() as f64;
        let left = ((i as f64 + 0.5) / n * 100.0).clamp(20.0, 80.0);
        Some(view! {
            <div class="chart-tip" style=format!("left:{left:.1}%")>
                <b>{bar_label(d.from, &d.step, i)}</b>
                {rows.iter().map(|(s, name, v)| view! { <span class="chart-row"><i class=colour_class(*s)></i>{display_name(name)}<b>{v.to_string()}</b></span> }).collect_view()}
                {(rows.len() != 1 && !lined).then(|| view! { <span class="chart-row chart-total">{if rows.is_empty() { "Nothing counted" } else { "Total" }}<b>{total.to_string()}</b></span> })}
            </div>
        })
    };
    view! {
        <div class="chart">
            <div class="chart-body">
                <div class="chart-y"><span>{move || if empty() { String::new() } else { short(top()) }}</span><span>{move || if empty() { String::new() } else { short(top() / 2) }}</span><span>"0"</span></div>
                <div class="chart-plot" on:pointerleave=move |_| hover.set(None)>
                    <div class="chart-cols" style=move || format!("grid-template-columns:repeat({},1fr)", bars())>
                        {move || (0..bars()).map(|i| view! { <i class:on=move || hover.get() == Some(i) on:pointerenter=move |_| hover.set(Some(i)) on:pointerdown=move |_| hover.set(Some(i))></i> }).collect_view()}
                    </div>
                    <svg class:line=graph == Graph::Line viewBox=move || format!("0 0 {} 100", bars() * 10) preserveAspectRatio="none" aria-hidden="true">
                        <line class="grid" x1="0" x2=move || (bars() * 10).to_string() y1="0" y2="0" />
                        <line class="grid" x1="0" x2=move || (bars() * 10).to_string() y1="50" y2="50" />
                        <line class="grid" x1="0" x2=move || (bars() * 10).to_string() y1="100" y2="100" />
                        {drawn}
                    </svg>
                    {tip}
                    <Show when=move || loading.get()><div class="chart-note"><span><Working /></span></div></Show>
                    <Show when=move || empty() && !loading.get()><div class="chart-note muted"><span>"Nothing counted in this time yet."</span></div></Show>
                </div>
            </div>
            <div class="chart-x"><span>{move || data.with(|d| bar_label(d.from, &d.step, 0))}</span><span>{move || data.with(|d| bar_label(d.from, &d.step, bars() - 1))}</span></div>
            <div class="chart-legend">
                {move || { let cs = colour(); series.with(|s| (s.len() > 1).then(|| s.iter().enumerate().map(|(i, (name, _))| view! { <span class="chip"><i class=colour_class(cs[i])></i>{display_name(name)}</span> }).collect_view())) }}
            </div>
        </div>
    }
    .into_any()
}

/// The highest value the scale has to reach: the highest stack of a bar chart, or the highest
/// single point of a line.
fn scale_max(s: &[(String, Vec<i64>)], lines: bool) -> i64 {
    let n = s.iter().map(|(_, p)| p.len()).max().unwrap_or(0);
    (0..n)
        .map(|i| {
            let at = s.iter().map(|(_, p)| p.get(i).copied().unwrap_or(0));
            if lines {
                at.max().unwrap_or(0)
            } else {
                at.sum::<i64>()
            }
        })
        .max()
        .unwrap_or(0)
}

/// The points of one line in the chart's own units (10 wide per step, 100 high): each at the
/// middle of its step. One point only is drawn as a short flat stroke, so it is still seen.
fn line_points(p: &[i64], n: usize, top: f64) -> String {
    let y = |v: i64| 100.0 - (v.max(0) as f64 / top * 100.0);
    match p.len() {
        0 => String::new(),
        1 => format!("{:.0},{:.2} {:.0},{:.2}", 2, y(p[0]), n * 10 - 2, y(p[0])),
        _ => p
            .iter()
            .enumerate()
            .map(|(i, v)| format!("{},{:.2}", i * 10 + 5, y(*v)))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// The slices of a ring: each series' total over the whole time, the biggest first, small ones in
/// "Other"; a total of nothing or less is not a slice.
fn slices(series: &[(String, Vec<i64>)]) -> Vec<(String, i64)> {
    ranked(series)
        .into_iter()
        .map(|(n, p)| (n, p.iter().sum::<i64>()))
        .filter(|(_, t)| *t > 0)
        .collect()
}

/// The ring: one slice per series with a thin gap between, the total in the middle, and a legend
/// with each name, its number and its share (so a slice reads without its colour).
#[component]
fn Ring(
    #[prop(into)] data: Signal<ChartData>,
    #[prop(into, optional)] loading: Signal<bool>,
) -> impl IntoView {
    let hover = RwSignal::new(None::<usize>);
    let parts = Memo::new(move |_| data.with(|d| slices(&d.series)));
    let colour =
        move || parts.with(|s| colours(&s.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>()));
    let total = move || parts.with(|s| s.iter().map(|(_, t)| t).sum::<i64>());
    let empty = move || parts.with(|s| s.is_empty());
    let share = move |t: i64| t as f64 * 100.0 / total().max(1) as f64;
    let arcs = move || {
        let cs = colour();
        let mut start = 0.0;
        parts.with(|s| {
            s.iter()
                .enumerate()
                .map(|(i, (_, t))| {
                    let (from, len) = (start, share(*t));
                    start += len;
                    // A thin gap in the page colour between slices; a lone slice is a whole ring.
                    let gap = if s.len() > 1 { 0.6_f64.min(len / 2.0) } else { 0.0 };
                    view! { <circle class=colour_class(cs[i]) class:on=move || hover.get() == Some(i) cx="21" cy="21" r="15.9155" stroke-dasharray=format!("{:.3} {:.3}", len - gap, 100.0 - len + gap) stroke-dashoffset=format!("{:.3}", 25.0 - from) on:pointerenter=move |_| hover.set(Some(i)) on:pointerleave=move |_| hover.set(None) /> }
                })
                .collect_view()
        })
    };
    let middle = move || match hover.get().and_then(|i| parts.with(|s| s.get(i).cloned())) {
        Some((n, t)) => (display_name(&n), short(t)),
        None => ("Total".to_string(), short(total())),
    };
    view! {
        <div class="chart donut">
            <div class="donut-body">
                <div class="donut-plot">
                    <svg viewBox="0 0 42 42" aria-hidden="true">{arcs}</svg>
                    <div class="donut-middle"><b>{move || middle().1}</b><span>{move || middle().0}</span></div>
                    <Show when=move || loading.get()><div class="chart-note"><span><Working /></span></div></Show>
                    <Show when=move || empty() && !loading.get()><div class="chart-note muted"><span>"Nothing counted in this time yet."</span></div></Show>
                </div>
                <div class="donut-legend">
                    {move || { let cs = colour(); parts.with(|s| s.iter().enumerate().map(|(i, (name, t))| view! { <span class="chart-row" class:on=move || hover.get() == Some(i) on:pointerenter=move |_| hover.set(Some(i)) on:pointerleave=move |_| hover.set(None)><i class=colour_class(cs[i])></i>{display_name(name)}<b>{short(*t)}</b><em>{format!("{:.0}%", share(*t))}</em></span> }).collect_view()) }}
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_top_is_a_round_number() {
        for (max, want) in [
            (0, 4),
            (3, 4),
            (5, 6),
            (9, 10),
            (11, 12),
            (13, 16),
            (21, 30),
            (41, 60),
            (81, 100),
            (110, 150),
            (151, 200),
            (215, 300),
            (301, 400),
            (1999, 2000),
            (2001, 3000),
        ] {
            assert_eq!(nice(max), want, "{max}");
        }
        // Every half is whole and the highest bar fills two thirds of the height or more.
        for max in 5..20_000 {
            let top = nice(max);
            assert_eq!(top % 2, 0, "{max}");
            assert!(max * 3 >= top * 2 - 2, "{max} under {top}");
        }
    }

    #[test]
    fn names_come_from_the_dashboard() {
        for (key, want) in [
            ("join_raid", "Join Raid"),
            ("joingate", "Join Gate"),
            ("automod", "Auto Mod"),
            ("automod_heat", "Auto Mod heat"),
            ("heat", "Heat"),
            ("antinuke", "Anti Nuke"),
            ("catch", "Golden Channel"),
            ("raider_list", "Raider List"),
            ("discord_automod", "Discord built-in AutoMod"),
            ("staff", "Staff"),
            ("quarantine", "Quarantine"),
            ("raid_caught", "Raid caught"),
            ("Other", "Other"),
        ] {
            assert_eq!(display_name(key), want, "{key}");
        }
    }

    #[test]
    fn small_series_join_other_and_the_biggest_comes_first() {
        let s: Vec<_> = (0..12).map(|i| (format!("k{i}"), vec![i, 1])).collect();
        let r = ranked(&s);
        assert_eq!(r.len(), MAX_SERIES + 1);
        assert_eq!(r[0].0, "k11");
        assert_eq!(r[MAX_SERIES].0, "Other");
        // Nothing is lost: the total over all bars is the same.
        let sum = |v: &[(String, Vec<i64>)]| v.iter().flat_map(|(_, p)| p).sum::<i64>();
        assert_eq!(sum(&r), sum(&s));
        // A series of only zeros is not drawn.
        assert_eq!(ranked(&[("a".into(), vec![0, 0])]).len(), 0);
    }

    #[test]
    fn a_kind_keeps_its_colour_and_other_is_grey() {
        let c = colours(&["ban", "kick", "raid_caught", "Other"]);
        assert_eq!((c[0], c[1], c[3]), (1, 4, OTHER));
        // The six kinds of moderation keep theirs, whichever of them a chart has.
        let c = colours(&["quarantine", "warn", "softban", "timeout", "kick", "ban"]);
        assert_eq!(c, [5, 0, 2, 3, 4, 1]);
        assert_eq!(colours(&["quarantine"]), [5]);
        // The same kind has the same colour in another chart, next to other kinds.
        assert_eq!(colours(&["timeout", "ban"])[1], 1);
        assert_eq!(
            colours(&["raid_caught"])[0],
            colours(&["raid_caught", "lockdown"])[0]
        );
        // No two kinds of one chart share a colour.
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        let mut c = colours(&names);
        c.sort();
        c.dedup();
        assert_eq!(c.len(), 7);
    }

    #[test]
    fn a_line_scales_to_its_highest_point_not_to_a_stack() {
        let s = vec![("a".to_string(), vec![5, 1]), ("b".to_string(), vec![5, 9])];
        assert_eq!(scale_max(&s, false), 10);
        assert_eq!(scale_max(&s, true), 9);
        assert_eq!(scale_max(&[], true), 0);
    }

    #[test]
    fn a_line_has_a_point_in_the_middle_of_each_step() {
        assert_eq!(
            line_points(&[0, 50, 100], 3, 100.0),
            "5,100.00 15,50.00 25,0.00"
        );
        // One point is a short flat stroke, none is nothing.
        assert_eq!(line_points(&[50], 1, 100.0), "2,50.00 8,50.00");
        assert_eq!(line_points(&[], 3, 100.0), "");
        // A negative correction does not draw below the floor.
        assert_eq!(line_points(&[-5, 5], 2, 10.0), "5,100.00 15,50.00");
    }

    #[test]
    fn a_ring_has_one_slice_per_series_with_something_in_it() {
        let s = vec![
            ("ban".to_string(), vec![1, 2]),
            ("kick".to_string(), vec![5, 0]),
            ("warn".to_string(), vec![0, 0]),
            ("timeout".to_string(), vec![-1, -1]),
        ];
        // Biggest first; an empty or negative total is not a slice.
        assert_eq!(
            slices(&s),
            vec![("kick".to_string(), 5), ("ban".to_string(), 3)]
        );
        // More than seven series: the small ones are one "Other" slice, nothing is lost.
        let many: Vec<_> = (1..=10).map(|i| (format!("k{i}"), vec![i])).collect();
        let r = slices(&many);
        assert_eq!(r.len(), MAX_SERIES + 1);
        assert_eq!(r.last().unwrap().0, "Other");
        assert_eq!(r.iter().map(|(_, t)| t).sum::<i64>(), 55);
    }

    #[test]
    fn levels_and_counts_are_read_apart() {
        let v = serde_json::json!({"from": 0, "step": "day", "kinds": {
            "ban": {"gauge": false, "series": [1, 2]},
            "members_total": {"gauge": true, "series": [10, 11]}}});
        let c = ChartData::from_api(&v, |_| true);
        assert_eq!(c.series, vec![("ban".to_string(), vec![1, 2])]);
        let l = ChartData::from_levels(&v, |_| true);
        assert_eq!(l.series, vec![("members_total".to_string(), vec![10, 11])]);
    }

    #[test]
    fn a_sum_adds_every_series_into_one() {
        let d = ChartData {
            from: 0.0,
            step: "day".into(),
            series: vec![("a".into(), vec![1, 2, 3]), ("b".into(), vec![4, 0, -1])],
        };
        assert_eq!(
            d.clone().summed("Bans").series,
            vec![("Bans".to_string(), vec![5, 2, 2])]
        );
        let none = ChartData {
            series: vec![],
            ..d
        };
        assert!(none.summed("x").series.is_empty());
    }
}
