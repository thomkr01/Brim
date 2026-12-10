//! Forms in DMs: Brim asks one question per DM message. The member types the answer, or presses a
//! button or picks from a menu for a choice. At the end Brim shows every answer with Send and
//! Change. The place is a DM draft (`brim_core::forms::dm`), and the send goes through the same
//! `submit` as the pop-up, so every rule of the form holds here too. Button ids start with `fd:`
//! and carry the form; the member is the one who presses, and the draft is theirs.
use anyhow::Result;
use brim_core::forms::{self as store, Body, DmDraft, NotSent, QKind, Sent, Submission, Via};
use serde_json::{json, Map, Value};
use twilight_model::{
    application::interaction::{Interaction, InteractionData},
    channel::message::{AllowedMentions, Embed, MessageFlags},
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        marker::{ChannelMarker, GuildMarker},
        Id,
    },
};

use crate::{
    app::App,
    forms::{answers_text, component, not_sent, reply_now, tell, with_withdraw, Who},
    giveaways::rendered,
    http_err,
};

const OOPS: &str = "Something went wrong. Try again in a moment.";

fn button(label: &str, id: String, style: u8, emoji: &str) -> Value {
    let mut b = json!({"type": 2, "style": style, "label": clip(label, 80), "custom_id": id});
    if let Some(e) = brim_logging::emoji::button_json(emoji) {
        b["emoji"] = e;
    }
    b
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn rows(list: Vec<Value>) -> Vec<Value> {
    list.chunks(5)
        .map(|r| json!({"type": 1, "components": r}))
        .collect()
}

/// One DM message: text, embeds and button rows.
struct Msg {
    text: String,
    embeds: Vec<Embed>,
    rows: Vec<Value>,
}

/// Question `at` of the form, as the DM preview of the editor draws it: plain text, or the
/// server's `form.dm_question` embed when the form asks for it. A choice gets a button per
/// option, a dropdown or checkboxes a menu; Skip for an optional question, Continue under a text
/// block, and Cancel under each.
async fn question(
    app: &App,
    gid: Id<GuildMarker>,
    form: i64,
    name: &str,
    body: &Body,
    at: usize,
) -> Msg {
    let q = &body.questions[at];
    let (n, count) = ((at + 1).to_string(), body.questions.len().to_string());
    let ask = if q.kind == QKind::Text {
        ""
    } else {
        q.title.as_str()
    };
    let (text, embeds) = if body.dm_embed {
        let vars = [
            ("form_title", name),
            ("question_number", n.as_str()),
            ("question_count", count.as_str()),
            ("question_title", ask),
            ("question_help", q.description.as_str()),
        ];
        rendered(app, gid, "form.dm_question", &vars).await
    } else {
        let help = if q.description.is_empty() {
            String::new()
        } else {
            format!("\n{}", q.description)
        };
        (
            format!("**{name}**\nQuestion {n} of {count}\n{ask}{help}"),
            vec![],
        )
    };
    Msg {
        text,
        embeds,
        rows: question_rows(form, at, q),
    }
}

/// The buttons or menu under a question, then Continue or Skip, and Cancel (also the preview's
/// sample).
pub(crate) fn question_rows(form: i64, at: usize, q: &store::Question) -> Vec<Value> {
    let id = |w: &str| format!("fd:{w}:{form}:{at}");
    let mut out = vec![];
    match q.kind {
        QKind::Choice => {
            let b = q
                .options
                .iter()
                .enumerate()
                .map(|(k, o)| button(&o.label, format!("{}:{k}", id("c")), 2, ""))
                .collect();
            out.extend(rows(b));
        }
        QKind::Dropdown | QKind::Checkboxes => {
            let options: Vec<Value> = q
                .options
                .iter()
                .enumerate()
                .map(|(k, o)| {
                    let mut v = json!({"label": clip(&o.label, 100), "value": k.to_string()});
                    if !o.description.is_empty() {
                        v["description"] = json!(clip(&o.description, 100));
                    }
                    v
                })
                .collect();
            let (lo, hi) = if q.kind == QKind::Checkboxes {
                let top = q.options.len().min(store::MAX_PICKS as usize);
                let hi = q.max_picks.map_or(top, usize::from).clamp(1, top);
                (q.min_picks.unwrap_or(1).max(1) as usize, hi)
            } else {
                (1, 1)
            };
            out.push(json!({"type": 1, "components": [{"type": 3, "custom_id": id("s"),
                "placeholder": "Choose", "min_values": lo.min(hi), "max_values": hi, "options": options}]}));
        }
        _ => {}
    }
    let mut last = vec![];
    if q.kind == QKind::Text {
        last.push(button("Continue", id("k"), 1, "{e:approve}"));
    } else if !q.required {
        last.push(button("Skip", id("k"), 2, ""));
    }
    last.push(button("Cancel", format!("fd:x:{form}"), 2, "{e:deny}"));
    out.push(json!({"type": 1, "components": last}));
    out
}

/// Send, Change and Cancel under the answers (also the preview's sample).
pub(crate) fn summary_rows(form: i64) -> Vec<Value> {
    rows(vec![
        button("Send", format!("fd:y:{form}"), 3, "{e:approve}"),
        button("Change", format!("fd:e:{form}"), 2, "{e:note}"),
        button("Cancel", format!("fd:x:{form}"), 2, "{e:deny}"),
    ])
}

/// The link to the member's DMs under "Check your DMs" (also the preview's sample).
pub(crate) fn dms_row(ch: Id<ChannelMarker>) -> Value {
    let mut link = button("Open DMs", String::new(), 5, "");
    if let Some(o) = link.as_object_mut() {
        o.remove("custom_id");
    }
    link["url"] = json!(format!("https://discord.com/channels/@me/{ch}"));
    json!({"type": 1, "components": [link]})
}

/// Every answer with Send, Change and Cancel.
async fn summary(
    app: &App,
    gid: Id<GuildMarker>,
    form: i64,
    name: &str,
    body: &Body,
    answers: &Map<String, Value>,
) -> Msg {
    let a = answers_text(body, answers);
    let a = if a.is_empty() { "-".to_string() } else { a };
    let (text, embeds) = rendered(
        app,
        gid,
        "form.dm_summary",
        &[("form_title", name), ("answers", &a)],
    )
    .await;
    Msg {
        text,
        embeds,
        rows: summary_rows(form),
    }
}

async fn send(app: &App, ch: Id<ChannelMarker>, m: &Msg) -> Result<()> {
    let rows: Vec<_> = m.rows.iter().cloned().map(component).collect();
    app.http
        .create_message(ch)
        .content(&m.text)
        .embeds(&m.embeds)
        .components(&rows)
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?;
    Ok(())
}

/// A text from the `form.reply` entry, as a DM message.
async fn say(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>, text: &str) -> Result<()> {
    let (t, e) = rendered(app, gid, "form.reply", &[("text", text)]).await;
    send(
        app,
        ch,
        &Msg {
            text: t,
            embeds: e,
            rows: vec![],
        },
    )
    .await
}

/// The other ways a form can be answered, for a member whose DMs are closed.
fn other_ways(body: &Body) -> &'static str {
    match (body.ways.popup, body.ways.web) {
        (true, true) => "You can answer in a pop-up or on the website instead.",
        (true, false) => "You can answer in a pop-up instead.",
        (false, true) => "You can answer on the website instead.",
        _ => "",
    }
}

/// The form's button with DM as its way: the checks of a send that need no answers, then the
/// first question in a DM. The answer in the server is private and says where to go.
pub(crate) async fn start(app: &App, i: &Interaction, who: &Who<'_>, form: i64) -> Result<()> {
    let client = app.http.interaction(app.me.cast());
    // Opening a DM can take longer than Discord's 3 seconds.
    let wait = InteractionResponse {
        kind: InteractionResponseType::DeferredChannelMessageWithSource,
        data: Some(InteractionResponseData {
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    };
    client.create_response(i.id, &i.token, &wait).await?;
    let r = match begin(app, who, form).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(?e, gid = %who.gid, "a form in DMs did not start");
            tell(app, who.gid, OOPS).await
        }
    };
    let d = r.data.unwrap_or_default();
    client
        .update_response(&i.token)
        .content(d.content.as_deref())
        .embeds(d.embeds.as_deref())
        .components(d.components.as_deref())
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?;
    Ok(())
}

async fn begin(app: &App, who: &Who<'_>, form: i64) -> Result<InteractionResponse> {
    let gid = who.gid;
    let (g, user) = (gid.get() as i64, who.user.id.get() as i64);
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
    let body = match store::can_start(&app.pool, (g, form), &f, Via::Dm).await? {
        Ok(b) => b,
        Err(e) => {
            let mut r = not_sent(app, gid, &e).await;
            if matches!(e, NotSent::Already) && store::waits(&app.pool, g, form, user).await? {
                r = with_withdraw(r, form);
            }
            return Ok(r);
        }
    };
    let name = store::get(&app.pool, g, form)
        .await?
        .map_or(String::new(), |f| f.name);
    store::dm_begin(&app.pool, form, user, &body.hash(), 0).await?;
    let first = question(app, gid, form, &name, &body, 0).await;
    let sent = async {
        let ch = app
            .http
            .create_private_channel(who.user.id)
            .await?
            .model()
            .await?
            .id;
        send(app, ch, &first).await?;
        anyhow::Ok(ch)
    };
    let ch = match tokio::time::timeout(crate::reply::DM_WAIT * 3, sent).await {
        Ok(Ok(ch)) => ch,
        Ok(Err(e)) => {
            store::drop_draft(&app.pool, form, user).await?;
            let closed = e
                .downcast_ref::<twilight_http::Error>()
                .is_some_and(http_err::dms_closed);
            if !closed {
                return Err(e);
            }
            let vars = [
                ("form_title", name.as_str()),
                ("other_ways", other_ways(&body)),
            ];
            let (t, e) = rendered(app, gid, "form.dm_closed", &vars).await;
            return Ok(reply_now(
                &t,
                e,
                vec![],
                InteractionResponseType::ChannelMessageWithSource,
            ));
        }
        Err(_) => {
            store::drop_draft(&app.pool, form, user).await?;
            return Ok(tell(app, gid, OOPS).await);
        }
    };
    let (t, e) = rendered(app, gid, "form.dm_started", &[("form_title", &name)]).await;
    let row = component(dms_row(ch));
    Ok(reply_now(
        &t,
        e,
        vec![row],
        InteractionResponseType::ChannelMessageWithSource,
    ))
}

/// A message to Brim in a DM: the answer to the question the member's DM form is at. False when
/// the member has no DM form, so the DM goes on to tickets.
pub async fn on_dm(app: &App, m: &twilight_model::channel::Message) -> Result<bool> {
    let user = m.author.id.get() as i64;
    let Some(dd) = store::dm_draft(&app.pool, user).await? else {
        return Ok(false);
    };
    let gid = Id::new(dd.guild as u64);
    let ch = m.channel_id;
    if !dd.live {
        store::drop_draft(&app.pool, dd.form, user).await?;
        let (t, e) = rendered(app, gid, "form.dm_timed_out", &[("form_title", &dd.name)]).await;
        send(
            app,
            ch,
            &Msg {
                text: t,
                embeds: e,
                rows: vec![],
            },
        )
        .await?;
        return Ok(true);
    }
    let step = dd.draft.step;
    let q = usize::try_from(step)
        .ok()
        .and_then(|s| dd.body.questions.get(s));
    match q.map(|q| q.kind) {
        None => {
            say(
                app,
                gid,
                ch,
                "Press Send to send your answers, or Change to fix one.",
            )
            .await?
        }
        Some(QKind::Short | QKind::Paragraph) => {
            let text = m.content.trim();
            if text.is_empty() {
                say(app, gid, ch, "Type your answer as text.").await?;
            } else {
                answer(app, ch, &dd, user, step as usize, json!(text)).await?;
            }
        }
        Some(QKind::Text) => say(app, gid, ch, "Press Continue above.").await?,
        Some(_) => say(app, gid, ch, "Use the buttons or the menu above to answer.").await?,
    }
    Ok(true)
}

/// Stores the answer to question `at` and sends the next question, or every answer when none is
/// left. A wrong answer is told, and the member answers the same question again.
async fn answer(
    app: &App,
    ch: Id<ChannelMarker>,
    dd: &DmDraft,
    user: i64,
    at: usize,
    value: Value,
) -> Result<()> {
    let gid = Id::new(dd.guild as u64);
    if dd.body.hash() != dd.draft.seen {
        store::drop_draft(&app.pool, dd.form, user).await?;
        return say(app, gid, ch, &NotSent::Changed.text()).await;
    }
    let Some(q) = dd.body.questions.get(at) else {
        return Ok(());
    };
    let mut answers = dd.draft.answers.clone();
    answers.insert(q.id.clone(), value);
    if let Err(why) = store::check_page(std::slice::from_ref(q), &answers) {
        return say(app, gid, ch, &why).await;
    }
    let next = dd.body.next_dm(&answers);
    let to = next.map_or(store::DM_SUMMARY, |n| n as i16);
    // Two quick messages: only the first one moves the form on.
    if !store::dm_move(&app.pool, dd.form, user, at as i16, &answers, to).await? {
        return Ok(());
    }
    let m = match next {
        Some(n) => question(app, gid, dd.form, &dd.name, &dd.body, n).await,
        None => summary(app, gid, dd.form, &dd.name, &dd.body, &answers).await,
    };
    send(app, ch, &m).await
}

/// Takes the buttons off the message a DM button sits on, so an answered question shows none.
fn done(text: Option<(String, Vec<Embed>)>) -> InteractionResponse {
    let (content, embeds) = match text {
        Some((t, e)) => (Some(t), Some(e)),
        None => (None, None),
    };
    InteractionResponse {
        kind: InteractionResponseType::UpdateMessage,
        data: Some(InteractionResponseData {
            content,
            embeds,
            components: Some(vec![]),
            ..Default::default()
        }),
    }
}

/// The buttons and menus of a DM form (`fd:` ids). False for other interactions.
pub async fn handle(app: &App, i: &Interaction) -> Result<bool> {
    let (id, values) = match &i.data {
        Some(InteractionData::MessageComponent(c)) => (c.custom_id.as_str(), c.values.clone()),
        _ => return Ok(false),
    };
    let Some(rest) = id.strip_prefix("fd:") else {
        return Ok(false);
    };
    let (Some(user), Some(ch)) = (i.author(), i.channel.as_ref().map(|c| c.id)) else {
        return Ok(true);
    };
    let client = app.http.interaction(app.me.cast());
    let parts: Vec<&str> = rest.split(':').collect();
    let num = |k: usize| {
        parts
            .get(k)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(-1)
    };
    let (form, uid) = (num(1), user.id.get() as i64);
    let Some(g) = store::form_guild(&app.pool, form).await? else {
        let r = reply_now(
            &NotSent::Gone.text(),
            vec![],
            vec![],
            InteractionResponseType::ChannelMessageWithSource,
        );
        client.create_response(i.id, &i.token, &r).await?;
        return Ok(true);
    };
    let gid: Id<GuildMarker> = Id::new(g as u64);
    // Send reads the member from Discord and waits for a turn to store: answer Discord first,
    // so that the press does not pass its 3 seconds.
    let late = parts.first() == Some(&"y");
    if late {
        let defer = InteractionResponse {
            kind: InteractionResponseType::DeferredUpdateMessage,
            data: None,
        };
        client.create_response(i.id, &i.token, &defer).await?;
    }
    let r = match route(app, &parts, &values, gid, form, uid, user).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(?e, %gid, "a form button in DMs failed");
            Step::only(tell(app, gid, OOPS).await)
        }
    };
    if !late {
        client.create_response(i.id, &i.token, &r.reply).await?;
    } else {
        let d = r.reply.data.unwrap_or_default();
        if r.reply.kind == InteractionResponseType::UpdateMessage {
            client
                .update_response(&i.token)
                .content(d.content.as_deref())
                .embeds(d.embeds.as_deref())
                .components(d.components.as_deref())
                .allowed_mentions(Some(&AllowedMentions::default()))
                .await?;
        } else {
            let mut f = client.create_followup(&i.token);
            if let Some(c) = d.content.as_deref() {
                f = f.content(c);
            }
            f.embeds(d.embeds.as_deref().unwrap_or_default())
                .components(d.components.as_deref().unwrap_or_default())
                .flags(d.flags.unwrap_or(MessageFlags::empty()))
                .allowed_mentions(Some(&AllowedMentions::default()))
                .await?;
        }
    }
    if let Some(m) = r.then {
        send(app, ch, &m).await?;
    }
    if let Some((dd, at, value)) = r.answer {
        answer(app, ch, &dd, uid, at, value).await?;
    }
    Ok(true)
}

/// The answer to a press, and the next message to send after it.
struct Step {
    reply: InteractionResponse,
    then: Option<Msg>,
    /// An answer to store after the reply: the draft, the question and the answer.
    answer: Option<(DmDraft, usize, Value)>,
}

impl Step {
    fn only(reply: InteractionResponse) -> Self {
        Self {
            reply,
            then: None,
            answer: None,
        }
    }
}

async fn route(
    app: &App,
    parts: &[&str],
    values: &[String],
    gid: Id<GuildMarker>,
    form: i64,
    uid: i64,
    user: &twilight_model::user::User,
) -> Result<Step> {
    let g = gid.get() as i64;
    let num = |k: usize| {
        parts
            .get(k)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(-1)
    };
    // The member's Withdraw needs no draft.
    if parts.first() == Some(&"w") {
        if !store::withdraw(&app.pool, g, form, uid).await? {
            return Ok(Step::only(crate::forms::unused(app, gid).await));
        }
        let name = store::get(&app.pool, g, form)
            .await?
            .map_or(String::new(), |f| f.name);
        return Ok(Step::only(done(Some(
            rendered(app, gid, "form.withdrawn", &[("form_title", &name)]).await,
        ))));
    }
    let dd = store::dm_draft(&app.pool, uid)
        .await?
        .filter(|d| d.form == form);
    let Some(dd) = dd.filter(|d| d.live) else {
        store::drop_draft(&app.pool, form, uid).await?;
        let name = store::get(&app.pool, g, form)
            .await?
            .map_or(String::new(), |f| f.name);
        return Ok(Step::only(done(Some(
            rendered(app, gid, "form.dm_timed_out", &[("form_title", &name)]).await,
        ))));
    };
    let step = dd.draft.step;
    let at = num(2);
    let q = usize::try_from(at)
        .ok()
        .and_then(|a| dd.body.questions.get(a));
    // A button of a question the member is not at (answered already, or changed since).
    let here = |k: &str| parts.first() == Some(&k) && at == step as i64 && q.is_some();
    let picked = |k: usize| {
        q.and_then(|q| q.options.get(k))
            .map(|o| json!(o.label.trim()))
    };
    let value = match parts.first().copied() {
        Some("c") if here("c") => picked(num(3).max(0) as usize),
        Some("s") if here("s") => {
            let labels: Vec<Value> = values
                .iter()
                .filter_map(|v| v.parse().ok())
                .filter_map(picked)
                .collect();
            match q.map(|q| q.kind) {
                Some(QKind::Checkboxes) => Some(Value::Array(labels)),
                _ => labels.into_iter().next(),
            }
        }
        Some("k") if here("k") && q.is_some_and(|q| q.kind == QKind::Text || !q.required) => {
            Some(Value::Null)
        }
        Some("x") => {
            store::drop_draft(&app.pool, form, uid).await?;
            let r = rendered(app, gid, "form.cancelled", &[("form_title", &dd.name)]).await;
            return Ok(Step::only(done(Some(r))));
        }
        Some("e") if step == store::DM_SUMMARY => {
            return Ok(Step::only(change(app, gid, form, &dd.body).await))
        }
        Some("q") if step == store::DM_SUMMARY => {
            let pick = values.first().and_then(|v| v.parse::<usize>().ok());
            let Some((n, q)) = pick.and_then(|n| dd.body.questions.get(n).map(|q| (n, q))) else {
                return Ok(Step::only(crate::forms::unused(app, gid).await));
            };
            let mut answers = dd.draft.answers.clone();
            answers.remove(&q.id);
            if !store::dm_move(&app.pool, form, uid, step, &answers, n as i16).await? {
                return Ok(Step::only(done(None)));
            }
            let m = question(app, gid, form, &dd.name, &dd.body, n).await;
            return Ok(Step {
                reply: done(None),
                then: Some(m),
                answer: None,
            });
        }
        Some("y") if step == store::DM_SUMMARY => {
            return send_form(app, gid, form, &dd, user).await
        }
        _ => return Ok(Step::only(crate::forms::unused(app, gid).await)),
    };
    let Some(value) = value else {
        return Ok(Step::only(crate::forms::unused(app, gid).await));
    };
    // The press takes the buttons off; `answer` sends the next message after it.
    Ok(Step {
        reply: done(None),
        then: None,
        answer: Some((dd, at as usize, value)),
    })
}

/// Change: a menu of the questions (25 to a menu, so 100 questions fit in four). The pick is
/// asked again, and after it the answers show again.
async fn change(app: &App, gid: Id<GuildMarker>, form: i64, body: &Body) -> InteractionResponse {
    let options: Vec<Value> = body
        .questions
        .iter()
        .enumerate()
        .filter(|(_, q)| q.kind != QKind::Text)
        .map(|(n, q)| json!({"label": clip(&format!("{}. {}", n + 1, q.title), 100), "value": n.to_string()}))
        .collect();
    let menus: Vec<_> = options
        .chunks(25)
        .enumerate()
        .map(|(k, o)| {
            component(json!({"type": 1, "components": [{"type": 3, "custom_id": format!("fd:q:{form}:{k}"),
                "placeholder": "Pick the question to change", "options": o}]}))
        })
        .collect();
    let (t, e) = rendered(
        app,
        gid,
        "form.reply",
        &[("text", "Pick the question to change.")],
    )
    .await;
    reply_now(
        &t,
        e,
        menus,
        InteractionResponseType::ChannelMessageWithSource,
    )
}

/// Send: the member is read once from Discord for the form's rules, then the one `submit` of
/// every way. The answers message shows the result in place of its buttons.
async fn send_form(
    app: &App,
    gid: Id<GuildMarker>,
    form: i64,
    dd: &DmDraft,
    user: &twilight_model::user::User,
) -> Result<Step> {
    let (g, uid) = (gid.get() as i64, user.id.get() as i64);
    let Some(member) = http_err::member(&app.http, gid, user.id).await? else {
        return Ok(Step::only(
            tell(app, gid, "You must be in the server to send this form.").await,
        ));
    };
    let f = crate::giveaways::facts(
        app,
        gid,
        uid as u64,
        user.bot,
        &member.roles,
        crate::giveaways::ms(member.joined_at),
        member.communication_disabled_until,
    )
    .await?;
    let sub = Submission {
        guild: g,
        form,
        facts: &f,
        answers: &dd.draft.answers,
        via: Via::Dm,
        seen: &dd.draft.seen,
        started_at: Some(dd.draft.started_at),
    };
    Ok(match store::submit(&app.pool, &sub).await? {
        Ok(sent) => {
            let (key, number) = match sent {
                Sent::New { number, .. } => ("form.sent", number),
                Sent::Edited { number, .. } => ("form.updated", number),
            };
            let n = number.to_string();
            let vars = [
                ("form_title", dd.name.as_str()),
                ("response_number", n.as_str()),
            ];
            let mut r = done(Some(rendered(app, gid, key, &vars).await));
            if store::waits(&app.pool, g, form, uid).await? {
                let row = json!({"type": 1, "components": [button("Withdraw", format!("fd:w:{form}"), 4, "{e:x}")]});
                if let Some(d) = r.data.as_mut() {
                    d.components = Some(vec![component(row)]);
                }
            }
            Step::only(r)
        }
        // Nothing was stored and the answers stay: Send can be pressed again.
        Err(e @ (NotSent::Busy | NotSent::Bad(_) | NotSent::Cooldown(_))) => {
            Step::only(not_sent(app, gid, &e).await)
        }
        Err(e) => {
            store::drop_draft(&app.pool, form, uid).await?;
            Step::only(done(Some(
                rendered(app, gid, "form.reply", &[("text", &e.text())]).await,
            )))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;
    use twilight_model::{channel::Message, guild::PartialMember, user::User};

    fn user(id: u64) -> User {
        serde_json::from_value(
            json!({"id": id.to_string(), "username": "u", "discriminator": "0", "avatar": null}),
        )
        .unwrap()
    }

    fn member() -> PartialMember {
        serde_json::from_value(
            json!({"roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00",
            "deaf": false, "mute": false, "flags": 0}),
        )
        .unwrap()
    }

    fn dm(from: u64, text: &str) -> Message {
        serde_json::from_value(
            json!({"id": "5", "channel_id": "77", "author": user(from), "content": text,
            "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
            "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
            "embeds": [], "components": [], "pinned": false, "type": 0}),
        )
        .unwrap()
    }

    /// A form with a typed question, a choice and an optional question, answered in DMs.
    async fn form(t: &T) -> i64 {
        let mut s = store::Starter::StaffApplication.setup();
        s.body.ways.dm = true;
        s.body.questions = serde_json::from_value(json!([
            {"id": "a", "kind": "short", "title": "Name", "required": true, "min": 2},
            {"id": "b", "kind": "choice", "title": "Pick", "required": true,
             "options": [{"label": "Red"}, {"label": "Blue"}]},
            {"id": "c", "kind": "short", "title": "More", "required": false}
        ]))
        .unwrap();
        store::create(&t.app.pool, t.g(0).get() as i64, 9, &s)
            .await
            .unwrap()
            .unwrap()
    }

    fn sent(t: &T) -> usize {
        t.calls("POST /channels/77/messages")
    }

    #[tokio::test]
    async fn a_form_in_dms_asks_each_question_and_sends_through_the_one_submit() {
        let Some(t) = T::new(828).await else { return };
        let (gid, g) = (t.g(0), t.g(0).get() as i64);
        let form = form(&t).await;
        let (uid, u, m) = (t.base + 5, user(t.base + 5), member());
        t.set(|k| {
            k.members.insert((gid.get(), uid), vec![]);
        });
        let who = Who {
            gid,
            user: &u,
            member: &m,
            message: None,
        };
        let r = begin(&t.app, &who, form).await.unwrap();
        assert!(serde_json::to_string(&r).unwrap().contains("@me/77"));
        assert_eq!(sent(&t), 1, "question 1");
        // Too short: told, and the same question stays.
        assert!(on_dm(&t.app, &dm(uid, "x")).await.unwrap());
        let d = store::dm_draft(&t.app.pool, uid as i64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(d.draft.step, 0);
        assert!(on_dm(&t.app, &dm(uid, "Sam")).await.unwrap());
        let d = store::dm_draft(&t.app.pool, uid as i64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(d.draft.step, 1);
        // Typing at a choice only points at the buttons.
        assert!(on_dm(&t.app, &dm(uid, "Red")).await.unwrap());
        // An old button of question 1 does nothing.
        let f = form.to_string();
        let s = route(&t.app, &["c", &f, "0", "0"], &[], gid, form, uid as i64, &u)
            .await
            .unwrap();
        assert!(s.answer.is_none());
        let s = route(&t.app, &["c", &f, "1", "1"], &[], gid, form, uid as i64, &u)
            .await
            .unwrap();
        let (dd, at, v) = s.answer.unwrap();
        answer(&t.app, Id::new(77), &dd, uid as i64, at, v)
            .await
            .unwrap();
        // Skip the optional one: every answer shows with Send.
        let s = route(&t.app, &["k", &f, "2"], &[], gid, form, uid as i64, &u)
            .await
            .unwrap();
        let (dd, at, v) = s.answer.unwrap();
        answer(&t.app, Id::new(77), &dd, uid as i64, at, v)
            .await
            .unwrap();
        let d = store::dm_draft(&t.app.pool, uid as i64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(d.draft.step, store::DM_SUMMARY);
        // Change question 1, answer it again, and the answers show again.
        let s = route(
            &t.app,
            &["q", &f, "0"],
            &["0".into()],
            gid,
            form,
            uid as i64,
            &u,
        )
        .await
        .unwrap();
        assert!(s.then.is_some());
        assert!(on_dm(&t.app, &dm(uid, "Alex")).await.unwrap());
        let d = store::dm_draft(&t.app.pool, uid as i64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(d.draft.step, store::DM_SUMMARY);
        let s = route(&t.app, &["y", &f], &[], gid, form, uid as i64, &u)
            .await
            .unwrap();
        assert!(serde_json::to_string(&s.reply)
            .unwrap()
            .contains(&format!("fd:w:{form}")));
        let (via, answers): (String, Value) = sqlx::query_as(
            "SELECT via, answers FROM form_responses WHERE form_id = $1 AND user_id = $2",
        )
        .bind(form)
        .bind(uid as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(via, "dm");
        assert_eq!(answers, json!({"a": "Alex", "b": "Blue"}));
        // The draft is gone, so a DM goes on to tickets.
        assert!(!on_dm(&t.app, &dm(uid, "hi")).await.unwrap());
        // Withdraw from the DM.
        let s = route(&t.app, &["w", &f], &[], gid, form, uid as i64, &u)
            .await
            .unwrap();
        assert!(serde_json::to_string(&s.reply)
            .unwrap()
            .contains("withdrawn"));
        assert!(!store::waits(&t.app.pool, g, form, uid as i64)
            .await
            .unwrap());
        t.cleanup().await;
    }

    #[tokio::test]
    async fn closed_dms_name_the_other_ways_and_a_late_answer_is_timed_out() {
        let Some(t) = T::new(829).await else { return };
        let gid = t.g(0);
        let form = form(&t).await;
        let (uid, u, m) = (t.base + 6, user(t.base + 6), member());
        let who = Who {
            gid,
            user: &u,
            member: &m,
            message: None,
        };
        t.set(|k| k.dms_closed = true);
        let r = serde_json::to_string(&begin(&t.app, &who, form).await.unwrap()).unwrap();
        assert!(
            r.contains("cannot send you a DM") && r.contains("pop-up"),
            "{r}"
        );
        assert!(store::dm_draft(&t.app.pool, uid as i64)
            .await
            .unwrap()
            .is_none());
        // Any other failed send is an error, and no draft is left either.
        t.set(|k| {
            k.dms_closed = false;
            k.fail_message = true;
        });
        assert!(begin(&t.app, &who, form).await.is_err());
        assert!(store::dm_draft(&t.app.pool, uid as i64)
            .await
            .unwrap()
            .is_none());
        t.set(|k| k.fail_message = false);
        begin(&t.app, &who, form).await.unwrap();
        sqlx::query(
            "UPDATE form_drafts SET expires_at = now() - interval '1 minute' WHERE form_id = $1",
        )
        .bind(form)
        .execute(&t.app.pool)
        .await
        .unwrap();
        assert!(on_dm(&t.app, &dm(uid, "Sam")).await.unwrap());
        assert!(store::dm_draft(&t.app.pool, uid as i64)
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            other_ways(&store::Body::default()),
            "You can answer in a pop-up instead."
        );
        t.cleanup().await;
    }
}
