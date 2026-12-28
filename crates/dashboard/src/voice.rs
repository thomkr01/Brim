//! Overview rows of Temporary voice channels and their Fix (it removes a bad pick; the settings
//! are on the Temporary channels page).

use crate::{auth::Sess, store, ApiError};
use axum::Json;
use brim_antinuke::{
    security::{Check, Fix, Severity},
    ChannelImg,
};
use brim_core::temp_voice::{VoiceCfg, CATEGORY_CAP};
use serde_json::Value;

/// A create channel or a picked category that was deleted, and a category with no room for more channels.
/// An empty channel list is a failed read, never a server without channels.
pub(crate) fn overview_check(config: &Value, chans: &[ChannelImg]) -> Vec<Check> {
    let cfg: VoiceCfg = serde_json::from_value(config["voice"].clone()).unwrap_or_default();
    if !cfg.enabled || chans.is_empty() {
        return vec![];
    }
    let live = |id: u64| chans.iter().find(|c| c.id == id);
    let mut rows = vec![];
    let gone = cfg
        .creators
        .iter()
        .filter_map(|c| c.channel)
        .any(|c| live(c.get()).is_none());
    if gone {
        rows.push(Check {
            id: "voice_create_gone".into(),
            severity: Severity::Warn,
            title: "A voice create channel was deleted",
            detail: "Members cannot join it to get a channel of their own. The Fix takes it off the list; pick another create channel on the Temporary channels page.".into(),
            fix: Some(fix()),
            steps: vec![],
        });
    }
    // A picked category that was deleted: the new channel names it, so Discord refuses each one.
    let no_category = cfg.creators.iter().any(|c| {
        c.channel.is_some_and(|x| live(x.get()).is_some())
            && c.category.is_some_and(|a| live(a.get()).is_none())
    });
    if no_category {
        rows.push(Check {
            id: "voice_category_gone".into(),
            severity: Severity::Warn,
            title: "A voice category was deleted",
            detail: "Members get no temporary channel there. The Fix takes the category off the list; pick another one on the Temporary channels page.".into(),
            fix: Some(fix()),
            steps: vec![],
        });
    }
    let full = |a: u64| chans.iter().filter(|x| x.parent == Some(a)).count() >= CATEGORY_CAP;
    // A picked category that is full: the Fix takes it off. The create channel's own category
    // full: only the owner can make room or pick another (B51).
    let picked = cfg
        .creators
        .iter()
        .any(|c| c.category.is_some_and(|a| full(a.get())));
    let parent = cfg.creators.iter().any(|c| {
        c.category.is_none()
            && c.channel
                .and_then(|x| live(x.get())?.parent)
                .is_some_and(full)
    });
    if picked || parent {
        rows.push(Check {
            id: "voice_category_full".into(),
            severity: Severity::Warn,
            title: "A voice category is full",
            detail: if picked {
                "Discord allows 50 channels in a category. Brim makes no new temporary channel there. The Fix takes the category off the list; pick another one on the Temporary channels page."
            } else {
                "Discord allows 50 channels in a category, and a create channel's category has no room. Brim makes no new temporary channel there. Move channels out of it, or pick another category for it on the Temporary channels page."
            }
            .into(),
            fix: picked.then(fix),
            steps: vec![],
        });
    }
    // On with no create channel left: members have nothing to join (B51).
    if !gone
        && !cfg
            .creators
            .iter()
            .any(|c| c.channel.is_some_and(|x| live(x.get()).is_some()))
    {
        rows.push(Check {
            id: "voice_no_create".into(),
            severity: Severity::Warn,
            title: "Temporary voice has no create channel",
            detail: "Temporary voice channels are on, but no create channel is set, so members cannot get a channel. Pick one on the Temporary channels page.".into(),
            fix: None,
            steps: vec![],
        });
    }
    rows
}

pub(crate) const FIX: &str = "voice_picks";

fn fix() -> Fix {
    Fix {
        label: "Remove the bad pick",
        role_id: None,
        channel_id: None,
        setting: Some(FIX),
        move_under_bot: false,
    }
}

/// The Fix: takes a create channel that is gone off the list, and a deleted or full category off its row.
/// It changes only the saved picks and gives Brim no right.
pub(crate) async fn remove_bad_picks(
    st: &crate::AppState,
    s: &Sess,
    guild: i64,
    version: i32,
    config: &Value,
    chans: &[ChannelImg],
) -> Result<Json<Value>, ApiError> {
    if chans.is_empty() {
        return Err(ApiError::BadRequest(
            "Brim could not read the server's channels. Try again.".into(),
        ));
    }
    let mut config = config.clone();
    let id = |v: &Value| v.as_str().and_then(|x| x.parse::<u64>().ok());
    let live = |id: u64| chans.iter().any(|c| c.id == id);
    let full = |id: u64| chans.iter().filter(|c| c.parent == Some(id)).count() >= CATEGORY_CAP;
    let list = config["voice"]["creators"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let kept: Vec<Value> = list
        .into_iter()
        .filter(|c| id(&c["channel"]).is_none_or(live))
        .map(|mut c| {
            if id(&c["category"]).is_some_and(|k| !live(k) || full(k)) {
                c["category"] = Value::Null;
            }
            c
        })
        .collect();
    // Nothing to take off: no new version (B51).
    if config["voice"]["creators"] == Value::Array(kept.clone()) {
        return Ok(Json(serde_json::json!({"ok": true})));
    }
    config["voice"]["creators"] = Value::Array(kept);
    let mut tx = st.db.begin().await?;
    let version = store::commit(&mut tx, guild, version, &config, s.user_id).await?;
    tx.commit().await?;
    crate::api::log_by(
        st,
        s,
        guild,
        &config,
        Some(version),
        "removed bad voice channel picks from the security score",
    )
    .await;
    Ok(Json(serde_json::json!({"version": version})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ch(id: u64, kind: u8, parent: Option<u64>) -> ChannelImg {
        ChannelImg {
            more: Default::default(),
            id,
            name: "x".into(),
            kind,
            parent,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        }
    }

    #[test]
    fn rows_name_a_gone_create_channel_and_a_full_category() {
        let on = json!({"voice": {"enabled": true, "creators": [{"channel": "5"}]}});
        let mut chans = vec![ch(1, 4, None), ch(5, 2, Some(1))];
        assert!(overview_check(&on, &chans).is_empty());
        assert!(overview_check(&json!({"voice": {"enabled": false}}), &chans).is_empty());
        assert_eq!(overview_check(&on, &chans[..1])[0].id, "voice_create_gone");
        assert!(overview_check(&on, &[]).is_empty());
        chans.extend((10..10 + CATEGORY_CAP as u64).map(|i| ch(i, 2, Some(1))));
        let r = overview_check(&on, &chans);
        assert_eq!(r[0].id, "voice_category_full");
        // The create channel's own category is full: no Fix, the owner makes room.
        assert!(r[0].fix.is_none());
        let picked =
            json!({"voice": {"enabled": true, "creators": [{"channel": "5", "category": "1"}]}});
        assert!(overview_check(&picked, &chans)[0].fix.is_some());
        // A picked category that was deleted: Discord refuses each new channel.
        let gone =
            json!({"voice": {"enabled": true, "creators": [{"channel": "5", "category": "9"}]}});
        let r = overview_check(&gone, &chans[..2]);
        assert_eq!(r[0].id, "voice_category_gone");
        assert!(r[0].fix.is_some());
        let none = json!({"voice": {"enabled": true, "creators": []}});
        assert_eq!(overview_check(&none, &chans)[0].id, "voice_no_create");
    }
}
