//! "Show info" buttons of saved messages (`info:<kind>`): the press answers with one of a few
//! read-only info texts, privately. The texts are those of the commands (About, Server info,
//! Commands, Ping), plus the presser's own info, the server's protection numbers and a banner
//! picture of them. Never the security score, another member's data, whitelists or permits of
//! others. Page buttons on the answer are the commands' own (`settings::page_row`), bound to the
//! member who pressed.
use anyhow::Result;
use brim_core::{msgaction, msgvars, permits::Level, stats};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use twilight_model::{
    application::interaction::Interaction,
    channel::message::{Component, Embed},
};

use crate::{
    app::{now_secs, App},
    reply, settings,
};

/// What a press answers: text, embeds, page buttons and a picture. Everything is private.
#[derive(Default)]
pub struct Out {
    pub content: String,
    pub embeds: Vec<Embed>,
    pub rows: Vec<Component>,
    pub picture: Option<Arc<Vec<u8>>>,
}

/// A refusal is the key of a short reply entry.
pub type Run = Result<std::result::Result<Out, &'static str>>;

/// A banner is drawn again at most this often per server and period.
const FRESH: Duration = Duration::from_secs(600);

type Drawn = HashMap<(u64, String), (Instant, Arc<Vec<u8>>)>;
static BANNERS: LazyLock<Mutex<Drawn>> = LazyLock::new(Default::default);

fn embed_out(e: Embed, rows: Vec<Component>) -> Out {
    Out {
        embeds: vec![e],
        rows,
        ..Default::default()
    }
}

/// The answer of the `info:<kind>` button for the member who pressed it.
pub async fn run(app: &App, i: &Interaction, kind: &str) -> Run {
    let (Some(gid), Some(user)) = (i.guild_id, i.author_id()) else {
        return Ok(Err("reply.menu.button_unused"));
    };
    let Some((_, name)) = msgaction::INFO.iter().find(|k| k.0 == kind) else {
        return Ok(Err("reply.menu.button_unused"));
    };
    let cfg = app.cfg(gid.get()).await?;
    if !cfg.misc.info_kinds.iter().any(|k| k == name) {
        return Ok(Err("reply.menu.info_off"));
    }
    let days = msgaction::info_days(&cfg.misc.info_period);
    let from_command = |(text, e, rows): (String, Option<Embed>, Vec<Component>)| Out {
        content: text,
        embeds: e.into_iter().collect(),
        rows,
        ..Default::default()
    };
    let out = match kind {
        "about" | "ping" => from_command(
            crate::general::answer(app, gid, user, &Level::None, None, true, kind, &[kind]).await?,
        ),
        "commands" => {
            let owner = app.guild_info(gid).await?.owner;
            let level = app.level(gid, owner, user).await?;
            from_command(
                crate::general::answer(
                    app,
                    gid,
                    user,
                    &level,
                    None,
                    true,
                    "commands",
                    &["commands"],
                )
                .await?,
            )
        }
        "server" => {
            let (e, pages) = crate::info::server_page(app, gid, 0).await?;
            embed_out(e, vec![settings::page_row(user.get(), "ginfo", 0, pages)])
        }
        "me" => embed_out(mine(app, i, gid, user).await?, vec![]),
        "numbers" => {
            let [raids, spam, links, verified] =
                stats::protection(&app.pool, gid.get() as i64, days).await?;
            let vars = [
                ("raids", number(raids)),
                ("spam", number(spam)),
                ("links", number(links)),
                ("verified", number(verified)),
                ("period", period_text(days)),
            ];
            embed_out(
                reply::answer(app, gid, "reply.info.numbers", &vars).await,
                vec![],
            )
        }
        _ => Out {
            picture: Some(banner(app, gid.get(), days).await?),
            ..Default::default()
        },
    };
    Ok(Ok(out))
}

use brim_automod::banner::grouped as number;

fn period_text(days: Option<i32>) -> String {
    match days {
        Some(d) => format!("the last {d} days"),
        None => "all time".into(),
    }
}

/// The presser's own info, from the interaction and their own rows only: the account, the roles,
/// warn points, active strikes, the Brim permit and the reason of the last case. Nothing of any
/// other member, no whitelist, no heat.
async fn mine(
    app: &App,
    i: &Interaction,
    gid: twilight_model::id::Id<twilight_model::id::marker::GuildMarker>,
    user: twilight_model::id::Id<twilight_model::id::marker::UserMarker>,
) -> Result<Embed> {
    let cfg = app.cfg(gid.get()).await?;
    let (g, u) = (gid.get() as i64, user.get() as i64);
    let points = brim_core::cases::warn_points(&app.pool, g, u).await?;
    let st = brim_automod::store::load_strikes(&app.pool, gid.get(), user.get()).await?;
    let strikes = brim_automod::strike::active(&st, &cfg.automod.strike, now_secs() * 1000);
    let owner = app.guild_info(gid).await?.owner;
    let level = crate::info::level_name(&app.level(gid, owner, user).await?);
    let last: Option<String> = sqlx::query_scalar(
        "SELECT reason FROM cases WHERE guild_id = $1 AND user_id = $2
           AND kind IN ('warn', 'timeout', 'kick', 'ban') AND reason IS NOT NULL
         ORDER BY case_no DESC LIMIT 1",
    )
    .bind(g)
    .bind(u)
    .fetch_optional(&app.pool)
    .await?;
    let last = last
        .map(|r| r.chars().take(200).collect::<String>())
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "None".into());
    let member = i.member.as_ref();
    let roles: Vec<String> = member
        .map(|m| m.roles.iter().map(|r| format!("<@&{r}>")).collect())
        .unwrap_or_default();
    let mut vars = vec![
        (
            "member.created_at",
            format!("<t:{}:R>", msgvars::snowflake_secs(user.get())),
        ),
        (
            "member.roles",
            if roles.is_empty() {
                "None".into()
            } else {
                roles.join(", ")
            },
        ),
        ("warn_points", format!("`{points}`")),
        ("strikes", format!("`{strikes}`")),
        ("permits", level),
        ("last_case", last),
    ];
    if let Some(j) = member.and_then(|m| m.joined_at) {
        vars.push(("member.joined_at", format!("<t:{}:R>", j.as_secs())));
    }
    Ok(reply::answer(app, gid, "reply.info.mine", &vars).await)
}

/// One draw at a time for each server, so a slow draw never holds another server's press.
static DRAWING: LazyLock<brim_core::keyed::Keyed<u64>> = LazyLock::new(Default::default);

async fn drawn(key: &(u64, String)) -> Option<Arc<Vec<u8>>> {
    let mut all = BANNERS.lock().await;
    all.retain(|_, (at, _)| at.elapsed() < FRESH);
    all.get(key).map(|(_, png)| png.clone())
}

/// The banner picture of the server's numbers, kept in memory for 10 minutes so many presses
/// draw it once. One lock per server around the draw: the first press draws, the others of that
/// server wait and use it.
async fn banner(app: &App, guild: u64, days: Option<i32>) -> Result<Arc<Vec<u8>>> {
    let key = (guild, period_text(days));
    if let Some(png) = drawn(&key).await {
        return Ok(png);
    }
    let gate = DRAWING.of(guild);
    let _one = gate.lock().await;
    if let Some(png) = drawn(&key).await {
        return Ok(png);
    }
    let [raids, spam, links, verified] = stats::protection(&app.pool, guild as i64, days).await?;
    let items = vec![
        (number(raids), "raid accounts stopped".to_string()),
        (number(spam), "spam messages removed".to_string()),
        (number(links), "links blocked".to_string()),
        (number(verified), "members verified".to_string()),
    ];
    let title = format!("Protected: {}", period_text(days));
    let png = tokio::task::spawn_blocking(move || brim_automod::banner::draw(&title, &items))
        .await?
        .ok_or_else(|| anyhow::anyhow!("the banner picture could not be drawn"))?;
    let png = Arc::new(png);
    let mut all = BANNERS.lock().await;
    // At most one picture per server that uses the button, and never a long list.
    if all.len() >= 256 {
        all.clear();
    }
    all.insert(key, (Instant::now(), png.clone()));
    Ok(png)
}
