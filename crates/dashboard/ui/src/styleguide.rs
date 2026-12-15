//! `#/ui`: every shared building block once, with the size tokens, so the look is judged in one place.
//! Not in the sidebar. Static sample content only: it reads no server data.
use crate::chart::{Chart, ChartData};
use crate::common::{AddButton, Brim, FoldArrow, Head, PageTabs, Pose, Tab, Working};
use crate::stat_cards::Graph;
use leptos::prelude::*;

/// (token, role) for the size table, smallest last.
const SIZES: &[(&str, &str)] = &[
    ("page-title", "Page title (32 px on a phone)"),
    ("figure", "Big figure (score, stats)"),
    ("section-title", "Heading: section and card titles"),
    ("ui", "Body text, buttons, inputs"),
    (
        "caption",
        "Small text: help lines, captions, chips, table headers, code",
    ),
];

/// Sample bars for the chart: `n` bars of `step` ending now, one series per name. A made-up
/// pattern (a slow rise, a weekly dip, a few spikes), the same on every load.
/// A sample for a ring: one made-up total per kind, as one bar.
fn totals(names: &[&str]) -> ChartData {
    let mut d = sample("day", 30, names);
    d.series = d
        .series
        .into_iter()
        .map(|(n, p)| (n, vec![p.iter().sum()]))
        .collect();
    d
}

/// A sample for a line: the levels reader for a level, else the counts reader.
fn lined(names: &[&str], n: usize, level: bool) -> ChartData {
    if !level {
        return sample("day", n, names);
    }
    // A level grows slowly and never falls to zero; it goes through the levels reader.
    let pts: Vec<i64> = (0..n as i64).map(|i| 1200 + i * 7 + (i % 5) * 3).collect();
    let kinds: serde_json::Map<String, serde_json::Value> = names
        .iter()
        .map(|k| {
            (
                k.to_string(),
                serde_json::json!({"gauge": true, "series": pts}),
            )
        })
        .collect();
    let now = (js_sys::Date::now() / 1000.0 / 86_400.0).floor() * 86_400.0;
    ChartData::from_levels(
        &serde_json::json!({"from": now - (n as f64 - 1.0) * 86_400.0, "step": "day", "kinds": kinds}),
        |_| true,
    )
}

fn sample(step: &str, n: usize, names: &[&str]) -> ChartData {
    let unit = if step == "hour" { 3_600.0 } else { 86_400.0 };
    let now = (js_sys::Date::now() / 1000.0 / unit).floor() * unit;
    // A week bar holds seven days, the last one ending today.
    let span = if step == "week" { 7.0 } else { 1.0 };
    let kinds: serde_json::Map<String, serde_json::Value> = names
        .iter()
        .enumerate()
        .map(|(k, name)| {
            let pts = (0..n)
                .map(|i| {
                    let x = (i * 7 + k * 13) % 11;
                    let base = (n - i) as i64 / 3 + (10 - k as i64 * 2).max(2);
                    let spike = if (i + k * 5) % 17 == 0 { 25 } else { 0 };
                    base * (k as i64 + 1) / 3 + x as i64 + spike
                })
                .collect();
            let pts: Vec<i64> = pts;
            (
                name.to_string(),
                serde_json::json!({"gauge": false, "series": pts}),
            )
        })
        .collect();
    // Through the reader of the stats API answer, so the sample draws what the pages will.
    ChartData::from_api(
        &serde_json::json!({"from": now - (n as f64 * span - 1.0) * unit, "step": step, "kinds": kinds}),
        |_| true,
    )
}

#[component]
pub fn StylePage() -> impl IntoView {
    let on = RwSignal::new(true);
    view! {
        <Head guild=String::new() page="Page".into() big="Page title".into() module=Some(("Module".to_string(), "#/ui".to_string())) />
        <div class="card">
            <h2>"Text sizes"</h2>
            <p class="muted">"Five sizes. A page uses these tokens, never its own size (CI checks style.css)."</p>
            {SIZES.iter().map(|(t, role)| view! {
                <div class="sg-size"><code>{format!("--fs-{t}")}</code><span class=format!("sg-fs-{t}")>{*role}</span></div>
            }).collect_view()}
        </div>
        <div class="cards"><div class="col">
            <div class="card">
                <h2>"Section title"</h2>
                <p class="muted">"Help text: one grey line that says what the section does."</p>
                <div class="row"><label>"Text field"</label><input aria-label="text field" placeholder="Type here" /></div>
                <div class="row"><label>"Select"</label><select aria-label="select"><option>"First choice"</option><option>"Second choice"</option></select></div>
                <div class="row tog" role="group" aria-label="toggle row sample">
                    <label>"Toggle row"<crate::common::Tip text="The info icon next to the name says what the switch does." /></label>
                    <input type="checkbox" class="sw" aria-label="toggle row" prop:checked=move || on.get() on:change=move |e| on.set(event_target_checked(&e)) />
                </div>
            </div>
            </div><div class="col">
            <div class="card">
                <h2>"Buttons"</h2>
                <p class="muted">"Orange only for the main button of a view."</p>
                <div class="row"><button>"Main action"</button><button class="ghost">"Quiet"</button><button class="go">"Turn on"</button><button class="danger">"Delete"</button></div>
                <div class="row"><button class="link">"Text link"</button><button disabled>"Disabled"</button><button class="ghost" aria-busy="true"><Working /></button></div>
                <h2>"Fold arrow"</h2>
                <p class="muted">"Every part that folds shows this arrow: down when closed, up when open."</p>
                <details class="more"><summary>"Closed"<FoldArrow /></summary><p>"The arrow turns up when the part opens."</p></details>
                <details class="more" open=true><summary>"Open"<FoldArrow /></summary><p>"Click to close it."</p></details>
                <h2>"Chips"</h2>
                <div class="row"><span class="chip">"Neutral"</span><span class="chip green">"On"</span><span class="chip blue">"Info"</span><span class="chip orange">"Warning"</span></div>
            </div>
        </div></div>
        <div class="card">
            <h2>"Tabs"</h2>
            <PageTabs tabs=vec![Tab::link("a", "Settings", "#/ui".into()), Tab::link("b", "Log", "#/ui".into()), Tab::link("c", "Blacklist", "#/ui".into())] active="a".to_string() />
            <div class="facts"><h2>"Stats"</h2><span class="stat"><span>"Members"</span><b>"1,204"</b></span><span class="stat"><span>"Cases"</span><b>"38"</b></span></div>
        </div>
        <div class="card empty pointing">
            <Pose pose=Brim::PointingRight />
            <div>
                <h3>"Nothing here yet"</h3>
                <p class="muted">"An empty list says what to do first."</p>
                <AddButton label="Add new item" />
            </div>
        </div>
        <div class="card">
            <h2>"Brim poses"</h2>
            <p class="muted">"Each pose means one thing and is used only there, beside text that says the same."</p>
            <div class="poses">{Brim::ALL.into_iter().map(|p| { let (name, rule) = p.rule(); view! { <figure><Pose pose=p /><figcaption><b>{name}</b><span class="muted">{rule}</span></figcaption></figure> } }).collect_view()}</div>
        </div>
        <div class="card">
            <h2>"All actions, 30 days"</h2>
            <p class="muted">"The sum of every kind, stacked. Each kind has its own plain chart colour, the same in every chart; the biggest is at the bottom."</p>
            <Chart data=sample("day", 30, &["ban", "timeout", "kick", "warn", "raid_caught", "purged_messages", "lockdown", "verify_failed"]) />
        </div>
        <div class="cards"><div class="col">
            <div class="card">
                <h2>"Bans by type, 30 days"</h2>
                <Chart data=sample("day", 30, &["staff", "automod", "joingate", "catch", "discord_app"]) />
            </div>
            <div class="card">
                <h2>"Forms, 12 weeks"</h2>
                <Chart data=sample("week", 12, &["form_response", "form_accepted", "form_denied", "form_withdrawn"]) />
            </div>
        </div><div class="col">
            <div class="card">
                <h2>"Giveaways, 24 hours"</h2>
                <Chart data=sample("hour", 24, &["giveaway_started", "giveaway_ended", "giveaway_cancelled"]) />
            </div>
            <div class="card">
                <h2>"Nothing counted"</h2>
                <Chart data=ChartData { from: 0.0, step: "day".into(), series: vec![("ban".into(), vec![0; 30])] } />
            </div>
            <div class="card">
                <h2>"Loading"</h2>
                <Chart data=ChartData::default() loading=true />
            </div>
        </div></div>
        <div class="cards"><div class="col">
            <div class="card">
                <h2>"Auto Mod actions by type, 30 days"</h2>
                <p class="muted">"A ring: the total in the middle, each type with its number and share."</p>
                <Chart graph=Graph::Pie data=totals(&["timeout", "kick", "ban", "warn"]) />
            </div>
            <div class="card">
                <h2>"Bans by source, 30 days"</h2>
                <Chart graph=Graph::Pie data=totals(&["staff", "automod", "joingate", "catch", "discord_app", "appeal", "raid_caught", "lockdown", "verify_failed"]) />
            </div>
        </div><div class="col">
            <div class="card">
                <h2>"Bans, 90 days"</h2>
                <p class="muted">"A sum over a long time as a line."</p>
                <Chart graph=Graph::Line data=lined(&["ban"], 90, false) />
            </div>
            <div class="card">
                <h2>"Members now, 90 days"</h2>
                <p class="muted">"A level (a value at a moment, not a sum) only draws as a line."</p>
                <Chart graph=Graph::Line data=lined(&["members_total"], 90, true) />
            </div>
            <div class="card">
                <h2>"Nothing counted"</h2>
                <Chart graph=Graph::Pie data=ChartData::default() />
            </div>
        </div></div>
        <div class="card"><h2>"Loading"</h2><p class="muted">"The one loading sign, for pages, panels and buttons."</p><Working /></div>
    }
}
