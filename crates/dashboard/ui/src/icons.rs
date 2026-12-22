//! Inline SVG icons from `assets/icons`, the same set the bot uses as custom emojis.
use leptos::prelude::*;

macro_rules! icons {
    ($($n:literal),*) => {
        fn svg(name: &str) -> &'static str {
            match name {
                $($n => include_str!(concat!("../../../../assets/icons/", $n, ".svg")),)*
                _ => "",
            }
        }
    };
}
icons!(
    "bot",
    "goodbye",
    "role_add",
    "welcome",
    "dashboard",
    "image",
    "calendar",
    "clock",
    "crab",
    "reason",
    "quarantine_role",
    "toggle_on",
    "toggle_off",
    "pin",
    "mail",
    "send",
    "copy",
    "eye",
    "success",
    "error",
    "warning",
    "right_sort",
    "bell",
    "menu",
    "arrow_up",
    "arrow_down",
    "edit",
    "link",
    "page_prev",
    "page_next",
    "checkbox_off",
    "modmail",
    "info",
    "setup_wizard",
    "sparkle",
    "fingerprint",
    "logs",
    "brim",
    "tray",
    "channel_text",
    "lock",
    "lockdown",
    "page",
    "ban",
    "globe",
    "sliders",
    "discord",
    "tag",
    "shield",
    "hand",
    "member_join",
    "glasses",
    "join_gate",
    "join_raid",
    "ban_list",
    "rocket",
    "qr_code",
    "moderator",
    "case",
    "analytics",
    "note",
    "report",
    "ticket",
    "target",
    "settings",
    "restore",
    "revert",
    "refresh",
    "history",
    "palette",
    "rescue_key",
    "chevron_right",
    "chat_shield",
    "announcement",
    "age_18",
    "word_censor",
    "backup",
    "trash",
    "back",
    "channel_voice",
    "category",
    "channel_stage",
    "forum",
    "server",
    "verification",
    "nsfw_filter",
    "webhook",
    "autorole",
    "approve",
    "deny",
    "docs",
    "eye_off",
    "giveaway_enter",
    "invite",
    "kick",
    "unlock",
    "role",
    "dropdown",
    "suspicious_account",
    "support",
    "appeal",
    "question",
    "message",
    "emoji",
    "code",
    "select",
    "notifications_feed",
    "video_new",
    "trophy",
    "congrats_1",
    "congrats_2",
    "congrats_3",
    "congrats_4",
    "congrats_5",
    "congrats_6",
    "congrats_7",
    "congrats_8",
    "confetti",
    "user_id",
    "star",
    "star_four",
    "star_four_hollow",
    "members",
    "owner",
    "more",
    "close",
    "alarm",
    "anti_spam",
    "anti_nuke",
    "arrow_left"
);

/// A `{e:name}` tag as an inline icon, for previews of text a server owner wrote.
// shortcut: only the icons listed above preview; others show as the tag. Add a name when a default uses it.
pub fn tag_html(name: &str) -> Option<String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let svg = svg(name);
    if svg.is_empty() {
        return None;
    }
    let n = N.fetch_add(1, Ordering::Relaxed);
    // The file ends with a newline; in a preview line (white-space: pre-wrap) it would break the line.
    let svg = svg
        .trim_end()
        .replace(&format!("\"{name}-"), &format!("\"t{name}{n}-"))
        .replace(&format!("#{name}-"), &format!("#t{name}{n}-"));
    Some(format!(
        "<span class=\"i emo\" aria-hidden=\"true\">{svg}</span>"
    ))
}

/// Text with each `{e:name}` tag that has an icon drawn as one. The letters of the CONGRATS word
/// (`congrats_1` to `congrats_8`) form one group that never breaks inside, so a narrow preview
/// breaks only at the spaces around it. The confetti around the word carry the class `conf` (the
/// first also holds the space after it) so a narrow preview can drop them: see `.conf` in style.css.
pub fn fill_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    let mut word = false;
    while let Some(at) = rest.find("{e:") {
        if at > 0 && std::mem::take(&mut word) {
            out.push_str("</span>");
        }
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find('}').map_or(rest.len(), |i| i + 1);
        let tag = &rest[..end];
        let name = tag.strip_prefix("{e:").and_then(|t| t.strip_suffix('}'));
        match name.and_then(tag_html) {
            Some(h) => {
                let letter = name.is_some_and(|n| n.starts_with("congrats_"));
                let confetti = name == Some("confetti");
                let after_word = word;
                if letter != word {
                    out.push_str(if letter { "<span class=\"emoword\">" } else { "</span>" });
                    word = letter;
                }
                if confetti && rest[end..].starts_with(" {e:congrats_1}") {
                    out.push_str(&format!("<span class=\"conf lead\">{h} </span>"));
                    rest = &rest[end + 1..];
                    continue;
                } else if confetti && after_word {
                    out.push_str(&format!("<span class=\"conf\">{h}</span>"))
                } else {
                    out.push_str(&h)
                }
            }
            None => out.push_str(tag),
        }
        rest = &rest[end..];
    }
    if word {
        out.push_str("</span>");
    }
    out.push_str(rest);
    out
}

/// Every copy gets its own gradient and mask ids: with shared ids every copy paints with the
/// first one's, which draws nothing once that one is hidden (closed nav group, hidden tab).
pub fn icon(name: &'static str) -> AnyView {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let svg = svg(name)
        .replace(&format!("\"{name}-"), &format!("\"{name}{n}-"))
        .replace(&format!("#{name}-"), &format!("#{name}{n}-"));
    view! { <span class="i" aria-hidden="true" inner_html=svg></span> }.into_any()
}

/// Discord's own logo, unchanged, for a link that leads into Discord. It takes the text colour
/// (`currentColor`), so CSS sets it to Discord blue or white.
pub fn discord_logo() -> AnyView {
    view! { <span class="i" aria-hidden="true" inner_html=DISCORD_LOGO></span> }.into_any()
}

const DISCORD_LOGO: &str = r#"<svg viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg"><path fill="currentColor" d="M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z"/></svg>"#;

#[cfg(test)]
mod tests {
    /// Every Brim emoji a default message or button uses, and that has a picture file, previews as an icon.
    #[test]
    fn every_emoji_the_bot_uses_has_a_preview_icon() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");
        let mut lost = std::collections::BTreeSet::new();
        for f in ["crates/logging/src/botmsg.rs", "crates/core/src/temp_voice.rs", "crates/core/src/forms/discord.rs", "crates/core/src/giveaways.rs"] {
            let text = std::fs::read_to_string(format!("{dir}/{f}")).unwrap();
            for part in text.split("{e:").skip(1) {
                let Some(name) = part.split('}').next().filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')) else { continue };
                if std::path::Path::new(&format!("{dir}/assets/icons/{name}.svg")).exists() && super::svg(name).is_empty() {
                    lost.insert(name.to_string());
                }
            }
        }
        assert!(lost.is_empty(), "add to the icon list in icons.rs: {lost:?}");
    }

    /// The CONGRATS letters sit in one group, so a narrow preview cannot break the word.
    #[test]
    fn the_congrats_letters_form_one_group() {
        let tags: String = (1..=8).map(|i| format!("{{e:congrats_{i}}}")).collect();
        let h = super::fill_tags(&format!("{{e:confetti}} {tags}{{e:confetti}}"));
        assert_eq!(h.matches("<span class=\"emoword\">").count(), 1, "{h}");
        assert!(h.contains("<span class=\"conf lead\">") && h.contains("<span class=\"conf\">"), "{h}");
        assert!(h.starts_with("<span class=\"conf lead\">") && !h.contains("</span> <span"), "{h}");
    }
}
