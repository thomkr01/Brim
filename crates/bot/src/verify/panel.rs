//! The panel (the Verify button) in the verification channel: posted once for each channel,
//! whoever made the channel and however often the settings are saved.

use super::{verify_panel, CHANNEL_LOCK, START};
use crate::app::App;
use anyhow::Result;
use twilight_model::{
    channel::{message::component::Component, Channel},
    id::{
        marker::{ChannelMarker, GuildMarker},
        Id,
    },
};

/// Posts the panel in the saved verification channel when Brim has not posted it there. Runs
/// after each save, so a channel the dashboard's setup made gets its panel, also when the bot was
/// down at the save.
pub(crate) async fn ensure(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let Some(live) = posted(app, gid).await? else {
        return Ok(());
    };
    // Setup saves the channel after it is made. Until then it counts as any other new channel, so
    // the full quarantine deny may be on it, and members in quarantine would not see the panel.
    // Not under the lock: the check may need it.
    crate::setup::enforce_quarantine(app, &live, false).await
}

/// [`ensure`] without the quarantine role: the live channel when it was looked at.
async fn posted(app: &App, gid: Id<GuildMarker>) -> Result<Option<Channel>> {
    // The first join and a remake save and post under this lock: wait, then read what they did.
    let _one_at_a_time = CHANNEL_LOCK.lock().await;
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let Some(ch) = v.channel.filter(|_| v.enabled) else {
        return Ok(None);
    };
    let noted: Option<Option<i64>> =
        sqlx::query_scalar("SELECT verify_panel FROM config_handled WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_optional(&app.pool)
            .await?;
    if noted.flatten() == Some(ch.get() as i64) {
        return Ok(None);
    }
    // A deleted channel or one of another server has its own Overview row.
    let live = match app.http.channel(ch).await {
        Err(e) if crate::http_err::gone(&e) => return Ok(None),
        r => r?.model().await?,
    };
    if live.guild_id != Some(gid) {
        return Ok(None);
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
        true => note(app, gid, ch).await?,
        false => post(app, gid, ch).await?,
    }
    Ok(Some(live))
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
            "target": "Everyone", "roles": ["503"], "channel": "700"},
            "antinuke": {"quarantine_role": "600"}});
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
        // Another channel is picked: it gets one of its own. While it was not saved it got the
        // full quarantine deny, as any new channel: now it is one that quarantined members see.
        let full = json!([{"id": "600", "type": 0, "allow": "0",
            "deny": brim_antinuke::QUARANTINE_DENY.to_string()}]);
        t.set(|m| {
            m.recent.clear();
            m.live.get_mut(&g).unwrap().channel(
                701,
                json!({"name": "verify", "permission_overwrites": full}),
            );
        });
        t.exec(
            r#"INSERT INTO guild_config (guild_id, version, config)
               SELECT guild_id, 2, jsonb_set(config, '{verification,channel}', '"701"')
               FROM guild_config WHERE guild_id = $1"#,
        )
        .await;
        t.app.forget_cfg(g);
        super::ensure(&t.app, t.g(0)).await.unwrap();
        let quarantine = || {
            let live = t.mock.lock().unwrap().live[&g].clone();
            let ows = live.named("verify").unwrap()["permission_overwrites"].clone();
            let o = ows.as_array().unwrap()[0].clone();
            let bits = |k: &str| o[k].as_str().unwrap().parse::<u64>().unwrap();
            brim_antinuke::verification_shape(bits("allow"), bits("deny"))
        };
        assert_eq!(t.calls("POST /channels/701/messages"), 1);
        assert!(quarantine(), "hidden from members in quarantine");
        // Someone deleted the message. The channel is noted as done, so setup asks for a new look.
        let said = || brim_core::setup_run::panel_in(&t.app.pool, g as i64);
        assert_eq!(said().await.unwrap(), Some(701));
        brim_core::setup_run::check_panel(&t.app.pool, g as i64)
            .await
            .unwrap();
        assert_eq!(said().await.unwrap(), None);
        assert_eq!(t.take(crate::app::FOLLOW_JOB).await.len(), 1);
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(t.calls("POST /channels/701/messages"), 2);
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }

    /// Verification is on without a channel, a setup run makes one, and a member joins: the bot
    /// makes no second one while the run holds the lock, and then uses the one the run saved, also
    /// before it heard of the save.
    #[tokio::test]
    async fn a_join_during_a_setup_makes_no_second_channel() {
        let Some(t) = T::new(912).await else { return };
        let g = t.g(0).get();
        let cfg = json!({"verification": {"enabled": true, "mode": "Captcha",
            "target": "Everyone", "roles": ["503"]}});
        t.server_config(0, t.owner(), cfg).await;
        t.set(|m| {
            let mut l = Live::new(g, t.owner(), 8);
            l.channel(700, json!({"name": "verification"}));
            m.live.insert(g, l);
        });
        let made = || t.calls(&format!("POST /guilds/{g}/channels"));
        let join = |u| {
            crate::verify::on_join(
                &t.app,
                t.g(0),
                twilight_model::id::Id::new(u),
                false,
                false,
                None,
                None,
            )
        };
        // The bot has read the settings without a channel.
        assert!(t.app.cfg(g).await.unwrap().verification.channel.is_none());
        let mut run = t.app.pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(brim_core::setup_run::verification_lock(g))
            .execute(&mut *run)
            .await
            .unwrap();
        join(9_001).await;
        assert_eq!(made(), 0, "made beside the one of the run");
        t.exec(
            r#"INSERT INTO guild_config (guild_id, version, config)
               SELECT guild_id, 2, jsonb_set(config, '{verification,channel}', '"700"')
               FROM guild_config WHERE guild_id = $1"#,
        )
        .await;
        run.commit().await.unwrap();
        join(9_002).await;
        assert_eq!(made(), 0, "the saved one was not seen");
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }

    /// A deleted verification channel is made again with what stood on it, and with Brim's own
    /// entry: @everyone may not write there, so without it Brim could not post the panel.
    #[tokio::test]
    async fn a_remade_channel_lets_brim_post() {
        let Some(t) = T::new(913).await else { return };
        let g = t.g(0).get();
        let cfg = json!({"verification": {"enabled": true, "mode": "Captcha",
            "target": "Everyone", "roles": ["503"], "channel": "700"},
            "antinuke": {"quarantine_role": "600"}});
        t.server_config(0, t.owner(), cfg).await;
        t.set(|m| {
            m.live.insert(g, Live::new(g, t.owner(), 8));
        });
        let old = serde_json::from_value(json!({"id": "700", "type": 0,
            "guild_id": g.to_string(), "name": "verify-here", "position": 3,
            "permission_overwrites": [
                {"id": g.to_string(), "type": 0, "allow": "66560", "deny": "2048"},
                {"id": "600", "type": 0, "allow": "0", "deny": "1024"}]}))
        .unwrap();
        crate::verify::deleted::on_channel_delete(&t.app, &old)
            .await
            .unwrap();
        let live = t.mock.lock().unwrap().live[&g].clone();
        let new = live.named("verify-here").expect("not made again");
        let ows = new["permission_overwrites"].as_array().unwrap().clone();
        let at = |id: u64| {
            let mut all = ows.iter().filter(|o| o["id"] == json!(id.to_string()));
            let o = all.next().unwrap_or_else(|| panic!("no entry for {id}"));
            assert!(all.next().is_none(), "two entries for {id}");
            let bits = |k: &str| o[k].as_str().unwrap().parse::<u64>().unwrap();
            (bits("allow"), bits("deny"))
        };
        let send = 1 << 11;
        assert_eq!(at(crate::test_support::ME).0 & send, send);
        assert_eq!(at(g), (66560, 2048));
        let (allow, deny) = at(600);
        assert!(brim_antinuke::verification_shape(allow, deny));
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }
}
