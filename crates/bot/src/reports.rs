//! Message context menus: Report Message (anyone) and the two purges (staff). A report is logged with
//! action buttons; the staff who press them need the Manage Reports permit plus the permit of the action.
use anyhow::Result;
use brim_logging::emoji::{Emoji, CLOSE, LINK, PAGE_FIRST, PAGE_LAST, PAGE_NEXT, PAGE_PREV};
use brim_logging::emoji::{AGE, MEMBER, NO, YES};
use brim_logging::{
    embed::{HANDLED, ORANGE},
    Log, LogKind,
};
use twilight_model::{
    application::interaction::{application_command::CommandData, Interaction, InteractionData},
    channel::{
        message::{
            component::{ActionRow, Button, ButtonStyle, Component, TextInput, TextInputStyle},
            embed::EmbedField,
            AllowedMentions, MessageFlags,
        },
        Message,
    },
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        marker::{AutoModerationRuleMarker, ChannelMarker, GuildMarker, UserMarker},
        Id,
    },
};

use crate::{
    app::App,
    commands::{self, ModKind},
    modcmds::{Anchor, ModCmd},
    reply::{self, Said},
};

/// One member cannot flood the report channel.
const REPORTS_PER_HOUR: i64 = 10;
const SNIPPET: usize = 300;
const ACTION_LOG: &str = "Action Log";

/// The purge a message context menu asks for; `Err` is the reply text.
pub fn message_menu(data: &CommandData) -> Result<ModCmd, String> {
    let msg = data
        .target_id
        .zip(data.resolved.as_ref())
        .and_then(|(t, r)| r.messages.get(&t.cast()));
    let Some(msg) = msg else {
        return Err("Message not found".into());
    };
    let from = match data.name.as_str() {
        "Purge 100 From Here" => Anchor::From(msg.id.get()),
        "Purge 100 Until Here" => Anchor::Until(msg.id.get()),
        _ => return Err(crate::reply::UNKNOWN_COMMAND.into()),
    };
    Ok(ModCmd::Purge {
        count: 100,
        user: None,
        from: Some(from),
        filters: vec![],
        own: vec![],
        before: None,
    })
}

fn button(label: &str, id: i64, action: &str, style: ButtonStyle) -> Component {
    Component::Button(Button {
        id: None,
        custom_id: Some(format!("report:{id}:{action}")),
        disabled: false,
        emoji: None,
        label: Some(label.into()),
        style,
        url: None,
        sku_id: None,
    })
}

pub(crate) fn rows(id: i64, jump: String, deletable: bool) -> Vec<Component> {
    let row = |components| {
        Component::ActionRow(ActionRow {
            id: None,
            components,
        })
    };
    let link = Component::Button(LINK.on(Button {
        id: None,
        custom_id: None,
        disabled: false,
        emoji: None,
        label: Some("View Message ↗".into()),
        style: ButtonStyle::Link,
        url: Some(jump),
        sku_id: None,
    }));
    vec![
        row(std::iter::once(link)
            .chain(deletable.then(|| button("Delete Message", id, "delete", ButtonStyle::Success)))
            .chain([button("Dismiss Report", id, "dismiss", ButtonStyle::Danger)])
            .collect()),
        row(vec![
            button("User Info", id, "cases", ButtonStyle::Secondary),
            button("Warn", id, "warn", ButtonStyle::Secondary),
            button("Timeout", id, "timeout", ButtonStyle::Secondary),
            button("Kick", id, "kick", ButtonStyle::Secondary),
            button("Ban", id, "ban", ButtonStyle::Secondary),
        ]),
    ]
}

async fn report(
    app: &App,
    gid: Id<GuildMarker>,
    reporter: Id<UserMarker>,
    msg: &Message,
    reporter_name: &str,
    reason: &str,
) -> Result<Option<Said>> {
    let g = gid.get() as i64;
    let no = |key| async move { Ok(Some(reply::say(app, gid, key, &[]).await)) };
    if !app.cfg(gid.get()).await?.modules.moderation {
        return no("reply.report.module_off").await;
    }
    let Some(log) = app
        .cfg(gid.get())
        .await?
        .logging
        .target(LogKind::Report, None)
    else {
        return no("reply.report.not_set_up").await;
    };
    if msg.author.bot {
        return no("reply.report.bot_message").await;
    }
    if msg.author.id == reporter {
        return no("reply.report.own_message").await;
    }
    let banned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM report_blacklist WHERE guild_id=$1 AND user_id=$2)",
    )
    .bind(g)
    .bind(reporter.get() as i64)
    .fetch_one(&app.pool)
    .await?;
    if banned {
        return no("reply.report.blacklisted").await;
    }
    // The normal "sent" answer, so a report never tells a member who is whitelisted.
    if app.whitelisted(gid, msg.author.id, "reports").await? {
        return Ok(None);
    }
    // Count and insert under one lock, or parallel reports all see room and pass the hourly cap.
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('reports:' || $1 || ':' || $2, 0))")
        .bind(g)
        .bind(reporter.get() as i64)
        .execute(&mut *tx)
        .await?;
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reports WHERE guild_id=$1 AND reporter_id=$2 AND created_at > now() - interval '1 hour'",
    )
    .bind(g)
    .bind(reporter.get() as i64)
    .fetch_one(&mut *tx)
    .await?;
    if recent >= REPORTS_PER_HOUR {
        return no("reply.report.too_many").await;
    }
    let content: String = msg.content.chars().take(SNIPPET).collect();
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO reports (guild_id, reporter_id, target_id, channel_id, message_id, content, reason)
         VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(g)
    .bind(reporter.get() as i64)
    .bind(msg.author.id.get() as i64)
    .bind(msg.channel_id.get() as i64)
    .bind(msg.id.get() as i64)
    .bind(&content)
    .bind(reason)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some(id) = id else {
        return no("reply.report.already").await;
    };
    let jump = format!(
        "https://discord.com/channels/{gid}/{}/{}",
        msg.channel_id, msg.id
    );
    let built = reported_log(
        &msg.author,
        (reporter, reporter_name),
        &jump,
        &content,
        reason,
    );
    let embed = crate::events::framed_log(app, gid, "log.report", built).await;
    let sent = app
        .http
        .create_message(log)
        .embeds(&[embed])
        .components(&rows(id, jump, true))
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await;
    posted(app, id, sent).await?;
    Ok(None)
}

/// Keeps where the report log was posted, so a change on the dashboard can edit it; a refused post
/// removes the report again.
async fn posted(
    app: &App,
    id: i64,
    sent: Result<twilight_http::Response<Message>, twilight_http::Error>,
) -> Result<()> {
    let m = match sent {
        Ok(r) => r.model().await?,
        Err(e) => {
            sqlx::query("DELETE FROM reports WHERE id=$1")
                .bind(id)
                .execute(&app.pool)
                .await?;
            return Err(e.into());
        }
    };
    sqlx::query("UPDATE reports SET log_channel_id=$2, log_message_id=$3 WHERE id=$1")
        .bind(id)
        .bind(m.channel_id.get() as i64)
        .bind(m.id.get() as i64)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Files a report for a message Discord's AutoMod already blocked, with the same action buttons
/// (minus Delete, the message is gone). `false` when this server has no report channel.
pub async fn file_native(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Option<Id<ChannelMarker>>,
    target: Id<UserMarker>,
    content: &str,
    rule: Id<AutoModerationRuleMarker>,
) -> Result<bool> {
    let Some(log) = app
        .cfg(gid.get())
        .await?
        .logging
        .target(LogKind::Report, None)
    else {
        return Ok(false);
    };
    let content: String = content.chars().take(SNIPPET).collect();
    // The blocked message has no id; milliseconds and 20 random bits keep the (guild, reporter,
    // message) key unique, also for a burst of blocks in one second.
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO reports (guild_id, reporter_id, target_id, channel_id, message_id, content, reason)
         VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING id",
    )
    .bind(gid.get() as i64)
    .bind(app.me.get() as i64)
    .bind(target.get() as i64)
    .bind(channel.map_or(0, |c| c.get() as i64))
    .bind((crate::automod::now_ms() << 20) | (rand::random::<u32>() & 0xF_FFFF) as i64)
    .bind(&content)
    .bind(format!("Discord AutoMod rule {rule}"))
    .fetch_one(&app.pool)
    .await?;
    let jump = format!(
        "https://discord.com/channels/{gid}/{}",
        channel.map_or(String::new(), |c| c.to_string())
    );
    let built = native_log(target, rule, &content);
    let embed = crate::events::framed_log(app, gid, "log.report", built).await;
    let sent = app
        .http
        .create_message(log)
        .embeds(&[embed])
        .components(&rows(id, jump, false))
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await;
    posted(app, id, sent).await?;
    Ok(true)
}

/// The job a dismiss or reopen on the dashboard queues: the report log in Discord gets the same
/// "Action Log" line, colour and buttons as a press there.
pub const POST_JOB: &str = "report_post";

pub async fn post_job(app: &App, gid: Id<GuildMarker>, payload: &serde_json::Value) -> Result<()> {
    let id = payload["id"].as_i64().unwrap_or(0);
    let by = payload["by"].as_i64().unwrap_or(0);
    #[allow(clippy::type_complexity)]
    let row: Option<(String, Option<i64>, Option<i64>, i64, i64, i64)> = sqlx::query_as(
        "SELECT status, log_channel_id, log_message_id, channel_id, message_id, reporter_id
         FROM reports WHERE id=$1 AND guild_id=$2",
    )
    .bind(id)
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    // A report from before the post was kept, or one that is gone: nothing to edit.
    let Some((status, Some(lc), Some(lm), channel, message, reporter)) = row else {
        return Ok(());
    };
    let (lc, lm) = (Id::<ChannelMarker>::new(lc as u64), Id::new(lm as u64));
    let msg = match app.http.message(lc, lm).await {
        Ok(r) => r.model().await?,
        Err(e) if crate::http_err::gone(&e) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let Some(mut embed) = msg.embeds.first().cloned() else {
        return Ok(());
    };
    // The status this job was queued for: a later change queues its own job, and a press in
    // Discord in between must not be written as this decision.
    let status = payload["status"].as_str().map_or(status, String::from);
    let open = status == "open";
    let what = if open { "reopened" } else { "dismissed" };
    let line = format!(
        "- **Report was {what} by** {} on the dashboard <t:{}:R>",
        brim_core::people::person(by),
        crate::app::now_secs()
    );
    add_line(&mut embed, line, Some(if open { ORANGE } else { HANDLED }));
    // Discord's AutoMod reports (filed by Brim) have no message to open or delete.
    let native = reporter == app.me.get() as i64;
    let components = if !open {
        vec![]
    } else if native {
        rows(
            id,
            format!("https://discord.com/channels/{gid}/{channel}"),
            false,
        )
    } else {
        rows(
            id,
            format!("https://discord.com/channels/{gid}/{channel}/{message}"),
            true,
        )
    };
    let embeds = [embed];
    app.http
        .update_message(lc, lm)
        .embeds(Some(&embeds))
        .components(Some(&components))
        .await?;
    Ok(())
}

/// Adds `line` to the report's "Action Log" field (a field holds 1024 characters; a very long
/// history just stops growing) and sets the colour.
fn add_line(embed: &mut twilight_model::channel::message::Embed, line: String, color: Option<u32>) {
    match embed.fields.iter_mut().find(|f| f.name == ACTION_LOG) {
        Some(f) if f.value.len() + line.len() < 1024 => f.value = format!("{}\n{line}", f.value),
        Some(_) => {}
        None => embed.fields.push(EmbedField {
            inline: false,
            name: ACTION_LOG.into(),
            value: line,
        }),
    }
    if color.is_some() {
        embed.color = color;
    }
}

/// A stored excerpt as the report log shows it: in a spoiler, or "(no text)".
fn excerpt(content: &str) -> String {
    if content.is_empty() {
        "(no text)".into()
    } else {
        format!("||{}||", content.replace('|', "|\u{200b}"))
    }
}

/// The report log of a message `author` wrote, reported by `reporter`.
pub(crate) fn reported_log(
    author: &twilight_model::user::User,
    (reporter, reporter_name): (Id<UserMarker>, &str),
    jump: &str,
    content: &str,
    reason: &str,
) -> Log {
    let created = ((author.id.get() >> 22) + 1_420_070_400_000) / 1000;
    let (member, by) = (format!("<@{}>", author.id), format!("<@{reporter}>"));
    let created = format!("<t:{created}:F>");
    let excerpt = excerpt(content);
    Log::new("", ORANGE)
        .entry("log.report.message_reported")
        .author(
            author,
            &format!("A message by {} has been reported!", author.name),
        )
        .thumbnail(author)
        .text(&format!(
            "{member}'s [message]({jump}) has been reported by {by}"
        ))
        .text(&format!(
            "{MEMBER} **Member:** {} [{}]",
            author.name, author.id
        ))
        .text(&format!("{AGE} **Creation:** {created}"))
        .time()
        .field("Reported Message:", &excerpt)
        .field("Reason:", reason)
        .footer(&format!(
            "Reported by {reporter_name} | TARGET: {}",
            author.id
        ))
        .var("member", &member)
        .var("member.username", &author.name)
        .var("member.id", &author.id.to_string())
        .var("member.created_at", &created)
        .var("message.link", jump)
        .var("by", &by)
        .var("reporter", reporter_name)
        .var("content", &excerpt)
        .var("reason", reason)
}

/// The report log of a message Discord's AutoMod rule `rule` blocked.
pub(crate) fn native_log(
    target: Id<UserMarker>,
    rule: Id<AutoModerationRuleMarker>,
    content: &str,
) -> Log {
    let excerpt = excerpt(content);
    Log::new("Discord AutoMod Report", ORANGE)
        .text(&format!(
            "<@{target}>'s message was blocked by Discord AutoMod rule `{rule}`"
        ))
        .time()
        .field("Blocked Message:", &excerpt)
        .footer(&format!("Reported by Brim | TARGET: {target}"))
        .var("member", &format!("<@{target}>"))
        .var("member.id", &target.to_string())
        .var("rule", &format!("`{rule}`"))
        .var("content", &excerpt)
}

const MODAL: &str = "reportm:";

/// Report Message asks for a reason first ("Report Message" modal).
#[allow(deprecated)]
async fn open_modal(app: &App, i: &Interaction, data: &CommandData) -> Result<()> {
    // Moderation off: no form; the member gets the refusal at once.
    if let Some(gid) = i.guild_id {
        if !app.cfg(gid.get()).await?.modules.moderation {
            let said = reply::say(app, gid, "reply.report.module_off", &[]).await;
            let resp = InteractionResponse {
                kind: InteractionResponseType::ChannelMessageWithSource,
                data: Some(InteractionResponseData {
                    content: (!said.text.is_empty()).then_some(said.text),
                    embeds: Some(said.embeds),
                    flags: Some(MessageFlags::EPHEMERAL),
                    ..Default::default()
                }),
            };
            let client = app.http.interaction(Id::new(app.me.get()));
            client.create_response(i.id, &i.token, &resp).await?;
            return Ok(());
        }
    }
    let msg = data
        .target_id
        .zip(data.resolved.as_ref())
        .and_then(|(t, r)| r.messages.get(&t.cast()));
    let Some(msg) = msg else { return Ok(()) };
    let input = Component::TextInput(TextInput {
        id: None,
        custom_id: "reason".into(),
        label: Some("Reason".into()),
        max_length: Some(1000),
        min_length: Some(1),
        placeholder: None,
        required: Some(true),
        style: TextInputStyle::Paragraph,
        value: None,
    });
    let resp = InteractionResponse {
        kind: InteractionResponseType::Modal,
        data: Some(InteractionResponseData {
            custom_id: Some(format!("{MODAL}{}:{}", msg.channel_id, msg.id)),
            title: Some("Report Message".into()),
            components: Some(vec![Component::ActionRow(ActionRow {
                id: None,
                components: vec![input],
            })]),
            ..Default::default()
        }),
    };
    app.http
        .interaction(Id::new(app.me.get()))
        .create_response(i.id, &i.token, &resp)
        .await?;
    Ok(())
}

async fn submit_report(app: &App, i: &Interaction, ids: &str, reason: &str) -> Result<()> {
    let client = app.http.interaction(Id::new(app.me.get()));
    let defer = InteractionResponse {
        kind: InteractionResponseType::DeferredChannelMessageWithSource,
        data: Some(InteractionResponseData {
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    };
    client.create_response(i.id, &i.token, &defer).await?;
    let ids = ids
        .split_once(':')
        .and_then(|(c, m)| Some((c.parse::<u64>().ok()?, m.parse::<u64>().ok()?)));
    let (Some(gid), Some(reporter), Some((c, m))) = (i.guild_id, i.author(), ids) else {
        return Ok(());
    };
    let refusal = match app.http.message(Id::new(c), Id::new(m)).await {
        Ok(r) => {
            let msg = r.model().await?;
            report(app, gid, reporter.id, &msg, &reporter.name, reason).await?
        }
        Err(_) => Some(reply::say(app, gid, "reply.report.not_found", &[]).await),
    };
    let said = match refusal {
        Some(no) => no,
        None => reply::say(app, gid, "reply.report.sent", &[]).await,
    };
    let text = (!said.text.is_empty()).then_some(said.text.as_str());
    let up = client.update_response(&i.token).content(text);
    up.embeds(Some(&said.embeds)).await?;
    Ok(())
}

/// The pressed button's effect: the private answer and the history line it adds to the report.
struct Outcome {
    text: Said,
    /// `(line, closes the report)`
    line: Option<(String, bool)>,
}

fn refused(text: impl Into<Said>) -> Outcome {
    Outcome {
        text: text.into(),
        line: None,
    }
}

async fn act(
    app: &App,
    gid: Id<GuildMarker>,
    actor_id: Id<UserMarker>,
    id: i64,
    action: &str,
) -> Result<Outcome> {
    let owner = app.guild_info(gid).await?.owner;
    let actor = app.level(gid, owner, actor_id).await?;
    let no = |key| async move { Ok(refused(reply::say(app, gid, key, &[]).await)) };
    if !actor.has("reports") {
        return no("reply.report.no_permit").await;
    }
    if let Some(why) = crate::commands::gated(app, gid, actor_id, &actor, "reports").await? {
        return Ok(refused(why));
    }
    let row: Option<(i64, i64, i64, String, i64)> = sqlx::query_as(
        "SELECT target_id, channel_id, message_id, content, reporter_id FROM reports WHERE id=$1 AND guild_id=$2",
    )
    .bind(id)
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    let Some((target, channel, message, content, reporter)) = row else {
        return no("reply.report.gone").await;
    };
    let target = Id::new(target as u64);
    let who = (actor_id, &actor);
    let reason = format!("Report #{id}");
    let (kind, name) = match action {
        "dismiss" => {
            return Ok(Outcome {
                text: reply::say(app, gid, "reply.report.dismissed", &[]).await,
                line: Some((
                    format!(
                        "- **Report was dismissed by** {} <t:{}:R>",
                        brim_core::people::person(actor_id),
                        crate::app::now_secs()
                    ),
                    true,
                )),
            })
        }
        "delete" => {
            if !app.cfg(gid.get()).await?.modules.moderation {
                return no("reply.report.module_off").await;
            }
            // A reported log message stays: nobody deletes in a log channel (owner decision 11-15).
            if app
                .cfg(gid.get())
                .await?
                .log_channels()
                .contains(&Id::new(channel as u64))
            {
                return no("reply.report.log_channel").await;
            }
            // The same immunity as `purge` of one member: never self, a permit holder or an immune member.
            let level = app.level(gid, owner, target).await?;
            let check = brim_core::permits::check(
                &actor,
                "reports",
                actor_id.get() as i64,
                &level,
                target.get() as i64,
                false,
            );
            if let Err(d) = check {
                let what = "delete the message of";
                return Ok(refused(crate::commands::deny_text(
                    what,
                    target.get(),
                    &level,
                    &d,
                )));
            }
            let gone = app
                .http
                .delete_message(Id::new(channel as u64), Id::new(message as u64))
                .await
                .map_err(anyhow::Error::from);
            return Ok(match gone {
                Ok(_) => Outcome {
                    text: reply::say(app, gid, "reply.report.deleted", &[]).await,
                    line: Some((
                        format!(
                            "- Message reported has been deleted by {} <t:{}:R>",
                            brim_core::people::person(actor_id),
                            crate::app::now_secs()
                        ),
                        true,
                    )),
                },
                Err(e) if crate::http_err::gone_any(&e) => {
                    refused(reply::say(app, gid, "reply.report.already_gone", &[]).await)
                }
                Err(e) => {
                    let why = crate::http_err::why(&e);
                    let key = "reply.report.delete_failed";
                    refused(reply::say(app, gid, key, &[("error", &why)]).await)
                }
            });
        }
        "warn" => (ModKind::Warn, "Warn"),
        "timeout" => (ModKind::Timeout, "Timeout"),
        "kick" => (ModKind::Kick, "Kick"),
        "ban" => (ModKind::Ban, "Ban"),
        _ => return no("reply.report.unknown_action").await,
    };
    // The button is the command: the server's settings for it count here too.
    let cmd = match kind {
        ModKind::Warn => "warn",
        ModKind::Timeout => "timeout",
        ModKind::Kick => "kick",
        _ => "ban",
    };
    if let Some(no) = crate::cmdcfg::button(app, gid, actor_id, &actor, cmd).await? {
        return Ok(refused(no));
    }
    let attempted = |text: Said| Outcome {
        line: Some((
            format!(
                "- {} attempted to **{name}** <t:{}:R>",
                brim_core::people::person(actor_id),
                crate::app::now_secs()
            ),
            false,
        )),
        text,
    };
    if kind == ModKind::Warn
        && crate::http_err::ban(&app.http, gid, target)
            .await?
            .is_some()
    {
        let said = reply::say(app, gid, "reply.report.already_banned", &[]).await;
        return Ok(attempted(said));
    }
    let points = app.cfg(gid.get()).await?.misc.warn_base_points;
    let done = commands::apply(
        app,
        gid,
        owner,
        who,
        kind,
        target,
        Some(&reason),
        None,
        points,
    )
    .await?;
    // A refusal never opens a case.
    let Some(case_no) = done.case else {
        return Ok(attempted(done.text.into()));
    };
    // The reported message (its stored excerpt) is the case's verified proof. A message Discord
    // AutoMod blocked has no id: the bot filed that report with a made-up one (`file_native`).
    let copy = brim_core::cases::MessageCopy {
        channel_id: channel,
        message_id: (reporter as u64 != app.me.get()).then_some(message),
        text: &content,
        files: vec![],
    };
    crate::proof::verified(app, gid, case_no, &copy).await;
    Ok(Outcome {
        text: done.text.into(),
        line: Some((
            format!(
                "- {} issued a **{name}** <t:{}:R>",
                brim_core::people::person(actor_id),
                crate::app::now_secs()
            ),
            true,
        )),
    })
}

const PER_PAGE: i64 = 8;

/// The page to show (clamped) and the page count for `total` cases.
fn paging(page: i64, total: i64) -> (i64, i64) {
    let pages = ((total + PER_PAGE - 1) / PER_PAGE).max(1);
    (page.clamp(0, pages - 1), pages)
}

/// "User Info": an overview embed and the member's cases, paged with the page buttons. `arg` is empty for
/// the first press (needs the Manage Reports permit) or `page:slot` / `x` from the pager.
async fn user_info(
    app: &App,
    i: &Interaction,
    gid: Id<GuildMarker>,
    actor_id: Id<UserMarker>,
    id: i64,
    arg: &str,
) -> Result<()> {
    let client = app.http.interaction(Id::new(app.me.get()));
    if arg == "x" {
        client.delete_response(&i.token).await?;
        return Ok(());
    }
    let first = arg.is_empty();
    if first {
        let owner = app.guild_info(gid).await?.owner;
        let level = app.level(gid, owner, actor_id).await?;
        let refused = if !level.has("reports") {
            Some(reply::say(app, gid, "reply.report.no_permit", &[]).await)
        } else {
            // The same panic lock and rate limit as the other report buttons.
            let gated = crate::commands::gated(app, gid, actor_id, &level, "reports").await?;
            gated.map(Said::from)
        };
        if let Some(why) = refused {
            return tell(app, &i.token, &why).await;
        }
    }
    let page: i64 = arg
        .split(':')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let target: i64 =
        sqlx::query_scalar("SELECT target_id FROM reports WHERE id=$1 AND guild_id=$2")
            .bind(id)
            .bind(gid.get() as i64)
            .fetch_one(&app.pool)
            .await?;
    let user = app.http.user(Id::new(target as u64)).await?.model().await?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM cases WHERE guild_id=$1 AND user_id=$2 AND {}",
        brim_core::cases::HAS_TARGET
    )))
    .bind(gid.get() as i64)
    .bind(target)
    .fetch_one(&app.pool)
    .await?;
    let (page, pages) = paging(page, total);
    let rows: Vec<(i32, String, bool, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT case_no, kind, active, extract(epoch from created_at)::bigint FROM cases
         WHERE guild_id=$1 AND user_id=$2 AND {} ORDER BY case_no DESC LIMIT $3 OFFSET $4",
        brim_core::cases::HAS_TARGET
    )))
    .bind(gid.get() as i64)
    .bind(target)
    .bind(PER_PAGE)
    .bind(page * PER_PAGE)
    .fetch_all(&app.pool)
    .await?;
    let created = ((user.id.get() >> 22) + 1_420_070_400_000) / 1000;
    let badges = user
        .public_flags
        .filter(|f| !f.is_empty())
        .map_or("None".into(), |f| format!("{f:?}"));
    let overview = crate::info::with_avatar(
        user_overview(app, gid, &user, created, &badges).await,
        &user,
    );
    let list: Vec<String> = rows
        .iter()
        .map(|(n, k, active, at)| {
            format!(
                "{} {n} [+{}] <t:{at}:R>",
                if *active { YES } else { NO },
                k.to_uppercase()
            )
        })
        .collect();
    let list = if list.is_empty() {
        crate::reply::say_line(app, gid, "reply.report.no_cases", &[]).await
    } else {
        list.join("\n")
    };
    let vars = [
        ("member.username", user.name.clone()),
        ("case_total", total.to_string()),
        ("case_list", list),
        ("page_no", (page + 1).to_string()),
        ("pages", pages.to_string()),
    ];
    let cases = crate::reply::answer(app, gid, "reply.report.user_cases", &vars).await;
    let embeds = [overview, cases];
    let pager = pager(id, page, pages);
    if first {
        client
            .create_followup(&i.token)
            .embeds(&embeds)
            .components(&[pager])
            .flags(MessageFlags::EPHEMERAL)
            .await?;
    } else {
        client
            .update_response(&i.token)
            .embeds(Some(&embeds))
            .components(Some(&[pager]))
            .await?;
    }
    Ok(())
}

/// The User Info overview of a reported member (entry `reply.report.user_overview`).
async fn user_overview(
    app: &App,
    gid: Id<GuildMarker>,
    user: &twilight_model::user::User,
    created: u64,
    badges: &str,
) -> twilight_model::channel::message::Embed {
    let vars = [
        ("member.username", user.name.clone()),
        (
            "member.tag",
            format!("{}#{:04}", user.name, user.discriminator),
        ),
        ("member.id", user.id.to_string()),
        ("member.created_at", format!("<t:{created}:F>")),
        ("badges", badges.to_string()),
    ];
    crate::reply::answer(app, gid, "reply.report.user_overview", &vars).await
}

pub(crate) fn pager(id: i64, page: i64, pages: i64) -> Component {
    let last = pages - 1;
    let b = |icon: Emoji, to: i64, slot: &str, style, off| match button(
        icon.fallback,
        id,
        &format!("cases:{to}:{slot}"),
        style,
    ) {
        Component::Button(b) => Component::Button(icon.on(Button { disabled: off, ..b })),
        c => c,
    };
    let grey = ButtonStyle::Secondary;
    Component::ActionRow(ActionRow {
        id: None,
        components: vec![
            b(PAGE_FIRST, 0, "f", grey, page == 0),
            b(PAGE_PREV, (page - 1).max(0), "p", grey, page == 0),
            b(PAGE_NEXT, (page + 1).min(last), "n", grey, page >= last),
            b(PAGE_LAST, last, "l", grey, page >= last),
            b(CLOSE, 0, "x", ButtonStyle::Danger, false),
        ],
    })
}

/// Reports and cases a button is acting on now, so two presses at once do not both act (one bot
/// process per database). The key is (0, report) or (server, case). Freed on drop, also on an
/// error or a panic.
type Claims = std::sync::Mutex<std::collections::HashSet<(u64, i64)>>;
static ACTING: std::sync::LazyLock<Claims> = std::sync::LazyLock::new(Default::default);

pub(crate) struct Acting((u64, i64));

impl Acting {
    pub(crate) fn claim(key: (u64, i64)) -> Option<Self> {
        // Lazy: a guard made for a lost claim would remove the winner's entry on drop.
        let won = ACTING.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
        won.then(|| Self(key))
    }
}

impl Drop for Acting {
    fn drop(&mut self) {
        ACTING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// Handles the report command's modal and the buttons of a report log message; `false` when the
/// interaction is not one of them.
pub async fn handle(app: &App, i: &Interaction) -> Result<bool> {
    let c = match &i.data {
        Some(InteractionData::ApplicationCommand(d)) if d.name == "Report Message" => {
            open_modal(app, i, d).await?;
            return Ok(true);
        }
        Some(InteractionData::ModalSubmit(m)) if m.custom_id.starts_with(MODAL) => {
            let reason = m
                .components
                .iter()
                .find_map(crate::verify::typed_text)
                .unwrap_or_default();
            submit_report(app, i, &m.custom_id[MODAL.len()..], reason.trim()).await?;
            return Ok(true);
        }
        Some(InteractionData::MessageComponent(c)) => c,
        _ => return Ok(false),
    };
    let parsed = c
        .custom_id
        .strip_prefix("report:")
        .and_then(|r| r.split_once(':'));
    let Some((id, action)) = parsed.and_then(|(id, a)| Some((id.parse::<i64>().ok()?, a))) else {
        return Ok(false);
    };
    let (Some(gid), Some(actor_id)) = (i.guild_id, i.author_id()) else {
        return Ok(true);
    };
    let client = app.http.interaction(Id::new(app.me.get()));
    let defer = InteractionResponse {
        kind: InteractionResponseType::DeferredUpdateMessage,
        data: None,
    };
    client.create_response(i.id, &i.token, &defer).await?;
    if let Some(arg) = action.strip_prefix("cases") {
        user_info(app, i, gid, actor_id, id, arg.trim_start_matches(':')).await?;
        return Ok(true);
    }
    let Some(_acting) = Acting::claim((0, id)) else {
        tell(
            app,
            &i.token,
            &reply::say(app, gid, "reply.report.busy", &[]).await,
        )
        .await?;
        return Ok(true);
    };
    let Outcome { text, line } = match act(app, gid, actor_id, id, action).await {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(?e, action, "report action failed");
            let why = crate::http_err::why(&e);
            refused(reply::say(app, gid, "reply.report.error", &[("error", &why)]).await)
        }
    };
    if let Some((line, closes)) = line {
        if closes {
            let status = if action == "dismiss" {
                "dismissed"
            } else {
                "actioned"
            };
            close(app, gid, id, actor_id, (status, action)).await?;
        }
        // It keeps the report's history in an "Action Log" field and turns the log green.
        if let Some(mut embed) = i.message.as_ref().and_then(|m| m.embeds.first().cloned()) {
            add_line(&mut embed, line, closes.then_some(HANDLED));
            let embeds = [embed];
            let u = client.update_response(&i.token).embeds(Some(&embeds));
            match action {
                "dismiss" => u.components(Some(&[])).await?,
                // The message is gone: only its Delete button goes; Ban, Kick, Timeout and Warn
                // stay (owner decision 2026-12-09).
                "delete" => {
                    let jump = i
                        .message
                        .as_ref()
                        .and_then(|m| m.components.first())
                        .and_then(|r| match r {
                            Component::ActionRow(r) => r.components.iter().find_map(|c| match c {
                                Component::Button(b) => b.url.clone(),
                                _ => None,
                            }),
                            _ => None,
                        })
                        .unwrap_or_default();
                    u.components(Some(&rows(id, jump, false))).await?
                }
                _ => u.await?,
            };
        }
    }
    tell(app, &i.token, &text).await?;
    Ok(true)
}

/// Closes an open report. A dismiss also counts for the moderator, as one on the dashboard does.
async fn close(
    app: &App,
    gid: Id<GuildMarker>,
    id: i64,
    by: Id<UserMarker>,
    (status, action): (&str, &str),
) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    // The first moderator who closed it stays recorded; a later Ban or Kick only adds a line.
    let target: Option<i64> = sqlx::query_scalar(
        "UPDATE reports SET status=$2, action=$3, handled_by=$4, handled_at=now()
         WHERE id=$1 AND status='open' AND guild_id=$5 RETURNING target_id",
    )
    .bind(id)
    .bind(status)
    .bind(action)
    .bind(by.get() as i64)
    .bind(gid.get() as i64)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(target) = target.filter(|_| status == "dismissed") {
        let done = brim_core::cases::ModAction {
            guild_id: gid.get() as i64,
            mod_id: by.get() as i64,
            kind: "report_dismiss",
            source: "bot",
            target_id: Some(target),
            case_no: None,
            audit_id: None,
            ai_client: None,
            feature: None,
        };
        brim_core::cases::record(&mut tx, done).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// A private answer to the presser: the entry's text and embeds.
async fn tell(app: &App, token: &str, said: &Said) -> Result<()> {
    let client = app.http.interaction(Id::new(app.me.get()));
    let mut followup = client.create_followup(token);
    if !said.text.is_empty() {
        followup = followup.content(&said.text);
    }
    followup
        .embeds(&said.embeds)
        .flags(MessageFlags::EPHEMERAL)
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Discord does not answer whether the member is banned: the press stops, and warns nobody.
    #[tokio::test]
    async fn warn_stops_when_the_ban_cannot_be_read() {
        let Some(t) = crate::test_support::T::new(32).await else {
            return;
        };
        crate::quarantine_tests::server(&t, 0, serde_json::json!({})).await;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO reports (guild_id, reporter_id, target_id, channel_id, message_id, content)
             VALUES ($1, 5, $2, 6, 7, 'x') RETURNING id",
        )
        .bind(t.g(0).get() as i64)
        .bind(t.base as i64 * 10 + 1)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        t.set(|m| {
            m.members
                .insert((t.g(0).get(), t.base * 10 + 1), Vec::new());
            m.fail_get = true;
        });
        let owner = twilight_model::id::Id::new(t.owner());
        let done = super::act(&t.app, t.g(0), owner, id, "warn").await;
        assert!(done.is_err());
        let cases = "SELECT count(*) FROM cases WHERE guild_id = $1";
        assert_eq!(t.count(cases).await, 0);
        t.exec("DELETE FROM reports WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// A dismiss in Discord counts for the moderator once, as one on the dashboard does.
    #[tokio::test]
    async fn a_dismiss_press_counts_for_the_moderator() {
        let Some(t) = crate::test_support::T::new(791).await else {
            return;
        };
        t.server_config(0, t.owner(), serde_json::json!({})).await;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO reports (guild_id, reporter_id, target_id, channel_id, message_id, content)
             VALUES ($1, 5, 8, 6, 7, 'x') RETURNING id",
        )
        .bind(t.g(0).get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let user = serde_json::json!({"id": t.owner().to_string(), "username": "m", "discriminator": "0", "avatar": null});
        let press: twilight_model::application::interaction::Interaction =
            serde_json::from_value(serde_json::json!({
                "id": "5", "application_id": "1", "type": 3, "token": "tok", "version": 1,
                "guild_id": t.g(0).get().to_string(), "channel_id": "1",
                "data": {"custom_id": format!("report:{id}:dismiss"), "component_type": 2},
                "member": {"user": user, "roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00",
                    "deaf": false, "mute": false, "flags": 0, "permissions": "0"},
                "entitlements": [], "authorizing_integration_owners": {}, "attachment_size_limit": 8388608
            }))
            .unwrap();
        // The second press finds the report closed already.
        for _ in 0..2 {
            super::handle(&t.app, &press).await.unwrap();
        }
        let counted = "SELECT count(*) FROM mod_actions
             WHERE guild_id = $1 AND kind = 'report_dismiss' AND source = 'bot' AND target_id = 8";
        assert_eq!(t.count(counted).await, 1);
        t.exec("DELETE FROM reports WHERE guild_id = $1").await;
        t.exec("DELETE FROM mod_actions WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    #[test]
    fn one_press_at_a_time_per_report() {
        let first = super::Acting::claim((0, -77)).unwrap();
        assert!(super::Acting::claim((0, -77)).is_none());
        drop(first);
        assert!(super::Acting::claim((0, -77)).is_some());
    }

    #[test]
    fn paging_clamps_and_counts() {
        assert_eq!(super::paging(5, 0), (0, 1));
        assert_eq!(super::paging(9, 17), (2, 3));
        assert_eq!(super::paging(1, 16), (1, 2));
    }
}
