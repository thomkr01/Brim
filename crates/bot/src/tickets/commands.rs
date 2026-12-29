use super::staff::{close, relay};
use super::*;

/// Whether `w` is a ticket command word, and then whether it is an admin one: the catalog's ticket
/// commands with their aliases (admin: Owner, Extra Owner or Trusted Admin there), and the short
/// words a ticket reads its own way.
pub(super) fn ticket_word(w: &str) -> Option<bool> {
    if crate::cmdcfg::TICKET_WORDS.contains(&w) {
        return Some(false);
    }
    let c = crate::general::lookup(w)?;
    crate::general::ticket_commands()
        .contains(&c.0)
        .then_some(c.2 == "immune")
}

/// Short names other commands already use; they mean the ticket command only inside a ticket.
const TICKET_ONLY: &[&str] = &[
    "r",
    "c",
    "s",
    "whitelist",
    "claim",
    "unclaim",
    "reassign",
    "priority",
    "tickettype",
    "ticketnote",
    "tnote",
    "ticketinfo",
];

/// The ticket-only commands `staff_work` runs.
const WORKFLOW: &[&str] = &[
    "claim",
    "unclaim",
    "reassign",
    "priority",
    "tickettype",
    "ticketnote",
    "tnote",
    "ticketinfo",
];

/// Staff talk in a ticket is relayed to the member; ticket commands run anywhere. True when handled.
pub async fn on_message(
    app: &App,
    m: &MessageCreate,
    gid: Id<GuildMarker>,
    rest: Option<&str>,
) -> Result<bool> {
    let cfg = app.cfg(gid.get()).await?;
    let word = rest.map(|r| {
        let r = r.trim_start();
        let (w, a) = r.split_once(char::is_whitespace).unwrap_or((r, ""));
        (w.to_lowercase(), a.trim())
    });
    let Some((word, args)) = word else {
        // Plain message: relayed when in a DM ticket, unless it starts with a bot mention.
        if m.content.trim().is_empty() && m.attachments.is_empty() {
            return Ok(false);
        }
        let Some(here) = ticket_here(app, gid, m.channel_id).await? else {
            return Ok(false);
        };
        if here.panel.is_some() {
            // The member reads the channel: nothing is relayed, the message restarts the clock.
            let member = here.user == Some(m.author.id);
            let staff = !member && allowed(app, gid, m, false).await?;
            if member || staff {
                touch(app, gid, m.channel_id, staff).await?;
            }
            return Ok(false);
        }
        let me = [format!("<@{}>", app.me), format!("<@!{}>", app.me)];
        if cfg.tickets.command_only || me.iter().any(|p| m.content.starts_with(p.as_str())) {
            return Ok(false);
        }
        let user = here.user;
        // T-01: seeing the channel (a wrong overwrite, a manual edit) does not make one staff.
        if !allowed(app, gid, m, false).await? {
            say_key(app, gid, m.channel_id, "reply.ticket.no_reply_access", &[]).await?;
            return Ok(true);
        }
        relay(app, m, gid, user, &m.content, cfg.tickets.anonymous, false).await?;
        return Ok(true);
    };
    let w = word.as_str();
    let Some(admin) = ticket_word(w) else {
        return Ok(false);
    };
    let ticket = ticket_here(app, gid, m.channel_id).await?;
    if TICKET_ONLY.contains(&w) && ticket.is_none() {
        return Ok(false);
    }
    let ch = m.channel_id;
    // The same silence rules as every other command: quarantined members and voice-channel chats.
    if crate::commands::ignored(app, m, gid, rest.unwrap_or_default()).await? {
        return Ok(true);
    }
    let owner = app.guild_info(gid).await?.owner;
    let level = app.level(gid, owner, m.author.id).await?;
    if !may(&level, admin) {
        let none = level == permits::Level::None;
        if none && (cfg.misc.ignore_no_permit || !app.cooled_down(gid.get(), m.author.id.get())) {
            return Ok(true);
        }
        let key = if admin {
            "reply.ticket.admin_only"
        } else {
            "reply.ticket.staff_only_command"
        };
        let command = format!("{}{w}", cfg.misc.prefix);
        say_key(app, gid, ch, key, &[("command", &command)]).await?;
        return Ok(true);
    }
    let pfx = cfg.misc.prefix.clone();
    let t = &cfg.tickets;
    if w != "ticketsetup" && w != "category" && t.category.is_none() {
        say_key(app, gid, ch, "reply.ticket.not_set_up", &[("prefix", &pfx)]).await?;
        return Ok(true);
    }
    let needs_ticket = matches!(
        w,
        "reply"
            | "r"
            | "areply"
            | "ar"
            | "close"
            | "c"
            | "aclose"
            | "ac"
            | "snippet"
            | "s"
            | "asnippet"
            | "as"
    );
    if needs_ticket && ticket.is_none() {
        say_key(app, gid, ch, "reply.ticket.not_ticket", &[]).await?;
        return Ok(true);
    }
    let relays = matches!(
        w,
        "reply" | "r" | "areply" | "ar" | "snippet" | "s" | "asnippet" | "as"
    );
    if relays && ticket.as_ref().is_some_and(|h| h.panel.is_some()) {
        say_key(app, gid, ch, "reply.ticket.panel_write_here", &[]).await?;
        return Ok(true);
    }
    if let Some(here) = ticket.as_ref().filter(|_| WORKFLOW.contains(&w)) {
        return staff_work(app, m, gid, &cfg, here, w, args)
            .await
            .map(|_| true);
    }
    run(app, m, gid, &cfg, ticket.map(|h| h.user), w, args).await?;
    Ok(true)
}

/// Ticket admin commands need Owner, Extra Owner or Trusted Admin; staff ones a Manage Tickets
/// permit (owner decision 11-15: permits only, no Discord roles). Checked live for every message.
async fn allowed(app: &App, gid: Id<GuildMarker>, m: &MessageCreate, admin: bool) -> Result<bool> {
    let owner = app.guild_info(gid).await?.owner;
    Ok(may(&app.level(gid, owner, m.author.id).await?, admin))
}

fn may(level: &permits::Level, admin: bool) -> bool {
    if admin {
        level.immune()
    } else {
        level.has("tickets")
    }
}

/// Claim, unclaim, reassign, priority, note and info in a ticket (Tickets 2.0).
async fn staff_work(
    app: &App,
    m: &MessageCreate,
    gid: Id<GuildMarker>,
    cfg: &crate::app::GuildCfg,
    here: &Here,
    w: &str,
    args: &str,
) -> Result<()> {
    let ch = m.channel_id;
    let pfx = &cfg.misc.prefix;
    let actor = m.author.id;
    let r = match w {
        "claim" => workflow::claim(app, gid, ch, actor).await?,
        "unclaim" => {
            let admin = allowed(app, gid, m, true).await?;
            workflow::unclaim(app, gid, ch, actor, admin).await?
        }
        "reassign" if !allowed(app, gid, m, true).await? => {
            return say_key(app, gid, ch, "reply.ticket.reassign_admin_only", &[]).await;
        }
        "reassign" => match user_ids(args).ok().and_then(|v| v.first().copied()) {
            Some(to) => workflow::reassign(app, gid, ch, actor, Id::new(to)).await?,
            None => return usage(app, gid, ch, &format!("`{pfx}reassign <member>`")).await,
        },
        "priority" => workflow::priority(app, gid, ch, actor, args).await?,
        "tickettype" => match cfg
            .tickets
            .types
            .iter()
            .find(|t| t.eq_ignore_ascii_case(args.trim()))
        {
            Some(k) => workflow::set_kind(app, gid, ch, actor, k, true).await?,
            None => {
                let choices = cfg.tickets.types.join(", ");
                Err(Line::with("reply.ticket.choices", &[("choices", &choices)]))
            }
        },
        "ticketnote" | "tnote" => {
            workflow::note(app, gid, here, m, args, cfg.tickets.log_channel).await?
        }
        _ => {
            return match workflow::summary(app, gid, ch).await? {
                Some(e) => say(app, ch, e).await,
                None => say_key(app, gid, ch, "reply.ticket.not_ticket", &[]).await,
            }
        }
    };
    // DM tickets have the buttons too; an older one without them is left as it is.
    if r.is_ok() && matches!(w, "claim" | "unclaim" | "reassign" | "tickettype") {
        if let Err(e) = panel::sync_intro(app, gid, ch, None).await {
            tracing::warn!(?e, %ch, "updating the ticket buttons failed");
        }
    }
    match r {
        Ok(None) => Ok(()),
        // The channel already got the visible notice.
        Ok(_) if matches!(w, "claim" | "unclaim" | "reassign") => Ok(()),
        Ok(Some(l)) | Err(l) => l.send(app, gid, ch).await,
    }
}

/// User ids typed as user mentions or numbers; `Err` holds the answer that names the issue.
fn user_ids(args: &str) -> Result<Vec<u64>, Line> {
    if let Some(t) = args
        .split_whitespace()
        .find(|t| t.starts_with("<@&") || t.starts_with("<#"))
    {
        return Err(Line::with("reply.ticket.users_bad", &[("typed", t)]));
    }
    ids(args).map_err(|()| "reply.ticket.users_not_found".into())
}

/// Ids typed as mentions or numbers; `Err` when a word is neither.
fn ids(args: &str) -> Result<Vec<u64>, ()> {
    args.split_whitespace()
        .map(|t| {
            let d = t
                .trim_start_matches(['<', '@', '!', '&', '#'])
                .trim_end_matches('>');
            d.parse::<u64>().ok().filter(|n| *n > 0).ok_or(())
        })
        .collect()
}

/// The usage line `line` of a ticket command, in its entry.
async fn usage(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>, line: &str) -> Result<()> {
    say_key(app, gid, ch, "reply.ticket.usage", &[("text", line)]).await
}

async fn save(
    app: &App,
    m: &MessageCreate,
    gid: Id<GuildMarker>,
    done: Line,
    f: impl FnOnce(&mut Value),
) -> Result<()> {
    let mut full = None;
    let r = settings::save(app, gid, m.author.id.get(), &["tickets"], |doc| {
        if !doc["tickets"].is_object() {
            doc["tickets"] = json!({});
        }
        let before = doc["tickets"].clone();
        f(&mut doc["tickets"]);
        // On the locked version, so two adds at once cannot both pass the cap.
        full = brim_core::sections::tickets_cap_hit(&doc["tickets"], &before);
        match full {
            Some(_) => Err(String::new()),
            None => Ok(()),
        }
    })
    .await?;
    match (r, full) {
        (Ok(_), _) => done.send(app, gid, m.channel_id).await,
        (Err(_), Some((list, count, cap))) => {
            let key = match list {
                "snippets" => "reply.ticket.snippets_full",
                _ => "reply.ticket.blacklist_full",
            };
            let (count, cap) = (count.to_string(), cap.to_string());
            let vars = [("count", count.as_str()), ("cap", cap.as_str())];
            say_key(app, gid, m.channel_id, key, &vars).await
        }
        (Err(e), None) => say(app, m.channel_id, error(&e)).await,
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    x.as_str()
                        .map(String::from)
                        .or_else(|| x.as_u64().map(|n| n.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn blocked_page(t: &TicketsCfg, page: usize) -> (Embed, usize) {
    let pages = t.blocked.len().div_ceil(25).max(1);
    let page = page.min(pages - 1);
    let lines: Vec<String> = t
        .blocked
        .iter()
        .skip(page * 25)
        .take(25)
        .map(|u| format!("<@{u}> ({u})"))
        .collect();
    (
        emb(
            &format!("{TICKET_BLOCK} Blacklist"),
            &lines.join("\n"),
            BLUE,
        )
        .build(),
        pages,
    )
}

pub fn snippets_page(t: &TicketsCfg, page: usize) -> (Embed, usize) {
    let pages = t.snippets.len().div_ceil(10).max(1);
    let page = page.min(pages - 1);
    let mut e = emb("Snippets", "", BLUE);
    for s in t.snippets.iter().skip(page * 10).take(10) {
        e = e.field(EmbedFieldBuilder::new(
            clip(&s.name, 256),
            clip(&s.content, 100),
        ));
    }
    (e.build(), pages)
}

async fn paged(app: &App, m: &MessageCreate, kind: &str, (e, pages): (Embed, usize)) -> Result<()> {
    let rows: Vec<Component> = (pages > 1)
        .then(|| settings::page_row(m.author.id.get(), kind, 0, pages))
        .into_iter()
        .collect();
    let embeds = [e];
    let mut post = app.http.create_message(m.channel_id).embeds(&embeds);
    if let Some(to) = crate::cmdcfg::reply_to(m.channel_id) {
        post = post.reply(to).fail_if_not_exists(false);
    }
    let sent = post.components(&rows).await?;
    crate::cmdcfg::sent(app, m.channel_id, sent, !rows.is_empty()).await
}

async fn run(
    app: &App,
    m: &MessageCreate,
    gid: Id<GuildMarker>,
    cfg: &crate::app::GuildCfg,
    ticket: Option<Option<Id<UserMarker>>>,
    w: &str,
    args: &str,
) -> Result<()> {
    let ch = m.channel_id;
    let t = &cfg.tickets;
    let pfx = &cfg.misc.prefix;
    let no = |line: String| async move { usage(app, gid, ch, &line).await };
    let said = |key: &'static str| say_key(app, gid, ch, key, &[]);
    match w {
        "reply" | "r" | "areply" | "ar" => {
            if args.is_empty() && m.attachments.is_empty() {
                return no(format!("`{pfx}{w} <message>`")).await;
            }
            let Some(user) = ticket else { return Ok(()) };
            relay(app, m, gid, user, args, w.starts_with('a'), false).await
        }
        "snippet" | "s" | "asnippet" | "as" => {
            let Some(user) = ticket else { return Ok(()) };
            let name = args.to_lowercase();
            match t.snippets.iter().find(|s| s.name == name) {
                Some(s) => relay(app, m, gid, user, &s.content, w.starts_with('a'), true).await,
                None => said("reply.ticket.snippet_not_found").await,
            }
        }
        "close" | "c" | "aclose" | "ac" => {
            let Some(user) = ticket else { return Ok(()) };
            close(app, gid, ch, user, &m.author, args, w.starts_with('a'), 0)
                .await
                .map(drop)
        }
        "closeall" | "acloseall" => {
            let action = crate::confirm::Action::CloseTickets {
                reason: args.to_string(),
                anon: w == "acloseall",
                here: Some(ch),
            };
            let job = crate::confirm::Pending::new(gid, m.author.id, action);
            crate::confirm::ask_confirm(app, m, job).await
        }
        "blacklist" | "block" | "whitelist" | "unblock" => {
            let add = matches!(w, "blacklist" | "block");
            let mut users = match user_ids(args) {
                Ok(users) => users,
                Err(why) => return why.send(app, gid, ch).await,
            };
            if users.is_empty() {
                users.extend(ticket.flatten().map(|u| u.get()));
            }
            if users.is_empty() {
                return said("reply.ticket.users_missing").await;
            }
            let done = if add {
                "reply.ticket.blacklisted"
            } else {
                "reply.ticket.unblacklisted"
            };
            save(app, m, gid, done.into(), |tk| {
                let mut list = strings(&tk["blocked"]);
                for u in users.iter().map(u64::to_string) {
                    list.retain(|x| *x != u);
                    if add {
                        list.push(u);
                    }
                }
                tk["blocked"] = json!(list);
            })
            .await
        }
        "blacklistclear" => {
            save(app, m, gid, "reply.ticket.blacklist_cleared".into(), |tk| {
                tk["blocked"] = json!([])
            })
            .await
        }
        "viewblacklist" if t.blocked.is_empty() => said("reply.ticket.blacklist_empty").await,
        "viewblacklist" => paged(app, m, "tkblock", blocked_page(t, 0)).await,
        "snippetadd" => {
            let (name, content) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
            let (name, content) = (name.to_lowercase(), content.trim());
            if name.is_empty() || content.is_empty() {
                return no(format!("`{pfx}snippetadd <name> <content>`")).await;
            }
            if name.chars().count() > 100 {
                return said("reply.ticket.snippet_name_long").await;
            }
            if content.chars().count() > 1000 {
                return said("reply.ticket.snippet_content_long").await;
            }
            if t.snippets.iter().any(|s| s.name == name) {
                return said("reply.ticket.snippet_exists").await;
            }
            let author = m.author.id.to_string();
            let entry = json!({"name": name, "content": content, "author": author});
            save(app, m, gid, "reply.ticket.snippet_added".into(), |tk| {
                let mut list = tk["snippets"].as_array().cloned().unwrap_or_default();
                list.push(entry);
                tk["snippets"] = json!(list);
            })
            .await
        }
        "snippetremove" => {
            let name = args.to_lowercase();
            if !t.snippets.iter().any(|s| s.name == name) {
                return said("reply.ticket.snippet_missing").await;
            }
            save(app, m, gid, "reply.ticket.snippet_removed".into(), |tk| {
                let mut list = tk["snippets"].as_array().cloned().unwrap_or_default();
                list.retain(|s| s["name"].as_str() != Some(name.as_str()));
                tk["snippets"] = json!(list);
            })
            .await
        }
        "snippetclear" => {
            save(app, m, gid, "reply.ticket.snippets_cleared".into(), |tk| {
                tk["snippets"] = json!([])
            })
            .await
        }
        "viewsnippet" | "viewsnippets" | "snippetlist" | "vs" if !args.is_empty() => {
            let name = args.to_lowercase();
            let Some(s) = t.snippets.iter().find(|s| s.name == name) else {
                return said("reply.ticket.snippet_missing").await;
            };
            let by = s
                .author
                .map_or("*Unknown*".to_string(), |a| format!("<@{a}>"));
            let e = emb("Snippet", "", BLUE)
                .field(EmbedFieldBuilder::new("Name", clip(&s.name, 1024)))
                .field(EmbedFieldBuilder::new("Content", clip(&s.content, 1024)))
                .field(EmbedFieldBuilder::new("Author", by));
            say(app, ch, e.build()).await
        }
        "viewsnippet" | "viewsnippets" | "snippetlist" | "vs" if t.snippets.is_empty() => {
            said("reply.ticket.snippets_empty").await
        }
        "viewsnippet" | "viewsnippets" | "snippetlist" | "vs" => {
            paged(app, m, "tksnip", snippets_page(t, 0)).await
        }
        "ticketsetup" | "category" => setup(app, m, gid, w, args).await,
        "pingrole" | "mentionrole" => {
            let mut here = false;
            let mut list = vec![];
            for tok in args.split_whitespace() {
                match tok.trim_start_matches('@').to_lowercase().as_str() {
                    "everyone" => list.push(gid.to_string()),
                    "here" => here = true,
                    _ => match ids(tok) {
                        Ok(v) => list.extend(v.iter().map(u64::to_string)),
                        Err(()) => return said("reply.ticket.roles_not_found").await,
                    },
                }
            }
            // The bot is in many servers: only this server's roles (the dashboard's check too).
            let roles = &app.guild_info(gid).await?.roles;
            if list.iter().any(|r| {
                r.parse()
                    .ok()
                    .and_then(Id::new_checked)
                    .is_none_or(|r| !roles.contains_key(&r))
            }) {
                return said("reply.ticket.roles_not_found").await;
            }
            if list.len() + usize::from(here) > 10 {
                return said("reply.ticket.roles_too_many").await;
            }
            save(app, m, gid, "reply.ticket.roles_updated".into(), |tk| {
                tk["ping_roles"] = json!(list);
                tk["ping_here"] = json!(here);
            })
            .await
        }
        "ticketlog" => {
            let given = match ids(args) {
                Ok(v) => v.first().copied(),
                Err(()) => return said("reply.ticket.log_channel_not_found").await,
            };
            // The bot is in many servers: transcripts go only to a channel of this one.
            if let Some(c) = given {
                let here = &app.guild_info(gid).await?.channels;
                if Id::new_checked(c).is_none_or(|c| !here.contains(&c)) {
                    return said("reply.ticket.log_channel_not_found").await;
                }
            }
            if t.log_channel.is_some() && given.is_none() {
                let done = "reply.ticket.logging_off".into();
                return save(app, m, gid, done, |tk| tk["log_channel"] = Value::Null).await;
            }
            let log = match given {
                Some(c) => c,
                None => {
                    if let Some(why) = crate::protecting::now(app, gid).await? {
                        return say(app, ch, error(&brim_core::protect::refusal(why))).await;
                    }
                    let ows = overwrites(gid, app.me.get(), &staff_roles(app, gid).await?);
                    super::make_log(app, gid, &ows).await?.get()
                }
            };
            save(app, m, gid, "reply.ticket.logging_on".into(), |tk| {
                tk["log_channel"] = json!(log.to_string())
            })
            .await
        }
        "commandonly" | "commandrequired" | "anonymous" | "loggingplus" | "advancedlogging"
        | "advancedlogs" => {
            let (key, now, [on, off]) = match w {
                "commandonly" | "commandrequired" => (
                    "command_only",
                    !t.command_only,
                    [
                        "reply.ticket.command_only_on",
                        "reply.ticket.command_only_off",
                    ],
                ),
                "anonymous" => (
                    "anonymous",
                    !t.anonymous,
                    ["reply.ticket.anonymous_on", "reply.ticket.anonymous_off"],
                ),
                _ => (
                    "full_log",
                    !t.full_log,
                    ["reply.ticket.full_log_on", "reply.ticket.full_log_off"],
                ),
            };
            let done = if now { on } else { off };
            save(app, m, gid, done.into(), |tk| tk[key] = json!(now)).await
        }
        "ticketgreeting" | "ticketclosing" => {
            let (key, done) = if w == "ticketgreeting" {
                ("greeting", "reply.ticket.greeting_set")
            } else {
                ("closing", "reply.ticket.closing_set")
            };
            save(app, m, gid, done.into(), |tk| tk[key] = json!(args)).await
        }
        "toggle" | "enable" | "disable" => {
            let pause = wanted_pause(w, t.paused);
            if w != "toggle" && pause == t.paused {
                return said(if pause {
                    "reply.ticket.creation_already_off"
                } else {
                    "reply.ticket.creation_already_on"
                })
                .await;
            }
            let done = if pause {
                "reply.ticket.creation_off"
            } else {
                "reply.ticket.creation_on"
            };
            save(app, m, gid, done.into(), |tk| {
                tk["paused"] = json!(pause);
                tk["pause_reason"] = json!(if pause { args } else { "" });
            })
            .await
        }
        "viewconfig" => {
            let roles = live_ids(app, gid, &t.ping_roles).await;
            say(app, ch, view_config(t, &roles, pfx, gid)).await
        }
        _ => Ok(()),
    }
}

/// Closes every open ticket of the server one by one (after the Yes of `closeall`) and says how
/// many closed.
pub async fn close_all(
    app: &App,
    gid: Id<GuildMarker>,
    staff: &User,
    reason: &str,
    anon: bool,
    here: Option<Id<ChannelMarker>>,
) -> Result<String> {
    let mut open: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT channel_id, user_id FROM tickets WHERE guild_id = $1 AND status = 'open'",
    )
    .bind(gid.get() as i64)
    .fetch_all(&app.pool)
    .await?;
    // The ticket that holds the question stays open, or its delete would take the answer with it.
    let before = open.len();
    open.retain(|(c, _)| Some(*c as u64) != here.map(Id::get));
    let kept = open.len() < before;
    let total = open.len();
    let mut closed = 0;
    for (c, u) in open {
        let (c, u) = (Id::new(c as u64), Id::new_checked(u as u64));
        match close(app, gid, c, u, staff, reason, anon, 0).await {
            Ok(true) => closed += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!(?e, channel = %c, "closing a ticket failed"),
        }
    }
    let mut text = closed_text(app, gid, closed, total, anon).await;
    if kept {
        text.push(' ');
        text.push_str(&crate::reply::say_line(app, gid, "reply.closeall.kept_open", &[]).await);
    }
    Ok(text)
}

/// `enable` and `disable` set the state they name; `toggle` flips it.
fn wanted_pause(w: &str, paused: bool) -> bool {
    match w {
        "enable" => false,
        "disable" => true,
        _ => !paused,
    }
}

async fn closed_text(
    app: &App,
    gid: Id<GuildMarker>,
    closed: usize,
    total: usize,
    anon: bool,
) -> String {
    let key = match (closed == total, anon) {
        (true, false) => "reply.closeall.done",
        (true, true) => "reply.closeall.done_anon",
        (false, false) => "reply.closeall.partly",
        (false, true) => "reply.closeall.partly_anon",
    };
    let [c, t, left] = [closed, total, total - closed].map(|n| n.to_string());
    let vars = [("closed", c.as_str()), ("total", &t), ("left", &left)];
    crate::reply::say_line(app, gid, key, &vars).await
}

fn view_config(
    t: &TicketsCfg,
    ping_roles: &[Id<RoleMarker>],
    pfx: &str,
    gid: Id<GuildMarker>,
) -> Embed {
    let or_unset = |s: String| {
        if s.is_empty() {
            "*Not set*".to_string()
        } else {
            s
        }
    };
    let on = |b: bool| if b { "Enabled" } else { "Disabled" }.to_string();
    let mut ping: Vec<String> = ping_roles
        .iter()
        .map(|r| {
            if r.get() == gid.get() {
                "@everyone".into()
            } else {
                format!("<@&{r}>")
            }
        })
        .collect();
    if t.ping_here {
        ping.push("@here".into());
    }
    let reason = if t.pause_reason.is_empty() {
        brim_core::sections::NO_PAUSE_REASON
    } else {
        &t.pause_reason
    };
    let creation = if t.paused {
        format!("Disabled ({})", clip(reason, 989))
    } else {
        "Enabled".into()
    };
    let f = |n: &str, v: String| EmbedFieldBuilder::new(n, v).inline();
    emb("Server Configurations", "", BLUE)
        .field(f("Prefix", pfx.to_string()))
        .field(f(
            "Category",
            t.category.map_or("*Not set*".into(), |c| format!("<#{c}>")),
        ))
        .field(f("Ping Roles", or_unset(ping.join(" "))))
        .field(f(
            "Logging",
            t.log_channel
                .map_or("*Not set*".into(), |c| format!("<#{c}>")),
        ))
        .field(f("Advanced Logging", on(t.full_log)))
        .field(f("Anonymous Messaging", on(t.anonymous)))
        .field(f("Command Only", on(t.command_only)))
        .field(f("Ticket Creation", creation))
        .field(EmbedFieldBuilder::new(
            "Greeting Message",
            or_unset(clip(&t.greeting, 1000)),
        ))
        .field(EmbedFieldBuilder::new(
            "Closing Message",
            or_unset(clip(&t.closing, 1000)),
        ))
        .build()
}

/// `ticketsetup` makes the category and the log channel; `category [name]` only a new category.
async fn setup(
    app: &App,
    m: &MessageCreate,
    gid: Id<GuildMarker>,
    w: &str,
    args: &str,
) -> Result<()> {
    let ch = m.channel_id;
    let name = if w == "category" && !args.is_empty() {
        args
    } else {
        "Tickets"
    };
    if name.chars().count() > 100 {
        return say_key(app, gid, ch, "reply.ticket.category_name_long", &[]).await;
    }
    // The lock of `ensure_category` and the dashboard's setup: one maker at a time. The config
    // is read after it.
    let mut held = app.pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("tickets_setup:{gid}"))
        .execute(&mut *held)
        .await?;
    app.forget_cfg(gid.get());
    let cfg = app.cfg(gid.get()).await?;
    let pfx = cfg.misc.prefix.clone();
    let exists = match cfg.tickets.category {
        Some(c) => super::channel_live(app, gid, c).await?,
        None => false,
    };
    if exists {
        let key = if w == "category" {
            "reply.ticket.category_exists"
        } else {
            "reply.ticket.already_set_up"
        };
        return say_key(app, gid, ch, key, &[]).await;
    }
    // A nuke revert brings the old category back, and a second one would stay.
    if let Some(why) = crate::protecting::now(app, gid).await? {
        return say(app, ch, error(&brim_core::protect::refusal(why))).await;
    }
    // A log channel the server has already stays the one in use.
    let has_log = match cfg.tickets.log_channel {
        Some(l) => super::channel_live(app, gid, l).await?,
        None => false,
    };
    let new_log = w == "ticketsetup" && !has_log;
    let (category, log) = make_category(app, gid, name, new_log).await?;
    let log = log.map(|l| l.to_string());
    let done = if w == "category" {
        "reply.ticket.category_made".into()
    } else {
        Line::with("reply.ticket.set_up", &[("prefix", &pfx)])
    };
    save(app, m, gid, done, |tk| {
        tk["enabled"] = json!(true);
        tk["category"] = json!(category.to_string());
        if let Some(l) = log {
            tk["log_channel"] = json!(l);
        }
    })
    .await?;
    held.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The catalog decides which ticket words need Owner, Extra Owner or Trusted Admin.
    #[test]
    fn ticket_words_come_from_the_catalog() {
        for (w, admin) in [
            ("reply", Some(false)),
            ("ar", Some(false)),
            ("r", Some(false)),
            ("whitelist", Some(false)),
            ("block", Some(false)),
            ("ticketsetup", Some(true)),
            ("ticketlog", Some(true)),
            ("logs", None),
            ("enable", Some(true)),
            ("viewconfig", Some(true)),
            ("ban", None),
            ("config", None),
        ] {
            assert_eq!(super::ticket_word(w), admin, "{w}");
        }
        assert_eq!(crate::tickets::words().count(), 52);
    }
    use super::*;

    /// R5: a new snippet past the cap is refused on the saved config; one already there can go.
    #[tokio::test]
    async fn snippets_stop_at_the_cap() {
        let Some(t) = crate::test_support::T::new(987).await else {
            return;
        };
        let full: Vec<Value> = (0..brim_core::sections::MAX_SNIPPETS)
            .map(|i| json!({"name": format!("s{i}"), "content": "x"}))
            .collect();
        let cfg = json!({"tickets": {"enabled": true, "category": "600", "snippets": full}});
        t.server_config(0, t.owner(), cfg).await;
        let gid = t.g(0);
        let info = crate::hierarchy::GuildInfo {
            owner: Id::new(t.owner()),
            roles: Default::default(),
            role_perms: Default::default(),
            managed: Default::default(),
            bots: Default::default(),
            unpermittable: Default::default(),
            parents: [(Id::new(601), Id::new(600))].into(),
            channels: [Id::new(600), Id::new(601)].into(),
            nsfw: Default::default(),
            voice: Default::default(),
            bot_top: 10,
            bot_perms: 1 << 3,
            fetched: std::time::Instant::now(),
        };
        t.app
            .guilds
            .lock()
            .unwrap()
            .insert(gid, std::sync::Arc::new(info));
        let msg = MessageCreate {
            channel_type: None,
            message: serde_json::from_value(json!({"id": "5", "channel_id": "601",
            "guild_id": gid.to_string(), "content": "t!",
            "author": {"id": t.owner().to_string(), "username": "o", "discriminator": "0", "avatar": null},
            "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
            "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
            "embeds": [], "components": [], "pinned": false, "type": 0}))
            .unwrap(),
        };
        async fn count(app: &App, gid: Id<GuildMarker>) -> usize {
            app.forget_cfg(gid.get());
            app.cfg(gid.get()).await.unwrap().tickets.snippets.len()
        }
        assert!(on_message(&t.app, &msg, gid, Some("snippetadd new hello"))
            .await
            .unwrap());
        assert_eq!(t.calls("the most allowed is 100"), 1);
        assert_eq!(count(&t.app, gid).await, 100);
        assert!(on_message(&t.app, &msg, gid, Some("snippetremove s0"))
            .await
            .unwrap());
        assert_eq!(count(&t.app, gid).await, 99);
        assert!(on_message(&t.app, &msg, gid, Some("snippetadd new hello"))
            .await
            .unwrap());
        assert_eq!(count(&t.app, gid).await, 100);
    }

    /// While Brim protects the server, no ticket category or log channel is made.
    #[tokio::test]
    async fn ticket_setup_makes_no_channel_during_panic() {
        let Some(t) = crate::test_support::T::new(43).await else {
            return;
        };
        t.server_config(0, t.owner(), json!({"tickets": {"enabled": true}}))
            .await;
        let gid = t.g(0);
        t.cache_channels(0, &[(601, 0)]);
        let msg = MessageCreate {
            channel_type: None,
            message: serde_json::from_value(json!({"id": "5", "channel_id": "601",
            "guild_id": gid.to_string(), "content": "t!",
            "author": {"id": t.owner().to_string(), "username": "o", "discriminator": "0", "avatar": null},
            "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
            "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
            "embeds": [], "components": [], "pinned": false, "type": 0}))
            .unwrap(),
        };
        t.app.panic_runs.lock().unwrap().insert(
            gid.get(),
            crate::app::PanicRun {
                lock_mod_commands: false,
                starting: 0,
            },
        );
        for word in ["ticketsetup", "category"] {
            assert!(on_message(&t.app, &msg, gid, Some(word)).await.unwrap());
        }
        // `ticketlog` needs a category.
        sqlx::query("UPDATE guild_config SET config = jsonb_set(config, '{tickets,category}', '\"600\"') WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        t.app.forget_cfg(gid.get());
        assert!(on_message(&t.app, &msg, gid, Some("ticketlog"))
            .await
            .unwrap());
        assert_eq!(t.calls(&format!("POST /guilds/{gid}/channels")), 0);
        assert_eq!(t.calls("Brim is protecting the server now"), 3);
        t.app.panic_runs.lock().unwrap().remove(&gid.get());
        t.cleanup().await;
    }

    /// A log channel that is there stays the one in use; one that is gone is made again.
    #[tokio::test]
    async fn ticket_setup_keeps_the_log_channel_in_use() {
        let Some(t) = crate::test_support::T::new(818).await else {
            return;
        };
        let gid = t.g(0);
        let msg: Message = serde_json::from_value(json!({"id": "5", "channel_id": "601",
            "guild_id": gid.to_string(), "content": "t!",
            "author": {"id": t.owner().to_string(), "username": "o", "discriminator": "0", "avatar": null},
            "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
            "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
            "embeds": [], "components": [], "pinned": false, "type": 0}))
        .unwrap();
        let msg = MessageCreate {
            channel_type: None,
            message: msg,
        };
        for there in [true, false] {
            let cfg = json!({"tickets": {"enabled": true, "log_channel": "602"}});
            t.exec("DELETE FROM guild_config WHERE guild_id = $1").await;
            t.exec("DELETE FROM guild_owners WHERE guild_id = $1").await;
            t.server_config(0, t.owner(), cfg).await;
            t.app.forget_cfg(gid.get());
            t.set(|m| {
                let mut l = crate::test_support::Live::new(gid.get(), t.owner(), 8);
                l.channel(601, json!({"name": "chat"}));
                if there {
                    l.channel(602, json!({"name": "my-log"}));
                } else {
                    m.gone_channels = vec![602];
                }
                m.next_channel = t.base + 50;
                m.live.insert(gid.get(), l);
                m.members
                    .insert((gid.get(), crate::test_support::ME), vec![]);
            });
            t.app.invalidate_guild(gid);
            on_message(&t.app, &msg, gid, Some("ticketsetup"))
                .await
                .unwrap();
            t.app.forget_cfg(gid.get());
            let cfg = t.app.cfg(gid.get()).await.unwrap();
            let tk = &cfg.tickets;
            assert!(tk.category.is_some());
            assert_eq!(tk.log_channel == Some(Id::new(602)), there);
        }
        t.cleanup().await;
    }

    #[test]
    fn enable_and_disable_set_their_state_and_toggle_flips() {
        for paused in [false, true] {
            assert!(!wanted_pause("enable", paused));
            assert!(wanted_pause("disable", paused));
            assert_eq!(wanted_pause("toggle", paused), !paused);
        }
    }

    #[test]
    fn blacklist_takes_users_only() {
        assert_eq!(user_ids("<@5> 6 <@!7>").ok(), Some(vec![5, 6, 7]));
        let key = |a| user_ids(a).err().map(|l| l.0);
        assert_eq!(key("<#5>"), Some("reply.ticket.users_bad"));
        assert_eq!(key("<@&5>"), Some("reply.ticket.users_bad"));
        assert_eq!(key("bob"), Some("reply.ticket.users_not_found"));
        assert_eq!(ids("<#5>"), Ok(vec![5]));
    }

    /// T-01, T-03, T-04: a plain message is relayed only for staff, a second close and a close
    /// cut off by a restart are handled, and a stale half-opened ticket does not block the member.
    #[tokio::test]
    async fn relay_needs_staff_and_closes_recover() {
        let Some(t) = crate::test_support::T::new(948).await else {
            return;
        };
        const CAT: u64 = 600;
        const CH: u64 = 601;
        const STAFF_ROLE: u64 = 55;
        const OLD_ACCESS: u64 = 56;
        // An access role left in an old config gives nothing any more (owner decision 11-15).
        let cfg = json!({"tickets": {"enabled": true, "category": CAT.to_string(),
            "access_roles": [OLD_ACCESS.to_string()]}});
        t.server_config(0, t.owner(), cfg).await;
        let gid = t.g(0);
        let info = crate::hierarchy::GuildInfo {
            owner: Id::new(t.owner()),
            roles: Default::default(),
            role_perms: Default::default(),
            managed: Default::default(),
            bots: Default::default(),
            unpermittable: Default::default(),
            parents: [(Id::new(CH), Id::new(CAT))].into(),
            channels: [Id::new(CAT), Id::new(CH)].into(),
            nsfw: Default::default(),
            voice: Default::default(),
            bot_top: 10,
            bot_perms: 1 << 3,
            fetched: std::time::Instant::now(),
        };
        t.app
            .guilds
            .lock()
            .unwrap()
            .insert(gid, std::sync::Arc::new(info));
        let (member, outsider, staff) = (t.base * 10 + 1, t.base * 10 + 2, t.base * 10 + 3);
        t.set(|m| {
            m.members.insert((gid.get(), member), vec![]);
            m.members.insert((gid.get(), outsider), vec![OLD_ACCESS]);
            m.members.insert((gid.get(), staff), vec![STAFF_ROLE]);
        });
        let (permit,): (i64,) = sqlx::query_as(
            "INSERT INTO permits (guild_id, name, rank, perms) VALUES ($1, 'Moderators', 1, '{tickets}') RETURNING id",
        )
        .bind(gid.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES ($1, $2, $3)")
            .bind(permit)
            .bind(gid.get() as i64)
            .bind(STAFF_ROLE as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO permit_members (permit_id, guild_id, user_id) VALUES ($1, $2, $3)",
        )
        .bind(permit)
        .bind(gid.get() as i64)
        .bind(staff as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 1, $2, $3)",
        )
        .bind(gid.get() as i64)
        .bind(member as i64)
        .bind(CH as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
        let msg = |from: u64, roles: &[u64]| -> MessageCreate {
            let roles: Vec<String> = roles.iter().map(u64::to_string).collect();
            MessageCreate {
                channel_type: None,
                message: serde_json::from_value(json!({"id": "5", "channel_id": CH.to_string(),
                "guild_id": gid.to_string(), "content": "hello",
                "author": {"id": from.to_string(), "username": "s", "discriminator": "0", "avatar": null},
                "member": {"roles": roles, "joined_at": "2020-01-01T00:00:00.000000+00:00",
                    "deaf": false, "mute": false, "flags": 0},
                "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
                "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
                "embeds": [], "components": [], "pinned": false, "type": 0}))
            .unwrap(),
            }
        };
        // Someone who only sees the channel, or holds an old access role: nothing reaches the member.
        assert!(on_message(&t.app, &msg(outsider, &[OLD_ACCESS]), gid, None)
            .await
            .unwrap());
        assert_eq!(t.calls("POST /users/@me/channels"), 0);
        assert_eq!(t.calls("not have access to reply"), 1);
        // Staff with a Manage Tickets permit: relayed.
        assert!(on_message(&t.app, &msg(staff, &[STAFF_ROLE]), gid, None)
            .await
            .unwrap());
        assert_eq!(t.calls("POST /users/@me/channels"), 1);
        // A close while another one runs loses and says so.
        t.exec("UPDATE tickets SET status = 'closing' WHERE guild_id = $1")
            .await;
        let u: User = serde_json::from_value(
            json!({"id": staff.to_string(), "username": "s", "discriminator": "0", "avatar": null}),
        )
        .unwrap();
        close(
            &t.app,
            gid,
            Id::new(CH),
            Some(Id::new(member)),
            &u,
            "",
            false,
            0,
        )
        .await
        .unwrap();
        assert_eq!(t.calls("already being closed"), 1);
        // Cut off by a restart with the channel still there: open again, staff told.
        t.set(|m| {
            m.text_channels.insert(CH, (gid.get(), false));
        });
        super::super::close_check(&t.app, gid, &json!({"channel": CH}))
            .await
            .unwrap();
        let status = "SELECT count(*) FROM tickets WHERE guild_id = $1 AND status = 'open' AND closed_at IS NULL";
        assert_eq!(t.count(status).await, 1);
        assert_eq!(t.calls("did not finish"), 1);
        // With the channel gone: closed.
        t.exec("UPDATE tickets SET status = 'closing' WHERE guild_id = $1")
            .await;
        t.set(|m| {
            m.text_channels.clear();
        });
        super::super::close_check(&t.app, gid, &json!({"channel": CH}))
            .await
            .unwrap();
        let closed = "SELECT count(*) FROM tickets WHERE guild_id = $1 AND status = 'closed' AND closed_at IS NOT NULL";
        assert_eq!(t.count(closed).await, 1);
        // A channel staff already deleted: the close still finishes (Discord answers 404).
        t.exec("INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 3, $1 * 10 + 1, 602)").await;
        close(
            &t.app,
            gid,
            Id::new(602),
            Some(Id::new(member)),
            &u,
            "",
            false,
            0,
        )
        .await
        .unwrap();
        let by = "SELECT count(*) FROM tickets WHERE guild_id = $1 AND number = 3 AND status = 'closed' AND closed_by = $1 * 10 + 3";
        assert_eq!(t.count(by).await, 1);
        // A half-opened ticket from before a restart no longer blocks a new one (T-04).
        sqlx::query("INSERT INTO tickets (guild_id, number, user_id, status, opened_at) VALUES ($1, 2, $2, 'creating', now() - interval '1 hour')")
            .bind(gid.get() as i64)
            .bind(outsider as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        assert!(matches!(
            super::super::claim_number(&t.app.pool, gid, Id::new(outsider), None)
                .await
                .unwrap(),
            super::super::Claim::Number(_)
        ));
        t.exec("DELETE FROM tickets WHERE guild_id = $1").await;
        t.exec("DELETE FROM ticket_users WHERE user_id BETWEEN $1 * 10 AND $1 * 10 + 9")
            .await;
        t.cleanup().await;
    }

    /// A ticket that ended only because its channel was deleted opens again in the channel a restore
    /// made; a ticket staff closed stays closed.
    #[tokio::test]
    async fn a_restore_opens_tickets_that_lost_their_channel() {
        let Some(t) = crate::test_support::T::new(321).await else {
            return;
        };
        let gid = t.g(0);
        t.exec("DELETE FROM tickets WHERE guild_id = $1").await;
        t.exec("INSERT INTO tickets (guild_id, number, user_id, channel_id, status, closed_at) VALUES ($1, 1, $1 * 10 + 1, 701, 'closed', now())").await;
        t.exec("INSERT INTO tickets (guild_id, number, user_id, channel_id, status, closed_at, closed_by) VALUES ($1, 2, $1 * 10 + 2, 702, 'closed', now(), 5)").await;
        let map = std::collections::HashMap::from([(701, 801), (702, 802)]);
        super::super::relink(&t.app, gid, &map).await;
        let open = "SELECT count(*) FROM tickets WHERE guild_id = $1 AND number = 1 AND status = 'open' AND channel_id = 801 AND closed_at IS NULL";
        assert_eq!(t.count(open).await, 1);
        let kept = "SELECT count(*) FROM tickets WHERE guild_id = $1 AND number = 2 AND status = 'closed' AND channel_id = 702";
        assert_eq!(t.count(kept).await, 1);
        t.exec("DELETE FROM tickets WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    #[test]
    fn ids_take_mentions_and_numbers_only() {
        assert_eq!(ids("<@1> <@!2> <@&3> 4"), Ok(vec![1, 2, 3, 4]));
        assert_eq!(ids("bob"), Err(()));
        assert_eq!(ids(""), Ok(vec![]));
    }

    /// A server with tickets on, channel `g + 4` in the ticket category `g + 3`, and a message there by the owner.
    async fn ticket_place(t: &crate::test_support::T, extra: serde_json::Value) -> MessageCreate {
        let gid = t.g(0);
        let (cat, ch) = (Id::new(gid.get() + 3), Id::new(gid.get() + 4));
        let mut tk = json!({"enabled": true, "category": cat.to_string()});
        for (k, v) in extra.as_object().into_iter().flatten() {
            tk[k] = v.clone();
        }
        t.server_config(0, t.owner(), json!({"tickets": tk})).await;
        let info = crate::hierarchy::GuildInfo {
            owner: Id::new(t.owner()),
            roles: Default::default(),
            role_perms: Default::default(),
            managed: Default::default(),
            bots: Default::default(),
            unpermittable: Default::default(),
            parents: [(ch, cat)].into(),
            channels: [cat, ch].into(),
            nsfw: Default::default(),
            voice: Default::default(),
            bot_top: 10,
            bot_perms: 1 << 3,
            fetched: std::time::Instant::now(),
        };
        t.app
            .guilds
            .lock()
            .unwrap()
            .insert(gid, std::sync::Arc::new(info));
        MessageCreate {
            channel_type: None,
            message: serde_json::from_value(json!({"id": "5", "channel_id": ch.to_string(),
                "guild_id": gid.to_string(), "content": "hello",
                "author": {"id": t.owner().to_string(), "username": "s", "discriminator": "0", "avatar": null},
                "member": {"roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00",
                    "deaf": false, "mute": false, "flags": 0},
                "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
                "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
                "embeds": [], "components": [], "pinned": false, "type": 0}))
            .unwrap(),
        }
    }

    /// A file on `ticketnote` is not lost with the command: the note carries it (here as a link,
    /// as the copy fails). In a DM ticket the command stays, as it holds the file.
    #[tokio::test]
    async fn a_file_on_a_ticket_note_is_kept() {
        let Some(t) = crate::test_support::T::new(793).await else {
            return;
        };
        let mut msg = ticket_place(&t, json!({})).await;
        msg.attachments = vec![
            serde_json::from_value(json!({"id": "3", "filename": "shot.png",
            "size": 10, "url": "http://127.0.0.1:1/shot.png", "proxy_url": "http://127.0.0.1:1/x"}))
            .unwrap(),
        ];
        let (gid, ch) = (t.g(0), msg.channel_id);
        let log = Id::new(gid.get() + 9);
        let delete = format!("DELETE /channels/{ch}/messages/5");
        let mut here = Here {
            number: 1,
            user: Some(Id::new(9)),
            panel: None,
        };
        let r = workflow::note(&t.app, gid, &here, &msg, "see this", None).await;
        assert!(r.unwrap().is_ok());
        assert_eq!(t.calls("shot.png) (not copied"), 1, "the note has the link");
        assert_eq!(t.calls(&delete), 0);
        // In a panel ticket the member reads the channel: the command goes.
        here.panel = Some("p".into());
        let r = workflow::note(&t.app, gid, &here, &msg, "see this", Some(log)).await;
        assert!(r.unwrap().is_ok());
        assert_eq!(t.calls("shot.png) (not copied"), 2);
        assert_eq!(t.calls(&delete), 1);
        t.cleanup().await;
    }

    /// A staff note is the record itself, not an answer: "delete replies" leaves it.
    #[tokio::test]
    async fn delete_replies_leaves_a_ticket_note() {
        let Some(t) = crate::test_support::T::new(639).await else {
            return;
        };
        let msg = ticket_place(&t, json!({})).await;
        let (gid, ch) = (t.g(0), msg.channel_id);
        t.exec(
            "INSERT INTO guild_config (guild_id, version, config)
             VALUES ($1, 2, '{\"misc\": {\"delete_replies_secs\": 5}}')",
        )
        .await;
        t.app.invalidate_guild(gid);
        let here = Here {
            number: 1,
            user: Some(Id::new(9)),
            panel: None,
        };
        let note = workflow::note(&t.app, gid, &here, &msg, "warned before", None);
        let run = crate::cmdcfg::test_run(gid, ch);
        let r = crate::cmdcfg::RUN.scope(run, note).await;
        assert!(r.unwrap().is_ok());
        assert_eq!(t.calls("warned before"), 1);
        let queued =
            "SELECT count(*) FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'delete_message'";
        assert_eq!(t.count(queued).await, 0);
        t.cleanup().await;
    }

    /// A data delete leaves an open ticket with `user_id = 0`: nothing reaches a member, and every
    /// close still takes the channel.
    #[tokio::test]
    async fn an_open_ticket_of_a_deleted_member_still_works_and_closes() {
        let Some(t) = crate::test_support::T::new(664).await else {
            return;
        };
        let msg = ticket_place(&t, json!({"auto_close_hours": 1})).await;
        let gid = t.g(0);
        let add =
            "INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 1, 0, $1 + 4)";
        t.exec(add).await;
        assert!(on_message(&t.app, &msg, gid, None).await.unwrap());
        assert_eq!(t.calls("The user was not found"), 1);
        close_all(&t.app, gid, &msg.author, "", false, None)
            .await
            .unwrap();
        assert_eq!(t.calls(&format!("DELETE /channels/{} ", gid.get() + 4)), 1);
        t.exec("INSERT INTO tickets (guild_id, number, user_id, channel_id, last_activity_at) VALUES ($1, 2, 0, $1 + 5, now() - interval '2 hours')").await;
        super::super::auto_close_guild(&t.app, gid).await.unwrap();
        assert_eq!(t.calls(&format!("DELETE /channels/{} ", gid.get() + 5)), 1);
        assert_eq!(t.calls("POST /users/@me/channels"), 0, "no DM");
        let open = "SELECT count(*) FROM tickets WHERE guild_id = $1 AND closed_at IS NULL";
        assert_eq!(t.count(open).await, 0);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn closeall_does_not_count_a_channel_that_stays() {
        let Some(t) = crate::test_support::T::new(665).await else {
            return;
        };
        let msg = ticket_place(&t, json!({})).await;
        t.exec(
            "INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 1, 5, $1 + 4)",
        )
        .await;
        t.set(|m| m.fail_delete_channel = true);
        let text = close_all(&t.app, t.g(0), &msg.author, "", false, None)
            .await
            .unwrap();
        assert!(text.contains("Closed 0 of 1"), "{text}");
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_ticket_whose_category_was_deleted_still_takes_commands() {
        let Some(t) = crate::test_support::T::new(877).await else {
            return;
        };
        let msg = ticket_place(&t, json!({})).await;
        let (gid, ch) = (t.g(0), msg.channel_id);
        t.exec(
            "INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 1, 5, $1 + 4)",
        )
        .await;
        // Discord leaves the channel outside any category.
        let mut info = t.app.guilds.lock().unwrap().remove(&gid).unwrap();
        std::sync::Arc::get_mut(&mut info).unwrap().parents.clear();
        t.app.guilds.lock().unwrap().insert(gid, info);
        let here = super::super::ticket_here(&t.app, gid, ch).await.unwrap();
        assert_eq!(here.map(|h| h.number), Some(1));
        t.cleanup().await;
    }

    /// The Ticket category changed (or the channel was moved): the open DM ticket stays one, and
    /// after the first read a message elsewhere costs no query.
    #[tokio::test]
    async fn a_dm_ticket_stays_one_when_the_ticket_category_changes() {
        let Some(t) = crate::test_support::T::new(786).await else {
            return;
        };
        let msg = ticket_place(&t, json!({"category": "999999"})).await;
        let (gid, ch) = (t.g(0), msg.channel_id);
        t.exec(
            "INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 1, 5, $1 + 4)",
        )
        .await;
        assert!(super::super::in_ticket(&t.app, gid, ch).await.unwrap());
        t.exec("DELETE FROM tickets WHERE guild_id = $1").await;
        let other = super::super::may_be_ticket(&t.app, gid, Id::new(t.base + 77));
        assert!(!other.await.unwrap());
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_note_that_the_log_refuses_is_answered() {
        let Some(t) = crate::test_support::T::new(666).await else {
            return;
        };
        let msg = ticket_place(&t, json!({"log_channel": "700"})).await;
        let gid = t.g(0);
        t.exec("INSERT INTO tickets (guild_id, number, user_id, channel_id, source, panel) VALUES ($1, 1, 5, $1 + 4, 'panel', 'p')").await;
        t.set(|m| m.fail_channels = vec![700]);
        let cfg = t.app.cfg(gid.get()).await.unwrap();
        let here = super::super::ticket_here(&t.app, gid, msg.channel_id)
            .await
            .unwrap()
            .unwrap();
        let log = cfg.tickets.log_channel;
        let said = workflow::note(&t.app, gid, &here, &msg, "secret", log).await;
        assert!(
            matches!(said, Ok(Err(_))),
            "the note is refused with a line"
        );
        t.cleanup().await;
    }
}
