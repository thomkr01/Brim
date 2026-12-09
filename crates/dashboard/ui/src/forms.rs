//! Forms page: the forms of a server (one card each, with its Accepting switch), New form (two
//! big choices, four starters and saved templates), and Templates. A form opens in the editor
//! (`formedit.rs`). Needs the Manage Forms permit perm (the server says so on refusal).
use crate::common::*;
use crate::formedit::{FormEditor, MADE_NOTE};
use crate::giveaway_plans::TemplateCard;
use crate::giveaways::s;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    List,
    New,
}

/// A form with no questions yet.
fn blank(kind: &str) -> Value {
    json!({"kind": kind, "name": "", "description": "", "open": true, "opens_at": null, "closes_at": null,
        "body": {"questions": [], "ways": {"popup": true, "dm": false, "web": false}}})
}

fn kind_name(k: &str) -> &'static str {
    if k == "application" {
        "Application"
    } else {
        "Form"
    }
}

/// What the editor opens with: the form's id (none: a new one), its setup, its response count and its first tab.
type Opened = (Option<i64>, Value, i64, &'static str);

#[component]
pub fn Forms(guild: String) -> impl IntoView {
    let g = StoredValue::new(guild.clone());
    let base = move || format!("/api/guilds/{}/forms", g.get_value());
    let data = RwSignal::new(None::<Value>);
    let failed = RwSignal::new(None::<String>);
    let dc = RwSignal::new(json!({}));
    let msg = Msg::default();
    let busy = RwSignal::new(false);
    let screen = RwSignal::new(Screen::List);
    let tab = crate::common::url_tab("tab", &["forms", "panels", "templates"], "forms");
    let editing = RwSignal::new(None::<Opened>);
    let load = move || {
        spawn_local(async move {
            let r = api("GET", &base(), None).await;
            if data.is_disposed() {
                return;
            }
            match r {
                Ok(v) => {
                    failed.set(None);
                    data.set(Some(v))
                }
                Err(e) => failed.set(Some(e)),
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
            Ok(v) => {
                dc.try_set(v);
            }
            Err(e) => { failed.try_set(Some(format!("The channel and role names could not be loaded. Reload the page: {e}"))); }
        }
    });
    // One action at a time; the list reads again after it.
    let send = move |url: String, body: Value, done: &'static str| {
        busy.set(true);
        spawn_local(async move {
            let r = api("POST", &url, Some(body)).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(_) => msg.done(done),
                Err(e) => msg.err(e),
            }
            load();
        })
    };
    let open_form = move |id: i64, tab0: &'static str| {
        busy.set(true);
        spawn_local(async move {
            let r = api("GET", &format!("{}/{id}", base()), None).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match r {
                Ok(v) => editing.set(Some((
                    Some(id),
                    v["setup"].clone(),
                    v["total"].as_i64().unwrap_or(0),
                    tab0,
                ))),
                Err(e) => msg.err(e),
            }
        })
    };
    let start = move |setup: Value| editing.set(Some((None, setup, 0, "questions")));
    let delete_form = move |id: i64, name: String| {
        ask(
            Ask::new(format!("Delete “{name}”?"))
                .text("Its responses are deleted too. This cannot be undone.")
                .yes("Delete")
                .danger(),
            move |_| send(format!("{}/{id}/delete", base()), json!({}), "Deleted."),
        )
    };
    let form_row = move |x: Value| {
        let id = x["id"].as_i64().unwrap_or(0);
        let name = s(&x["name"]);
        let (waiting, total) = (
            x["waiting"].as_i64().unwrap_or(0),
            x["total"].as_i64().unwrap_or(0),
        );
        let n = x["questions"].as_i64().unwrap_or(0);
        let mut line = vec![
            format!("{n} question{}", if n == 1 { "" } else { "s" }),
            format!("{total} response{}", if total == 1 { "" } else { "s" }),
        ];
        if waiting > 0 {
            line.push(format!("{waiting} waiting"));
        }
        let on = x["open"] == true;
        let made = x["channel"] == "made";
        let issue = s(&x["channel_issue"]);
        let nm = name.clone();
        view! {
            <li class="card">
                <div class="row">
                    <div class="grow">
                        <div class="row"><b>{name.clone()}</b><span class="chip">{kind_name(&s(&x["kind"]))}</span></div>
                        <div class="muted small">{line.join(" · ")}</div>
                        {(!issue.is_empty()).then(|| view! { <div class="warn small">{issue.clone()}</div> })}
                    </div>
                    <div class="row">
                        <div class="tog"><label for=format!("fm-on-{id}")>"Accepting"</label>
                            <input id=format!("fm-on-{id}") type="checkbox" class="sw" role="switch" prop:checked=on disabled=move || busy.get()
                                on:change=move |e| {
                                    let c = event_target_checked(&e);
                                    let url = format!("{}/{id}/accepting", base());
                                    if !c && made {
                                        // The switch stays on until staff confirm.
                                        event_target::<web_sys::HtmlInputElement>(&e).set_checked(true);
                                        ask(Ask::new("Switch Accepting off?").text(MADE_NOTE).yes("Switch off"),
                                            move |_| send(url, json!({"open": false}), "Saved."));
                                    } else {
                                        send(url, json!({"open": c}), "Saved.")
                                    }
                                } /></div>
                        {(total > 0).then(|| view! { <button class="ghost" disabled=move || busy.get() on:click=move |_| open_form(id, "responses")>"Responses"</button> })}
                        <button class="ghost" disabled=move || busy.get() on:click=move |_| open_form(id, "questions")>"Edit"</button>
                        <button class="danger" aria-label="delete this form" disabled=move || busy.get() on:click=move |_| delete_form(id, nm.clone())>"Delete"</button>
                    </div>
                </div>
            </li>
        }
    };
    let can_add = move || {
        data.with(|v| {
            v.as_ref().is_some_and(|v| {
                v["forms"].as_array().map_or(0, Vec::len)
                    < v["limits"]["forms"].as_u64().unwrap_or(50) as usize
            })
        })
    };
    let forms_tab = move || {
        let Some(v) = data.get() else {
            return view! { <p><Working /></p> }.into_any();
        };
        let all = v["forms"].as_array().cloned().unwrap_or_default();
        if all.is_empty() {
            return view! { <Empty title="No forms yet" hint="Make a form for applications, partner requests or feedback." label="New form" add=Callback::new(move |_| screen.set(Screen::New)) /> }.into_any();
        }
        view! {
            <div class="row"><h2>"Forms"</h2><span class="sp"></span>
                <AddButton label="New form" attr:disabled=move || !can_add() on:click=move |_| screen.set(Screen::New) /></div>
            <ul class="stack">{all.into_iter().map(form_row).collect_view()}</ul>
        }.into_any()
    };
    let template_list = move || {
        let all = data
            .with(|v| {
                v.as_ref()
                    .map(|v| v["templates"].as_array().cloned().unwrap_or_default())
            })
            .unwrap_or_default();
        if all.is_empty() {
            return view! { <p class="muted">"No templates yet. Open a form and press Save as template."</p> }.into_any();
        }
        view! { <ul class="stack">{all.into_iter().map(|t| {
            let (id, name, tpl) = (t["id"].as_i64().unwrap_or(0), s(&t["name"]), t["template"].clone());
            let n = tpl["body"]["questions"].as_array().map_or(0, Vec::len);
            let line = format!("{} · {n} question{}", kind_name(&s(&tpl["kind"])), if n == 1 { "" } else { "s" });
            let (nm, nm2) = (name.clone(), name.clone());
            view! { <TemplateCard name=nm2 line busy
                on_use=Callback::new(move |_| { let mut v = tpl.clone(); v["name"] = json!(name.clone()); v["open"] = json!(true); screen.set(Screen::List); tab.set("forms"); start(v) })
                on_delete=Callback::new(move |_| ask(Ask::new(format!("Delete “{nm}”?")).text("Forms made from it keep working.").yes("Delete").danger(),
                    move |_| send(format!("/api/guilds/{}/form-templates/{id}/delete", g.get_value()), json!({}), "Deleted."))) /> }
        }).collect_view()}</ul> }.into_any()
    };
    let new_screen = move || {
        let starters = data
            .with(|v| {
                v.as_ref()
                    .map(|v| v["starters"].as_array().cloned().unwrap_or_default())
            })
            .unwrap_or_default();
        view! {
            <div class="row"><crate::common::Back label="Forms" on_back=move |_| screen.set(Screen::List) /></div>
            <div class="newform">
            <h2>"New form"</h2>
            <div class="home-grid">
                <button class="card big" on:click=move |_| start(blank("application"))><b>"Application"</b><span class="muted">"Staff accept or deny each response."</span></button>
                <button class="card big" on:click=move |_| start(blank("form"))><b>"Form"</b><span class="muted">"Only collect the answers."</span></button>
            </div>
            <h3>"Or start from a ready form"</h3>
            <div class="home-grid">{starters.into_iter().map(|st| {
                let setup = st["setup"].clone();
                let n = setup["body"]["questions"].as_array().map_or(0, Vec::len);
                view! { <button class="card big" on:click=move |_| start(setup.clone())>
                    <b>{s(&st["setup"]["name"])}</b>
                    <span class="muted">{format!("{} · {n} questions", kind_name(&s(&st["setup"]["kind"])))}</span></button> }
            }).collect_view()}</div>
            <h3>"Your templates"</h3>
            {move || template_list()}
            </div>
        }
    };
    let list_screen = move || {
        if let Some(e) = failed.get() {
            return view! { <p class="err">{e}</p> }.into_any();
        }
        view! {
            <PageTabs tabs=vec![Tab::state("forms", "Forms"), Tab::state("panels", "Panels"), Tab::state("templates", "Templates")]
                active=Signal::derive(move || tab.get().to_string()) on_pick=Callback::new(move |k| tab.set(k)) />
            {move || match tab.get() {
                "templates" => template_list(),
                "panels" => view! { <crate::formpanels::Panels guild=g.get_value() data dc /> }.into_any(),
                _ => forms_tab(),
            }}
        }.into_any()
    };
    view! {
        {move || match editing.get() {
            Some((id, setup, total, tab0)) => view! {
                <FormEditor guild=guild.clone() id setup total tab0 data dc
                    on_close=Callback::new(move |_| { editing.set(None); screen.set(Screen::List); load() })
                    reload=Callback::new(move |_| load()) /> }.into_any(),
            None if screen.get() == Screen::New => new_screen().into_any(),
            None => list_screen(),
        }}
        <Toast msg />
    }
}
