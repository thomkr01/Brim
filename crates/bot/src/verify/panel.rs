//! The panel (the Verify button) in the verification channel: posted once for each channel,
//! whoever made the channel and however often the settings are saved.

use super::{verify_panel, CHANNEL_LOCK, START};
use crate::app::App;
use anyhow::Result;
use twilight_model::{
    channel::message::component::Component,
    id::{
        marker::{ChannelMarker, GuildMarker},
        Id,
    },
};

/// Posts the panel in the saved verification channel when Brim has not posted it there. Runs
/// after each save, so a channel the dashboard's setup made gets its panel, also when the bot was
/// down at the save.
pub(crate) async fn ensure(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    // The first join and a remake save and post under this lock: wait, then read what they did.
    let _one_at_a_time = CHANNEL_LOCK.lock().await;
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let Some(ch) = v.channel.filter(|_| v.enabled) else {
        return Ok(());
    };
    let noted: Option<Option<i64>> =
        sqlx::query_scalar("SELECT verify_panel FROM config_handled WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_optional(&app.pool)
            .await?;
    if noted.flatten() == Some(ch.get() as i64) {
        return Ok(());
    }
    // A deleted channel or one of another server has its own Overview row.
    let live = match app.http.channel(ch).await {
        Err(e) if crate::http_err::gone(&e) => return Ok(()),
        r => r?.model().await?,
    };
    if live.guild_id != Some(gid) {
        return Ok(());
    }
    // Posted by the command, or by a run that a stop cut off before the note.
    let recent = app.http.channel_messages(ch).limit(100).await?;
    let there = recent.models().await?.iter().any(|m| {
        m.author.id == app.me
            && m.components.iter().any(|c| match c {
                Component::ActionRow(r) => r.components.iter().any(
                    |b| matches!(b, Component::Button(b) if b.custom_id.as_deref() == Some(START)),
                ),
                _ => false,
            })
    });
    match there {
        true => note(app, gid, ch).await,
        false => post(app, gid, ch).await,
    }
}

/// Posts the panel in `ch` and notes that it has one.
pub(super) async fn post(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    let stored = crate::reply::stored_msg(app, gid, "verify.panel").await;
    let (embed, buttons) = verify_panel(&super::guild_name(app, gid).await, stored.as_ref());
    app.http
        .create_message(ch)
        .embeds(&[embed])
        .components(&[buttons])
        .await?;
    note(app, gid, ch).await
}

async fn note(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    sqlx::query(
        "INSERT INTO config_handled (guild_id, verify_panel) VALUES ($1, $2)
         ON CONFLICT (guild_id) DO UPDATE SET verify_panel = $2",
    )
    .bind(gid.get() as i64)
    .bind(ch.get() as i64)
    .execute(&app.pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::test_support::{Live, T};
    use serde_json::json;

    /// Setup makes #verification and saves it: the panel comes with the save, once, also when the
    /// save comes twice or the bot starts again, and the first join makes no second channel.
    #[tokio::test]
    async fn a_saved_channel_gets_its_panel_once() {
        let Some(t) = T::new(910).await else { return };
        let g = t.g(0).get();
        let cfg = json!({"verification": {"enabled": true, "mode": "Captcha",
            "target": "Everyone", "roles": ["503"], "channel": "700"}});
        t.server_config(0, t.owner(), cfg).await;
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.set(|m| {
            let mut l = Live::new(g, t.owner(), 8);
            l.channel(700, json!({"name": "verification"}));
            m.live.insert(g, l);
        });
        let posts = || t.calls("POST /channels/700/messages");
        // Two saves at once.
        let (a, b) = tokio::join!(super::ensure(&t.app, t.g(0)), super::ensure(&t.app, t.g(0)));
        a.unwrap();
        b.unwrap();
        assert_eq!(posts(), 1);
        crate::verify::on_join(
            &t.app,
            t.g(0),
            twilight_model::id::Id::new(9_001),
            false,
            false,
            None,
            None,
        )
        .await;
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(posts(), 1);
        assert_eq!(t.calls("POST /guilds/"), 0, "a second channel");
        // The note was lost with the bot: the message in the channel tells.
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        let (_, row) = brim_logging::embed::verify_panel("x", None);
        let mut msg = json!({"id": "5", "channel_id": "700", "content": "", "type": 0,
            "author": {"id": crate::test_support::ME.to_string(), "username": "b",
                "discriminator": "0", "avatar": null},
            "timestamp": "2026-01-01T00:00:00+00:00", "edited_timestamp": null, "tts": false,
            "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
            "embeds": [], "pinned": false});
        msg["components"] = json!([row]);
        t.set(|m| m.recent = vec![msg]);
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(posts(), 1, "posted beside the one that is there");
        // Another channel is picked: it gets one of its own.
        t.set(|m| {
            m.recent.clear();
            m.live
                .get_mut(&g)
                .unwrap()
                .channel(701, json!({"name": "verify"}));
        });
        t.exec(
            r#"INSERT INTO guild_config (guild_id, version, config)
               SELECT guild_id, 2, jsonb_set(config, '{verification,channel}', '"701"')
               FROM guild_config WHERE guild_id = $1"#,
        )
        .await;
        t.app.forget_cfg(g);
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(t.calls("POST /channels/701/messages"), 1);
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }
}
