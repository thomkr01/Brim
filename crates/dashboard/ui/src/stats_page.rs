//! The statistics page of a server: the graph cards (`stat_cards`), the saved choices of the
//! server (`/stats/layout`) and the counts of all cards in one call (`/stats/batch`). Every staff
//! member sees the cards; Trusted Admins and above add, change, hide, move and reset them. The
//! same page is the bot owner's page of all servers (`owner`), with its own layout, the Servers
//! cards, a list of the most active servers, and a server filter.
use crate::chart::{display_name, Chart, ChartData};
use crate::common::*;
use crate::stat_cards::{
    graphs_for, topic, Graph, Premade, Shown, OWNER_PREMADE, PREMADE, RANGES, TOPICS,
};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

/// One card as the page holds it: a premade one (code) or one a person made (saved).
#[derive(Clone, PartialEq, Debug)]
struct Item {
    id: String,
    title: String,
    topic: String,
    cause: Option<String>,
    shown: Shown,
    graph: Graph,
    range: String,
    premade: bool,
}

impl Item {
    fn premade(p: &Premade) -> Self {
        Item {
            id: p.id.into(),
            title: p.title.into(),
            topic: p.topic.into(),
            cause: p.cause.map(Into::into),
            shown: p.shown,
            graph: p.graph,
            range: p.range.into(),
            premade: true,
        }
    }

    fn from_json(v: &Value) -> Option<Self> {
        let text = |k: &str| v[k].as_str().map(String::from);
        Some(Item {
            id: text("id")?,
            title: text("title")?,
            topic: text("topic")?,
            cause: text("cause"),
            shown: match v["shown"].as_str()? {
                "sum" => Shown::Sum,
                "split" => Shown::Split,
                _ => return None,
            },
            graph: match v["graph"].as_str()? {
                "bars" => Graph::Bars,
                "line" => Graph::Line,
                "pie" => Graph::Pie,
                _ => return None,
            },
            range: text("range")?,
            premade: false,
        })
    }

    fn to_json(&self) -> Value {
        let mut v = json!({
            "id": self.id, "title": self.title, "topic": self.topic,
            "shown": if self.shown == Shown::Sum { "sum" } else { "split" },
            "graph": match self.graph { Graph::Bars => "bars", Graph::Line => "line", Graph::Pie => "pie" },
            "range": self.range,
        });
        if let Some(c) = &self.cause {
            v["cause"] = json!(c);
        }
        v
    }

    /// What the batch route is asked for this card. A topic of one kind is asked as that kind, so
    /// its causes are the series; every other card is asked for all kinds (or one cause).
    fn ask(&self) -> Value {
        let mut v = json!({ "range": self.range });
        if let Some(k) = self.one_kind() {
            v["kind"] = json!(k);
        }
        if let Some(c) = &self.cause {
            v["feature"] = json!(c);
        }
        v
    }

    fn one_kind(&self) -> Option<&'static str> {
        let t = topic(&self.topic)?;
        (t.kinds.len() == 1 && !t.levels && self.cause.is_none()).then(|| t.kinds[0])
    }

    /// The numbers of the answer to [`Item::ask`], as the chart takes them.
    fn data(&self, answer: &Value) -> ChartData {
        let Some(t) = topic(&self.topic) else {
            return ChartData::default();
        };
        let all = self.one_kind().is_some();
        let kinds = t.kinds_for(self.cause.as_deref());
        let keep = |k: &str| all || kinds.is_empty() || kinds.contains(&k);
        let d = if t.levels {
            ChartData::from_levels(answer, keep)
        } else {
            ChartData::from_api(answer, keep)
        };
        if self.shown == Shown::Sum {
            d.summed(t.name)
        } else {
            d
        }
    }
}

/// What a server saved: its own cards, the order of the cards shown, the premade cards it hid.
#[derive(Clone, Default, PartialEq, Debug)]
struct Layout {
    custom: Vec<Item>,
    order: Vec<String>,
    hidden: Vec<String>,
}

impl Layout {
    fn from_json(v: &Value) -> Self {
        let ids = |k: &str| -> Vec<String> {
            v[k].as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        };
        Layout {
            custom: v["custom"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Item::from_json)
                .collect(),
            order: ids("order"),
            hidden: ids("hidden"),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "custom": self.custom.iter().map(Item::to_json).collect::<Vec<_>>(),
            "order": self.order,
            "hidden": self.hidden,
        })
    }

    /// Adds the server's own card `it`. A change of the premade card `from` is a copy that takes
    /// its place among the `shown` cards.
    fn add(&mut self, it: Item, from: Option<&Item>, shown: Vec<String>) {
        if let Some(f) = from.filter(|f| f.premade) {
            self.hidden.push(f.id.clone());
            // The order as shown: the stored one names only cards that were moved.
            self.order = shown;
            if let Some(p) = self.order.iter_mut().find(|o| **o == f.id) {
                *p = it.id.clone();
            }
        }
        self.custom.push(it);
    }

    /// The premade cards that are not hidden, then the server's own: the ones to ask the counts for.
    fn candidates(&self, owner: bool) -> Vec<Item> {
        let first: &[Premade] = if owner { OWNER_PREMADE } else { &[] };
        first
            .iter()
            .chain(PREMADE)
            .filter(|p| !self.hidden.iter().any(|h| h == p.id))
            .map(Item::premade)
            .chain(self.custom.iter().cloned())
            .collect()
    }

    /// The cards shown, in order. A premade card shows once its topic has counted anything (a
    /// server that never had a raid does not see the raid card); a card of the server's own always.
    /// Cards the order does not name keep their place after the named ones.
    fn shown(&self, ever: &[String], owner: bool) -> Vec<Item> {
        let counted = |it: &Item| {
            !it.premade
                || topic(&it.topic).is_some_and(|t| {
                    let kinds = t.kinds_for(it.cause.as_deref());
                    if kinds.is_empty() {
                        !ever.is_empty()
                    } else {
                        kinds.iter().any(|k| ever.iter().any(|e| e == k))
                    }
                })
        };
        let mut v: Vec<Item> = self.candidates(owner).into_iter().filter(counted).collect();
        v.sort_by_key(|it| {
            self.order
                .iter()
                .position(|o| *o == it.id)
                .unwrap_or(usize::MAX)
        });
        v
    }

    /// The premade cards the server hid, to bring back.
    fn hidden_cards(&self, owner: bool) -> Vec<Item> {
        let first: &[Premade] = if owner { OWNER_PREMADE } else { &[] };
        first
            .iter()
            .chain(PREMADE)
            .filter(|p| self.hidden.iter().any(|h| h == p.id))
            .map(Item::premade)
            .collect()
    }
}

/// The ids with `id` one place earlier or later.
fn layout_path(owner: bool, guild: &str) -> String {
    if owner {
        "/api/stats/layout".into()
    } else {
        format!("/api/guilds/{guild}/stats/layout")
    }
}

fn moved(ids: &[String], id: &str, up: bool) -> Vec<String> {
    let mut v = ids.to_vec();
    if let Some(i) = v.iter().position(|x| x == id) {
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        if let Some(j) = j.filter(|j| *j < v.len()) {
            v.swap(i, j);
        }
    }
    v
}

fn range_label(r: &str) -> &'static str {
    match r {
        "24h" => "24 hours",
        "7d" => "7 days",
        "30d" => "30 days",
        "90d" => "90 days",
        "365d" => "1 year",
        _ => "All time",
    }
}

fn graph_label(g: Graph) -> &'static str {
    match g {
        Graph::Bars => "Bars",
        Graph::Line => "Line",
        Graph::Pie => "Ring",
    }
}

/// The card form: a new card, or a change of a card (a premade one becomes the server's own copy).
#[derive(Clone, PartialEq)]
struct Edit {
    /// The card changed: `None` is a new one.
    from: Option<Item>,
    title: String,
    topic: String,
    shown: Shown,
    graph: Graph,
    range: String,
}

impl Edit {
    fn new() -> Self {
        Edit {
            from: None,
            title: String::new(),
            topic: "all".into(),
            shown: Shown::Sum,
            graph: Graph::Bars,
            range: "30d".into(),
        }
    }

    fn of(it: &Item) -> Self {
        Edit {
            from: Some(it.clone()),
            title: it.title.clone(),
            topic: it.topic.clone(),
            shown: it.shown,
            graph: it.graph,
            range: it.range.clone(),
        }
    }

    /// Keeps the choices that go together: a level is only a sum, and the graph is one that fits.
    fn fit(&mut self) {
        let Some(t) = topic(&self.topic) else { return };
        if t.levels {
            self.shown = Shown::Sum;
        }
        let ok = graphs_for(t, self.shown);
        if !ok.contains(&self.graph) {
            self.graph = ok[0];
        }
    }

    /// The card this makes; the title is made from the choices when left empty.
    fn item(&self, id: String) -> Item {
        let name = topic(&self.topic).map_or("", |t| t.name);
        let title = self.title.trim();
        Item {
            id,
            title: if title.is_empty() {
                format!("{name}, {}", range_label(&self.range))
            } else {
                title.chars().take(60).collect()
            },
            topic: self.topic.clone(),
            // A copy of a premade card keeps its cause; a card of the server's own keeps its own.
            cause: self.from.as_ref().and_then(|f| f.cause.clone()),
            shown: self.shown,
            graph: self.graph,
            range: self.range.clone(),
            premade: false,
        }
    }
}

/// The colour sets of a chart (`data-palette`, see style.css): "" is the normal one.
const PALETTES: [(&str, &str); 4] = [("", "Normal"), ("rg", "Red-green"), ("by", "Blue-yellow"), ("grey", "Greys")];
const PALETTE_KEY: &str = "stats-palette";

/// The saved choice, or Normal when nothing is saved or the browser blocks storage.
fn saved_palette() -> &'static str {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(PALETTE_KEY).ok().flatten())
        .and_then(|k| PALETTES.iter().map(|p| p.0).find(|p| *p == k))
        .unwrap_or("")
}

#[component]
pub fn Stats(guild: String, #[prop(optional)] owner: bool) -> impl IntoView {
    let g = StoredValue::new(guild);
    let access = use_context::<Access>();
    // The bot owner's page has no server, so no server access: the owner changes it.
    let admin = move || owner || access.is_some_and(|a| a.rank() >= 3);
    let (layout, ever) = (
        RwSignal::new(Layout::default()),
        RwSignal::new(Vec::<String>::new()),
    );
    let answers = RwSignal::new(Vec::<(String, Value)>::new());
    let (loaded, msg) = (RwSignal::new(false), Msg::default());
    let edit = RwSignal::new(None::<Edit>);
    let items = Memo::new(move |_| layout.with(|l| ever.with(|e| l.shown(e, owner))));
    // The owner page: the most active servers, and the one server the graphs are about (none: all).
    let top = RwSignal::new(Value::Null);
    let only = RwSignal::new(String::new());

    // Only the newest load counts: an older answer can hold another layout or another server.
    let seq = crate::common::Newest::new();
    let load = move || {
        if g.is_disposed() {
            return;
        }
        let mine = seq.start();
        let one = only.get_untracked();
        spawn_local(async move {
            let base = if owner {
                "/api/stats".to_string()
            } else {
                format!("/api/guilds/{}/stats", g.get_value())
            };
            let lay = match api("GET", &format!("{base}/layout"), None).await {
                Ok(v) => Layout::from_json(&v),
                Err(e) => return msg.err(e),
            };
            if !mine() {
                return;
            }
            // One call for every card that could show: it also says which kinds were ever counted.
            let cards = lay.candidates(owner);
            let mut body = json!({ "cards": cards.iter().map(Item::ask).collect::<Vec<_>>() });
            if owner && !one.is_empty() {
                // A number, not text: the route reads a server id.
                body["guild"] = one.parse::<i64>().map_or(Value::Null, |g| json!(g));
            }
            let answer = api("POST", &format!("{base}/batch"), Some(body)).await;
            if !mine() {
                return;
            }
            match answer {
                Ok(v) => {
                    let got = v["cards"].as_array().cloned().unwrap_or_default();
                    answers.set(cards.iter().map(|c| c.id.clone()).zip(got).collect());
                    ever.set(
                        v["ever"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect(),
                    );
                    // One server's answer has no list: keep the list the picker is made from.
                    if !v["top"].is_null() {
                        top.set(v["top"].clone());
                    }
                    layout.set(lay);
                    loaded.set(true);
                    msg.clear_error();
                }
                Err(e) => msg.err(e),
            }
        });
    };
    load();

    // The graph form as it opened.
    let start = StoredValue::new(None::<Edit>);
    let saving = RwSignal::new(false);
    // A change of the layout: saved whole, then the page reads everything again.
    let save = move |l: Layout, done: &'static str, form: bool| {
        saving.set(true);
        spawn_local(async move {
            match api(
                "PUT",
                &layout_path(owner, &g.get_value()),
                Some(l.to_json()),
            )
            .await
            {
                Ok(_) => {
                    // At once: the next change must build on this one, not on what `load` reads.
                    layout.try_set(l);
                    saving.try_set(false);
                    // The form stays open when its save is refused.
                    if form {
                        edit.try_set(None);
                    }
                    msg.done(done);
                    load()
                }
                Err(e) => {
                    saving.try_set(false);
                    msg.refused(e);
                    load()
                }
            }
        });
    };
    let shown_ids = move || items.get().into_iter().map(|i| i.id).collect::<Vec<_>>();
    // Whether the card form changes a card that `of` names.
    let changing = move |of: &dyn Fn(&Item) -> bool| {
        edit.try_with_untracked(|e| e.as_ref().and_then(|e| e.from.as_ref()).is_some_and(of)) == Some(true)
    };
    let hide = move |it: Item| {
        // The form of a card that goes closes with it.
        let open = changing(&|f| f.id == it.id);
        let mut l = layout.get_untracked();
        if it.premade {
            l.hidden.push(it.id.clone());
        } else {
            l.custom.retain(|c| c.id != it.id);
        }
        l.order.retain(|o| *o != it.id);
        save(l, if it.premade { "Hidden." } else { "Removed." }, open);
    };
    let shift = move |id: String, up: bool| {
        let mut l = layout.get_untracked();
        l.order = moved(&shown_ids(), &id, up);
        save(l, "Moved.", false);
    };
    let restore = move |id: String| {
        let mut l = layout.get_untracked();
        l.hidden.retain(|h| *h != id);
        save(l, "Added back.", false);
    };
    let reset = move |_| {
        ask(
            Ask::new("Back to the premade graphs?")
                .text("Your own graphs, their order and the hidden ones are removed.")
                .yes("Reset")
                .danger(),
            move |_| {
                saving.set(true);
                let path = layout_path(owner, &g.get_value());
                spawn_local(async move {
                    let answer = api("DELETE", &path, None).await;
                    saving.try_set(false);
                    match answer {
                        Ok(_) => {
                            layout.try_set(Layout::default());
                            // A graph of their own is gone, and its form with it.
                            if changing(&|f| !f.premade) {
                                edit.try_set(None);
                            }
                            msg.done("Back to the premade graphs.");
                            load()
                        }
                        Err(e) => {
                            msg.refused(e);
                            load()
                        }
                    }
                });
            },
        )
    };
    let store = move |e: Edit| {
        // A change built before the one on its way is stored would undo it.
        if saving.get_untracked() {
            return;
        }
        let mut l = layout.get_untracked();
        if e.from.is_none() && l.custom.len() >= 24 {
            return msg.err("At most 24 graphs of your own. Remove one first.");
        }
        let own = e.from.as_ref().filter(|f| !f.premade).map(|f| f.id.clone());
        let id = own
            .clone()
            .unwrap_or_else(|| format!("c{}", js_sys::Date::now() as u64));
        let it = e.item(id.clone());
        match own {
            Some(old) => {
                if let Some(c) = l.custom.iter_mut().find(|c| c.id == old) {
                    *c = it;
                }
            }
            None => l.add(it, e.from.as_ref(), shown_ids()),
        }
        save(l, "Saved.", true);
    };
    let editor = crate::guard::guard(
        move || {
            edit.try_with_untracked(|e| e.is_some() && start.try_with_value(|s| s != e) == Some(true))
                == Some(true)
        },
        move || saving.try_get_untracked() == Some(true),
        || None,
        move || {
            if let Some(e) = edit.get_untracked() {
                store(e)
            }
        },
    )
    .discard(move || {
        edit.try_set(None);
    })
    .editor();
    let open_form = move |e: Edit| {
        // The open card again: nothing to do, and a save before it would be undone.
        let id = |e: &Edit| e.from.as_ref().map(|f| f.id.clone());
        if id(&e).is_some() && edit.with_untracked(|o| o.as_ref().and_then(id)) == id(&e) {
            return;
        }
        editor.close(move || {
            start.set_value(Some(e.clone()));
            edit.set(Some(e));
        })
    };

    let form = move || {
        let e = edit.get()?;
        let set = move |f: fn(&mut Edit, String)| {
            move |ev| {
                let v = event_target_value(&ev);
                edit.update(|e| {
                    if let Some(e) = e {
                        f(e, v);
                        e.fit();
                    }
                })
            }
        };
        let cause = e.from.as_ref().and_then(|f| f.cause.clone());
        let t = topic(&e.topic);
        Some(view! {
            <div class="card stat-form">
                <h3>{if e.from.is_some() { "Change graph" } else { "New graph" }}</h3>
                <div class="row">
                    <label for="stat-title">"Title"</label>
                    <input id="stat-title" maxlength="60" placeholder="Made from your choices when empty" prop:value=e.title.clone()
                        on:input=set(|e, v| e.title = v) />
                </div>
                <div class="row">
                    <label for="stat-topic">"What to count"</label>
                    <select id="stat-topic" on:change=set(|e, v| e.topic = v)>
                        {TOPICS.iter().filter(|t| owner || !t.owner_only).map(|t| view! { <option value=t.id prop:selected=e.topic == t.id>{t.name}</option> }).collect_view()}
                    </select>
                    {cause.map(|c| view! { <span class="muted">"Only what "{display_name(&c)}" did"</span> })}
                </div>
                <div class="row">
                    <label for="stat-shown">"Shown as"</label>
                    <select id="stat-shown" disabled=t.is_some_and(|t| t.levels) on:change=set(|e, v| e.shown = if v == "split" { Shown::Split } else { Shown::Sum })>
                        <option value="sum" prop:selected=e.shown == Shown::Sum>"One total"</option>
                        <option value="split" prop:selected=e.shown == Shown::Split>"Split by type or cause"</option>
                    </select>
                </div>
                <div class="row">
                    <label for="stat-graph">"Graph"</label>
                    <select id="stat-graph" on:change=set(|e, v| e.graph = match v.as_str() { "line" => Graph::Line, "pie" => Graph::Pie, _ => Graph::Bars })>
                        {t.map(|t| graphs_for(t, e.shown)).unwrap_or(&[]).iter().map(|g| view! { <option value=graph_label(*g).to_lowercase().replace("ring", "pie") prop:selected=e.graph == *g>{graph_label(*g)}</option> }).collect_view()}
                    </select>
                </div>
                <div class="row">
                    <label for="stat-range">"Time"</label>
                    <select id="stat-range" on:change=set(|e, v| e.range = v)>
                        {RANGES.iter().map(|r| view! { <option value=*r prop:selected=e.range == *r>{range_label(r)}</option> }).collect_view()}
                    </select>
                </div>
                <div class="row">
                    <button disabled=move || saving.get() on:click=move |_| store(e.clone())>"Save"</button>
                    <button class="ghost" on:click=move |_| editor.close(move || edit.set(None))>"Cancel"</button>
                </div>
            </div>
        })
    };

    let card = move |it: Item| {
        let (id, title, range) = (it.id.clone(), it.title.clone(), range_label(&it.range));
        let known = topic(&it.topic).is_some();
        let data = {
            let it = it.clone();
            Signal::derive(move || {
                answers.with(|a| {
                    a.iter()
                        .find(|(i, _)| *i == it.id)
                        .map(|(_, v)| it.data(v))
                        .unwrap_or_default()
                })
            })
        };
        let graph = it.graph;
        let (item, premade) = (StoredValue::new(it.clone()), it.premade);
        view! {
            <div class="card stat-card" id=format!("stat-{id}")>
                <div class="row">
                    <h3>{title}</h3>
                    <span class="sp"></span>
                    <span class="muted">{range}</span>
                </div>
                {if known {
                    view! { <Chart data graph loading=Signal::derive(move || !loaded.get()) /> }.into_any()
                } else {
                    view! { <p class="muted">"No longer counted."</p> }.into_any()
                }}
                <Show when=admin>
                    <div class="row">
                        {known.then(|| view! { <button class="ghost" on:click=move |_| open_form(Edit::of(&item.get_value()))>"Change"</button> })}
                        <button class="ghost" disabled=move || saving.get() on:click=move |_| hide(item.get_value())>{if premade { "Hide" } else { "Remove" }}</button>
                        <span class="sp"></span>
                        <button class="ghost" aria-label="Move up" disabled=move || saving.get() on:click=move |_| shift(item.get_value().id, true)>"Up"</button>
                        <button class="ghost" aria-label="Move down" disabled=move || saving.get() on:click=move |_| shift(item.get_value().id, false)>"Down"</button>
                    </div>
                </Show>
            </div>
        }
    };

    // The colour choice is personal: kept in this browser only, never on the server.
    let palette = RwSignal::new(saved_palette());
    let pick_palette = move |k: &'static str| {
        palette.set(k);
        if let Some(st) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = st.set_item(PALETTE_KEY, k);
        }
    };

    view! {
        <div data-palette=move || palette.get()>
        <div class="row stat-bar">
            <Show when=admin>
                // Off until the saved graphs are here: a save writes the whole layout.
                <button class="add" disabled=move || !loaded.get() on:click=move |_| open_form(Edit::new())><span class="plus" aria-hidden="true">"+"</span>"Add graph"</button>
                <button class="ghost" disabled=move || saving.get() on:click=reset>"Reset to default"</button>
            </Show>
            <div class="seg" role="group" aria-label="colours">
                {PALETTES.into_iter().map(|(k, name)| view! {
                    <button class:on=move || palette.get() == k on:click=move |_| pick_palette(k)>{name}</button>
                }).collect_view()}
            </div>
        </div>
        {owner.then(|| view! {
            <div class="row stat-only">
                <label for="stat-only">"Servers"</label>
                <select id="stat-only" on:change=move |e| { only.set(event_target_value(&e)); load() }>
                    <option value="" prop:selected=move || only.get().is_empty()>"All servers together"</option>
                    {move || top.with(|t| t["servers"].as_array().cloned().unwrap_or_default()).into_iter().map(|s| {
                        let id = s["guild_id"].as_str().unwrap_or("").to_string();
                        let name = s["name"].as_str().map_or_else(|| id.clone(), String::from);
                        let sel = id.clone();
                        view! { <option value=id prop:selected=move || only.get() == sel>{name}</option> }
                    }).collect_view()}
                </select>
            </div>
        })}
        {form}
        <Show when=move || loaded.get() && items.with(|i| i.is_empty()) fallback=|| ()>
            <p class="card empty muted">"Nothing counted yet. Graphs show up here as Brim counts things."</p>
        </Show>
        <div class="stat-cards">{move || items.get().into_iter().map(card).collect_view()}</div>
        {owner.then(|| view! {
            <Show when=move || only.get().is_empty() && top.with(|t| t["servers"].as_array().is_some_and(|s| !s.is_empty()))>
                <div class="card scroll stat-top"><h3>"Most active servers, last 30 days"</h3>
                    <table class="data stats">
                        <thead><tr><th>"Server"</th><th>"Members"</th><th>"Actions"</th></tr></thead>
                        <tbody>{move || top.with(|t| t["servers"].as_array().cloned().unwrap_or_default()).into_iter().map(|s| view! { <tr>
                            <td>{s["name"].as_str().map_or_else(|| s["guild_id"].as_str().unwrap_or("").to_string(), String::from)}</td>
                            <td data-label="Members">{s["members"].as_i64().map(|m| m.to_string()).unwrap_or_default()}</td>
                            <td data-label="Actions">{s["n"].as_i64().unwrap_or(0).to_string()}</td>
                        </tr> }).collect_view()}</tbody>
                    </table></div>
            </Show>
        })}
        <Show when=move || admin() && layout.with(|l| !l.hidden.is_empty())>
            <div class="card">
                <h3>"Hidden graphs"</h3>
                <div class="row">{move || layout.with(|l| l.hidden_cards(owner)).into_iter().map(|c| { let id = c.id.clone(); view! { <button class="ghost" disabled=move || saving.get() on:click=move |_| restore(id.clone())>{format!("Show: {}", c.title)}</button> } }).collect_view()}</div>
            </div>
        </Show>
        <Toast msg />
        </div>
    }
}

/// The newest actions of the server, by Brim and by staff.
#[component]
pub fn Recent(guild: String) -> impl IntoView {
    let (rows, msg) = (RwSignal::new(None::<Vec<Value>>), Msg::default());
    let failed = RwSignal::new(false);
    let path = format!("/api/guilds/{guild}/stats/recent");
    spawn_local(async move {
        match api("GET", &path, None).await {
            Ok(v) => _ = rows.try_set(v.as_array().cloned()),
            Err(e) => {
                failed.try_set(true);
                msg.err(e)
            }
        }
    });
    let list = move || {
        let Some(rows) = rows.get() else {
            if failed.get() {
                return view! { <p class="muted">"Could not be loaded. Reload the page to try again."</p> }.into_any();
            }
            return view! { <p><Working /></p> }.into_any();
        };
        if rows.is_empty() {
            return view! { <p class="card empty muted">"Nothing counted yet."</p> }.into_any();
        }
        view! {
            <div class="card"><ul class="stat-recent">{rows.into_iter().map(|r| {
                let at = crate::datareq::when(&r["at"]);
                let n = r["n"].as_i64().filter(|n| *n != 1).map(|n| format!(" × {n}")).unwrap_or_default();
                let case = r["case_no"].as_i64().map(|c| view! { " "<a href=format!("#/{guild}/cases/{c}")>{format!("case\u{a0}#{c}")}</a> });
                view! { <li><span class="muted">{at}</span>" "<b>{display_name(r["kind"].as_str().unwrap_or(""))}</b>{n}<span class="muted">" · "{display_name(r["feature"].as_str().unwrap_or(""))}</span>{case}</li> }
            }).collect_view()}</ul></div>
        }
        .into_any()
    };
    view! { {list}<Toast msg /> }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[Item]) -> Vec<&str> {
        v.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn a_layout_survives_json() {
        let mut e = Edit::new();
        e.topic = "ban".into();
        e.shown = Shown::Split;
        e.fit();
        let l = Layout {
            custom: vec![e.item("c1".into())],
            order: vec!["c1".into(), "forms".into()],
            hidden: vec!["catch".into()],
        };
        assert_eq!(Layout::from_json(&l.to_json()), l);
        // Nothing saved, or garbage, is an empty layout.
        assert_eq!(Layout::from_json(&json!({})), Layout::default());
        assert_eq!(
            Layout::from_json(&json!({"custom": [{"id": 5}]})),
            Layout::default()
        );
    }

    #[test]
    fn a_changed_premade_card_takes_its_place() {
        let ever = ["raid".to_string()];
        let mut l = Layout::default();
        let before = l.shown(&ever, false);
        let shown: Vec<String> = before.iter().map(|i| i.id.clone()).collect();
        let mut e = Edit::of(&before[0]);
        e.title = "Mine".into();
        l.add(e.item("c1".into()), e.from.as_ref(), shown);
        let after = l.shown(&ever, false);
        assert_eq!(ids(&after)[0], "c1");
        assert_eq!(ids(&after)[1..], ids(&before)[1..]);
    }

    #[test]
    fn a_premade_card_shows_once_its_topic_was_counted() {
        let l = Layout::default();
        assert!(l.shown(&[], false).is_empty());
        let seen = l.shown(&["raid".into()], false);
        assert!(ids(&seen).contains(&"join_raid"), "{:?}", ids(&seen));
        assert!(ids(&seen).contains(&"all_actions"));
        assert!(!ids(&seen).contains(&"forms"));
        // A card of the server's own always shows; a hidden premade card does not.
        let mut mine = Edit::new();
        mine.topic = "forms".into();
        let l = Layout {
            custom: vec![mine.item("c9".into())],
            hidden: vec!["join_raid".into()],
            ..Layout::default()
        };
        let seen = l.shown(&["raid".into()], false);
        assert!(ids(&seen).contains(&"c9"));
        assert!(!ids(&seen).contains(&"join_raid"));
        assert_eq!(ids(&l.hidden_cards(false)), ["join_raid"]);
    }

    #[test]
    fn the_owner_page_starts_with_its_own_cards_and_a_server_page_never_has_them() {
        let l = Layout::default();
        let ever = [
            "servers_total".to_string(),
            "server_join".into(),
            "ban".into(),
        ];
        let owner = l.shown(&ever, true);
        assert_eq!(ids(&owner)[..2], ["servers", "server_moves"]);
        assert!(ids(&owner).contains(&"all_actions"));
        assert!(!ids(&l.shown(&ever, false)).contains(&"servers"));
        assert!(!l.candidates(false).iter().any(|c| c.id == "server_moves"));
        // Hiding works on the owner cards too.
        let hid = Layout {
            hidden: vec!["servers".into()],
            ..Layout::default()
        };
        assert_eq!(ids(&hid.hidden_cards(true)), ["servers"]);
        assert!(hid.hidden_cards(false).is_empty());
    }

    #[test]
    fn the_order_names_some_cards_and_the_rest_follow() {
        let l = Layout {
            order: vec!["catch".into(), "all_actions".into()],
            ..Layout::default()
        };
        let seen = l.shown(&["ban".into(), "catch".into()], false);
        assert_eq!(ids(&seen)[..2], ["catch", "all_actions"]);
        let all = ids(&seen);
        assert!(all.iter().position(|i| *i == "bans_source").unwrap() > 1);
        // A move swaps with the neighbour and stops at the ends.
        let v: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        assert_eq!(moved(&v, "b", true), ["b", "a", "c"]);
        assert_eq!(moved(&v, "c", false), v);
        assert_eq!(moved(&v, "a", true), v);
        assert_eq!(moved(&v, "zz", true), v);
    }

    #[test]
    fn a_card_asks_for_what_it_shows() {
        let mut e = Edit::new();
        e.topic = "ban".into();
        e.shown = Shown::Split;
        e.fit();
        assert_eq!(
            e.item("x".into()).ask(),
            json!({"range": "30d", "kind": "ban"})
        );
        e.topic = "moderation".into();
        assert_eq!(e.item("x".into()).ask(), json!({"range": "30d"}));
        let p = Item::premade(&PREMADE[1]);
        assert_eq!(p.ask(), json!({"range": "30d", "feature": "automod"}));
    }

    #[test]
    fn the_answer_becomes_the_series_of_the_card() {
        let answer = json!({"from": 0, "step": "day", "kinds": {
            "ban": {"gauge": false, "series": [1, 2]},
            "kick": {"gauge": false, "series": [3, 0]},
            "raid": {"gauge": false, "series": [9, 9]},
            "members_total": {"gauge": true, "series": [10, 11]}}});
        let mut e = Edit::new();
        e.topic = "moderation".into();
        e.shown = Shown::Split;
        e.fit();
        let split = e.item("a".into()).data(&answer);
        // Only the kinds of the topic, one series each; raids and levels are not in it.
        let names: Vec<_> = split.series.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(names, ["ban", "kick"]);
        e.shown = Shown::Sum;
        let sum = e.item("a".into()).data(&answer);
        assert_eq!(sum.series, vec![("Moderation".to_string(), vec![4, 2])]);
        // A level reads the levels, as a line.
        e.topic = "members_total".into();
        e.fit();
        assert_eq!(e.graph, Graph::Line);
        assert_eq!(
            e.item("a".into()).data(&answer).series,
            vec![("Members now".to_string(), vec![10, 11])]
        );
        // A topic that is not in the list any more draws nothing.
        e.topic = "gone".into();
        assert!(e.item("a".into()).data(&answer).series.is_empty());
    }

    #[test]
    fn every_premade_card_with_a_cause_draws_what_is_counted_under_it() {
        // The kinds the bot counts under each cause, for the cards' topics.
        let counted: [(&str, &[&str]); 8] = [
            ("automod", &["ban", "kick", "timeout", "warn"]),
            ("discord_automod", &["warn", "timeout"]),
            ("warn_points", &["ban", "kick", "timeout"]),
            ("staff", &["ban", "softban", "kick", "timeout", "warn", "quarantine"]),
            ("appeal", &["unban", "untimeout"]),
            ("joingate", &["ban", "kick", "timeout", "warn"]),
            ("join_raid", &["raid", "raid_caught", "raid_stopped", "lockdown"]),
            ("raider_list", &["ban", "kick", "quarantine"]),
        ];
        for p in PREMADE {
            let Some(cause) = p.cause else { continue };
            let (_, kinds) = counted.iter().find(|c| c.0 == cause).expect(cause);
            let answer: serde_json::Map<String, Value> = kinds
                .iter()
                .map(|k| (k.to_string(), json!({"gauge": false, "series": [1]})))
                .collect();
            let card = Item::premade(p);
            let drawn = card.data(&json!({ "kinds": answer }));
            assert_eq!(drawn.series.len(), kinds.len(), "{}", p.id);
            // A copy of the card that a server saved draws the same.
            let copy = Item::from_json(&card.to_json()).unwrap();
            assert_eq!(copy.data(&json!({ "kinds": answer })).series, drawn.series, "{}", p.id);
            // The card shows when only its own counts exist.
            let ever: Vec<String> = kinds.iter().map(|k| k.to_string()).collect();
            let shown = Layout::default().shown(&ever, false);
            assert!(shown.iter().any(|c| c.id == p.id), "{}", p.id);
        }
    }

    #[test]
    fn the_form_keeps_its_choices_together() {
        let mut e = Edit::new();
        e.topic = "members_total".into();
        e.shown = Shown::Split;
        e.graph = Graph::Pie;
        e.fit();
        assert_eq!((e.shown, e.graph), (Shown::Sum, Graph::Line));
        e.topic = "ban".into();
        e.fit();
        // A line is still a fit for a sum of one kind.
        assert_eq!(e.graph, Graph::Line);
        e.shown = Shown::Split;
        e.fit();
        assert_eq!(e.graph, Graph::Bars);
        // The title is made from the choices when left empty, and cut at 60 characters.
        assert_eq!(e.item("x".into()).title, "Bans, 30 days");
        e.title = "x".repeat(80);
        assert_eq!(e.item("x".into()).title.chars().count(), 60);
    }
}
