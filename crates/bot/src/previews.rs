//! The sample messages the dashboard shows in its previews. The bot builds them at startup with
//! the same functions it sends them with and saves them for the dashboard, so a preview always
//! matches what this bot version sends, custom emojis included.
use anyhow::Result;
use base64::Engine as _;
use brim_automod::{
    join::{Action, RaidCfg},
    strike::{strike, StrikeCfg, StrikeState},
};
use brim_logging::{embed::verify_panel, Log};
use serde_json::{json, Value};
use sqlx::PgPool;
use twilight_model::{
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::Id,
};

use crate::antinuke::Applied;
use crate::panic::{self, Backup};
use crate::{antinuke, automod, commands, joingate, prefix::Flags, reply, tickets, verify};
use brim_core::sections::FilterAction;

const MEMBER: u64 = 1001;
const YOU: u64 = 1002;
const ROGUE: u64 = 1003;
const GENERAL: u64 = 2001;
const SERVER: &str = "Your Server";

/// A log as `send_log` sends it.
fn log(l: Log) -> Value {
    json!({"embeds": [l.time().build()]})
}

fn interaction(r: InteractionResponse) -> Value {
    serde_json::to_value(r.data).unwrap()
}

fn embed(e: twilight_model::channel::message::Embed) -> Value {
    json!({"embeds": [e]})
}

/// A ticket in both places: the member's DMs and the staff channel. `{prefix}` and `{text}` are
/// filled in by the dashboard from the settings.
fn tickets() -> Vec<(&'static str, Value)> {
    let user = |id: u64, name: &str| -> twilight_model::user::User {
        serde_json::from_value(
            json!({"id": id.to_string(), "username": name, "discriminator": "0", "avatar": null}),
        )
        .unwrap()
    };
    let (member, staff) = (user(MEMBER, "Mika"), user(YOU, "Sam"));
    let s = tickets::Server {
        id: Id::new(1),
        name: SERVER.into(),
        icon: None,
        own: vec![],
    };
    let (confirm, row) = tickets::confirm(&s, &member, Id::new(1));
    let ask = "Hi, someone in the server keeps sending me scam links.";
    let (sent, got) = tickets::from_member(&s, &member, ask);
    let answer = "Thanks, we are looking into it.";
    let (dm, copy) = tickets::from_staff(&s, &staff, &member, answer, false);
    let (dm_anon, copy_anon) = tickets::from_staff(&s, &staff, &member, answer, true);
    let intro = |cmd| embed(tickets::intro("{prefix}", cmd, &member, &[], false));
    let reason = "Solved, thanks for the report.";
    let notice = |closing| {
        let (_, e) = tickets::notice(&s, closing, "{text}", &member, "").expect("it has a text");
        json!({ "embeds": e })
    };
    vec![
        (
            "ticket_confirm",
            json!({"embeds": confirm.build().1, "components": [row]}),
        ),
        ("ticket_sent", json!({"embeds": sent.build().1})),
        ("ticket_received", embed(got.build())),
        ("ticket_reply", json!({"embeds": dm.build().1})),
        ("ticket_reply_anon", json!({"embeds": dm_anon.build().1})),
        ("ticket_reply_copy", embed(copy.build())),
        ("ticket_reply_copy_anon", embed(copy_anon.build())),
        ("ticket_intro", intro(false)),
        ("ticket_intro_cmd", intro(true)),
        ("ticket_greeting", notice(false)),
        ("ticket_closing", notice(true)),
        (
            "ticket_closed",
            json!({"embeds": tickets::closed(&s, &member, reason, Some(&staff)).build().1}),
        ),
        (
            "ticket_closed_anon",
            json!({"embeds": tickets::closed(&s, &member, reason, None).build().1}),
        ),
    ]
}

/// A finished action on [`MEMBER`] with its DM delivered.
fn applied(kind: &str, compact: bool) -> reply::Applied {
    reply::Applied {
        target: Some(MEMBER),
        case: Some(4151),
        text: reply::case_text(compact, (4151, kind, MEMBER), Some("toxic"), YOU),
        dm: reply::DmOutcome::Sent,
        posted: false,
    }
}

/// Result embeds for each punishment, once with every target done and once with one refused.
fn results() -> Vec<(String, Value)> {
    let hour = Some(3600);
    let cases: [(&str, &str, Flags, Option<i64>); 7] = [
        ("warn", "warn", Flags::default(), None),
        ("timeout", "timeout", Flags::default(), hour),
        ("kick", "kick", Flags::default(), None),
        ("ban", "ban", Flags::default(), None),
        ("softban", "softban", Flags::default(), None),
        ("tempban", "ban", Flags::default(), Some(7 * 86_400)),
        ("quarantine", "quarantine", Flags::default(), None),
    ];
    let mut out = vec![];
    for (key, kind, flags, dur) in cases {
        let ok = [applied(kind, false)];
        let refused = reply::Applied {
            target: Some(ROGUE),
            text: format!("Cannot {kind} <@{ROGUE}>: they are immune"),
            ..Default::default()
        };
        let one_failed = [applied(kind, false), refused];
        let embeds = |done: &[reply::Applied]| json!({"embeds": reply::result_embeds(kind, done, (flags, dur), Some("toxic"), YOU)});
        out.push((format!("{key}_result_all"), embeds(&ok)));
        out.push((format!("{key}_result_failed"), embeds(&one_failed)));
    }
    out
}

/// The DM a member gets for each punishment and each removal.
fn dms() -> Vec<(String, Value)> {
    let kinds = [
        ("warn", None),
        ("timeout", Some(3600)),
        ("quarantine", None),
        ("kick", None),
        ("ban", None),
        ("softban", None),
        ("tempban", Some(7 * 86_400)),
        ("unquarantine", None),
        ("untimeout", None),
        ("unban", None),
    ];
    kinds
        .into_iter()
        .map(|(k, d)| {
            let e = reply::dm_embed(k, SERVER, Some("toxic"), Some("you"), d);
            (format!("dm_{k}"), embed(e))
        })
        .collect()
}

fn messages() -> Value {
    let full = applied("ban", false);
    let compact = applied("ban", true);
    let act = strike(&mut StrikeState::default(), &StrikeCfg::default(), 0);
    let sum = antinuke::RevertSummary {
        ops: 5,
        done: vec![],
        failed: vec![],
        reinvite: vec![],
        recreated: 5,
        stripped: 0,
        missing: 0,
    };
    let nuke = |applied, bot_role| {
        let why = format!(
            "{:?} limit reached (5/min, 20/hour)",
            brim_antinuke::Action::ChannelDelete
        );
        log(antinuke::report_log(
            (Some(4152), "n7Kd2x"),
            ROGUE,
            antinuke::Contained { applied, bot_role },
            &why,
            &sum,
        ))
    };
    let case = (
        "9g5udu".to_string(),
        json!({"quarantined": [ROGUE], "failed": [], "fragments": {ROGUE.to_string(): 8}}),
    );
    let gone = crate::backup::Counts {
        created: 4,
        deleted: 0,
        updated: 1,
    };
    let restored = crate::backup::Summary {
        channels: gone,
        ..Default::default()
    };
    let raid = RaidCfg {
        action: Action::Kick,
        ..RaidCfg::default()
    };
    let raiders = [
        (1_234_567_890_123, "free nitro"),
        (1_234_567_890_456, "free nitro 2"),
        (1_234_567_890_789, "free nitro 3"),
    ];
    let code = "Ab3dE9fGh1_0123456789";
    let help_cfg = verify::VerificationCfg {
        roles: vec![Id::new(3001)],
        verify: brim_automod::join::VerifyCfg {
            on_fail: brim_automod::join::FailAction::Kick,
            ..Default::default()
        },
        ..Default::default()
    };
    let gate_bot = joingate::Detail {
        filters: &["No Avatar", "Suspicious Account"],
        is_bot: true,
        adder: Some(YOU),
    };
    let ((_, panel), buttons) = verify_panel(SERVER, None);
    let answer = verify::row(verify::button("Answer", &format!("{}1", verify::ENTER)));
    let captcha = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD
            .encode(verify::new_captcha(&Default::default()).1)
    );
    let challenge = |body: &str, png: bool| {
        let mut e = json!(verify::challenge_embed(body, png, 120_000));
        if png {
            e["image"]["url"] = json!(captcha);
        }
        json!({"embeds": [e], "components": [answer], "flags": 64})
    };
    let reply_text = |t: &str| {
        interaction(verify::ephemeral(
            InteractionResponseType::ChannelMessageWithSource,
            Some(t),
        ))
    };
    let mut all = json!({
        "names": {"users": {MEMBER.to_string(): "Mika", YOU.to_string(): "Sam", ROGUE.to_string(): "rogue-admin"}, "channels": {GENERAL.to_string(): "general"}, "roles": {"3001": "Member"}},
        "ban_result": json!({"embeds": reply::result_embeds("ban", &[full], (Flags::default(), None), Some("toxic"), YOU)}),
        "ban_compact": {"content": reply::summary("ban", true, &[compact], Some("toxic"), YOU)},
        "automod_warn": log(automod::filter_log("Mika", FilterAction::Warn, "Use of blacklisted words", (GENERAL, "you all suck"), MEMBER)),
        "automod_kick": log(automod::filter_log("Mika", FilterAction::Kick, "Posting an invite link", (GENERAL, "Join my server everyone discord.gg/example"), MEMBER)),
        "automod_timeout": log(automod::timeout_log("Mika", "Spamming the same message", (MEMBER, GENERAL), act.timeout_ms, act.strike)),
        "mod_log": log(commands::mod_log_embed((4151, "ban"), (YOU, MEMBER), None, Some("DM ads"))),
        "raider_alert": {
            "embeds": [crate::raiders::alert_log(MEMBER, "raid", "Joined 40 servers with alt accounts").time().build()],
            "components": crate::raiders::alert_rows(MEMBER),
        },
        "raider_action": log(crate::raiders::action_log(MEMBER, "nuke", "Quarantine", None)),
        "raider_removal": log(crate::raiders::lift_log(MEMBER, "Unbanned.")),
        "raider_listed_dm": {"content": crate::raiders::listed_text(MEMBER, Some(("Mika", false)), 3, &[
            ("Your Server".into(), Some(1200), (1_234_567_890, "auto_nuke".into(), "n7Kd2x".into(), json!({"case": 4152, "count": 5, "filter": "anti-nuke"}), 1_762_000_000)),
            ("Another Server".into(), Some(340), (1_234_567_891, "auto_raid".into(), "ab12cd34ef_1234567891".into(), json!({"count": 12, "filter": "join raid"}), 1_762_000_100)),
            ("Third Server".into(), None, (1_234_567_892, "auto_spam".into(), "1300000000000000000".into(), json!({"count": 4, "filter": "coordinated spam"}), 1_762_000_200)),
        ])},
        "nuke_quarantined": nuke(Applied::Quarantined, None),
        "nuke_no_quarantine": nuke(Applied::Off, None),
        "nuke_bot_cleared": nuke(Applied::Quarantined, Some(true)),
        "nuke_bot_kicked": nuke(Applied::Kicked, Some(false)),
        "panic_report_disabled": log(panic::report(Some(&case), &Backup::Disabled)),
        "panic_report_none": log(panic::report(Some(&case), &Backup::None)),
        "panic_report_loaded": log(panic::report(Some(&case), &Backup::Loaded(restored))),
        "panic_report_failed": log(panic::report(Some(&case), &Backup::Failed("Missing Permissions".into()))),
        "raid": log(joingate::raid_trigger_log(&raid, &raiders, code, crate::invites::raid_url(code))),
        "raid_report": {
            "embeds": [joingate::raid_report_log(raiders.len() as i64, Some(code), None).time().build()],
            "components": [{"type": 1, "components": [{"type": 2, "style": 5, "label": joingate::RAID_REPORT, "url": crate::invites::raid_url(code)}]}],
        },
        "verify_panel": {"embeds": panel, "components": [buttons]},
        "verify_button": interaction(verify::embed_reply(verify::passed_embed(SERVER))),
        "verify_web": interaction(verify::web_link(Id::new(1))),
        "verify_captcha": challenge(verify::PROMPT, true),
        "verify_simple": challenge(&verify::new_sum().0, false),
        "verify_dm": reply_text("Check your DMs for the challenge."),
        "note_modified": log(crate::modview::note_log(&brim_core::notes::NoteLog {
            action: brim_core::notes::NoteAction::Modify,
            id: Some("1d300v".into()),
            user: Some(MEMBER),
            by: YOU,
            text: Some("Asked staff for the raid list twice".into()),
            old: Some("Asked staff for the raid list".into()),
            ..Default::default()
        })),
        "verify_help": interaction(verify::help(&help_cfg, None)),
        "verify_deleted": log(verify::deleted::deleted_log("deleted_by_trusted", &[("channel.name", "verify-here"), ("by", "<@1003>"), ("made", "Brim made a new one: <#2001>.")])),
        "joingate_kick": log(joingate::gate_log(ROGUE, Action::Kick, "join gate", gate_bot, None)),
    });
    for (k, v) in tickets() {
        all[k] = v;
    }
    for (k, v) in results().into_iter().chain(dms()) {
        all[k] = v;
    }
    let question = crate::confirm::sample_question(MEMBER);
    all["confirm_question"] = json!({"embeds": [question.0], "components": [question.1]});
    all
}

/// The buttons Brim adds under a default message, by message key, built by the code that posts
/// them. The dashboard draws them under the preview, where the owner cannot edit them.
fn added_buttons() -> Value {
    let user = Id::new(MEMBER);
    let server = tickets::Server {
        id: Id::new(1),
        name: SERVER.into(),
        icon: None,
        own: vec![],
    };
    let sample: twilight_model::user::User = serde_json::from_value(
        json!({"id": "1", "username": "Mika", "discriminator": "0", "avatar": null}),
    )
    .unwrap();
    let claim = json!([crate::giveaways::claim_row(1)]);
    let jump = || "https://discord.com/channels/1/2/3".to_string();
    let link = |label: &'static str| crate::events::link_row(Some(&(label, jump())));
    let links = |labels: &[&str]| json!({"type": 1, "components": labels.iter().map(|l| crate::welcome::link(l, jump())).collect::<Vec<_>>()});
    use brim_logging::{GO_CHANNEL, GO_MESSAGE, GO_POLL};
    let mut m = json!({
        "giveaway.running": [crate::giveaways::enter_row(1, "", "{e:giveaway_enter}")],
        "giveaway.winners": claim,
        "giveaway.reroll": claim,
        "giveaway.winner_dm": claim,
        "reply.giveaway.confirm": [crate::giveaways::confirm_row("cancel", (1, 0), user)],
        "ticket.confirm": [tickets::confirm(&server, &sample, Id::new(1)).1],
        "reply.confirm.question": [crate::confirm::sample_question(MEMBER).1],
        "log.mod_command.raider_list_match": crate::raiders::alert_rows(MEMBER),
        "log.mod_command.case": crate::undo::rows(4151, "ban"),
        "verify.panel": [verify_panel(SERVER, None).1],
        "verify.banned": [verify::row(crate::welcome::link("Join again", jump()))],
        "verify.kicked": [verify::row(crate::welcome::link("Join again", jump()))],
        "verify.ban_ended": [verify::row(crate::welcome::link("Join again", jump()))],
        "log.report.message_reported": crate::reports::rows(1, jump(), true),
        "log.join_raid.raid_report": crate::events::link_row(Some(&(joingate::RAID_REPORT, jump()))),
        "log.auto_mod.nsfw_image_found": [crate::nsfw::row(1)],
        "log.report.discord_automod_report": crate::reports::rows(1, jump(), false),
        "reply.report.user_cases": [crate::reports::pager(1, 0, 3)],
        "welcome.added": [links(&["Setup wizard", brim_core::SUPPORT_NAME])],
        "reply.help.invite": [links(&["Add Brim", "Dashboard", brim_core::SUPPORT_NAME])],
        // Forms: the buttons under the answers to a member (`forms.rs`, `forms_dm.rs`).
        "form.page_saved": [brim_core::forms::page_buttons(1, 1, "a1b2")],
        "form.sent": [brim_core::forms::withdraw_button(1)],
        "form.updated": [brim_core::forms::withdraw_button(1)],
        "form.choose": crate::forms::choose_rows(1, 1, brim_core::forms::Ways { popup: true, dm: true, web: false }),
        "form.dm_started": [crate::forms_dm::dms_row(Id::new(1))],
        "form.dm_summary": crate::forms_dm::summary_rows(1),
        // The sample question is typed, like the sample question text: Skip and Cancel.
        "form.dm_question": crate::forms_dm::question_rows(1, 0, &brim_core::forms::Question {
            kind: brim_core::forms::QKind::Paragraph,
            required: false,
            ..Default::default()
        }),
        // The post of a button menu: Brim adds its button (`reaction_roles.rs`).
        "rr.post": brim_core::reaction_roles::post_message(
            None,
            &[brim_core::reaction_roles::Menu::default()],
        )["components"],
    });
    // One link button, with the label the sender gives it.
    for (label, keys) in [
        ("Message Logs", &["log.ticket.ticket_closed"][..]),
        ("Join", &["dm.invite_link"]),
        ("Open the queue", &["dm.raider_notify"]),
        ("Dashboard", &["reply.help.dashboard"]),
        // Only ban and timeout DMs carry the appeal link (`commands.rs`).
        (
            "Appeal",
            &["dm.punish.ban", "dm.punish.tempban", "dm.punish.timeout"],
        ),
    ] {
        for k in keys {
            m[*k] = json!([links(&[label])]);
        }
    }
    for (k, row) in crate::settings::pagers(MEMBER) {
        m[k] = json!([row]);
    }
    // The links the log entries carry (`render.rs`): the label comes from the same constant.
    for (label, keys) in [
        (
            GO_MESSAGE,
            &[
                "log.message.message_edited",
                "log.message.message_published",
            ][..],
        ),
        (GO_POLL, &["log.poll.poll_created", "log.poll.poll_ended"]),
        (
            GO_CHANNEL,
            &[
                "log.channel.channel_create",
                "log.channel.channel_update",
                "log.channel.channel_overwrite_create",
                "log.channel.channel_overwrite_update",
                "log.channel.channel_overwrite_delete",
                "log.thread.thread_create",
                "log.thread.thread_update",
                "log.thread.thread_archived_automatically",
                "log.channel.stage_start",
                "log.channel.stage_update",
            ],
        ),
    ] {
        for k in keys {
            m[*k] = json!(link(label));
        }
    }
    m
}

/// Saves the samples, and the command list under `commands`, for the dashboard; run at startup,
/// once the custom emojis are loaded.
pub async fn publish(pool: &PgPool) -> Result<()> {
    let mut m = messages();
    m["buttons"] = added_buttons();
    m["commands"] = crate::general::catalog();
    sqlx::query(
        "INSERT INTO bot_previews (id, messages) VALUES (true, $1)
         ON CONFLICT (id) DO UPDATE SET messages = excluded.messages, updated_at = now()",
    )
    .bind(m)
    .execute(pool)
    .await?;
    Ok(())
}

/// Each source file and how many sends with buttons or menus it has. A new send fails
/// `every_send_with_buttons_is_known`: declare its buttons in `added_buttons` (or as a panel in
/// the dashboard's `added_buttons`), then raise its count here.
// shortcut: counts call sites by text, so a send through a new helper is not seen; replace it with a
// typed send path when one exists.
#[cfg(test)]
const SENDS_WITH_BUTTONS: &[(&str, usize)] = &[
    ("bot/src/antinuke/guards.rs", 1),
    ("bot/src/antinuke/report.rs", 1),
    ("bot/src/appeals.rs", 3),
    ("bot/src/automod.rs", 1),
    ("bot/src/confirm.rs", 5),
    ("bot/src/datareq.rs", 1),
    ("bot/src/events.rs", 4),
    ("bot/src/form_channel.rs", 1),
    ("bot/src/forms.rs", 8),
    ("bot/src/forms_dm.rs", 11),
    ("bot/src/giveaways.rs", 8),
    ("bot/src/invite_cmds.rs", 1),
    ("bot/src/joingate.rs", 1),
    ("bot/src/msgmenu.rs", 1),
    ("bot/src/msgrun/dead.rs", 1),
    // The Discord AutoMod timeout DM: the same `dm.automod_timeout` as Auto Mod sends.
    ("bot/src/native.rs", 1),
    ("bot/src/nsfw.rs", 1),
    ("bot/src/owner.rs", 2),
    ("bot/src/raiders/join.rs", 1),
    ("bot/src/raiders/review.rs", 2),
    ("bot/src/raiders/tasks.rs", 1),
    ("bot/src/reaction_roles.rs", 4),
    ("bot/src/reply.rs", 7),
    ("bot/src/reports.rs", 8),
    ("bot/src/scheduler.rs", 1),
    ("bot/src/settings/mod.rs", 2),
    ("bot/src/slash.rs", 1),
    ("bot/src/temp_voice_panel.rs", 4),
    ("bot/src/tickets/commands.rs", 1),
    ("bot/src/tickets/dm.rs", 6),
    ("bot/src/tickets/mod.rs", 2),
    ("bot/src/tickets/panel.rs", 7),
    // The panel post, and the one-time edit of its buttons after a ticket type rename.
    ("bot/src/tickets/public.rs", 3),
    ("bot/src/tickets/staff.rs", 1),
    ("bot/src/undo.rs", 1),
    ("bot/src/verify.rs", 8),
    ("bot/src/verify/panel.rs", 1),
    ("bot/src/welcome.rs", 1),
    ("bot/src/whitelist.rs", 5),
    ("dashboard/src/appeals.rs", 1),
    ("dashboard/src/discord.rs", 1),
    // Saved messages are sent by the shared path `brim_core::msgsend`.
    ("dashboard/src/embeds.rs", 1),
];

#[test]
fn every_send_with_buttons_is_known() {
    let marks = [
        ".components(",
        "components: Some(",
        "send_log_rows(",
        "send_log_link(",
        "dm_msg(",
        "send_dm(",
        "\"components\":",
    ];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    for dir in ["bot/src", "dashboard/src"] {
        let mut todo = vec![root.join(dir)];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let name = p.to_string_lossy().replace('\\', "/");
                if p.is_dir() {
                    todo.push(p);
                    continue;
                }
                if !name.ends_with(".rs")
                    || name.ends_with("test.rs")
                    || name.ends_with("tests.rs")
                    || name.ends_with("previews.rs")
                    || name.ends_with("test_support.rs")
                {
                    continue;
                }
                let src = std::fs::read_to_string(&p).unwrap();
                let code = src.split("\n#[cfg(test)]\nmod ").next().unwrap();
                let n: usize = marks.iter().map(|m| code.matches(m).count()).sum();
                if n > 0 {
                    let short = name.split("/../").last().unwrap().to_string();
                    found.push((short, n));
                }
            }
        }
    }
    found.sort();
    let pinned: Vec<(String, usize)> = SENDS_WITH_BUTTONS
        .iter()
        .map(|(f, n)| (f.to_string(), *n))
        .collect();
    assert_eq!(found, pinned);
}

#[test]
fn added_buttons_belong_to_real_messages() {
    for (k, rows) in added_buttons().as_object().unwrap() {
        assert!(brim_logging::botmsg::find(k).is_some(), "{k} is no message");
        assert!(rows[0]["components"][0]["type"] == 2, "{k} has no button");
    }
}

#[test]
fn every_sample_has_a_message() {
    let m = messages();
    let o = m.as_object().unwrap();
    assert!(o.len() > 10);
    for (k, v) in o.iter().filter(|(k, _)| *k != "names") {
        assert!(
            v["embeds"].is_array() || v["content"].is_string(),
            "{k} is empty"
        );
    }
}

#[cfg(test)]
mod front_page {
    /// Every sample message the front page names must exist, so a renamed default cannot leave a blank window.
    #[test]
    fn scenes_name_real_samples() {
        let src = include_str!("../../dashboard/ui/src/landing.rs");
        let all = super::messages();
        let keys: Vec<&str> = src
            .split("E(\"")
            .skip(1)
            .chain(src.split("X(\"").skip(1))
            .filter_map(|r| r.split('"').next())
            .collect();
        assert!(keys.len() > 10, "found no scenes");
        for k in keys {
            assert!(
                all.get(k).is_some_and(|v| !v.is_null()),
                "front page names a missing sample: {k}"
            );
            // `{prefix}` is filled by the front page with the sample prefix; no other variable may be left.
            let text = all[k].to_string().replace("{prefix}", "t!");
            assert!(
                !text.contains('{')
                    || !text.split('{').skip(1).any(|r| r
                        .starts_with(|c: char| c.is_ascii_lowercase())
                        && r.split('}').next().is_some_and(|v| v
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c == '_'))),
                "unfilled variable in sample {k}"
            );
        }
    }
}
