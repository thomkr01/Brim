//! Forms in Discord: the panel buttons, the pop-ups (several in a row for a long form), the review
//! post with its Accept, Deny and Open ticket buttons, the result DM, the roles a form gives and the
//! tickets it opens. The rows, the rules and the one write path (`submit`) are in
//! `brim_core::forms`; the dashboard decides through the same `decide`.
use anyhow::Result;
use brim_core::{
    forms::{
        self as store, Body, Draft, NotSent, QKind, Question, Review, Sent, Submission, Via,
        ROLES_JOB, SUMMARY_ABOVE,
    },
    jobs,
    sections::{AppealField, TicketPanel},
};
use brim_logging::{
    embed::{clip, GREEN, ORANGE},
    Log, LogKind,
};
use serde_json::{Map, Value};
use std::{collections::HashSet, sync::Mutex};
use twilight_model::{
    application::interaction::{
        modal::{ModalInteractionComponent, ModalInteractionData},
        Interaction, InteractionData,
    },
    channel::message::{
        component::{
            CheckboxGroup, CheckboxGroupOption, Component, Label, SelectDefaultValue, SelectMenu,
            SelectMenuOption, SelectMenuType, TextDisplay, TextInput, TextInputStyle,
        },
        AllowedMentions, Embed, MessageFlags,
    },
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        marker::{ChannelMarker, GuildMarker, RoleMarker},
        Id,
    },
};

use crate::{
    app::{now_secs, App},
    events::send_log,
    giveaways::{line, rendered},
    http_err, reply,
};

const PAGE: &str = "fm:p:";
const NEXT: &str = "fm:n:";
const REASON: &str = "fm:r:";
const OOPS: &str = "Something went wrong. Try again in a moment.";
/// A role job waits this long at a time while Brim protects the server; after `WAITS` waits
/// (an hour) staff are told once.
const WAIT_SECS: i64 = 600;
const WAITS: u64 = 6;

/// A row of buttons the core builds (the dashboard draws the same one).
pub(crate) fn component(v: Value) -> Component {
    serde_json::from_value(v).expect("a button row of the core is a component")
}

/// Continue and Cancel under "page saved".
pub(crate) fn page_row(form: i64, page: usize, hash: &str) -> Component {
    component(store::page_buttons(form, page, hash))
}

/// The buttons under a review post (see `store::review_buttons`).
pub(crate) fn review_row(
    id: i64,
    decide: bool,
    ticket: Option<(i32, Option<String>)>,
    can_open: bool,
) -> Option<Component> {
    let t = ticket.as_ref().map(|(n, u)| (*n, u.as_deref()));
    store::review_buttons(id, decide, t, can_open).map(component)
}

pub(crate) fn reply_now(
    text: &str,
    embeds: Vec<Embed>,
    components: Vec<Component>,
    kind: InteractionResponseType,
) -> InteractionResponse {
    InteractionResponse {
        kind,
        data: Some(InteractionResponseData {
            content: Some(text.to_string()).filter(|t| !t.is_empty()),
            embeds: Some(embeds),
            components: Some(components),
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    }
}

/// A private answer made of the `form.reply` entry around `text`.
pub(crate) async fn tell(app: &App, gid: Id<GuildMarker>, text: &str) -> InteractionResponse {
    let (t, e) = rendered(app, gid, "form.reply", &[("text", text)]).await;
    reply_now(
        &t,
        e,
        vec![],
        InteractionResponseType::ChannelMessageWithSource,
    )
}

/// The private "This button is no longer in use" answer of every old button (the entry
/// `reply.menu.button_unused`, the same as for saved messages).
pub(crate) async fn unused(app: &App, gid: Id<GuildMarker>) -> InteractionResponse {
    let said = crate::reply::say(app, gid, "reply.menu.button_unused", &[]).await;
    reply_now(
        &said.text,
        said.embeds,
        vec![],
        InteractionResponseType::ChannelMessageWithSource,
    )
}

// ---------------------------------------------------------------------------------------------
// The pop-up

fn text_input(q: &Question, prefill: Option<&Value>) -> Component {
    let max = q.max.map_or(store::MAX_ANSWER, usize::from).min(4000) as u16;
    let value = prefill
        .and_then(Value::as_str)
        .map(|v| v.chars().take(max as usize).collect::<String>());
    #[allow(deprecated)]
    Component::TextInput(TextInput {
        id: None,
        custom_id: q.id.clone(),
        label: None,
        max_length: Some(max),
        min_length: q.min.map(|m| m.min(max)),
        placeholder: Some(q.placeholder.clone()).filter(|p| !p.is_empty()),
        required: Some(q.required),
        style: if q.kind == QKind::Paragraph {
            TextInputStyle::Paragraph
        } else {
            TextInputStyle::Short
        },
        value,
    })
}

fn picked(prefill: Option<&Value>) -> Vec<String> {
    prefill
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// One part of a pop-up: the input of a question inside its label, or a text block.
fn part(q: &Question, prefill: Option<&Value>) -> Component {
    if q.kind == QKind::Text {
        let content = if q.title.trim().is_empty() {
            q.description.clone()
        } else {
            format!("**{}**\n{}", q.title, q.description)
        };
        return Component::TextDisplay(TextDisplay { id: None, content });
    }
    let (lo, hi) = (
        q.min_picks.unwrap_or(if q.required { 1 } else { 0 }),
        q.max_picks,
    );
    let component = match q.kind {
        QKind::Short | QKind::Paragraph => text_input(q, prefill),
        QKind::Choice | QKind::Dropdown => Component::SelectMenu(SelectMenu {
            channel_types: None,
            custom_id: q.id.clone(),
            default_values: None,
            disabled: false,
            id: None,
            kind: SelectMenuType::Text,
            max_values: Some(1),
            min_values: Some(u8::from(q.required)),
            options: Some(
                q.options
                    .iter()
                    .map(|o| SelectMenuOption {
                        default: prefill.and_then(Value::as_str) == Some(o.label.trim()),
                        description: Some(o.description.clone()).filter(|d| !d.is_empty()),
                        emoji: None,
                        label: o.label.clone(),
                        value: o.label.trim().to_string(),
                    })
                    .collect(),
            ),
            placeholder: Some(q.placeholder.clone()).filter(|p| !p.is_empty()),
            required: Some(q.required),
        }),
        QKind::Checkboxes => {
            let now = picked(prefill);
            Component::CheckboxGroup(CheckboxGroup {
                custom_id: q.id.clone(),
                id: None,
                max_values: Some(
                    hi.unwrap_or(q.options.len() as u8)
                        .min(q.options.len() as u8),
                ),
                min_values: Some(lo.min(q.options.len() as u8)),
                options: q
                    .options
                    .iter()
                    .map(|o| CheckboxGroupOption {
                        default: Some(now.iter().any(|n| n == o.label.trim())),
                        description: Some(o.description.clone()).filter(|d| !d.is_empty()),
                        label: o.label.clone(),
                        value: o.label.trim().to_string(),
                    })
                    .collect(),
                required: Some(q.required),
            })
        }
        // Member, role and channel: Discord's own pickers.
        k => {
            let ids = picked(prefill)
                .iter()
                .filter_map(|s| s.parse::<u64>().ok())
                .take(hi.unwrap_or(1) as usize)
                .map(|n| match k {
                    QKind::Member => SelectDefaultValue::User(Id::new(n.max(1))),
                    QKind::Role => SelectDefaultValue::Role(Id::new(n.max(1))),
                    _ => SelectDefaultValue::Channel(Id::new(n.max(1))),
                })
                .collect::<Vec<_>>();
            Component::SelectMenu(SelectMenu {
                channel_types: None,
                custom_id: q.id.clone(),
                default_values: Some(ids).filter(|d| !d.is_empty()),
                disabled: false,
                id: None,
                kind: match k {
                    QKind::Member => SelectMenuType::User,
                    QKind::Role => SelectMenuType::Role,
                    _ => SelectMenuType::Channel,
                },
                max_values: Some(hi.unwrap_or(1)),
                min_values: Some(lo.max(u8::from(q.required))),
                options: None,
                placeholder: Some(q.placeholder.clone()).filter(|p| !p.is_empty()),
                required: Some(q.required),
            })
        }
    };
    Component::Label(Label {
        id: None,
        description: Some(q.description.clone()).filter(|d| !d.is_empty()),
        label: clip(&q.title, 45),
        component: Box::new(component),
    })
}

/// The pop-up of one page; the title shows "(2/3)" on a form of several pages.
pub(crate) fn modal(
    form: (i64, &str),
    body: &Body,
    page: usize,
    given: &Map<String, Value>,
) -> InteractionResponse {
    let pages = body.pages();
    let page = page.min(pages.len().saturating_sub(1));
    let title = if pages.len() > 1 {
        let tail = format!(" ({}/{})", page + 1, pages.len());
        format!("{}{tail}", clip(form.1, 45 - tail.chars().count()))
    } else {
        clip(form.1, 45)
    };
    InteractionResponse {
        kind: InteractionResponseType::Modal,
        data: Some(InteractionResponseData {
            custom_id: Some(format!("{PAGE}{}:{page}:{}", form.0, body.hash())),
            title: Some(title),
            components: Some(
                pages
                    .get(page)
                    .map(|p| p.iter().map(|q| part(q, given.get(&q.id))).collect())
                    .unwrap_or_default(),
            ),
            ..Default::default()
        }),
    }
}

/// What the member sent in a pop-up, by the custom id of each part.
fn sent_values(m: &ModalInteractionData) -> Map<String, Value> {
    fn walk(c: &ModalInteractionComponent, out: &mut Map<String, Value>) {
        let ids = |v: Vec<String>| Value::Array(v.into_iter().map(Value::String).collect());
        match c {
            ModalInteractionComponent::TextInput(t) => {
                out.insert(t.custom_id.clone(), Value::String(t.value.clone()));
            }
            ModalInteractionComponent::StringSelect(s) => {
                // A choice has one value; the answer is that text.
                if let Some(v) = s.values.first() {
                    out.insert(s.custom_id.clone(), Value::String(v.clone()));
                }
            }
            ModalInteractionComponent::CheckboxGroup(g) => {
                out.insert(g.custom_id.clone(), ids(g.values.clone()));
            }
            ModalInteractionComponent::UserSelect(s) => {
                let v = s.values.iter().map(|i| i.get().to_string()).collect();
                out.insert(s.custom_id.clone(), ids(v));
            }
            ModalInteractionComponent::RoleSelect(s) => {
                let v = s.values.iter().map(|i| i.get().to_string()).collect();
                out.insert(s.custom_id.clone(), ids(v));
            }
            ModalInteractionComponent::ChannelSelect(s) => {
                let v = s.values.iter().map(|i| i.get().to_string()).collect();
                out.insert(s.custom_id.clone(), ids(v));
            }
            ModalInteractionComponent::ActionRow(r) => {
                r.components.iter().for_each(|c| walk(c, out))
            }
            ModalInteractionComponent::Label(l) => walk(&l.component, out),
            _ => {}
        }
    }
    let mut out = Map::new();
    m.components.iter().for_each(|c| walk(c, &mut out));
    out
}

/// The text of a pop-up with one input (the reason).
fn typed(m: &ModalInteractionData) -> String {
    m.components
        .iter()
        .find_map(crate::verify::typed_text)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn reason_modal(accept: bool, id: i64) -> InteractionResponse {
    #[allow(deprecated)]
    let input = Component::TextInput(TextInput {
        id: None,
        custom_id: "reason".into(),
        label: None,
        max_length: Some(store::MAX_REASON as u16),
        min_length: None,
        placeholder: None,
        required: Some(false),
        style: TextInputStyle::Paragraph,
        value: None,
    });
    InteractionResponse {
        kind: InteractionResponseType::Modal,
        data: Some(InteractionResponseData {
            custom_id: Some(format!("{REASON}{}:{id}", if accept { "a" } else { "d" })),
            title: Some(if accept { "Accept" } else { "Deny" }.into()),
            components: Some(vec![Component::Label(Label {
                id: None,
                description: None,
                label: "Reason (optional)".into(),
                component: Box::new(input),
            })]),
            ..Default::default()
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// The buttons and pop-ups

/// Handles the panel buttons, the pop-up pages, and the review post's buttons. False for other
/// interactions.
pub async fn handle(app: &App, i: &Interaction) -> Result<bool> {
    let id = match &i.data {
        Some(InteractionData::MessageComponent(c)) => c.custom_id.as_str(),
        Some(InteractionData::ModalSubmit(m)) => m.custom_id.as_str(),
        _ => return Ok(false),
    };
    let Some(rest) = id.strip_prefix("fm:") else {
        return Ok(false);
    };
    let (Some(gid), Some(member), Some(user)) = (i.guild_id, i.member.as_ref(), i.author()) else {
        return Ok(true);
    };
    let client = app.http.interaction(app.me.cast());
    let who = Who {
        gid,
        user,
        member,
        message: i.message.as_ref().map(|m| m.id.get()),
    };
    let out = match route(app, i, &who, rest).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(?e, %gid, "a form button failed");
            // A database pool with no free connection is a burst, not a fault.
            let busy = e.chain().any(|c| {
                c.downcast_ref::<sqlx::Error>()
                    .is_some_and(|s| matches!(s, sqlx::Error::PoolTimedOut))
            });
            let text = if busy {
                NotSent::Busy.text()
            } else {
                OOPS.to_string()
            };
            Some(tell(app, gid, &text).await)
        }
    };
    if let Some(r) = out {
        client.create_response(i.id, &i.token, &r).await?;
    }
    Ok(true)
}

pub(crate) struct Who<'a> {
    pub gid: Id<GuildMarker>,
    pub user: &'a twilight_model::user::User,
    pub member: &'a twilight_model::guild::PartialMember,
    /// The message a button sits on.
    pub message: Option<u64>,
}

async fn route(
    app: &App,
    i: &Interaction,
    who: &Who<'_>,
    rest: &str,
) -> Result<Option<InteractionResponse>> {
    let parts: Vec<&str> = rest.split(':').collect();
    let num = |s: &str| s.parse::<i64>().unwrap_or(0);
    let data = i.data.as_ref();
    Ok(match (parts.as_slice(), data) {
        (["o", form], Some(InteractionData::MessageComponent(_))) => {
            open(app, i, who, num(form), None).await?
        }
        // A way the member picked (see `choose`).
        (["h", form, w], Some(InteractionData::MessageComponent(_))) => {
            let way = match *w {
                "d" => Via::Dm,
                _ => Via::Popup,
            };
            open(app, i, who, num(form), Some(way)).await?
        }
        (["n", form, page, hash], Some(InteractionData::MessageComponent(_))) => {
            Some(start(app, who, num(form), Some((num(page).max(0) as usize, hash))).await?)
        }
        (["x", form], Some(InteractionData::MessageComponent(_))) => {
            store::drop_draft(&app.pool, num(form), who.user.id.get() as i64).await?;
            let name = store::get(&app.pool, who.gid.get() as i64, num(form))
                .await?
                .map_or(String::new(), |f| f.name);
            let (t, e) = rendered(app, who.gid, "form.cancelled", &[("form_title", &name)]).await;
            Some(reply_now(
                &t,
                e,
                vec![],
                InteractionResponseType::UpdateMessage,
            ))
        }
        (["p", form, page, hash], Some(InteractionData::ModalSubmit(m))) => {
            Some(send_page(app, who, num(form), (num(page).max(0) as usize, hash), m).await?)
        }
        ([w @ ("a" | "d"), id], Some(InteractionData::MessageComponent(_))) => {
            Some(ask_reason(app, who, w == &"a", num(id)).await?)
        }
        (["r", w @ ("a" | "d"), id], Some(InteractionData::ModalSubmit(m))) => {
            Some(decided_here(app, who, w == &"a", num(id), &typed(m)).await?)
        }
        (["t", id], Some(InteractionData::MessageComponent(_))) => {
            open_ticket_button(app, i, who, num(id)).await?
        }
        (["w", form], Some(InteractionData::MessageComponent(_))) => {
            Some(withdraw(app, who, num(form)).await?)
        }
        _ => Some(unused(app, who.gid).await),
    })
}

/// A press of the form's button opens the way the form sets (`Body::opens_way`), or asks the
/// member to pick one. `picked`: the member's pick, from the private answer `choose` made.
async fn open(
    app: &App,
    i: &Interaction,
    who: &Who<'_>,
    form: i64,
    picked: Option<Via>,
) -> Result<Option<InteractionResponse>> {
    let g = who.gid.get() as i64;
    if picked.is_none() {
        let on = match who.message {
            Some(m) => store::on_panel(&app.pool, g, m as i64, form).await?,
            None => false,
        };
        if !on {
            return Ok(Some(unused(app, who.gid).await));
        }
    }
    let f = store::get(&app.pool, g, form).await?;
    // A form that is gone gets its answer from the pop-up's checks.
    let way = match (picked, &f) {
        (Some(w), _) => Some(w),
        (None, Some(f)) => f.body.opens_way(),
        (None, None) => Some(Via::Popup),
    };
    Ok(match (way, f) {
        (Some(Via::Dm), _) => {
            crate::forms_dm::start(app, i, who, form).await?;
            None
        }
        (Some(Via::Popup), _) | (_, None) => Some(start(app, who, form, None).await?),
        (_, Some(f)) => Some(choose(app, who.gid, &f).await),
    })
}

/// The private answer that asks the member how to answer: one button per way that is on.
async fn choose(app: &App, gid: Id<GuildMarker>, f: &store::Form) -> InteractionResponse {
    let (t, e) = rendered(app, gid, "form.choose", &[("form_title", &f.name)]).await;
    let rows = choose_rows(f.guild_id, f.id, f.body.ways)
        .into_iter()
        .map(component)
        .collect();
    reply_now(
        &t,
        e,
        rows,
        InteractionResponseType::ChannelMessageWithSource,
    )
}

/// One button per way that is on, the website as a link (also the preview's sample).
pub(crate) fn choose_rows(guild: i64, form: i64, w: store::Ways) -> Vec<Value> {
    let mut row = vec![];
    for (on, label, id, emoji) in [
        (w.popup, "Pop-up", "p", "{e:docs}"),
        (w.dm, "DM", "d", "{e:note}"),
    ] {
        if on {
            let mut b = serde_json::json!({"type": 2, "style": 1, "label": label,
                "custom_id": format!("fm:h:{form}:{id}")});
            if let Some(e) = brim_logging::emoji::button_json(emoji) {
                b["emoji"] = e;
            }
            row.push(b);
        }
    }
    if let Some(l) = w.web.then(|| store::web_link(guild, form)).flatten() {
        let mut b = serde_json::json!({"type": 2, "style": 5, "label": "Website", "url": l});
        if let Some(e) = brim_logging::emoji::button_json("{e:website}") {
            b["emoji"] = e;
        }
        row.push(b);
    }
    if row.is_empty() {
        vec![]
    } else {
        vec![serde_json::json!({"type": 1, "components": row})]
    }
}

/// The pop-up of a page, after the checks that need no answers.
/// `next`: a Continue or Fix button, with the hash of the questions it was made for.
async fn start(
    app: &App,
    who: &Who<'_>,
    form: i64,
    next: Option<(usize, &str)>,
) -> Result<InteractionResponse> {
    let gid = who.gid;
    let g = gid.get() as i64;
    let user = who.user.id.get() as i64;
    let f = crate::giveaways::facts(
        app,
        gid,
        user as u64,
        who.user.bot,
        &who.member.roles,
        crate::giveaways::ms(who.member.joined_at),
        who.member.communication_disabled_until,
    )
    .await?;
    let (name, body) = match store::can_start(&app.pool, (g, form), &f, Via::Popup).await? {
        Ok(b) => b,
        Err(e) => return not_started(app, gid, form, user, &e).await,
    };
    let hash = body.hash();
    if next.is_some_and(|(_, h)| h != hash) {
        store::drop_draft(&app.pool, form, user).await?;
        return Ok(not_sent(app, gid, &NotSent::Changed).await);
    }
    let mut draft = store::draft(&app.pool, form, user).await?;
    if draft.as_ref().is_some_and(|d| d.seen != hash) {
        store::drop_draft(&app.pool, form, user).await?;
        draft = None;
    }
    let page = match (&next, &draft) {
        (Some((p, _)), _) => *p,
        (None, Some(d)) => d.step.max(0) as usize,
        _ => 0,
    };
    let given = draft.map(|d| d.answers).unwrap_or_default();
    Ok(modal((form, &name), &body, page, &given))
}

/// Why a form cannot be started, with the Withdraw button while the member's answers wait.
pub(crate) async fn not_started(
    app: &App,
    gid: Id<GuildMarker>,
    form: i64,
    user: i64,
    e: &NotSent,
) -> Result<InteractionResponse> {
    let r = not_sent(app, gid, e).await;
    let g = gid.get() as i64;
    let waits = matches!(e, NotSent::Already) && store::waits(&app.pool, g, form, user).await?;
    Ok(if waits { with_withdraw(r, form) } else { r })
}

/// The answer about a sent or edited response to the form `name`.
pub(crate) async fn sent_text(
    app: &App,
    gid: Id<GuildMarker>,
    name: &str,
    sent: Sent,
) -> (String, Vec<Embed>) {
    let (key, number) = match sent {
        Sent::New { number, .. } => ("form.sent", number),
        Sent::Edited { number, .. } => ("form.updated", number),
    };
    let n = number.to_string();
    let vars = [("form_title", name), ("response_number", n.as_str())];
    rendered(app, gid, key, &vars).await
}

/// Adds the Withdraw button to a private answer about an application that waits.
pub(crate) fn with_withdraw(mut r: InteractionResponse, form: i64) -> InteractionResponse {
    if let Some(d) = r.data.as_mut() {
        d.components = Some(vec![component(store::withdraw_button(form))]);
    }
    r
}

/// The member's Withdraw button: their open application of the form is withdrawn.
async fn withdraw(app: &App, who: &Who<'_>, form: i64) -> Result<InteractionResponse> {
    let g = who.gid.get() as i64;
    if !store::withdraw(&app.pool, g, form, who.user.id.get() as i64).await? {
        return Ok(unused(app, who.gid).await);
    }
    let name = store::get(&app.pool, g, form)
        .await?
        .map_or(String::new(), |f| f.name);
    let (t, e) = rendered(app, who.gid, "form.withdrawn", &[("form_title", &name)]).await;
    Ok(reply_now(
        &t,
        e,
        vec![],
        InteractionResponseType::UpdateMessage,
    ))
}

pub(crate) async fn not_sent(app: &App, gid: Id<GuildMarker>, e: &NotSent) -> InteractionResponse {
    tell(app, gid, &e.text()).await
}

/// A sent page: checked on its own, kept in the draft, and the form is sent after the last page.
async fn send_page(
    app: &App,
    who: &Who<'_>,
    form: i64,
    (page, seen): (usize, &str),
    m: &ModalInteractionData,
) -> Result<InteractionResponse> {
    let gid = who.gid;
    let g = gid.get() as i64;
    let user = who.user.id.get() as i64;
    let f = crate::giveaways::facts(
        app,
        gid,
        user as u64,
        who.user.bot,
        &who.member.roles,
        crate::giveaways::ms(who.member.joined_at),
        who.member.communication_disabled_until,
    )
    .await?;
    // The same checks as at the start, at each page: a member who got timed out half way stops here.
    let (name, body) = match store::can_start(&app.pool, (g, form), &f, Via::Popup).await? {
        Ok(b) => b,
        Err(e) => return Ok(not_sent(app, gid, &e).await),
    };
    let hash = body.hash();
    if hash != seen {
        store::drop_draft(&app.pool, form, user).await?;
        return Ok(not_sent(app, gid, &NotSent::Changed).await);
    }
    let pages = body.pages();
    let Some(questions) = pages.get(page) else {
        return Ok(not_sent(app, gid, &NotSent::Changed).await);
    };
    let mut d = match store::draft(&app.pool, form, user).await? {
        Some(d) if d.seen == hash => d,
        _ => Draft {
            answers: Map::new(),
            step: 0,
            seen: hash.clone(),
            started_at: sqlx::types::chrono::Utc::now(),
        },
    };
    let got = sent_values(m);
    for q in *questions {
        match got.get(&q.id) {
            Some(v) => d.answers.insert(q.id.clone(), v.clone()),
            None => d.answers.remove(&q.id),
        };
    }
    if let Err(why) = store::check_page(questions, &d.answers) {
        return fix_page(app, who, form, page, &d, &why).await;
    }
    if page + 1 < pages.len() {
        d.step = page as i16 + 1;
        store::save_draft(&app.pool, form, user, &d).await?;
        let (a, b) = ((page + 1).to_string(), pages.len().to_string());
        let vars = [
            ("form_title", name.as_str()),
            ("page_number", a.as_str()),
            ("page_count", b.as_str()),
        ];
        let (t, e) = rendered(app, gid, "form.page_saved", &vars).await;
        let next = page_row(form, page + 1, &hash);
        return Ok(reply_now(
            &t,
            e,
            vec![next],
            InteractionResponseType::ChannelMessageWithSource,
        ));
    }
    let sub = Submission {
        guild: g,
        form,
        facts: &f,
        answers: &d.answers,
        via: Via::Popup,
        seen: &hash,
        started_at: Some(d.started_at),
    };
    Ok(match store::submit(&app.pool, &sub).await? {
        Ok(sent) => {
            let (t, e) = sent_text(app, gid, &name, sent).await;
            let r = reply_now(
                &t,
                e,
                vec![],
                InteractionResponseType::ChannelMessageWithSource,
            );
            if store::waits(&app.pool, g, form, user).await? {
                with_withdraw(r, form)
            } else {
                r
            }
        }
        Err(NotSent::Bad(why)) => return fix_page(app, who, form, pages.len() - 1, &d, &why).await,
        // No turn in time: the answers are kept and the button opens the last page again.
        Err(NotSent::Busy) => {
            return fix_page(app, who, form, pages.len() - 1, &d, &NotSent::Busy.text()).await
        }
        Err(e) => {
            if matches!(e, NotSent::Changed | NotSent::Gone) {
                store::drop_draft(&app.pool, form, user).await?;
            }
            not_sent(app, gid, &e).await
        }
    })
}

/// A wrong answer is told at its page; the answers stay, and Fix opens the page again.
async fn fix_page(
    app: &App,
    who: &Who<'_>,
    form: i64,
    page: usize,
    d: &Draft,
    why: &str,
) -> Result<InteractionResponse> {
    let kept = Draft {
        answers: d.answers.clone(),
        step: page as i16,
        seen: d.seen.clone(),
        started_at: d.started_at,
    };
    store::save_draft(&app.pool, form, who.user.id.get() as i64, &kept).await?;
    // The page's Continue button, as "Fix it".
    let mut fix = store::page_buttons(form, page, &d.seen);
    fix["components"] = serde_json::json!([{ "type": 2, "style": 1, "label": "Fix it",
        "custom_id": format!("{NEXT}{form}:{page}:{}", d.seen),
        "emoji": brim_logging::emoji::button_json("{e:approve}") }]);
    let (t, e) = rendered(app, who.gid, "form.reply", &[("text", why)]).await;
    Ok(reply_now(
        &t,
        e,
        vec![component(fix)],
        InteractionResponseType::ChannelMessageWithSource,
    ))
}

// ---------------------------------------------------------------------------------------------
// The review post

/// A member of staff who may decide: the Manage Forms permit by user ID (never a role or a Discord
/// permission), and no mod lock during panic mode. The refusal as text.
async fn may_decide(app: &App, who: &Who<'_>) -> Result<Option<String>> {
    let gid = who.gid;
    let owner = app.guild_info(gid).await?.owner;
    let level = app.level(gid, owner, who.user.id).await?;
    if !level.has("forms") {
        return Ok(Some("You need the Manage Forms permit for this.".into()));
    }
    crate::commands::gated(app, gid, who.user.id, &level, "forms").await
}

async fn ask_reason(
    app: &App,
    who: &Who<'_>,
    accept: bool,
    id: i64,
) -> Result<InteractionResponse> {
    if let Some(no) = may_decide(app, who).await? {
        return Ok(tell(app, who.gid, &no).await);
    }
    let post = match who.message {
        Some(m) => store::review_at(&app.pool, who.gid.get() as i64, id, m as i64).await?,
        None => None,
    };
    match post {
        Some(r) if r.status == "open" => Ok(reason_modal(accept, id)),
        _ => Ok(tell(app, who.gid, "This response was decided already.").await),
    }
}

/// The History line of what staff did with a response in Discord, as the dashboard writes its own.
async fn history(app: &App, who: &Who<'_>, what: &str, form: &str) {
    let by = who.user.id;
    let text = format!(
        "{} {what} of the form “{form}”",
        brim_core::people::person(by)
    );
    crate::channel_push::history(app, who.gid.get() as i64, by.get() as i64, &text).await;
}

async fn decided_here(
    app: &App,
    who: &Who<'_>,
    accept: bool,
    id: i64,
    reason: &str,
) -> Result<InteractionResponse> {
    let gid = who.gid;
    if let Some(no) = may_decide(app, who).await? {
        return Ok(tell(app, gid, &no).await);
    }
    let Some(r) = store::review(&app.pool, gid.get() as i64, id).await? else {
        return Ok(tell(app, gid, "This response does not exist anymore.").await);
    };
    let done = store::decide(
        &app.pool,
        gid.get() as i64,
        r.form_id,
        id,
        who.user.id.get() as i64,
        accept,
        reason,
    )
    .await?;
    // The queued job edits the post and tells the member.
    if done.is_ok() {
        let what = if accept { "accepted" } else { "denied" };
        history(app, who, &format!("{what} response #{}", r.number), &r.name).await;
    }
    Ok(tell(
        app,
        gid,
        match &done {
            Ok(()) if accept => "Accepted. The member is told.",
            Ok(()) => "Denied. The member is told.",
            Err(why) => why,
        },
    )
    .await)
}

/// Markdown and mention characters in member text, so an answer is shown as typed.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '[' | ']' | '*' | '_' | '~' | '|' | '>' | '<' | '`'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// One answer as the review post shows it: text escaped, picks as mentions.
fn shown(q: &Question, a: &Value) -> String {
    let list = |f: &dyn Fn(&str) -> String| {
        a.as_array()
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_str)
                    .map(f)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    match q.kind {
        QKind::Member => list(&|id| format!("<@{id}>")),
        QKind::Role => list(&|id| format!("<@&{id}>")),
        QKind::Channel => list(&|id| format!("<#{id}>")),
        QKind::Checkboxes => list(&escape),
        _ => escape(a.as_str().unwrap_or_default()),
    }
}

pub(crate) fn answers_text(body: &Body, answers: &Map<String, Value>) -> String {
    let mut out = String::new();
    for q in body.questions.iter().filter(|q| q.kind != QKind::Text) {
        // A skipped question of a DM form holds null until the send.
        let Some(a) = answers.get(&q.id).filter(|a| !a.is_null()) else {
            continue;
        };
        out.push_str(&format!("**{}**\n{}\n\n", escape(&q.title), shown(q, a)));
    }
    if out.chars().count() > 3500 {
        out = out.chars().take(3500).collect::<String>() + "\n…";
    }
    out.trim().to_string()
}

struct Post {
    content: String,
    embeds: Vec<Embed>,
    components: Vec<Component>,
    roles: Vec<Id<RoleMarker>>,
}

/// The review post of a response as it stands: the answers, the decision, and the buttons.
async fn post_of(app: &App, gid: Id<GuildMarker>, r: &Review) -> Result<Post> {
    let body = &r.body.0;
    let status = match r.status.as_str() {
        s @ ("accepted" | "denied") => {
            let by = r.decided_by.map(|u| format!("<@{u}>")).unwrap_or_default();
            let why = r.reason.as_deref().map(escape).unwrap_or_default();
            let key = format!("form.status_{s}");
            line(app, gid, &key, &[("staff", &by), ("reason", &why)]).await
        }
        "withdrawn" => line(app, gid, "form.status_withdrawn", &[]).await,
        _ => String::new(),
    };
    let who = r
        .user_id
        .map_or("Anonymous".to_string(), |u| format!("<@{u}>"));
    let n = r.number.to_string();
    let answers = answers_text(body, &r.answers.0);
    let vars = [
        ("form_title", r.name.as_str()),
        ("response_number", n.as_str()),
        ("applicant", who.as_str()),
        ("response_status", status.as_str()),
        ("answers", answers.as_str()),
    ];
    let (above, embeds) = rendered(app, gid, "form.review", &vars).await;
    let ticket = match r.ticket_number {
        Some(n) => {
            let ch: Option<Option<i64>> = sqlx::query_scalar(
                "SELECT channel_id FROM tickets WHERE guild_id = $1 AND number = $2",
            )
            .bind(gid.get() as i64)
            .bind(n)
            .fetch_optional(&app.pool)
            .await?;
            Some((
                n,
                ch.flatten()
                    .map(|c| format!("https://discord.com/channels/{gid}/{c}")),
            ))
        }
        None => None,
    };
    let tickets_on = app.cfg(gid.get()).await?.tickets.enabled && r.user_id.is_some();
    let decide = r.kind == "application" && r.status == "open";
    let components = review_row(r.id, decide, ticket, tickets_on)
        .into_iter()
        .collect();
    let roles = body.ping_roles.clone();
    let content = roles
        .iter()
        .map(|r| format!("<@&{r}> "))
        .collect::<String>();
    // Only the roles ping (`Post::roles`), never a name in the text.
    let content = match above.is_empty() {
        true => content.trim().to_string(),
        false => clip(&format!("{}\n{above}", content.trim()), 2000),
    };
    Ok(Post {
        content: content.trim().to_string(),
        embeds,
        components,
        roles,
    })
}

fn permanent(e: &anyhow::Error) -> bool {
    // Unknown channel, missing access, missing permissions.
    matches!(http_err::code(e), Some(10003 | 50001 | 50013))
}

/// The `form_response` job: the review post (or one summary line under load), the roles job, and
/// the ticket for each response.
pub(crate) async fn response_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(id) = p["id"].as_i64() else {
        return Ok(());
    };
    let edited = p["edited"].as_bool().unwrap_or(false);
    let g = gid.get() as i64;
    let Some(r) = store::review(&app.pool, g, id).await? else {
        return Ok(());
    };
    let body = &r.body.0;
    // A failing post must not hold back the roles and the ticket: the error is returned last.
    let posted = match (body.review_channel, r.review_msg) {
        (Some(ch), None) => post_or_sum(app, gid, &r, ch).await,
        (Some(_), Some(m)) if edited && m > 0 => edit_post(app, gid, &r).await,
        _ => Ok(()),
    };
    if !edited && !body.roles_on_submit.is_empty() && r.user_id.is_some() {
        let at = now_secs();
        jobs::enqueue(&app.pool, g, ROLES_JOB, serde_json::json!({"id": id}), at).await?;
    }
    if !edited && body.ticket_each && r.ticket_number.is_none() && r.user_id.is_some() {
        // One ticket after the other (a server's heavy jobs run one at a time): a burst does not hit Discord's
        // channel limits. A refusal is kept on the response.
        if ticket_of(app, gid, &r).await?.is_ok() {
            // The post went out before the ticket: it shows the ticket now. A run again would
            // not draw it, so a failure is only logged.
            if let Some(r) = store::review(&app.pool, g, id).await? {
                if let Err(e) = edit_post(app, gid, &r).await {
                    tracing::warn!(?e, "drawing the review post failed");
                }
            }
        }
    }
    posted
}

async fn post_or_sum(
    app: &App,
    gid: Id<GuildMarker>,
    r: &Review,
    ch: Id<ChannelMarker>,
) -> Result<()> {
    if store::backlog(&app.pool, r.form_id).await? > SUMMARY_ABOVE {
        let taken = store::take_backlog(&app.pool, r.form_id).await?;
        if !taken.is_empty() {
            let count = taken.len().to_string();
            let vars = [
                ("form_title", r.name.as_str()),
                ("response_count", count.as_str()),
            ];
            let (t, e) = rendered(app, gid, "form.summary", &vars).await;
            let sent = app
                .http
                .create_message(ch)
                .content(&t)
                .embeds(&e)
                .allowed_mentions(Some(&AllowedMentions::default()))
                .await;
            if let Err(e) = sent {
                let e = anyhow::Error::from(e);
                if !permanent(&e) {
                    store::give_backlog_back(&app.pool, &taken).await?;
                    return Err(e);
                }
                tracing::warn!(?e, %gid, "Brim cannot post in the review channel");
            }
        }
        return Ok(());
    }
    let post = post_of(app, gid, r).await?;
    let am = AllowedMentions {
        roles: post.roles.clone(),
        ..Default::default()
    };
    let sent = app
        .http
        .create_message(ch)
        .content(&post.content)
        .embeds(&post.embeds)
        .components(&post.components)
        .allowed_mentions(Some(&am))
        .await;
    match sent {
        Ok(m) => {
            let m = m.model().await?;
            store::set_review_msg(&app.pool, r.id, Some(ch.get() as i64), m.id.get() as i64).await
        }
        Err(e) => {
            let e = anyhow::Error::from(e);
            if !permanent(&e) {
                return Err(e);
            }
            // The channel is gone or closed to Brim: the response stays on the dashboard.
            tracing::warn!(?e, %gid, "Brim cannot post in the review channel");
            store::set_review_msg(&app.pool, r.id, None, 0).await
        }
    }
}

/// Draws the review post again (a changed answer, a decision, a ticket).
async fn edit_post(app: &App, gid: Id<GuildMarker>, r: &Review) -> Result<()> {
    let (Some(ch), Some(m)) = (r.review_channel, r.review_msg.filter(|m| *m > 0)) else {
        return Ok(());
    };
    let post = post_of(app, gid, r).await?;
    let edit = app
        .http
        .update_message(Id::new(ch as u64), Id::new(m as u64))
        .content(Some(&post.content))
        .embeds(Some(&post.embeds))
        .components(Some(&post.components))
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await;
    match edit {
        Ok(_) => Ok(()),
        // The post was deleted: nothing to draw.
        Err(e) if http_err::gone(&e) => Ok(()),
        Err(e) => {
            let e = anyhow::Error::from(e);
            if !permanent(&e) {
                return Err(e);
            }
            // The decision DM must still go out.
            tracing::warn!(?e, %gid, "Brim cannot edit the review post");
            Ok(())
        }
    }
}

/// The `form_posts_gone` job: the review posts of a deleted form lose their buttons. A post that
/// is gone or that Brim may no longer edit is passed; a run again edits the same posts again.
pub(crate) async fn posts_gone_job(app: &App, p: &Value) -> Result<()> {
    let posts: Vec<(i64, i64)> = serde_json::from_value(p["posts"].clone()).unwrap_or_default();
    for (ch, m) in posts {
        let (Some(ch), Some(m)) = (Id::new_checked(ch as u64), Id::new_checked(m as u64)) else {
            continue;
        };
        if let Err(e) = app.http.update_message(ch, m).components(Some(&[])).await {
            let e = anyhow::Error::from(e);
            if !http_err::gone_any(&e) && !http_err::forbidden_any(&e) {
                return Err(e);
            }
        }
    }
    Ok(())
}

/// The `form_decided` job: the review post shows the decision, and the member gets the DM.
pub(crate) async fn decided_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(id) = p["id"].as_i64() else {
        return Ok(());
    };
    let Some(r) = store::review(&app.pool, gid.get() as i64, id).await? else {
        return Ok(());
    };
    if !["accepted", "denied", "withdrawn", "collected"].contains(&r.status.as_str()) {
        return Ok(());
    }
    edit_post(app, gid, &r).await?;
    // The member withdrew it themselves, or the form only collects now: no DM.
    if ["withdrawn", "collected"].contains(&r.status.as_str()) {
        return Ok(());
    }
    let Some(user) = r.user_id.and_then(|u| Id::new_checked(u as u64)) else {
        return Ok(());
    };
    let server = crate::verify::guild_name(app, gid).await;
    let why = r
        .reason
        .as_deref()
        .map(|w| format!("**Reason:** {}", escape(w)))
        .unwrap_or_default();
    let vars = [
        ("form_title", r.name.as_str()),
        ("guild.name", server.as_str()),
        ("reason", why.as_str()),
    ];
    let key = format!("form.{}", r.status);
    let (t, e) = reply::WHO
        .scope((user, None), rendered(app, gid, &key, &vars))
        .await;
    reply::send_dm(app, user, &t, &e, &[]).await;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Roles and tickets

/// The `form_roles` job: gives the form's roles to the member once every rule passed. A timed-out,
/// quarantined or flagged member gets none, and nothing is given during panic mode or a lockdown
/// (the job waits and tries again).
pub(crate) async fn roles_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(id) = p["id"].as_i64() else {
        return Ok(());
    };
    let tries = p["n"].as_u64().unwrap_or(0);
    let Some(r) = store::review(&app.pool, gid.get() as i64, id).await? else {
        return Ok(());
    };
    let (Some(user), roles) = (
        r.user_id.and_then(|u| Id::new_checked(u as u64)),
        &r.body.0.roles_on_submit,
    ) else {
        return Ok(());
    };
    if roles.is_empty() {
        return Ok(());
    }
    // Protection first: the roles wait until Brim no longer protects the server, however long,
    // and are never dropped. After an hour, staff are told once that they wait.
    if crate::protecting::now(app, gid).await?.is_some() {
        let p = serde_json::json!({"id": id, "n": tries + 1});
        jobs::enqueue(
            &app.pool,
            gid.get() as i64,
            ROLES_JOB,
            p,
            now_secs() + WAIT_SECS,
        )
        .await?;
        if tries + 1 == WAITS {
            let log = Log::new("Form Roles Waiting", ORANGE)
                .line("Member", &brim_core::people::person(user))
                .line("Form", &format!("{} #{}", escape(&r.name), r.number))
                .line(
                    "Why",
                    "Brim protects the server now. It gives the roles when that ends.",
                );
            if let Err(e) = send_log(app, gid.get(), LogKind::Role, log).await {
                tracing::warn!(?e, "logging waiting form roles failed");
            }
        }
        return Ok(());
    }
    let Some(m) = http_err::member(&app.http, gid, user).await? else {
        return Ok(());
    };
    let f = crate::giveaways::facts(
        app,
        gid,
        user.get(),
        m.user.bot,
        &m.roles,
        crate::giveaways::ms(m.joined_at),
        m.communication_disabled_until,
    )
    .await?;
    if f.quarantined || f.flagged || f.timed_out {
        return Ok(());
    }
    // Safe at save and again at each give.
    let (safe, ..) =
        crate::give_role::allowed(app, gid, roles, brim_core::give_role::For::Form).await?;
    let mut given = vec![];
    for role in safe.into_iter().filter(|r| !m.roles.contains(r)) {
        match app.http.add_guild_member_role(gid, user, role).await {
            Ok(_) => given.push(format!("<@&{role}>")),
            Err(e) => {
                let e = anyhow::Error::from(e);
                // The member left, or Brim may not give this role: say so and go on.
                if matches!(http_err::code(&e), Some(10007)) {
                    return Ok(());
                }
                if !matches!(http_err::code(&e), Some(10011 | 50001 | 50013)) {
                    return Err(e);
                }
                tracing::warn!(?e, %gid, "giving a form role failed");
            }
        }
    }
    if !given.is_empty() {
        let log = Log::new("Form Roles Given", GREEN)
            .line("Member", &brim_core::people::person(user))
            .line("Form", &format!("{} #{}", escape(&r.name), r.number))
            .line("Roles", &given.join(" "));
        if let Err(e) = send_log(app, gid.get(), LogKind::Role, log).await {
            tracing::warn!(?e, "logging form roles failed");
        }
    }
    Ok(())
}

/// Response ids whose ticket is being opened now, so two presses open one ticket.
static OPENING: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

struct Opening(i64);

impl Opening {
    fn claim(id: i64) -> Option<Self> {
        // The lock is free again before a lost claim drops its guard value.
        let won = OPENING.lock().unwrap().get_or_insert_default().insert(id);
        won.then(|| Self(id))
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        if let Some(s) = OPENING.lock().unwrap().as_mut() {
            s.remove(&self.0);
        }
    }
}

/// The ticket of a response: the one made before, or a new one through the ticket code the panels
/// use, with every ticket cap as it is. `Err` is why not (also kept on the response).
async fn ticket_of(
    app: &App,
    gid: Id<GuildMarker>,
    r: &Review,
) -> Result<Result<(i32, Id<ChannelMarker>), String>> {
    let g = gid.get() as i64;
    let find = |n: i32| async move {
        let ch: Option<Option<i64>> = sqlx::query_scalar(
            "SELECT channel_id FROM tickets WHERE guild_id = $1 AND number = $2",
        )
        .bind(g)
        .bind(n)
        .fetch_optional(&app.pool)
        .await?;
        anyhow::Ok(ch.flatten().map(|c| Id::<ChannelMarker>::new(c as u64)))
    };
    if let Some(n) = r.ticket_number {
        if let Some(ch) = find(n).await? {
            return Ok(Ok((n, ch)));
        }
    }
    let Some(_busy) = Opening::claim(r.id) else {
        return Ok(Err("A ticket is being opened for this response.".into()));
    };
    // Another job may have finished while this one waited for its turn.
    if let Some(n) = store::review(&app.pool, g, r.id)
        .await?
        .and_then(|x| x.ticket_number)
    {
        if let Some(ch) = find(n).await? {
            return Ok(Ok((n, ch)));
        }
    }
    let cfg = app.cfg(gid.get()).await?;
    let fail = |why: String| async move {
        store::set_ticket(&app.pool, r.id, None, Some(&clip(&why, 200))).await?;
        anyhow::Ok(Err(why))
    };
    if !cfg.tickets.enabled {
        return fail("Turn on Tickets to use this.".into()).await;
    }
    let Some(user) = r.user_id.and_then(|u| Id::new_checked(u as u64)) else {
        return fail("An anonymous response has no member to open a ticket for.".into()).await;
    };
    let Some(m) = http_err::member(&app.http, gid, user).await? else {
        return fail("The member is not in the server.".into()).await;
    };
    // The ticket code takes a panel: this one stands for the form, and shows the answers.
    let body = &r.body.0;
    let questions: Vec<&Question> = body
        .questions
        .iter()
        .filter(|q| q.kind != QKind::Text && r.answers.0.contains_key(&q.id))
        .take(15)
        .collect();
    let panel = TicketPanel {
        id: format!("form-{}", r.form_id),
        name: clip(&r.name, 80),
        per_member: 5,
        fields: questions
            .iter()
            .map(|q| AppealField {
                label: q.title.clone(),
                long: false,
                required: false,
                options: vec![],
                multi: false,
                min: None,
                max: None,
            })
            .collect(),
        kind: body.ticket_type.clone(),
        ..Default::default()
    };
    let answers: Vec<String> = questions
        .iter()
        .map(|q| clip(&shown(q, &r.answers.0[&q.id]), 300))
        .collect();
    let kind = if cfg.tickets.types.contains(&body.ticket_type) {
        body.ticket_type.as_str()
    } else {
        ""
    };
    let made =
        crate::tickets::panel::open(app, gid, &cfg, &panel, kind, &m.user, &m.roles, &answers)
            .await?;
    match made {
        Ok(ch) => {
            let n: Option<i32> = sqlx::query_scalar(
                "SELECT number FROM tickets WHERE guild_id = $1 AND channel_id = $2",
            )
            .bind(g)
            .bind(ch.get() as i64)
            .fetch_optional(&app.pool)
            .await?;
            store::set_ticket(&app.pool, r.id, n, None).await?;
            Ok(Ok((n.unwrap_or(0), ch)))
        }
        Err(key) => {
            let t = reply::say(app, gid, key, &[]).await;
            let why = if t.text.is_empty() {
                t.embeds
                    .first()
                    .and_then(|e| e.description.clone())
                    .unwrap_or_default()
            } else {
                t.text
            };
            fail(why).await
        }
    }
}

/// The Open ticket button of the review post.
async fn open_ticket_button(
    app: &App,
    i: &Interaction,
    who: &Who<'_>,
    id: i64,
) -> Result<Option<InteractionResponse>> {
    let gid = who.gid;
    if let Some(no) = may_decide(app, who).await? {
        return Ok(Some(tell(app, gid, &no).await));
    }
    let post = match who.message {
        Some(m) => store::review_at(&app.pool, gid.get() as i64, id, m as i64).await?,
        None => None,
    };
    let Some(r) = post else {
        return Ok(Some(
            tell(app, gid, "This response does not exist anymore.").await,
        ));
    };
    let client = app.http.interaction(app.me.cast());
    let defer = InteractionResponse {
        kind: InteractionResponseType::DeferredChannelMessageWithSource,
        data: Some(InteractionResponseData {
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    };
    client.create_response(i.id, &i.token, &defer).await?;
    let told = match ticket_of(app, gid, &r).await {
        Ok(Ok((_, ch))) => {
            let what = format!("opened a ticket for response #{}", r.number);
            history(app, who, &what, &r.name).await;
            // The post shows the ticket now.
            if let Some(r) = store::review(&app.pool, gid.get() as i64, id).await? {
                if let Err(e) = edit_post(app, gid, &r).await {
                    tracing::warn!(?e, "drawing the review post failed");
                }
            }
            line(
                app,
                gid,
                "form.ticket_opened",
                &[("channel", &format!("<#{ch}>"))],
            )
            .await
        }
        Ok(Err(why)) => line(app, gid, "form.reply", &[("text", &why)]).await,
        Err(e) => {
            tracing::warn!(?e, %gid, "opening a ticket for a response failed");
            OOPS.into()
        }
    };
    client
        .update_response(&i.token)
        .content(Some(told.as_str()))
        .await?;
    Ok(None)
}

/// The `form_ticket` job the dashboard's Open ticket button queues.
pub(crate) async fn ticket_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(id) = p["id"].as_i64() else {
        return Ok(());
    };
    let Some(r) = store::review(&app.pool, gid.get() as i64, id).await? else {
        return Ok(());
    };
    // Whatever the result, it is kept on the response and the dashboard shows it.
    ticket_of(app, gid, &r).await?.ok();
    if let Some(r) = store::review(&app.pool, gid.get() as i64, id).await? {
        edit_post(app, gid, &r).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;
    use serde_json::json;
    use twilight_model::{guild::PartialMember, user::User};

    fn user(id: u64) -> User {
        serde_json::from_value(
            json!({"id": id.to_string(), "username": "u", "discriminator": "0", "avatar": null}),
        )
        .unwrap()
    }

    fn member(timed_out: bool) -> PartialMember {
        let until = timed_out.then_some("2099-01-01T00:00:00.000000+00:00");
        serde_json::from_value(
            json!({"roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00",
            "deaf": false, "mute": false, "flags": 0, "communication_disabled_until": until}),
        )
        .unwrap()
    }

    fn modal_data(id: &str, answers: &[(&str, &str)]) -> ModalInteractionData {
        let c: Vec<Value> = answers
            .iter()
            .map(|(k, v)| json!({"type": 18, "id": 1, "component": {"type": 4, "id": 2, "custom_id": k, "value": v}}))
            .collect();
        serde_json::from_value(json!({"custom_id": id, "components": c})).unwrap()
    }

    fn text(r: &InteractionResponse) -> String {
        serde_json::to_string(r).unwrap()
    }

    async fn open_button(app: &App, w: Who<'_>, id: String) -> InteractionResponse {
        let i: Interaction = serde_json::from_value(json!({"id": "1", "application_id": "1", "type": 3, "token": "x", "version": 1, "attachment_size_limit": 0, "authorizing_integration_owners": {}, "entitlements": [],
            "data": {"custom_id": id, "component_type": 2}})).unwrap();
        route(app, &i, &w, id.strip_prefix("fm:").unwrap())
            .await
            .unwrap()
            .unwrap()
    }

    async fn make(
        t: &T,
        questions: usize,
        mutate: impl FnOnce(&mut store::Setup),
    ) -> (i64, store::Setup) {
        let mut s = store::Starter::StaffApplication.setup();
        s.body.questions = (1..=questions)
            .map(|i| serde_json::from_value(json!({"id": format!("x{i}"), "kind": "short", "title": "Question", "required": true})).unwrap())
            .collect();
        mutate(&mut s);
        let id = store::create(&t.app.pool, t.g(0).get() as i64, 9, &s)
            .await
            .unwrap()
            .unwrap();
        (id, s)
    }

    async fn post_panel(t: &T, form: i64, message: i64) {
        let g = t.g(0).get() as i64;
        let b = store::Btn {
            form,
            ..Default::default()
        };
        let p = store::save_panel(&t.app.pool, g, None, &[b])
            .await
            .unwrap()
            .unwrap();
        store::record_post(&t.app.pool, g, p, 400, message)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_panel_button_works_only_on_a_posted_panel_and_a_chain_sends_the_form() {
        let Some(t) = T::new(820).await else { return };
        let (gid, g) = (t.g(0), t.g(0).get() as i64);
        let (form, _) = make(&t, 6, |_| {}).await;
        post_panel(&t, form, 500).await;
        let (u, m) = (user(t.base + 5), member(false));
        let on = |message| Who {
            gid,
            user: &u,
            member: &m,
            message,
        };
        let id = format!("fm:o:{form}");
        let forged = open_button(&t.app, on(Some(501)), id.clone()).await;
        assert!(
            text(&forged).contains("no longer in use"),
            "another message"
        );
        let none = open_button(&t.app, on(None), id.clone()).await;
        assert!(text(&none).contains("no longer in use"));
        let first = open_button(&t.app, on(Some(500)), id).await;
        assert_eq!(
            first.kind,
            InteractionResponseType::Modal,
            "the first pop-up"
        );
        // Page 1 of 2: five answers, the draft is saved and Continue comes.
        let hash = store::get(&t.app.pool, g, form)
            .await
            .unwrap()
            .unwrap()
            .setup()
            .body
            .hash();
        let p0 = modal_data(
            &format!("fm:p:{form}:0:{hash}"),
            &[
                ("x1", "a"),
                ("x2", "a"),
                ("x3", "a"),
                ("x4", "a"),
                ("x5", "a"),
            ],
        );
        let r = send_page(&t.app, &on(None), form, (0, &hash), &p0)
            .await
            .unwrap();
        assert!(
            text(&r).contains(&format!("fm:n:{form}:1:{hash}")),
            "Continue"
        );
        assert!(store::draft(&t.app.pool, form, (t.base + 5) as i64)
            .await
            .unwrap()
            .is_some());
        // A missing answer on the last page asks for a fix and sends nothing.
        let bad = modal_data(&format!("fm:p:{form}:1:{hash}"), &[]);
        let r = send_page(&t.app, &on(None), form, (1, &hash), &bad)
            .await
            .unwrap();
        assert!(text(&r).contains("fm:n:"), "Fix");
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM form_responses WHERE guild_id = $1")
            .bind(g)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
        let p1 = modal_data(&format!("fm:p:{form}:1:{hash}"), &[("x6", "a")]);
        let r = send_page(&t.app, &on(None), form, (1, &hash), &p1)
            .await
            .unwrap();
        assert!(text(&r).contains("are sent"), "{}", text(&r));
        assert!(
            store::draft(&t.app.pool, form, (t.base + 5) as i64)
                .await
                .unwrap()
                .is_none(),
            "draft gone"
        );
        assert_eq!(
            t.take("form_response").await.len(),
            1,
            "one job for the review post"
        );
        // A changed form stops a pop-up built from the old questions.
        let u2 = user(t.base + 6);
        let late = Who {
            gid,
            user: &u2,
            member: &m,
            message: None,
        };
        let r = send_page(&t.app, &late, form, (0, "old-hash"), &p0)
            .await
            .unwrap();
        assert!(text(&r).contains("changed"), "{}", text(&r));
    }

    #[tokio::test]
    async fn a_timed_out_member_cannot_start_or_continue() {
        let Some(t) = T::new(821).await else { return };
        let (gid, g) = (t.g(0), t.g(0).get() as i64);
        let (form, _) = make(&t, 6, |_| {}).await;
        post_panel(&t, form, 500).await;
        let (u, m) = (user(t.base + 5), member(true));
        let who = Who {
            gid,
            user: &u,
            member: &m,
            message: Some(500),
        };
        let r = start(&t.app, &who, form, None).await.unwrap();
        assert_ne!(r.kind, InteractionResponseType::Modal);
        let hash = store::get(&t.app.pool, g, form)
            .await
            .unwrap()
            .unwrap()
            .setup()
            .body
            .hash();
        let p0 = modal_data(&format!("fm:p:{form}:0:{hash}"), &[("x1", "a")]);
        let r = send_page(&t.app, &who, form, (0, &hash), &p0)
            .await
            .unwrap();
        assert!(store::draft(&t.app.pool, form, (t.base + 5) as i64)
            .await
            .unwrap()
            .is_none());
        assert_ne!(r.kind, InteractionResponseType::Modal);
    }

    #[tokio::test]
    async fn a_review_button_is_bound_to_its_server_and_post() {
        let Some(t) = T::new(822).await else { return };
        t.server_config(0, t.owner(), json!({})).await;
        t.server_config(1, t.owner() + 1, json!({})).await;
        let (g0, g1) = (t.g(0), t.g(1));
        let (form, s) = make(&t, 2, |_| {}).await;
        let Sent::New { id: rid, .. } = store::submit(
            &t.app.pool,
            &store::Submission {
                guild: g0.get() as i64,
                form,
                facts: &brim_core::giveaways::Facts {
                    user: t.base + 5,
                    roles: &[],
                    bot: false,
                    quarantined: false,
                    flagged: false,
                    timed_out: false,
                    raid_joiner: false,
                    unverified: false,
                    joined_ms: Some(0),
                    now_ms: 4_000_000_000_000,
                },
                answers: json!({"x1": "a", "x2": "b"}).as_object().unwrap(),
                via: Via::Popup,
                seen: &s.body.hash(),
                started_at: None,
            },
        )
        .await
        .unwrap()
        .unwrap() else {
            panic!("sent")
        };
        store::set_review_msg(&t.app.pool, rid, Some(77), 88)
            .await
            .unwrap();
        let (u, m) = (user(t.owner() + 1), member(false));
        // The owner of server 1 presses a button with server 0's response id: nothing opens.
        let other = Who {
            gid: g1,
            user: &u,
            member: &m,
            message: Some(88),
        };
        let r = ask_reason(&t.app, &other, true, rid).await.unwrap();
        assert_ne!(r.kind, InteractionResponseType::Modal, "another server");
        let r = decided_here(&t.app, &other, true, rid, "").await.unwrap();
        assert!(text(&r).contains("does not exist"), "{}", text(&r));
        let (o, m0) = (user(t.owner()), member(false));
        let mine = Who {
            gid: g0,
            user: &o,
            member: &m0,
            message: Some(89),
        };
        let r = ask_reason(&t.app, &mine, true, rid).await.unwrap();
        assert_ne!(r.kind, InteractionResponseType::Modal, "another post");
        let mine = Who {
            message: Some(88),
            ..mine
        };
        let r = ask_reason(&t.app, &mine, true, rid).await.unwrap();
        assert_eq!(r.kind, InteractionResponseType::Modal, "the right post");
        decided_here(&t.app, &mine, true, rid, "welcome")
            .await
            .unwrap();
        assert_eq!(t.take("form_decided").await.len(), 1);
        // The statistics triggers count the answer and the decision made in Discord.
        let count = |kind: &'static str| {
            let pool = t.app.pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>("SELECT coalesce(sum(n), 0)::bigint FROM stat_events WHERE guild_id = $1 AND kind = $2")
                    .bind(g0.get() as i64)
                    .bind(kind)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(count("form_response").await, 1);
        assert_eq!(count("form_accepted").await, 1);
        let again = ask_reason(&t.app, &mine, false, rid).await.unwrap();
        assert!(text(&again).contains("decided already"));
    }

    async fn answer_n(t: &T, form: i64, s: &store::Setup, n: u64) -> Vec<i64> {
        let mut ids = vec![];
        for i in 0..n {
            let f = brim_core::giveaways::Facts {
                user: t.base + 100 + i,
                roles: &[],
                bot: false,
                quarantined: false,
                flagged: false,
                timed_out: false,
                raid_joiner: false,
                unverified: false,
                joined_ms: Some(0),
                now_ms: 4_000_000_000_000,
            };
            let a = json!({"x1": "a", "x2": "b"});
            let sub = store::Submission {
                guild: t.g(0).get() as i64,
                form,
                facts: &f,
                answers: a.as_object().unwrap(),
                via: Via::Popup,
                seen: &s.body.hash(),
                started_at: None,
            };
            if let Ok(Sent::New { id, .. }) = store::submit(&t.app.pool, &sub).await.unwrap() {
                ids.push(id);
            }
        }
        ids
    }

    #[tokio::test]
    async fn few_responses_get_posts_and_many_get_one_summary_and_a_decision_edits_the_post() {
        let Some(t) = T::new(823).await else { return };
        t.server_config(0, t.owner(), json!({})).await;
        let gid = t.g(0);
        let (form, s) = make(&t, 2, |s| {
            s.body.review_channel = Some(Id::new(300));
            s.body.several = true;
        })
        .await;
        let ids = answer_n(&t, form, &s, 3).await;
        for id in &ids {
            response_job(&t.app, gid, &json!({"id": id})).await.unwrap();
        }
        assert_eq!(t.calls("channels/300/messages"), 3, "one post each");
        let r = store::review(&t.app.pool, gid.get() as i64, ids[0])
            .await
            .unwrap()
            .unwrap();
        assert!(r.review_msg.is_some_and(|m| m > 0));
        response_job(&t.app, gid, &json!({"id": ids[0]}))
            .await
            .unwrap();
        assert_eq!(
            t.calls("channels/300/messages"),
            3,
            "a second job posts nothing"
        );
        store::decide(&t.app.pool, gid.get() as i64, form, ids[0], 9, true, "ok")
            .await
            .unwrap()
            .unwrap();
        decided_job(&t.app, gid, &json!({"id": ids[0]}))
            .await
            .unwrap();
        assert_eq!(t.calls("PATCH"), 1, "the post is edited");
        // A burst: more than SUMMARY_ABOVE waiting, one summary and no more posts.
        let many = answer_n(&t, form, &s, 30).await;
        // The summary line does not go out: the answers wait for the next try.
        t.set(|m| m.fail_message_5xx = true);
        let first = json!({"id": many[0]});
        assert!(response_job(&t.app, gid, &first).await.is_err());
        t.set(|m| m.fail_message_5xx = false);
        assert_eq!(store::backlog(&t.app.pool, form).await.unwrap(), 21);
        let before = t.calls("channels/300/messages");
        for id in &many {
            response_job(&t.app, gid, &json!({"id": id})).await.unwrap();
        }
        assert_eq!(
            t.calls("channels/300/messages") - before,
            1,
            "one summary line"
        );
        // Changed to "Only collect": a waiting post is drawn again, and no DM says anything.
        let (edits, dms) = (t.calls("PATCH"), t.calls("POST /channels/77/messages"));
        let mut only = s.clone();
        only.kind = brim_core::forms::Kind::Form;
        store::update(&t.app.pool, gid.get() as i64, form, &only)
            .await
            .unwrap()
            .unwrap();
        decided_job(&t.app, gid, &json!({"id": ids[1]}))
            .await
            .unwrap();
        assert_eq!(t.calls("PATCH") - edits, 1);
        assert_eq!(t.calls("POST /channels/77/messages"), dms);
    }

    #[tokio::test]
    async fn a_decision_reaches_the_member_when_brim_cannot_edit_the_review_post() {
        let Some(t) = T::new(660).await else { return };
        t.server_config(0, t.owner(), json!({})).await;
        let gid = t.g(0);
        let (form, s) = make(&t, 2, |s| s.body.review_channel = Some(Id::new(300))).await;
        let id = answer_n(&t, form, &s, 1).await[0];
        response_job(&t.app, gid, &json!({"id": id})).await.unwrap();
        store::decide(&t.app.pool, gid.get() as i64, form, id, 9, true, "ok")
            .await
            .unwrap()
            .unwrap();
        t.set(|m| m.fail_channels = vec![300]);
        decided_job(&t.app, gid, &json!({"id": id})).await.unwrap();
        assert_eq!(t.calls("POST /channels/77/messages"), 1, "the DM");
        t.cleanup().await;
    }

    #[tokio::test]
    async fn the_review_post_shows_the_ticket_that_each_response_opens() {
        let Some(t) = T::new(661).await else { return };
        let cfg = json!({"tickets": {"enabled": true, "log_channel": "602"}});
        t.server_config(0, t.owner(), cfg).await;
        let gid = t.g(0);
        t.set(|m| {
            m.members.insert((gid.get(), t.base + 100), vec![]);
            m.text_channels.insert(602, (gid.get(), false));
        });
        let (form, s) = make(&t, 2, |s| {
            s.body.review_channel = Some(Id::new(300));
            s.body.ticket_each = true;
        })
        .await;
        let id = answer_n(&t, form, &s, 1).await[0];
        response_job(&t.app, gid, &json!({"id": id})).await.unwrap();
        let r = store::review(&t.app.pool, gid.get() as i64, id)
            .await
            .unwrap()
            .unwrap();
        assert!(r.ticket_number.is_some(), "{:?}", r.ticket_number);
        assert_eq!(t.calls("PATCH /channels/300/messages/"), 1);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn roles_on_submit_skip_quarantined_members_and_dangerous_roles() {
        let Some(t) = T::new(824).await else { return };
        t.server_config(0, t.owner(), json!({})).await;
        let (gid, g) = (t.g(0), t.g(0).get());
        let (form, s) = make(&t, 2, |s| {
            s.body.roles_on_submit = vec![Id::new(900), Id::new(901)];
            s.body.several = true;
        })
        .await;
        t.set(|m| {
            // Brim's own role sits above both.
            m.roles.insert(
                g,
                vec![(900, false, 0, 1), (901, false, 8, 2), (950, false, 0, 5)],
            );
            m.members.insert((g, crate::test_support::ME), vec![950]);
            m.members.insert((g, t.base + 100), vec![]);
            m.members.insert((g, t.base + 101), vec![]);
        });
        t.app.invalidate_guild(gid);
        sqlx::query(
            "INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, $2, '{}')",
        )
        .bind(g as i64)
        .bind((t.base + 101) as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
        let ids = answer_n(&t, form, &s, 2).await;
        for id in &ids {
            roles_job(&t.app, gid, &json!({"id": id})).await.unwrap();
        }
        let have = |u: u64| t.mock.lock().unwrap().members[&(g, t.base + u)].clone();
        assert_eq!(have(100), vec![900], "the safe role only");
        assert!(have(101).is_empty(), "a quarantined member gets none");
    }
}
