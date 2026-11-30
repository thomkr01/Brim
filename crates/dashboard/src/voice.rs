//! Overview rows of Temporary voice channels. They only name the problem; the settings are on
//! the Voice page.

use brim_antinuke::{
    security::{Check, Severity},
    ChannelImg,
};
use brim_core::temp_voice::{VoiceCfg, CATEGORY_CAP};
use serde_json::Value;

/// A create channel that was deleted, and a category with no room for more channels.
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
            detail: "Members cannot join it to get a channel of their own. Pick another create channel on the Voice page.".into(),
            fix: None,
            steps: vec![],
        });
    }
    let full = cfg.creators.iter().any(|c| {
        let at = c
            .category
            .map(|x| x.get())
            .or_else(|| live(c.channel?.get())?.parent);
        at.is_some_and(|a| chans.iter().filter(|x| x.parent == Some(a)).count() >= CATEGORY_CAP)
    });
    if full {
        rows.push(Check {
            id: "voice_category_full".into(),
            severity: Severity::Warn,
            title: "A voice category is full",
            detail: "Discord allows 50 channels in a category. Brim makes no new temporary channel there. Pick another category on the Voice page.".into(),
            fix: None,
            steps: vec![],
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ch(id: u64, kind: u8, parent: Option<u64>) -> ChannelImg {
        ChannelImg {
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
        assert_eq!(overview_check(&on, &chans)[0].id, "voice_category_full");
    }
}
