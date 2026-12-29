//! Overview rows for a feature that is on but cannot work on this server: an allow that beats
//! what Brim sets on a log channel, a setting that points at something gone, a role Brim may no longer give, a
//! problem a feature already noted, and a channel or permission Brim itself lacks. They read the
//! Discord image and config the Overview already has, and a few small queries: no extra Discord
//! call.
use crate::{auth::Sess, ops::Live, ApiError, AppState};
use axum::Json;
use brim_antinuke::{
    reach,
    security::{Check, Fix, Severity},
    ChannelImg, CATEGORY,
};
use brim_core::{give_role::For, job_words as words, temp_voice::CATEGORY_CAP};
use reqwest::Method;
use serde_json::{json, Value};

/// The [`Fix::setting`] that takes View Channel from the non-staff readers of a log channel.
pub(crate) const LOG_READERS: &str = "log_readers";
/// The [`Fix::setting`] that lets Brim into the channels it uses.
pub(crate) const BOT_IN: &str = "bot_in";
/// The [`Fix::setting`] that makes deleted log channels, the appeals channel and the Tickets parts
/// again (`sections::remake_gone`).
pub(crate) const GONE_AGAIN: &str = "gone_again";
/// Sections whose broken setting leaves the server open: their rows are red.
const PROTECTION: &[&str] = &[
    "antinuke",
    "panic",
    "verification",
    "joingate",
    "joinraid",
    "lockdown",
    "logging",
    "catch",
];

/// Fields whose own Overview row says when they are gone (quarantine role, main roles,
/// verification roles, golden channel, voice create channels): the "gone" row leaves them to it,
/// Brim's own access still checks them. Lists that only leave things out, where a deleted pick
/// changes nothing and Brim needs no access, are not read.
const SKIP: &[(&str, &str)] = &[
    ("antinuke", "quarantine_role"),
    ("lockdown", "main_roles"),
    ("verification", "roles"),
    ("catch", "channel"),
    ("voice", "creators"),
];
/// Fields of channels Brim only reads: it needs View Channel there, nothing more.
const READS: &[&str] = &["partner_channels", "ticket_categories"];
const HARMLESS: &[&str] = &[
    "ignored_channels",
    "ignored_roles",
    "whitelisted_categories",
    "sticky_roles.never",
    "blocked_roles",
];

fn row(
    id: String,
    severity: Severity,
    title: &'static str,
    detail: String,
    fix: Option<Fix>,
    steps: Vec<String>,
    page: Option<(&str, &str)>,
) -> Value {
    let mut v = json!(Check {
        id,
        severity,
        title,
        detail,
        fix,
        steps,
    });
    // The row's button opens that page: "Open Tickets".
    if let Some((p, name)) = page {
        v["page"] = json!(p);
        v["page_label"] = json!(format!("Open {name}"));
    }
    v
}

fn fix(label: &'static str, setting: &'static str, channel: Option<u64>) -> Option<Fix> {
    Some(Fix {
        label,
        role_id: None,
        channel_id: channel.map(|c| c.to_string()),
        setting: Some(setting),
        move_under_bot: false,
    })
}

/// "a, b and c".
pub(crate) fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// At most 10 names, then how many more.
fn some(items: &[String]) -> String {
    if items.len() <= 10 {
        return and_list(items);
    }
    format!("{} and {} more", items[..10].join(", "), items.len() - 10)
}

fn num(v: &Value) -> Option<u64> {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| v.as_u64())
}

/// Whether a config section runs: its switch is on (sections without one always run) and its
/// module is not off.
fn runs(schema: &[Value], config: &Value, k: &str) -> bool {
    let has_switch = schema.iter().any(|s| {
        s["fields"].as_array().into_iter().flatten().any(|f| {
            f["path"] == "enabled" && f["section"].as_str().or(s["name"].as_str()) == Some(k)
        })
    });

    let switched = match brim_core::sections::switch_keys(k) {
        ["enabled"] => !has_switch || config[k]["enabled"] == true,
        // Panic Mode is on by its own settings.
        _ => brim_core::sections::part_on(k, &config[k]),
    };
    switched && brim_core::sections::module_of(k).is_none_or(|m| config["modules"][m] != false)
}

/// Whether a section runs now (its switch on and its module not off): one rule for every row.
pub(crate) fn on(config: &Value, k: &str) -> bool {
    runs(crate::schema::schema(), config, k)
}

/// A channel, category or role a running section points at: (section, field title, what it must
/// be, id, whether its own Overview row already says when it is gone, whether Brim only reads it).
type Pick = (&'static str, String, crate::schema::Ref, u64, bool, bool);

/// Every channel, category and role a running section points at, once.
fn picks(config: &Value) -> Vec<Pick> {
    let schema = crate::schema::schema();
    let mut out: Vec<Pick> = vec![];
    for &k in crate::access::SECTIONS {
        if !runs(schema, config, k) {
            continue;
        }
        for (path, title, kind, id) in crate::schema::refs_in(schema, k, &config[k]) {
            let Ok(id) = id.parse::<u64>() else { continue };
            // Matched with the section, so a list named `never` elsewhere is not left out.
            let full = format!("{k}.{path}");
            if HARMLESS.iter().any(|h| full.ends_with(h)) {
                continue;
            }
            // One line per thing a section points at, also when two fields hold it (D5).
            if !out.iter().any(|x| x.0 == k && x.3 == id) {
                out.push((
                    k,
                    title,
                    kind,
                    id,
                    SKIP.contains(&(k, path.as_str())),
                    READS.iter().any(|r| path.ends_with(r)),
                ));
            }
        }
    }
    out
}

fn page_of(k: &str) -> Option<&'static str> {
    crate::access::PAGES.iter().copied().find(|p| *p == k)
}

pub(crate) async fn rows(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &Live,
) -> Result<Vec<Value>, ApiError> {
    let mut out = vec![];
    // An empty list is a failed Discord read, never a server without channels or roles.
    if !l.image.channels.is_empty() && !l.image.roles.is_empty() {
        let picks = picks(config);
        out.extend(log_readers(st, guild, l).await?);
        out.extend(gone(config, &picks, l));
        out.extend(given(st, guild, config, l).await?);
        out.extend(bot_access(&picks, l));
        out.extend(level_gone(st, guild, l).await?);
    }
    out.extend(noted(st, guild, config).await?);
    Ok(out)
}

/// The roles Discord made for bots: a booster or integration role is a member's role like any other.
fn bot_roles(l: &Live) -> impl Iterator<Item = u64> + '_ {
    l.roles
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["managed"] == true && !r["tags"]["bot_id"].is_null())
        .filter_map(|r| num(&r["id"]))
}

/// Log channels that a role or member without a staff permit can read.
async fn log_readers(st: &AppState, guild: i64, l: &Live) -> Result<Vec<Value>, ApiError> {
    let open: Vec<&ChannelImg> = l
        .image
        .channels
        .iter()
        .filter(|c| l.setup.log_channels.contains(&c.id))
        .collect();
    if open.is_empty() {
        return Ok(vec![]);
    }
    let (staff, ok) = readers_ok(st, guild, l).await?;
    Ok(open
        .into_iter()
        .filter_map(|c| {
            let who: Vec<String> =
                reach::log_readers(c, l.safety.id, &l.setup.main_roles, &staff, &ok)
                    .iter()
                    .map(|o| match o.is_role {
                        true => l
                            .image
                            .roles
                            .iter()
                            .find(|r| r.id == o.target)
                            .map_or_else(|| "a deleted role".into(), |r| r.name.clone()),
                        false => format!("<@{}>", o.target),
                    })
                    .collect();
            (!who.is_empty()).then(|| {
                row(
                    format!("log_readers_{}", c.id),
                    Severity::Bad,
                    "Log channel is open to members without a staff permit",
                    format!(
                        "{} lets {} read it. Logs show deleted messages and staff actions. The Fix takes View Channel from them; staff with a permit keep it.",
                        reach::place(c),
                        some(&who)
                    ),
                    fix("Hide from them", LOG_READERS, Some(c.id)),
                    vec![],
                    None,
                )
            })
        })
        .collect())
}

/// Who may read a log channel: the staff roles by permits and the bot roles; the owner, the Extra
/// Owners, Brim and the members of the staff permits.
async fn readers_ok(st: &AppState, guild: i64, l: &Live) -> Result<(Vec<u64>, Vec<u64>), ApiError> {
    let staff: Vec<u64> = l
        .setup
        .staff_roles
        .iter()
        .chain(&l.setup.bot_roles)
        .copied()
        .chain(bot_roles(l))
        .collect();
    let owner = num(&l.guild["owner_id"]).unwrap_or_default() as i64;
    let ok: Vec<u64> = brim_core::permits::staff_users(&st.db, guild, owner)
        .await?
        .into_iter()
        .map(|u| u as u64)
        .chain(l.setup.trusted.iter().copied())
        .collect();
    Ok((staff, ok))
}

/// The Fix: View Channel off for the non-staff readers of one log channel, after a backup.
pub(crate) async fn hide_log(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
    channel: Option<&str>,
) -> crate::api::Res {
    let l = crate::ops::live(st, guild, config).await?;
    let c = l
        .image
        .channels
        .iter()
        .find(|c| {
            Some(c.id.to_string().as_str()) == channel && l.setup.log_channels.contains(&c.id)
        })
        .ok_or(ApiError::NotFound)?;
    crate::channel_access::not_locked(st, c.id).await?;
    let (staff, ok) = readers_ok(st, guild, &l).await?;
    let ows = reach::log_readers(c, guild as u64, &l.setup.main_roles, &staff, &ok);
    // Only with a backup, so Backups can put the old access back.
    let Some(backup) = crate::ops::backup(st, guild, &l).await? else {
        return Err(ApiError::BadRequest(
            "Brim takes no backup during a lock, panic mode or a nuke revert. Try again when it ends.".into(),
        ));
    };
    for o in &ows {
        st.discord
            .call(
                Method::PUT,
                &format!("/channels/{}/permissions/{}", c.id, o.target),
                Some(crate::ops::overwrite_body(o)),
            )
            .await?;
    }
    crate::api::log_by(st, s, guild, config, None, &format!("took View Channel in the log channel <#{}> from {} role(s) and member(s) without a staff permit from the security score, {}", c.id, ows.len(), crate::recovery::backup_named(Some(backup)))).await;
    Ok(Json(json!({"ok": true, "backup": backup})))
}

/// Settings that point at a channel, category or role that is gone or of the wrong kind, one row
/// per page; ticket categories with no room for a new ticket.
fn gone(config: &Value, picks: &[Pick], l: &Live) -> Vec<Value> {
    use crate::schema::Ref;
    let chan = |id: u64| l.image.channels.iter().find(|c| c.id == id);
    let mut out = vec![];
    let mut sections: Vec<&'static str> = picks.iter().map(|p| p.0).collect();
    sections.dedup();
    for k in sections {
        let (mut deleted, mut wrong) = (vec![], vec![]);
        // "Make it again" only where it makes every deleted one.
        let makes = crate::sections::remade(config, k);
        let mut remade = true;
        for (_, title, kind, id, _, _) in picks.iter().filter(|p| p.0 == k && !p.4) {
            let what = the(title);
            match kind {
                Ref::Role if !l.image.roles.iter().any(|r| r.id == *id) => {
                    remade = false;
                    deleted.push(format!("{what} role"))
                }
                Ref::Role => {}
                _ => match chan(*id) {
                    None => {
                        remade &= makes.contains(id);
                        deleted.push(what)
                    }
                    Some(c) if *kind == Ref::Category && c.kind != CATEGORY => {
                        wrong.push(format!("{what} is a channel, not a category"))
                    }
                    Some(c) if *kind == Ref::Channel && c.kind == CATEGORY => {
                        wrong.push(format!("{what} is a category, not a channel"))
                    }
                    Some(_) => {}
                },
            }
        }
        let name = crate::channels::section_title(k).unwrap_or_else(|| k.to_string());
        let sev = if PROTECTION.contains(&k) {
            Severity::Bad
        } else {
            Severity::Warn
        };
        if !deleted.is_empty() {
            out.push(row(
                format!("setting_gone_{k}"),
                sev,
                "A setting points at something deleted",
                format!(
                    "{name}: {} {} deleted. That part does not work until {}.",
                    and_list(&deleted),
                    if deleted.len() == 1 { "was" } else { "were" },
                    if remade {
                        "the Fix makes it again, or you pick a new one"
                    } else {
                        "you pick a new one"
                    }
                ),
                remade
                    .then(|| fix("Make it again", GONE_AGAIN, None))
                    .flatten(),
                vec![],
                page_of(k).map(|p| (p, name.as_str())),
            ));
        }
        if !wrong.is_empty() {
            out.push(row(
                format!("setting_kind_{k}"),
                sev,
                "A setting has the wrong kind of channel",
                format!(
                    "{name}: {}. That part does not work until you pick the right kind.",
                    and_list(&wrong)
                ),
                None,
                vec![],
                page_of(k).map(|p| (p, name.as_str())),
            ));
        }
    }
    let full: Vec<String> = picks
        .iter()
        .filter(|p| p.0 == "tickets" && p.2 == Ref::Category)
        .filter_map(|p| chan(p.3))
        .filter(|c| c.kind == CATEGORY)
        .filter(|c| {
            l.image
                .channels
                .iter()
                .filter(|x| x.parent == Some(c.id))
                .count()
                >= CATEGORY_CAP
        })
        .map(|c| c.name.clone())
        .collect();
    if !full.is_empty() {
        out.push(row(
            "ticket_category_full".into(),
            Severity::Warn,
            "A ticket category is full",
            format!(
                "Discord allows 50 channels in a category, and {} has no room. Members cannot open a ticket there. Close old tickets, or add another ticket category.",
                and_list(&full)
            ),
            None,
            vec![],
            Some(("tickets", "Tickets")),
        ));
    }
    out
}

/// The Owner and Trusted Admin roles Auto Setup made, deleted in Discord (the Staff role has its
/// own row with a Fix). Brim gives them to the members of those levels.
async fn level_gone(st: &AppState, guild: i64, l: &Live) -> Result<Option<Value>, ApiError> {
    let gone: Vec<String> = brim_core::permits::level_roles(&st.db, guild)
        .await?
        .into_iter()
        .filter(|(level, r)| level != "staff" && !l.image.roles.iter().any(|x| x.id == *r as u64))
        .map(|(level, _)| match level.as_str() {
            "owner" => "Owner".to_string(),
            _ => "Trusted Admin".to_string(),
        })
        .collect();
    Ok((!gone.is_empty()).then(|| {
        row(
            "level_role_gone".into(),
            Severity::Warn,
            "A level role was deleted",
            format!("The {} role was deleted in Discord, so its members do not get it and lose the channels it opens. The Fix makes it again as Auto Setup does, and Brim gives it to the members of that level.", and_list(&gone)),
            fix("Make it again", crate::staff_role::LEVEL_FIX, None),
            vec![],
            None,
        )
    }))
}

/// Roles Brim hands out that it may not give now, by the one rule of every give
/// (`give_role::Know`, the bot's `give_role::allowed`). Brim skips them.
async fn given(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &Live,
) -> Result<Vec<Value>, ApiError> {
    let ids = |v: &Value| -> Vec<u64> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(num)
            .chain(num(v))
            .collect()
    };
    let mut uses: Vec<(&'static str, &'static str, Vec<u64>, For)> = vec![];
    let schema = crate::schema::schema();
    if runs(schema, config, "verification") {
        uses.push((
            "Verification",
            "verification",
            ids(&Value::from(brim_automod::join::verify_roles_of(config))),
            For::Verification,
        ));
    }
    // Giveaways and forms are parts of Community: while it is off, they do not run.
    let community = config["modules"]["community"] != false;
    let won: Vec<u64> = sqlx::query_scalar::<_, Option<String>>(
        "SELECT extras->>'winner_role' FROM giveaways WHERE guild_id = $1 AND status = 'running' AND extras ? 'winner_role'
         UNION SELECT extras->>'winner_role' FROM giveaway_plans WHERE guild_id = $1 AND enabled AND extras ? 'winner_role'",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?
    .iter()
    .filter_map(|r| r.as_deref()?.parse().ok())
    .collect();
    if community {
        uses.push(("Giveaways (winner role)", "giveaways", won, For::Giveaway));
    }
    let forms: Vec<Value> = sqlx::query_scalar(
        "SELECT body->'roles_on_submit' FROM forms WHERE guild_id = $1 AND open AND jsonb_typeof(body->'roles_on_submit') = 'array'",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    if community {
        uses.push((
            "Forms (roles on submit)",
            "forms",
            forms.iter().flat_map(ids).collect(),
            For::Form,
        ));
    }
    if uses.iter().all(|u| u.2.is_empty()) || l.image.roles.is_empty() {
        return Ok(vec![]);
    }
    let know = crate::give_role::Know::new(st, guild, config, l).await?;
    let out = uses
        .into_iter()
        .filter_map(|(what, page, roles, user)| {
            let mut lines: Vec<String> = roles
                .iter()
                .filter_map(|&id| {
                    if !l.image.roles.iter().any(|r| r.id == id) && page == "verification" {
                        // The schema's own picks are the "gone" row.
                        return None;
                    }
                    let why = know.reason(id, user)?;
                    Some(format!("{} ({why})", know.name(id)))
                })
                .collect();
            once(&mut lines);
            (!lines.is_empty()).then(|| {
                row(
                    format!("given_role_{page}"),
                    Severity::Warn,
                    "Brim cannot give a role",
                    format!(
                        "{what}: {}. Brim skips it, so members do not get it. Pick another role, or fix the role in Server Settings > Roles.",
                        some(&lines)
                    ),
                    None,
                    vec![],
                    Some((page, what.split(' ').next().unwrap_or(what))),
                )
            })
        })
        .collect();
    Ok(out)
}

/// Brim's own permissions: what its roles lack, and the channels it uses where an overwrite shuts
/// it out. Nothing of this applies while Brim has Administrator.
fn bot_access(picks: &[Pick], l: &Live) -> Vec<Value> {
    let (roles, g, bot_roles, bot) = (&l.image.roles, l.safety.id, &l.setup.bot_roles, l.setup.bot);
    let mut out = vec![];
    let missing = |needs| {
        let l = reach::bot_missing(needs, roles, g, bot_roles);
        l.iter().map(|s| s.to_string()).collect::<Vec<_>>()
    };
    let (parts, lock) = (missing(reach::BOT_NEEDS), missing(reach::LOCK_NEEDS));
    if !(parts.is_empty() && lock.is_empty()) {
        let mut says = vec![];
        if !parts.is_empty() {
            says.push(format!(
                "Brim's roles do not have {}. The parts of Brim that need them fail.",
                and_list(&parts)
            ));
        }
        if !lock.is_empty() {
            says.push(format!(
                "Brim's roles do not have {}. Members keep them in a lock.",
                and_list(&lock)
            ));
        }
        out.push(row(
            "bot_missing_perms".into(),
            match parts.is_empty() {
                true => Severity::Warn,
                false => Severity::Bad,
            },
            "Brim lacks permissions it needs",
            format!("{} Give Brim's role Administrator.", says.join(" ")),
            None,
            // This row carries the steps; Overview hides the "Bot role permissions" row then.
            brim_antinuke::security::steps("bot_admin_only"),
            None,
        ));
    }
    let want = wanted(picks, l);
    let shut: Vec<&ChannelImg> = l
        .image
        .channels
        .iter()
        .filter(|c| {
            want.iter()
                .any(|&(id, w)| id == c.id && reach::bot_blocked(c, roles, g, bot_roles, bot, w))
        })
        .collect();
    if !shut.is_empty() {
        let names: Vec<String> = shut.iter().map(|c| reach::place(c)).collect();
        out.push(row(
            "bot_shut_out".into(),
            Severity::Bad,
            "Brim cannot use some channels it needs",
            format!(
                "An overwrite keeps Brim out of {}. The Fix gives Brim its own allow there: View Channel, Send Messages and Embed Links (Manage Channels in a category, Connect and Move Members in a voice channel).",
                some(&names)
            ),
            fix("Let Brim in", BOT_IN, None),
            vec![],
            None,
        ));
    }
    out
}

/// What Brim needs in each channel it uses: View Channel where it only reads, else
/// [`reach::bot_wants`]. Log channels too.
fn wanted(picks: &[Pick], l: &Live) -> Vec<(u64, u64)> {
    let kind = |id: u64| l.image.channels.iter().find(|c| c.id == id).map(|c| c.kind);
    picks
        .iter()
        .filter(|p| p.2 != crate::schema::Ref::Role)
        .map(|p| (p.3, p.5))
        .chain(l.setup.log_channels.iter().map(|&c| (c, false)))
        .filter_map(|(id, reads)| {
            let k = kind(id)?;
            Some((
                id,
                if reads {
                    reach::VIEW
                } else {
                    reach::bot_wants(k)
                },
            ))
        })
        .collect()
}

/// The Fix: Brim's own member overwrite gets what [`reach::bot_blocked`] wants, in every channel it
/// uses. It only adds Brim's access: no backup needed.
pub(crate) async fn let_bot_in(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
) -> crate::api::Res {
    let l = crate::ops::live(st, guild, config).await?;
    let (g, bot) = (l.safety.id, l.setup.bot);
    let want = wanted(&picks(config), &l);
    // Discord lets Brim allow itself only what its roles grant.
    let base = reach::bot_base(&l.image.roles, g, &l.setup.bot_roles);
    let (mut done, mut failed) = (0, 0);
    for (c, want) in l.image.channels.iter().filter_map(|c| {
        let (_, w) = want.iter().find(|&&(id, w)| {
            id == c.id && reach::bot_blocked(c, &l.image.roles, g, &l.setup.bot_roles, bot, w)
        })?;
        Some((c, *w & base))
    }) {
        let (allow, deny) = c
            .overwrites
            .iter()
            .find(|o| !o.is_role && o.target == bot)
            .map_or((0, 0), |o| (o.allow, o.deny));
        let o = brim_antinuke::OverwriteImg {
            target: bot,
            is_role: false,
            allow: allow | want,
            deny: deny & !want,
        };
        match st
            .discord
            .call(
                Method::PUT,
                &format!("/channels/{}/permissions/{bot}", c.id),
                Some(crate::ops::overwrite_body(&o)),
            )
            .await
        {
            Ok(_) => done += 1,
            Err(e) => {
                tracing::warn!(?e, channel = c.id, "letting Brim into a channel failed");
                failed += 1;
            }
        }
    }
    crate::api::log_by(
        st,
        s,
        guild,
        config,
        None,
        &format!(
            "let Brim into {done} channel(s) it uses from the security score ({failed} failed)"
        ),
    )
    .await;
    Ok(Json(json!({"ok": true, "failed": failed})))
}

/// Problems the features already noted on their own rows, counted per feature, and work that keeps
/// failing: one indexed query each.
async fn noted(st: &AppState, guild: i64, config: &Value) -> Result<Vec<Value>, ApiError> {
    let db = &st.db;
    let mut out = vec![];
    // Messages run with the Messages module, giveaways and forms with Community: off, they do not run.
    let messages = config["modules"]["messages"] != false;
    let community = config["modules"]["community"] != false;
    // Each card on the Messages page says why; the row counts the same rows (W10): a schedule
    // stopped or still failing, any trigger with a problem (paused or not).
    let (stopped, failing, triggers): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE kind = 'schedule' AND NOT enabled),
                count(*) FILTER (WHERE kind = 'schedule' AND enabled),
                count(*) FILTER (WHERE kind = 'trigger')
         FROM message_rules WHERE guild_id = $1 AND issue IS NOT NULL",
    )
    .bind(guild)
    .fetch_one(db)
    .await?;
    let sticky: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sticky_msgs WHERE guild_id = $1 AND issue IS NOT NULL",
    )
    .bind(guild)
    .fetch_one(db)
    .await?;
    let n = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut msg = vec![];
    if stopped > 0 {
        msg.push(n(stopped, "schedule stopped", "schedules stopped"));
    }
    if failing > 0 {
        msg.push(n(failing, "schedule fails", "schedules fail"));
    }
    if triggers > 0 {
        msg.push(n(
            triggers,
            "trigger has a problem",
            "triggers have a problem",
        ));
    }
    if sticky > 0 {
        msg.push(n(
            sticky,
            "sticky message has a problem",
            "sticky messages have a problem",
        ));
    }
    if messages && !msg.is_empty() {
        out.push(row(
            "messages_noted".into(),
            Severity::Warn,
            "Some messages do not run",
            format!(
                "{}. Each card on the Messages page says why.",
                and_list(&msg)
            ),
            None,
            vec![],
            Some(("embeds", "Messages")),
        ));
    }
    let (running, plans): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM giveaways WHERE guild_id = $1 AND status = 'running' AND issue IS NOT NULL),
                (SELECT count(*) FROM giveaway_plans WHERE guild_id = $1 AND issue IS NOT NULL)",
    )
    .bind(guild)
    .fetch_one(db)
    .await?;
    if community && running + plans > 0 {
        let mut g = vec![];
        if running > 0 {
            g.push(if running == 1 {
                "1 running giveaway lost its message or channel".to_string()
            } else {
                format!("{running} running giveaways lost their message or channel")
            });
        }
        if plans > 0 {
            g.push(if plans == 1 {
                "1 giveaway plan stopped".to_string()
            } else {
                format!("{plans} giveaway plans stopped")
            });
        }
        out.push(row(
            "giveaways_noted".into(),
            Severity::Warn,
            "Some giveaways do not run",
            format!(
                "{}. The Giveaways page marks them and says why.",
                and_list(&g)
            ),
            None,
            vec![],
            Some(("giveaways", "Giveaways")),
        ));
    }
    if community && !brim_core::forms::anonymous_ready() {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM forms WHERE guild_id = $1 AND open AND body->>'anonymous' = 'true' ORDER BY id",
        )
        .bind(guild)
        .fetch_all(db)
        .await?;
        if !names.is_empty() {
            out.push(row(
                "forms_no_key".into(),
                Severity::Warn,
                "Anonymous forms cannot take answers",
                format!(
                    "{} {} anonymous, and the server has no forms key, so every answer fails.",
                    some(&names.iter().map(|n| format!("“{n}”")).collect::<Vec<_>>()),
                    if names.len() == 1 { "is" } else { "are" }
                ),
                None,
                vec![
                    "Set FORMS_KEY in the server's .env (DEPLOY.md, Forms key) and restart Brim."
                        .into(),
                ],
                Some(("forms", "Forms")),
            ));
        }
    }
    // A job is claimed once per try: two or more means it failed and waits for its next try.
    let failing: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT kind FROM scheduled_jobs WHERE guild_id = $1 AND attempts >= 2 ORDER BY kind",
    )
    .bind(guild)
    .fetch_all(db)
    .await?;
    if !failing.is_empty() {
        out.push(row(
            "jobs_failing".into(),
            Severity::Warn,
            "Some work failed and waits for a new try",
            format!(
                "Brim could not finish {} and tries again by itself; it gives up after {} tries in all. Most often Brim lacks a permission, or a channel or message it uses was deleted.",
                and_list(&failing.iter().map(|k| words::name(k).to_string()).collect::<Vec<_>>()),
                brim_core::jobs::MAX_ATTEMPTS
            ),
            None,
            vec![],
            one_page(&failing),
        ));
    }
    // Work Brim gave up on in the last 7 days (B34): the job row is gone, the bot kept a copy.
    let gave_up: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (kind) kind, error FROM jobs_given_up
         WHERE guild_id = $1 AND at > now() - interval '7 days' ORDER BY kind, at DESC",
    )
    .bind(guild)
    .fetch_all(db)
    .await?;
    if !gave_up.is_empty() {
        let kinds: Vec<String> = gave_up.iter().map(|(k, _)| k.clone()).collect();
        let run_again = words::runs_again();
        let (again, other): (Vec<&str>, Vec<&str>) = kinds
            .iter()
            .map(String::as_str)
            .partition(|k| run_again.contains(k));
        let why: Vec<String> = gave_up
            .iter()
            .map(|(k, e)| {
                // The words of a Brim from before this list.
                let e = if e == "see logs" { words::INSIDE } else { e };
                format!("{}: {}", words::name(k), e.trim_end_matches('.'))
            })
            .collect();
        let mut then: Vec<String> = vec![];
        if !again.is_empty() {
            then.push("When the cause is gone, press Run again.".into());
        }
        for k in other {
            let text = match again.is_empty() && kinds.len() == 1 {
                true => words::then(k).to_string(),
                false => format!("For {}: {}", words::name(k), words::then(k)),
            };
            then.push(text);
        }
        out.push(row(
            "jobs_given_up".into(),
            Severity::Warn,
            "Brim gave up on some work",
            format!(
                "Brim could not finish some work and stopped trying. {}. {}",
                some(&why),
                then.join(" ")
            ),
            (!again.is_empty())
                .then(|| fix("Run again", JOBS_AGAIN, None))
                .flatten(),
            vec![],
            one_page(&kinds),
        ));
    }
    // Written by the bot when Discord keeps refusing its calls here, or when a raid found Brim may
    // not remove members (bot discord_health.rs). Shown for one hour.
    let refused: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM discord_refusals WHERE guild_id = $1 AND at > now() - interval '1 hour')",
    )
    .bind(guild)
    .fetch_one(db)
    .await?;
    if refused {
        out.push(row(
            "discord_refusals".into(),
            Severity::Bad,
            "Discord refuses Brim's actions",
            "Discord refused many of Brim's actions in this server, or a raid found that Brim may not remove members. Brim sends none here for some minutes, so its bot account stays safe. Check that Brim's role has Kick Members, Ban Members and Timeout Members, and that it is above the roles of the members it acts on.".into(),
            None,
            vec![],
            None,
        ));
    }
    out.extend(backups_late(st, guild, config).await?);
    Ok(out)
}

/// The [`Fix::setting`] that queues the given-up work again.
pub(crate) const JOBS_AGAIN: &str = "jobs_again";

/// The Fix: queues each given-up job of the last 7 days that may run again, and clears the list.
pub(crate) async fn jobs_again(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
) -> crate::api::Res {
    let mut tx = st.db.begin().await?;
    // Only the work that runs again leaves the list: the rest still tells what to do.
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "DELETE FROM jobs_given_up WHERE guild_id = $1 AND kind = ANY($2) RETURNING kind, payload",
    )
    .bind(guild)
    .bind(words::runs_again())
    .fetch_all(&mut *tx)
    .await?;
    if rows.is_empty() {
        return Err(crate::ApiError::BadRequest(
            "None of this work can run again from here. The row says what to do.".into(),
        ));
    }
    let now = chrono::Utc::now().timestamp();
    let mut queued = vec![];
    for (kind, mut payload) in rows {
        if let Some(p) = payload.as_object_mut() {
            p.remove(words::UNTOLD);
        }
        brim_core::jobs::enqueue(&mut *tx, guild, &kind, payload, now).await?;
        queued.push(words::name(&kind).to_string());
    }
    tx.commit().await?;
    once(&mut queued);
    crate::api::log_by(
        st,
        s,
        guild,
        config,
        None,
        &format!("queued {} again from the security score", and_list(&queued)),
    )
    .await;
    Ok(Json(json!({"ok": true})))
}

/// Keeps the first of each text, also of repeats that are not neighbours.
fn once(list: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|x| seen.insert(x.clone()));
}

/// The page of a job kind, with its name for the button.
fn job_page(kind: &str) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        k if k.starts_with("giveaway") => ("giveaways", "Giveaways"),
        k if k.starts_with("form") => ("forms", "Forms"),
        "temp_voice_disconnect" => ("lockdown", "Lockdown"),
        "backup_load" => ("backups", "Backups"),
        k if k == brim_core::push::run::KIND => ("channel_setup", "Channel Setup"),
        _ => return None,
    })
}

/// The one page all these jobs belong to, if there is one.
fn one_page(kinds: &[String]) -> Option<(&'static str, &'static str)> {
    let first = job_page(kinds.first()?)?;
    kinds
        .iter()
        .all(|k| job_page(k) == Some(first))
        .then_some(first)
        .filter(|p| page_of(p.0).is_some())
}

/// "Ticket category" is "the ticket category".
fn the(title: &str) -> String {
    let mut c = title.chars();
    match c.next() {
        Some(f) => format!("the {}{}", f.to_lowercase(), c.as_str()),
        None => String::new(),
    }
}

/// Backups are on and none was taken for two intervals and an hour (since the newest backup, or
/// since backups were last switched on). None while a lock or panic holds them back.
async fn backups_late(st: &AppState, guild: i64, config: &Value) -> Result<Vec<Value>, ApiError> {
    let db = &st.db;
    let mut out = vec![];
    let b = &config["backups"];
    if b["enabled"] == true
        && b["auto"] != false
        && !brim_core::push::live::no_backup_now(db, guild).await?
    {
        let hours = b["interval_hours"].as_i64().unwrap_or(3).clamp(1, 24 * 7) as i32;
        // Since the newest backup, or since backups were last switched on.
        let late: bool = sqlx::query_scalar(
            "SELECT coalesce(
                (SELECT max(created_at) FROM backups WHERE guild_id = $1),
                (SELECT min(created_at) FROM guild_config WHERE guild_id = $1 AND config->'backups'->>'enabled' = 'true'
                   AND version > (SELECT coalesce(max(version), 0) FROM guild_config
                                  WHERE guild_id = $1 AND config->'backups'->>'enabled' IS DISTINCT FROM 'true')),
                now()) < now() - make_interval(hours => $2 * 2 + 1)",
        )
        .bind(guild)
        .bind(hours)
        .fetch_one(db)
        .await?;
        if late {
            out.push(row(
                "backups_late".into(),
                Severity::Warn,
                "Backups have stopped",
                format!("Backups are on, but Brim has taken none in the last {} hours. Check that Brim is online and has its permissions.", hours * 2 + 1),
                None,
                vec![],
                Some(("backups", "Backups")),
            ));
        }
    }
    Ok(out)
}

/// A row's members (`<@id>`, or "member <id>" in older texts) become "a member": Viewers do not see
/// who (owner decision 2026-11-17). Others see the names, which the page fills in.
pub(crate) fn hide_members(rows: &mut [Value]) {
    fn ids(t: &str, open: &str, close: &str) -> String {
        let mut out = String::new();
        let mut rest = t;
        while let Some(i) = rest.find(open) {
            let after = &rest[i + open.len()..];
            let n = after.bytes().take_while(u8::is_ascii_digit).count();
            out.push_str(&rest[..i]);
            if n > 0 && after[n..].starts_with(close) {
                out.push_str("a member");
                rest = &after[n + close.len()..];
            } else {
                out.push_str(open);
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }
    fn hide(v: &mut Value) {
        match v {
            Value::String(t) => *t = ids(&ids(t, "<@", ">"), "member ", ""),
            Value::Array(a) => a.iter_mut().for_each(hide),
            Value::Object(o) => o.values_mut().for_each(hide),
            _ => {}
        }
    }
    rows.iter_mut().for_each(hide);
}

#[cfg(test)]
mod tests {
    use super::*;
    use brim_antinuke::security::{GuildSafety, Setup};

    const G: u64 = 1;

    fn live(roles: Value, channels: Value, setup: Setup) -> Live {
        Live {
            safety: GuildSafety {
                id: G,
                mfa: 1,
                verification: 2,
                content_filter: 2,
                notifications: 1,
            },
            setup,
            bot_pos: 5,
            image: brim_core::push::live::live_image(G as i64, &roles, &channels),
            roles,
            channels,
            guild: json!({"owner_id": "9"}),
        }
    }

    fn setup() -> Setup {
        Setup {
            quarantine_role: Some(2),
            log_fallback: true,
            unwhitelisted_staff: vec![],
            bot_roles: vec![8],
            mod_log: true,
            modules: vec![],
            main_roles: vec![3],
            mod_roles: vec![],
            trusted: vec![9, 7],
            log_channels: vec![30],
            bot: 7,
            verification_channel: None,
            quarantine_channel: None,
            enforce_quarantine: true,
            verification_roles: vec![],
            staff_roles: vec![4],
        }
    }

    fn roles(bot_perms: u64) -> Value {
        json!([
            {"id": "1", "name": "@everyone", "permissions": "1024", "position": 0},
            {"id": "2", "name": "Quarantine", "permissions": "0", "position": 1},
            {"id": "3", "name": "Member", "permissions": "0", "position": 2},
            {"id": "4", "name": "Mods", "permissions": "0", "position": 3},
            {"id": "6", "name": "Server Booster", "permissions": "0", "position": 1, "managed": true, "tags": {"premium_subscriber": null}},
            {"id": "8", "name": "Brim", "permissions": bot_perms.to_string(), "position": 5, "managed": true, "tags": {"bot_id": "7"}}
        ])
    }

    /// "Make it again" stands only when the Fix makes everything that was deleted: a ticket
    /// panel's own category is picked by hand.
    #[test]
    fn a_deleted_panel_category_has_no_fix() {
        let channels = json!([
            {"id": "40", "type": 4, "name": "Support", "position": 0, "permission_overwrites": []},
            {"id": "30", "type": 0, "name": "ticket-logs", "position": 1, "permission_overwrites": []}
        ]);
        let l = live(roles(8), channels, setup());
        let row = |category: &str, panel: &str| {
            let config = json!({"tickets": {"enabled": true, "category": category,
                "log_channel": "30", "panels": [{"id": "a", "category": panel}]}});
            gone(&config, &picks(&config), &l).remove(0)
        };
        assert!(row("40", "77")["fix"].is_null());
        assert!(row("76", "77")["fix"].is_null());
        assert_eq!(row("76", "40")["fix"]["setting"], GONE_AGAIN);
    }

    /// A menu whose channel is gone cannot be posted there again: the row leads to the page.
    #[tokio::test]
    async fn a_reaction_post_without_a_channel_offers_no_repost() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_964_000_000).await else {
            return;
        };
        sqlx::query("insert into reaction_posts (guild_id, name, message, menus, channel_id, message_id) values ($1, 'Colours', '{}', '[]', 555, 556)")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let channels = json!([{"id": "30", "type": 0, "name": "a", "position": 0, "permission_overwrites": []}]);
        let l = live(roles(8), channels, setup());
        let config =
            json!({"modules": {"reaction_roles": true}, "reaction_roles": {"enabled": true}});
        let rows = crate::reaction_roles::overview_rows(&st, g, &config, &l)
            .await
            .unwrap();
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
        let row = rows
            .iter()
            .find(|r| r["title"] == "A reaction role post is gone");
        let row = row.expect("a row");
        assert!(row["fix"].is_null(), "{row}");
        assert_eq!(row["page"], "reaction_roles");
    }

    /// Verification does not run while Server Joins is off, so no row speaks of it.
    #[tokio::test]
    async fn verification_in_an_off_module_has_no_rows() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_953_200_000).await else {
            return;
        };
        let mut l = live(roles(8), json!([]), setup());
        l.guild = json!({"features": ["MEMBER_VERIFICATION_GATE_ENABLED"]});
        for (module, shown) in [(true, true), (false, false)] {
            let config =
                json!({"modules": {"server_joins": module}, "verification": {"enabled": true}});
            let rows = crate::reaction_roles::overview_rows(&st, g, &config, &l)
                .await
                .unwrap();
            assert_eq!(
                rows.iter().any(|r| r["id"] == "rr_rules_screen"),
                shown,
                "{rows:?}"
            );
        }
    }

    /// One server with each problem: a log channel a role reads, deleted and
    /// wrong-kind picks, and Brim without Administrator shut out of the log channel.
    #[test]
    fn rows_from_the_image_name_each_problem() {
        let channels = json!([
            {"id": "20", "type": 0, "name": "boosters", "position": 0, "permission_overwrites": [
                {"id": "2", "type": 0, "allow": "0", "deny": "1024"},
                {"id": "6", "type": 0, "allow": "1024", "deny": "0"}]},
            {"id": "30", "type": 0, "name": "mod-logs", "position": 1, "permission_overwrites": [
                {"id": "1", "type": 0, "allow": "0", "deny": "1024"},
                {"id": "4", "type": 0, "allow": "1024", "deny": "0"},
                {"id": "3", "type": 0, "allow": "0", "deny": "1024"},
                {"id": "11", "type": 0, "allow": "1024", "deny": "0"},
                {"id": "9", "type": 1, "allow": "1024", "deny": "0"},
                {"id": "12", "type": 1, "allow": "1024", "deny": "0"}]},
            {"id": "40", "type": 4, "name": "Support", "position": 2, "permission_overwrites": []}
        ]);
        let l = live(roles(1 << 28), channels, setup());
        // Role 11 and member 12 read the log channel; Mods (staff) and the owner (9) may.
        let r = reach::log_readers(&l.image.channels[1], G, &[3], &[4, 8], &[9, 7]);
        assert_eq!(r.iter().map(|o| o.target).collect::<Vec<_>>(), vec![11, 12]);
        let config = json!({
            "logging": {"routes": {"mod_command": "30", "join_gate": "99"}, "ignored_channels": ["98"]},
            "tickets": {"enabled": true, "category": "30", "log_channel": "40"},
            "verification": {"enabled": false, "channel": "97"},
            "antinuke": {"enabled": true, "quarantine_role": "96"}
        });
        let p = picks(&config);
        // The off section, the ignored list and the quarantine role (its own row) are left out.
        assert!(p.iter().all(|x| x.0 != "verification" && x.3 != 98));
        assert!(p.iter().any(|x| x.3 == 96 && x.4));
        let g = gone(&config, &p, &l);
        let ids: Vec<&str> = g.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["setting_kind_tickets", "setting_gone_logging"]);
        assert_eq!(g[0]["severity"], "warn");
        assert_eq!(g[1]["severity"], "bad");
        let t = g[0]["detail"].as_str().unwrap();
        assert!(
            t.starts_with("Tickets: the ")
                && t.contains("is a channel, not a category")
                && t.contains("is a category, not a channel"),
            "{t}"
        );
        assert_eq!(g[0]["page"], "tickets");
        assert_eq!(g[0]["page_label"], "Open Tickets");
        assert!(g[1]["detail"].as_str().unwrap().contains("was deleted"));
        let b = bot_access(&p, &l);
        let ids: Vec<&str> = b.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["bot_missing_perms", "bot_shut_out"]);
        assert!(b[1]["detail"].as_str().unwrap().contains("#mod-logs"));
        assert!(!b[0]["steps"].as_array().unwrap().is_empty());
        // All parts work, but a lock leaves members what Brim cannot give back: a warning.
        let needs = reach::BOT_NEEDS.iter().fold(0, |p, n| p | n.0);
        let b = bot_access(&p, &live(roles(needs), json!([]), setup()));
        assert_eq!((b.len(), &b[0]["severity"]), (1, &json!("warn")), "{b:?}");
        let t = b[0]["detail"].as_str().unwrap();
        assert!(t.contains("Create Polls") && t.contains("in a lock"), "{t}");
        // Everything a lock can take is named by one of the two lists.
        let named = reach::LOCK_NEEDS.iter().fold(needs, |p, n| p | n.0);
        let takes = brim_automod::lockdown::SILENCE | brim_automod::lockdown::VOICE;
        assert_eq!(takes & !named, 0);
        assert!(bot_access(&p, &live(roles(named), json!([]), setup())).is_empty());
        // With Administrator Brim is never shut out.
        let admin = live(roles(1 << 3), l.channels.clone(), setup());
        assert!(bot_access(&p, &admin).is_empty());
    }

    /// Viewers see "a member" where a row names a member, in either form; roles stay.
    #[test]
    fn viewers_see_no_member_ids() {
        let mut r = vec![
            json!({"detail": "<@12> and member 34 read <@&5>; member list", "fix": {"does": "<@12>"}}),
        ];
        hide_members(&mut r);
        assert_eq!(
            r[0]["detail"],
            "a member and a member read <@&5>; member list"
        );
        assert_eq!(r[0]["fix"]["does"], "a member");
    }

    /// A ticket category with 50 channels has no room for a ticket.
    #[test]
    fn a_full_ticket_category_is_shown() {
        let mut list = vec![
            json!({"id": "40", "type": 4, "name": "Support", "position": 0, "permission_overwrites": []}),
        ];
        for i in 0..50 {
            list.push(json!({"id": (100 + i).to_string(), "type": 0, "name": "t", "parent_id": "40", "position": i, "permission_overwrites": []}));
        }
        let l = live(roles(1 << 3), json!(list), setup());
        let config = json!({"tickets": {"enabled": true, "category": "40"}});
        let g = gone(&config, &picks(&config), &l);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0]["id"], "ticket_category_full");
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. The rows a feature noted, a job
    /// that failed, late backups and a form role Brim may not give are read from the database.
    #[tokio::test]
    async fn noted_problems_and_given_roles_come_from_the_database() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_955_000_000 + std::process::id() as i64;
        let st = AppState {
            db: db.clone(),
            discord: crate::discord::Discord {
                http: reqwest::Client::new(),
                client_id: String::new(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api: String::new(),
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let clean = || async {
            for t in ["scheduled_jobs", "forms", "backups", "jobs_given_up"] {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "delete from {t} where guild_id = $1"
                )))
                .bind(g)
                .execute(&db)
                .await
                .unwrap();
            }
            sqlx::query("delete from guild_config where guild_id = $1")
                .bind(g)
                .execute(&db)
                .await
                .unwrap();
        };
        clean().await;
        let config = json!({"backups": {"enabled": true, "interval_hours": 3}});
        // Backups switched on 8 hours ago and none taken; one job failed once.
        sqlx::query("insert into guild_config (guild_id, version, config, created_at) values ($1, 1, '{}', now() - interval '9 hours'), ($1, 2, $2, now() - interval '8 hours')")
            .bind(g)
            .bind(&config)
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("insert into scheduled_jobs (guild_id, kind, run_at, attempts) values ($1, 'giveaway_end', now(), 2), ($1, 'unban', now(), 1)")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        let rows = noted(&st, g, &config).await.unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["jobs_failing", "backups_late"]);
        assert!(rows[0]["detail"]
            .as_str()
            .unwrap()
            .contains("the end of a giveaway"));
        assert_eq!(rows[0]["page"], "giveaways");
        assert!(!rows[0]["detail"].as_str().unwrap().contains("unban"));
        // Given-up work stays 7 days (B34); a timed unlock is not run again late.
        sqlx::query("insert into jobs_given_up (guild_id, kind, error) values ($1, 'giveaway_end', 'Missing Access'), ($1, 'unlock', 'x')")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        let rows = noted(&st, g, &config).await.unwrap();
        let up = rows.iter().find(|r| r["id"] == "jobs_given_up").unwrap();
        assert!(up["detail"].as_str().unwrap().contains("Missing Access"));
        assert_eq!(up["fix"]["setting"], JOBS_AGAIN);
        // A row from a Brim that kept "see logs": it says what to do, and names no job kind.
        sqlx::query("insert into jobs_given_up (guild_id, kind, error) values ($1, 'verify_grant_all', 'see logs')")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        let rows = noted(&st, g, &config).await.unwrap();
        let up = rows.iter().find(|r| r["id"] == "jobs_given_up").unwrap();
        let text = up["detail"].as_str().unwrap();
        assert!(!text.contains("see logs") && !text.contains('_'), "{text}");
        assert!(
            text.contains("Press Unlock on the dashboard's Lockdown page."),
            "{text}"
        );
        assert!(text.contains("press Run again"), "{text}");
        // Run again queues the work as it was, without the note that no post told of it.
        brim_core::job_words::gave_up(&db, g, "permit_sync", &json!({"after": "5"}), "x")
            .await
            .unwrap();
        let s = Sess {
            id: String::new(),
            user_id: 7,
            username: "x".into(),
            access_token: String::new(),
            stepped_up: false,
            step_up_guild: None,
            csrf: String::new(),
        };
        // A kind that was given up twice, with another one between, is named once.
        sqlx::query(
            "insert into jobs_given_up (guild_id, kind, error) values ($1, 'giveaway_end', 'x')",
        )
        .bind(g)
        .execute(&db)
        .await
        .unwrap();
        let _ = jobs_again(&st, &s, g, &config).await;
        let line: String = sqlx::query_scalar(
            "select text from dashboard_audit where guild_id = $1 order by id desc limit 1",
        )
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(line.matches("the end of a giveaway").count(), 1, "{line}");
        let queued: Value = sqlx::query_scalar(
            "select payload from scheduled_jobs where guild_id = $1 and kind = 'permit_sync'",
        )
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(queued, json!({"after": "5"}));
        // A backup an hour old: on time.
        sqlx::query("insert into backups (guild_id, image, created_at) values ($1, '{}', now() - interval '1 hour')")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        let rows = noted(&st, g, &config).await.unwrap();
        assert!(rows.iter().all(|r| r["id"] != "backups_late"));
        // An open form gives role 6, which Discord manages: Brim cannot give it.
        sqlx::query("insert into forms (guild_id, kind, name, body, created_by) values ($1, 'form', 'f', $2, 1)")
            .bind(g)
            .bind(json!({"roles_on_submit": ["6", "3"]}))
            .execute(&db)
            .await
            .unwrap();
        // Two more forms: role 8 is unfit too, and role 6 is given twice.
        for role in ["8", "6"] {
            sqlx::query("insert into forms (guild_id, kind, name, body, created_by) values ($1, 'form', $2, $3, 1)")
                .bind(g)
                .bind(role)
                .bind(json!({"roles_on_submit": [role]}))
                .execute(&db)
                .await
                .unwrap();
        }
        let l = live(roles(1 << 3), json!([]), setup());
        let rows = given(&st, g, &json!({}), &l).await.unwrap();
        assert_eq!(rows.len(), 1);
        let t = rows[0]["detail"].as_str().unwrap();
        assert_eq!(t.matches("Server Booster").count(), 1, "{t}");
        assert_eq!(rows[0]["id"], "given_role_forms");
        let t = rows[0]["detail"].as_str().unwrap();
        assert!(
            t.contains("Server Booster (Discord manages it") && !t.contains("Member"),
            "{t}"
        );
        clean().await;
    }
}
