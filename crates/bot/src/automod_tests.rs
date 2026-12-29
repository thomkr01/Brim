//! Tests of automod's message text and its punishment paths (own file to keep automod.rs short).
//! The DB tests run only when DATABASE_URL points at a scratch Postgres, with the mock Discord in `test_support`.
use super::{parts::app_text, *};
use crate::test_support::T;
use serde_json::{json, Value};

/// A guild message by user 50 in channel 7, with `extra` fields on top.
pub(crate) fn msg(extra: Value) -> Message {
    let mut m = json!({
        "id": "100", "channel_id": "7", "type": 0, "content": "", "timestamp": "2026-01-01T00:00:00.000000+00:00",
        "edited_timestamp": null, "tts": false, "mention_everyone": false, "mentions": [],
        "mention_roles": [], "attachments": [], "embeds": [], "pinned": false,
        "author": {"id": "50", "username": "x", "discriminator": "0", "avatar": null},
    });
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    serde_json::from_value(m).unwrap()
}

#[test]
fn app_posts_are_read_with_their_embeds_and_link_buttons() {
    let embeds = json!([
        {"type": "rich", "title": "Free nitro", "description": "claim at steamcommunity.ru",
         "fields": [{"name": "f", "value": "discord.gg/abc", "inline": false}],
         "footer": {"text": "foot"}, "author": {"name": "auth", "url": "https://a.example"}},
        {"type": "link", "url": "https://news.example/x", "description": "preview text"},
        {"type": "rich", "url": "https://news.example/x", "description": "own embed"},
    ]);
    let components = json!([{"type": 1, "components": [
        {"type": 2, "style": 5, "label": "Go", "url": "https://phish.example"}
    ]}]);
    let hook = msg(
        json!({"webhook_id": "9", "content": "see https://news.example/x",
                          "embeds": embeds, "components": components}),
    );
    let text = app_text(&hook);
    for part in [
        "Free nitro",
        "steamcommunity.ru",
        "discord.gg/abc",
        "foot",
        "auth",
        "https://a.example",
        "https://phish.example",
        "own embed",
    ] {
        assert!(text.contains(part), "{part} missing in {text:?}");
    }
    // Discord's preview of a link in the content is not read twice.
    assert!(!text.contains("preview text"));
    // A member's own post: Discord made its embeds.
    let member = msg(json!({"embeds": embeds}));
    assert_eq!(app_text(&member), "");
    // A member forwarding an app's post: its rich embeds and buttons are read, previews are not.
    let forward = msg(json!({"message_snapshots": [{"message": {
        "embeds": embeds, "components": components, "content": "see https://news.example/x",
        "attachments": [], "mentions": [], "mention_roles": [], "type": 0,
        "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null,
    }}]}));
    let text = app_text(&forward);
    for part in ["steamcommunity.ru", "own embed", "https://phish.example"] {
        assert!(text.contains(part), "{part} missing in {text:?}");
    }
    assert!(!text.contains("preview text"));
}

#[test]
fn only_webhooks_and_apps_add_files_in_an_edit() {
    let edited = json!("2026-01-01T00:01:00.000000+00:00");
    assert!(files_can_be_new(&msg(json!({}))));
    assert!(!files_can_be_new(&msg(json!({"edited_timestamp": edited}))));
    assert!(files_can_be_new(&msg(
        json!({"edited_timestamp": edited, "application_id": "3"})
    )));
    assert!(files_can_be_new(&msg(
        json!({"edited_timestamp": edited, "webhook_id": "9"})
    )));
}

#[test]
fn forwarded_attachments_count_as_the_message_s_own() {
    let file = |id: &str| {
        json!({"id": id, "filename": "a.png", "size": 10, "url": "https://cdn.discordapp.com/a.png",
               "proxy_url": "https://media.discordapp.net/a.png", "content_type": "image/png"})
    };
    let m = msg(json!({
        "attachments": [file("1")],
        "message_snapshots": [{"message": {
            "attachments": [file("2")], "content": "", "embeds": [], "mentions": [], "mention_roles": [],
            "type": 0, "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null,
        }}],
    }));
    let ids: Vec<u64> = attachments(&m).map(|a| a.id.get()).collect();
    assert_eq!(ids, [1, 2]);
}

/// A failed timeout (the mock has no member PATCH) is reported and still runs the strike-cap lockdown.
#[tokio::test]
async fn a_failed_strike_timeout_still_locks_at_the_cap() {
    let Some(t) = T::new(90).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"automod": {"enabled": true, "auto_lockdown": {"enabled": true, "strikes": 1}}}),
    )
    .await;
    let cfg = t.app.cfg(gid.get()).await.unwrap();
    let user = Id::new(t.base + 5);
    let r = strike_member(&t.app, &cfg, gid, (user, "x"), Id::new(7), None, None).await;
    assert!(r.unwrap_err().downcast_ref::<Punished>().is_some());
    assert!(t.calls("PATCH") >= 1, "timeout tried");
    assert!(
        t.calls("/roles") >= 1,
        "lockdown planned after the failed timeout"
    );
    t.exec("DELETE FROM automod_strikes WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A heat timeout files its case as `automod_heat`, so the statistics tell it from a filter.
#[tokio::test]
async fn a_heat_timeout_is_counted_as_automod_heat() {
    let Some(t) = T::new(702).await else { return };
    let gid = t.g(0);
    t.set(|m| {
        m.members.insert((gid.get(), t.base + 5), vec![]);
    });
    t.server_config(0, t.owner(), json!({"automod": {"enabled": true}}))
        .await;
    let cfg = t.app.cfg(gid.get()).await.unwrap();
    let user = Id::new(t.base + 5);
    let _ = strike_member(&t.app, &cfg, gid, (user, "x"), Id::new(7), None, None).await;
    let n = t
        .count("SELECT count(*) FROM mod_actions WHERE guild_id = $1 AND kind = 'timeout' AND feature = 'automod_heat'")
        .await;
    assert_eq!(n, 1);
    t.exec("DELETE FROM automod_strikes WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM mod_actions WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// The purge of the channel reaches its last 100 messages only: a tracked message past them is
/// deleted on its own, and every deleted message is counted.
#[tokio::test]
async fn a_heat_purge_deletes_and_counts_every_tracked_message() {
    let Some(t) = T::new(636).await else { return };
    let gid = t.g(0);
    let user = t.base + 5;
    t.server_config(
        0,
        t.owner(),
        json!({"automod": {"enabled": true}, "misc": {"purge_last_100": true}}),
    )
    .await;
    let cfg = t.app.cfg(gid.get()).await.unwrap();
    let now = crate::app::now_secs();
    let id = |n: u64| (((now * 1000 - 1_420_070_400_000) as u64) << 22) + n;
    let (listed, older) = (id(1), id(2));
    let sent = twilight_model::util::Timestamp::from_secs(now).unwrap();
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![]);
        m.recent = vec![json!({"id": listed.to_string(), "channel_id": "7",
            "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null},
            "content": "spam", "timestamp": sent.iso_8601().to_string(), "type": 0, "attachments": [],
            "embeds": [], "mentions": [], "mention_roles": [], "mention_everyone": false,
            "pinned": false, "tts": false})];
    });
    let mut history = brim_automod::heat::UserHistory::default();
    history.track(7, listed);
    history.track(7, older);
    let state = (Default::default(), history);
    t.app.heat.lock().unwrap().insert((gid.get(), user), state);
    let spammer = (Id::new(user), "x");
    let _ = strike_member(&t.app, &cfg, gid, spammer, Id::new(7), None, None).await;
    assert_eq!(t.calls(&format!("DELETE /channels/7/messages/{older}")), 1);
    // The count is written by a task of its own.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let n = t
        .count("SELECT coalesce(sum(n), 0)::bigint FROM stat_daily WHERE guild_id = $1 AND kind = 'purged_messages'")
        .await;
    assert_eq!(n, 2);
    for sql in [
        "DELETE FROM automod_strikes WHERE guild_id = $1",
        "DELETE FROM mod_actions WHERE guild_id = $1",
        "DELETE FROM stat_daily WHERE guild_id = $1",
    ] {
        t.exec(sql).await;
    }
    t.cleanup().await;
}

/// The restore job belongs to its membership, and a member who left or waits for verification
/// gets nothing (and no retried job).
#[tokio::test]
async fn main_roles_come_back_only_to_the_same_verified_membership() {
    let Some(t) = T::new(91).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"lockdown": {"main_roles": ["11"]}, "misc": {"remove_main_roles_on_timeout": true}}),
    )
    .await;
    let user = t.base + 5;
    let up: twilight_model::gateway::payload::incoming::MemberUpdate =
        serde_json::from_value(json!({
            "guild_id": gid.to_string(), "roles": ["11"], "pending": false, "deaf": false, "mute": false,
            "joined_at": "2026-01-01T00:00:00.000000+00:00",
            "communication_disabled_until": "2099-01-01T00:00:00.000000+00:00",
            "user": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null},
        }))
        .unwrap();
    // The role removal fails at the mock, after the job was queued.
    let _ = crate::timeout_roles::on_member_update(&t.app, &up).await;
    let job: Value = sqlx::query_scalar(
        "SELECT payload FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'restore_main_roles'",
    )
    .bind(gid.get() as i64)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    let joined = up.joined_at.unwrap().as_micros();
    assert_eq!(job["joined_at"], json!(joined));
    // Left the server: done, not retried.
    crate::timeout_roles::restore(&t.app, gid, &job)
        .await
        .unwrap();
    // Back (same membership) but held for verification: nothing is given.
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![]);
    });
    sqlx::query(
        "INSERT INTO member_roles (guild_id, user_id, roles, joined_at, pending) VALUES ($1, $2, '{}', now(), true)",
    )
    .bind(gid.get() as i64)
    .bind(user as i64)
    .execute(&t.app.pool)
    .await
    .unwrap();
    let mut same = job.clone();
    same["joined_at"] = Value::Null;
    crate::timeout_roles::restore(&t.app, gid, &same)
        .await
        .unwrap();
    assert_eq!(t.calls("PUT"), 0, "no role added");
    t.exec("DELETE FROM member_roles WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A main role given back during the timeout is taken again and joins the one restore job: no
/// second job, so the role comes back once.
#[tokio::test]
async fn a_main_role_given_back_during_a_timeout_keeps_one_restore_job() {
    let Some(t) = T::new(905).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"lockdown": {"main_roles": ["11", "12"]}, "misc": {"remove_main_roles_on_timeout": true}}),
    )
    .await;
    let user = t.base + 5;
    let update = |roles: &[&str]| -> twilight_model::gateway::payload::incoming::MemberUpdate {
        serde_json::from_value(json!({
            "guild_id": gid.to_string(), "roles": roles, "pending": false, "deaf": false, "mute": false,
            "joined_at": "2026-01-01T00:00:00.000000+00:00",
            "communication_disabled_until": "2099-01-01T00:00:00.000000+00:00",
            "user": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null},
        }))
        .unwrap()
    };
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![11, 12]);
    });
    crate::timeout_roles::on_member_update(&t.app, &update(&["11", "12"]))
        .await
        .unwrap();
    // Another feature gives role 12 back; Brim takes it again.
    crate::timeout_roles::on_member_update(&t.app, &update(&["12"]))
        .await
        .unwrap();
    let jobs: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'restore_main_roles'",
    )
    .bind(gid.get() as i64)
    .fetch_all(&t.app.pool)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 1, "one restore job");
    assert_eq!(jobs[0]["roles"], json!([11, 12]));
    t.cleanup().await;
}

/// A main role that was deleted during the timeout, or that Brim may not give, does not keep the
/// others from the member. What failed is still an error, and one that a later try can end counts
/// before a deleted role.
#[tokio::test]
async fn one_role_that_fails_does_not_keep_the_others_from_the_member() {
    let Some(t) = T::new(275).await else { return };
    let (gid, user) = (t.g(0), t.base + 5);
    t.server_config(0, t.owner(), json!({})).await;
    let restore = |gone: Option<u64>, refuse: Option<u64>| {
        let t = &t;
        async move {
            t.set(|m| {
                m.members.insert((gid.get(), user), vec![]);
                (m.gone_role, m.refuse_role) = (gone, refuse);
            });
            let job = json!({"user": user, "roles": [11, 12, 13]});
            let r = crate::timeout_roles::restore(&t.app, gid, &job).await;
            let has = t.mock.lock().unwrap().members[&(gid.get(), user)].clone();
            (has, r.err().and_then(|e| crate::http_err::code(&e)))
        }
    };
    assert_eq!(restore(Some(11), None).await, (vec![12, 13], Some(10011)));
    assert_eq!(restore(None, Some(12)).await, (vec![11, 13], Some(50013)));
    assert_eq!(restore(Some(11), Some(12)).await, (vec![13], Some(50013)));
    assert_eq!(restore(None, None).await, (vec![11, 12, 13], None));
    t.cleanup().await;
}

/// A member quarantined when the timeout ends gets the main roles into the quarantine's saved list,
/// not on their account, so the release gives them back.
#[tokio::test]
async fn main_roles_of_a_quarantined_member_go_to_the_quarantine() {
    let Some(t) = T::new(95).await else { return };
    let gid = t.g(0);
    t.server_config(0, t.owner(), json!({})).await;
    let user = t.base + 5;
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![]);
    });
    sqlx::query("INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, $2, '{12}')")
        .bind(gid.get() as i64)
        .bind(user as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    let job = json!({"user": user, "roles": [11, 12]});
    crate::timeout_roles::restore(&t.app, gid, &job)
        .await
        .unwrap();
    let mut saved: Vec<i64> = sqlx::query_scalar(
        "SELECT saved_roles FROM quarantines WHERE guild_id = $1 AND user_id = $2",
    )
    .bind(gid.get() as i64)
    .bind(user as i64)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    saved.sort();
    assert_eq!(saved, [11, 12]);
    assert_eq!(t.calls("PUT"), 0, "no role added during the quarantine");
    t.cleanup().await;
}

/// Heat panic's raiders are held with automod off, also when a server app posts for them.
#[tokio::test]
async fn raiders_are_held_with_automod_off() {
    let Some(t) = T::new(89).await else { return };
    let gid = t.g(0);
    t.server_config(0, t.owner(), json!({"automod": {"enabled": false}}))
        .await;
    let raider = t.base + 5;
    t.app
        .heat_raiders
        .lock()
        .unwrap()
        .insert(gid.get(), ([raider].into(), crate::app::now_secs() + 600));
    let own = msg(json!({"guild_id": gid.to_string(),
        "author": {"id": raider.to_string(), "username": "x", "discriminator": "0", "avatar": null}}));
    let _ = on_message(
        &t.app,
        &MessageCreate {
            channel_type: None,
            message: own,
        },
        false,
    )
    .await;
    assert_eq!(
        t.calls("DELETE /channels/7/messages/100"),
        1,
        "their post is removed"
    );
    assert_eq!(
        t.calls(&format!("PATCH /guilds/{gid}/members/{raider}")),
        1,
        "and they are timed out"
    );
    let via_app = msg(json!({"guild_id": gid.to_string(), "id": "101",
        "author": {"id": "1", "username": "bot", "discriminator": "0", "avatar": null, "bot": true},
        "interaction_metadata": {"id": "5", "type": 2, "authorizing_integration_owners": {"0": "1"},
            "user": {"id": raider.to_string(), "username": "x", "discriminator": "0", "avatar": null}}}));
    let _ = on_message(
        &t.app,
        &MessageCreate {
            channel_type: None,
            message: via_app,
        },
        false,
    )
    .await;
    assert_eq!(
        t.calls("DELETE /channels/7/messages/101"),
        1,
        "a server app's post for them too"
    );
    assert_eq!(t.calls(&format!("PATCH /guilds/{gid}/members/{raider}")), 2);
    // Their button click updating a shared panel does not delete the panel.
    let panel = msg(json!({"guild_id": gid.to_string(), "id": "102",
        "author": {"id": "1", "username": "bot", "discriminator": "0", "avatar": null, "bot": true},
        "interaction_metadata": {"id": "6", "type": 3, "authorizing_integration_owners": {"0": "1"},
            "user": {"id": raider.to_string(), "username": "x", "discriminator": "0", "avatar": null}}}));
    let _ = on_edit(&t.app, &panel).await;
    assert_eq!(t.calls("DELETE /channels/7/messages/102"), 0);
    t.cleanup().await;
}

#[test]
fn an_app_message_is_filtered_once_per_text() {
    let m = |content: &str| msg(json!({"id": "910001", "webhook_id": "9", "content": content}));
    assert!(new_text(&m("hi")), "the post");
    assert!(!new_text(&m("hi")), "a preview update with the same text");
    assert!(
        new_text(&m("hi discord.gg/x")),
        "a fill or edit with new text"
    );
    assert!(!new_text(&m("hi discord.gg/x")));
    // An image-only deferred fill: same (empty) text, a new file.
    let fill =
        |files: Value| msg(json!({"id": "910002", "application_id": "3", "attachments": files}));
    assert!(new_text(&fill(json!([]))), "the LOADING post");
    let img = json!([{"id": "1", "filename": "a.png", "size": 10, "url": "https://cdn.discordapp.com/a.png",
        "proxy_url": "https://media.discordapp.net/a.png", "content_type": "image/png"}]);
    assert!(new_text(&fill(img.clone())), "the fill adds an image");
    assert!(!new_text(&fill(img)), "the same image again");
}

/// A user-installed app's reply to a button click is deleted for its text, but the clicker did not
/// write it: no strike or timeout. A reply to a command is the member's post and is punished.
#[tokio::test]
async fn a_button_reply_is_deleted_but_punishes_nobody() {
    let Some(t) = T::new(88).await else { return };
    let gid = t.g(0);
    let cfg = json!({"automod": {"enabled": true,
        "filters": {"words": {"filter": {"enabled": true, "action": null}, "strict": ["scam"]}}}});
    t.server_config(0, t.owner(), cfg).await;
    let reply = |id: &str, kind: u8, user: u64| {
        let m = msg(
            json!({"guild_id": gid.to_string(), "id": id, "content": "scam", "application_id": "3",
            "author": {"id": "3", "username": "app", "discriminator": "0", "avatar": null, "bot": true},
            "interaction_metadata": {"id": "6", "type": kind, "authorizing_integration_owners": {"1": user.to_string()},
                "user": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null}}}),
        );
        MessageCreate {
            channel_type: None,
            message: m,
        }
    };
    let clicker = t.base + 5;
    let _ = on_message(&t.app, &reply("100", 3, clicker), false).await;
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 1, "deleted");
    assert_eq!(t.calls("PATCH"), 0, "nobody timed out");
    let strikes: i64 =
        sqlx::query_scalar("SELECT count(*) FROM automod_strikes WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
    assert_eq!(strikes, 0, "no strike");
    let _ = on_message(&t.app, &reply("101", 2, t.base + 6), false).await;
    assert!(t.calls("PATCH") >= 1, "a command reply strikes the member");
    t.exec("DELETE FROM automod_strikes WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// The golden channel's test mode only logs, so automod still sees the message.
#[tokio::test]
async fn catch_log_mode_leaves_the_message_to_automod() {
    let Some(t) = T::new(92).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"catch": {"enabled": true, "channel": "7", "action": "Log"}}),
    )
    .await;
    let m = MessageCreate {
        channel_type: None,
        message: msg(json!({"guild_id": gid.to_string()})),
    };
    assert!(!crate::catch::on_message(&t.app, &m).await.unwrap());
    t.cleanup().await;
}

/// A whitelisted member's native hits neither act nor count towards a server scope.
#[tokio::test]
async fn native_hits_of_whitelisted_members_do_not_fill_a_scope() {
    let Some(t) = T::new(93).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"discord_automod": {
            "actions": {"77": ["timeout"]},
            "scopes": {"77": {"scope": "server", "triggers": 2, "duration_s": 60}},
        }}),
    )
    .await;
    t.set(|m| {
        m.rules
            .insert(gid.get(), vec![native_rule(gid.get(), &["x"])]);
    });
    let hit =
        |user: u64| -> twilight_model::gateway::payload::incoming::AutoModerationActionExecution {
            serde_json::from_value(json!({
                "guild_id": gid.to_string(), "action": {"type": 1}, "rule_id": "77",
                "rule_trigger_type": 1, "user_id": user.to_string(), "content": "x",
                "matched_keyword": null, "matched_content": null,
            }))
            .unwrap()
        };
    // Approved, or every hit stops before the whitelist check and the asserts prove nothing.
    crate::native::on_guild_create(&t.app, gid).await.unwrap();
    crate::native::on_native_hit(&t.app, &hit(t.owner()))
        .await
        .unwrap();
    crate::native::on_native_hit(&t.app, &hit(t.base + 5))
        .await
        .unwrap();
    assert_eq!(t.calls("PATCH"), 0, "the owner's hit did not count");
    crate::native::on_native_hit(&t.app, &hit(t.base + 6))
        .await
        .unwrap();
    assert!(t.calls("PATCH") >= 1, "two members' hits fill the scope");
    t.cleanup().await;
}

/// A kick that Discord refuses counts towards the server's limit of refused calls.
#[tokio::test]
async fn a_refused_native_kick_counts_towards_the_refusal_limit() {
    use crate::discord_health::{note, refusing, SERVER_LIMIT};
    use brim_automod::join::Action;
    let Some(t) = T::new(756).await else { return };
    let gid = t.g(0);
    let cfg = json!({"discord_automod": {"actions": {"77": ["kick"]}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.rules
            .insert(gid.get(), vec![native_rule(gid.get(), &["x"])]);
        let live = crate::test_support::Live::new(gid.get(), t.owner(), 0);
        m.live.insert(gid.get(), live);
        m.members.insert((gid.get(), t.base + 5), vec![]);
    });
    crate::native::on_guild_create(&t.app, gid).await.unwrap();
    for _ in 0..SERVER_LIMIT - 1 {
        note(gid.get(), Action::Kick, &forbidden(&t).await);
    }
    assert!(!refusing(gid.get(), Action::Kick));
    let hit = serde_json::from_value(json!({
        "guild_id": gid.to_string(), "action": {"type": 1}, "rule_id": "77",
        "rule_trigger_type": 1, "user_id": (t.base + 5).to_string(), "content": "x",
        "matched_keyword": null, "matched_content": null,
    }))
    .unwrap();
    t.set(|m| m.fail_writes = Some((0, 100, 403)));
    let _ = crate::native::on_native_hit(&t.app, &hit).await;
    assert!(refusing(gid.get(), Action::Kick));
    t.cleanup().await;
}

/// So does a refused timeout of a heat strike (message or thread) and of a Discord AutoMod rule.
#[tokio::test]
async fn a_refused_heat_timeout_counts_towards_the_refusal_limit() {
    use crate::discord_health::{note, refusing, SERVER_LIMIT};
    use brim_automod::join::Action;
    let Some(t) = T::new(760).await else { return };
    let (gid, user) = (t.g(0), t.base + 6);
    let cfg = json!({"discord_automod": {"actions": {"77": ["timeout"]}},
        "automod": {"enabled": true,
            "filters": {"words": {"filter": {"enabled": true}, "strict": ["scam"]}}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.rules
            .insert(gid.get(), vec![native_rule(gid.get(), &["x"])]);
        let live = crate::test_support::Live::new(gid.get(), t.owner(), 0);
        m.live.insert(gid.get(), live);
        for u in [5, 6, 7] {
            m.members.insert((gid.get(), t.base + u), vec![]);
        }
    });
    crate::native::on_guild_create(&t.app, gid).await.unwrap();
    let timeout = Action::Timeout(0);
    for _ in 0..SERVER_LIMIT - 3 {
        note(gid.get(), timeout, &forbidden(&t).await);
    }
    let refuse = || t.set(|m| m.fail_writes = Some((0, 1, 403)));
    let spent = || t.mock.lock().unwrap().fail_writes.is_none_or(|w| w.1 == 0);
    for u in [t.base + 5, user] {
        let mut heat = t.app.heat.lock().unwrap();
        heat.insert((gid.get(), u), (hot(), Default::default()));
    }
    refuse();
    let _ = on_message(&t.app, &post(&t, "100", t.base + 5, "hello"), false).await;
    assert!(spent(), "the message strike was sent");
    let thread = serde_json::from_value(json!({
        "id": "41", "type": 11, "guild_id": gid.to_string(), "parent_id": "7",
        "owner_id": user.to_string(), "name": "scam here", "newly_created": true,
        "thread_metadata": {"archived": false, "auto_archive_duration": 60,
            "archive_timestamp": "2026-01-01T00:00:00.000000+00:00", "locked": false},
    }))
    .unwrap();
    refuse();
    let _ = crate::activity::on_thread(&t.app, &thread).await;
    assert!(spent(), "the thread strike was sent");
    assert!(!refusing(gid.get(), timeout));
    let hit = serde_json::from_value(json!({
        "guild_id": gid.to_string(), "action": {"type": 1}, "rule_id": "77",
        "rule_trigger_type": 1, "user_id": (t.base + 7).to_string(), "content": "x",
        "matched_keyword": null, "matched_content": null,
    }))
    .unwrap();
    refuse();
    let _ = crate::native::on_native_hit(&t.app, &hit).await;
    assert!(refusing(gid.get(), timeout));
    done(t).await;
}

/// So does the timeout of a heat panic raider's message and a punishment at a warn point level.
#[tokio::test]
async fn brims_own_punishments_count_towards_the_refusal_limit() {
    use crate::discord_health::{note, refusing, SERVER_LIMIT};
    use brim_automod::join::Action;
    let Some(t) = T::new(626).await else { return };
    let (gid, raider, member) = (t.g(0), t.base + 6, t.base + 7);
    let cfg = json!({"misc": {"auto_warn_actions": true,
        "warn_actions": [{"points": 1, "action": "ban"}]}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        let live = crate::test_support::Live::new(gid.get(), t.owner(), 0);
        m.live.insert(gid.get(), live);
        m.members.insert((gid.get(), raider), vec![]);
        m.members.insert((gid.get(), member), vec![]);
    });
    let timeout = Action::Timeout(0);
    for _ in 0..SERVER_LIMIT - 1 {
        note(gid.get(), timeout, &forbidden(&t).await);
        note(gid.get(), Action::Ban, &forbidden(&t).await);
    }
    t.app
        .heat_raiders
        .lock()
        .unwrap()
        .insert(gid.get(), ([raider].into(), crate::app::now_secs() + 600));
    t.set(|m| m.fail_writes = Some((0, 100, 403)));
    let patch = format!("PATCH /guilds/{gid}/members/{raider}");
    let _ = on_message(&t.app, &post(&t, "100", raider, "hello"), false).await;
    assert!(refusing(gid.get(), timeout));
    let _ = on_message(&t.app, &post(&t, "101", raider, "hello"), false).await;
    assert_eq!(t.calls(&patch), 1, "no more once the server kept refusing");

    let case = brim_core::cases::NewCase {
        guild_id: gid.get() as i64,
        kind: "warn",
        user_id: member as i64,
        mod_id: 1,
        reason: None,
        points: 1,
        duration_s: None,
        proof: None,
        inverse: None,
        feature: "staff",
    };
    brim_core::cases::create(&t.app.pool, case).await.unwrap();
    let cfg = t.app.cfg(gid.get()).await.unwrap();
    let warn = |u: u64| {
        crate::commands::apply_warn_actions(
            &t.app,
            &cfg.misc,
            gid,
            twilight_model::id::Id::new(u),
            1,
            None,
        )
    };
    assert!(warn(member).await.is_err());
    assert!(refusing(gid.get(), Action::Ban));
    let sent = t.calls("POST");
    assert!(warn(member).await.is_err());
    assert_eq!(t.calls(&format!("PUT /guilds/{gid}/bans/{member}")), 1);
    assert_eq!(
        t.calls("POST"),
        sent,
        "no DM tells of a ban that is not sent"
    );
    done(t).await;
}

/// The error of a call Discord refuses.
async fn forbidden(t: &T) -> anyhow::Error {
    t.set(|m| m.fail_writes = Some((0, 1, 403)));
    let call = t
        .app
        .http
        .remove_guild_member(t.g(0), twilight_model::id::Id::new(t.base));
    call.await.unwrap_err().into()
}

/// Owner decision 2026-11-13: a Discord AutoMod rule changed by someone without a permit triggers no
/// Brim action until a trusted change.
#[tokio::test]
async fn a_rule_changed_without_a_permit_triggers_nothing_until_a_trusted_change() {
    let Some(t) = T::new(264).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"discord_automod": {"actions": {"77": ["timeout"]}}}),
    )
    .await;
    t.set(|m| {
        m.rules
            .insert(gid.get(), vec![native_rule(gid.get(), &["x"])]);
    });
    let edit = |id: u64, actor: u64| -> twilight_model::guild::audit_log::AuditLogEntry {
        serde_json::from_value(json!({
            "id": id.to_string(), "action_type": 141, "guild_id": gid.to_string(), "target_id": "77",
            "user_id": actor.to_string(), "reason": null, "changes": [],
        }))
        .unwrap()
    };
    let hit: twilight_model::gateway::payload::incoming::AutoModerationActionExecution =
        serde_json::from_value(json!({
            "guild_id": gid.to_string(), "action": {"type": 1}, "rule_id": "77",
            "rule_trigger_type": 1, "user_id": (t.base + 6).to_string(), "content": "x",
            "matched_keyword": null, "matched_content": null,
        }))
        .unwrap();
    // Approved first, so the refusal below comes from the untrusted change.
    crate::native::on_guild_create(&t.app, gid).await.unwrap();
    crate::native::on_rule_audit(&t.app, &edit(2, t.base + 5))
        .await
        .unwrap();
    // An older trusted entry arriving late (a replay, a parallel task) does not clear it.
    crate::native::on_rule_audit(&t.app, &edit(1, t.owner()))
        .await
        .unwrap();
    // The bot's own sync of the rule keeps the verdict.
    crate::native::on_rule_audit(&t.app, &edit(3, crate::test_support::ME))
        .await
        .unwrap();
    crate::native::on_native_hit(&t.app, &hit).await.unwrap();
    assert_eq!(t.calls("PATCH"), 0, "no action after an untrusted change");
    crate::native::rule_changed(gid.get(), 77);
    // A fresh entry: the gateway update just now is its own, not a later change.
    let now = ((crate::automod::now_ms() - 1_420_070_400_000) as u64) << 22;
    crate::native::on_rule_audit(&t.app, &edit(now, t.owner()))
        .await
        .unwrap();
    crate::native::on_native_hit(&t.app, &hit).await.unwrap();
    assert!(t.calls("PATCH") >= 1, "acts again after the owner's change");
    t.cleanup().await;
}

/// Native rule 77 as Discord's JSON, blocking `words`.
fn native_rule(guild: u64, words: &[&str]) -> Value {
    json!({
        "id": "77", "guild_id": guild.to_string(), "name": "r", "creator_id": "5",
        "event_type": 1, "trigger_type": 1, "trigger_metadata": {"keyword_filter": words},
        "actions": [{"type": 1}], "enabled": true, "exempt_roles": [], "exempt_channels": [],
    })
}

fn native_hit(
    guild: u64,
    rule: u64,
    user: u64,
) -> twilight_model::gateway::payload::incoming::AutoModerationActionExecution {
    serde_json::from_value(json!({
        "guild_id": guild.to_string(), "action": {"type": 1}, "rule_id": rule.to_string(),
        "rule_trigger_type": 1, "user_id": user.to_string(), "content": "x",
        "matched_keyword": null, "matched_content": null,
    }))
    .unwrap()
}

fn rule_edit(guild: u64, id: u64, actor: u64) -> twilight_model::guild::audit_log::AuditLogEntry {
    serde_json::from_value(json!({
        "id": id.to_string(), "action_type": 141, "guild_id": guild.to_string(),
        "target_id": "77", "user_id": actor.to_string(), "reason": null, "changes": [],
    }))
    .unwrap()
}

/// Plan item 1: the bot acts on a native rule only in a state a trusted person approved. Rules that
/// exist at GuildCreate are approved once, also when the log fails; a hit approves nothing. A
/// change with no audit entry (the bot lacks View Audit Log) stops actions until a trusted change.
#[tokio::test]
async fn a_native_rule_acts_only_in_an_approved_state() {
    let Some(t) = T::new(741).await else { return };
    let g = t.g(0).get();
    t.server_config(
        0,
        t.owner(),
        json!({"discord_automod": {"actions": {"77": ["timeout"]}},
               "logging": {"routes": {"auto_mod": "88"}}}),
    )
    .await;
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["x"])]);
        m.fail_rules = true;
        m.fail_channels.push(88);
    });
    let hit = |user: u64| {
        let app = &t.app;
        async move { crate::native::on_native_hit(app, &native_hit(g, 77, user)).await }
    };
    assert!(crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .is_err());
    t.set(|m| m.fail_rules = false);
    hit(t.base + 1).await.unwrap();
    assert_eq!(t.calls("PATCH"), 0, "a hit approves nothing");
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    hit(t.base + 2).await.unwrap();
    assert_eq!(t.calls("PATCH"), 1, "approved once at GuildCreate");
    assert_eq!(
        t.count(
            "SELECT count(*) FROM automod_rule_approved WHERE guild_id = $1 AND approved_by = 0"
        )
        .await,
        2,
        "rule 77 and the guild's done marker"
    );
    // Someone changes the rule in Discord; no audit entry comes.
    let changed = native_rule(g, &["y"]);
    t.set(|m| {
        m.rules.insert(g, vec![changed.clone()]);
    });
    crate::native::rule_seen(&serde_json::from_value(changed).unwrap());
    hit(t.base + 3).await.unwrap();
    assert_eq!(t.calls("PATCH"), 1, "no action on a state nobody approved");
    // The owner's change in Discord approves the rule as it is now.
    crate::native::on_rule_audit(&t.app, &rule_edit(g, 1, t.owner()))
        .await
        .unwrap();
    hit(t.base + 4).await.unwrap();
    assert_eq!(t.calls("PATCH"), 2, "acts again after the owner's change");
    t.cleanup().await;
}

/// Q1 (owner decision 11-14): a guild that adds the bot later, or comes back after its data was purged,
/// gets the rules it has then approved once at GuildCreate.
#[tokio::test]
async fn a_guild_back_after_the_purge_gets_its_rules_approved_once() {
    let Some(t) = T::new(747).await else { return };
    let g = t.g(0).get();
    let cfg = json!({"discord_automod": {"actions": {"77": ["timeout"]}}});
    t.server_config(0, t.owner(), cfg.clone()).await;
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["x"])]);
    });
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    let approved = || t.count("SELECT count(*) FROM automod_rule_approved WHERE guild_id = $1");
    assert_eq!(approved().await, 2, "rule 77 and the done marker");
    brim_core::db::purge_guild(&t.app.pool, g as i64)
        .await
        .unwrap();
    assert_eq!(approved().await, 0);
    // Back with a rule changed while the bot was away: approved as it is now.
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["y"])]);
    });
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    assert_eq!(approved().await, 2);
    crate::native::on_native_hit(&t.app, &native_hit(g, 77, t.base + 1))
        .await
        .unwrap();
    assert_eq!(
        t.calls("PATCH"),
        1,
        "acts on the rule approved at the return"
    );
    t.cleanup().await;
}

/// A trusted entry approves the fetched rule only if no gateway update came after it; a failed
/// fetch is logged and approves nothing. GuildCreate drops the rules held from the old session.
#[tokio::test]
async fn a_trusted_entry_approves_only_its_own_state() {
    let Some(t) = T::new(743).await else { return };
    let g = t.g(0).get();
    t.server_config(
        0,
        t.owner(),
        json!({"discord_automod": {"actions": {"77": ["timeout"]}},
               "logging": {"routes": {"auto_mod": "88"}}}),
    )
    .await;
    t.app.log_public.lock().unwrap().insert(
        (t.g(0), twilight_model::id::Id::new(88)),
        (false, std::time::Instant::now()),
    );
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["x"])]);
    });
    let approved = || {
        t.count("SELECT count(*) FROM automod_rule_approved WHERE guild_id = $1 AND rule_id = 77")
    };
    // An entry from a minute ago, and a gateway update just now: a later change.
    let old = ((crate::automod::now_ms() - 60_000 - 1_420_070_400_000) as u64) << 22;
    crate::native::rule_changed(g, 77);
    crate::native::on_rule_audit(&t.app, &rule_edit(g, old, t.owner()))
        .await
        .unwrap();
    assert_eq!(approved().await, 0, "left for the later change's entry");
    // A fresh entry, its fetch fails.
    let fresh = ((crate::automod::now_ms() - 1_420_070_400_000) as u64) << 22;
    t.set(|m| m.fail_rules = true);
    crate::native::rule_changed(g, 77);
    crate::native::on_rule_audit(&t.app, &rule_edit(g, fresh, t.owner()))
        .await
        .unwrap();
    assert_eq!(approved().await, 0, "a failed fetch approves nothing");
    assert_eq!(t.calls("POST /channels/88/messages"), 1, "and is logged");
    t.set(|m| m.fail_rules = false);
    crate::native::rule_changed(g, 77);
    crate::native::on_rule_audit(&t.app, &rule_edit(g, fresh + 1, t.owner()))
        .await
        .unwrap();
    assert_eq!(approved().await, 1, "its own state is approved");
    crate::native::on_native_hit(&t.app, &native_hit(g, 77, t.base + 1))
        .await
        .unwrap();
    assert_eq!(t.calls("PATCH"), 1);
    // A new session missed a change: GuildCreate drops the held state, the hit fetches it.
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["y"])]);
    });
    t.exec("INSERT INTO automod_rule_approved (guild_id, rule_id, fingerprint, approved_by) VALUES ($1, 0, '', 0)").await;
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    crate::native::on_native_hit(&t.app, &native_hit(g, 77, t.base + 2))
        .await
        .unwrap();
    assert_eq!(t.calls("PATCH"), 1, "the missed change is not approved");
    t.cleanup().await;
}

/// The bot hashes twilight's model of a rule, the dashboard and the sync Discord's JSON.
#[test]
fn twilight_and_discord_json_give_one_fingerprint() {
    let raw = json!({
        "id": "77", "guild_id": "1", "name": "r", "creator_id": "5", "event_type": 1,
        "trigger_type": 1, "enabled": true, "exempt_roles": ["3"], "exempt_channels": [],
        "trigger_metadata": {"keyword_filter": ["a"], "regex_patterns": [], "allow_list": []},
        "actions": [{"type": 1, "metadata": {}}, {"type": 2, "metadata": {"channel_id": "4"}}],
    });
    let model: twilight_model::guild::auto_moderation::AutoModerationRule =
        serde_json::from_value(raw.clone()).unwrap();
    let fp = brim_automod::discord_api::rule_fingerprint;
    assert_eq!(fp(&raw), fp(&serde_json::to_value(model).unwrap()));
}

/// The first-start approval skips a rule an audit entry shows was changed without a permit.
#[tokio::test]
async fn first_start_skips_a_rule_changed_without_a_permit() {
    let Some(t) = T::new(742).await else { return };
    let g = t.g(0).get();
    t.server_config(
        0,
        t.owner(),
        json!({"discord_automod": {"actions": {"77": ["timeout"], "78": ["timeout"]}}}),
    )
    .await;
    let mut other = native_rule(g, &["z"]);
    other["id"] = json!("78");
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["x"]), other]);
    });
    crate::native::on_rule_audit(&t.app, &rule_edit(g, 1, t.base + 5))
        .await
        .unwrap();
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    crate::native::on_native_hit(&t.app, &native_hit(g, 78, t.base + 1))
        .await
        .unwrap();
    assert_eq!(t.calls("PATCH"), 1, "rule 78 was approved");
    assert_eq!(
        t.count("SELECT count(*) FROM automod_rule_approved WHERE guild_id = $1 AND rule_id = 77")
            .await,
        0,
        "rule 77 was not"
    );
    t.cleanup().await;
}

fn create(m: Message) -> MessageCreate {
    MessageCreate {
        channel_type: None,
        message: m,
    }
}

/// A scam link with its own Ban: an automod-permit holder is banned too (a hacked mod), the grace
/// window after an earlier punishment does not soften it, and the same message is punished once.
/// The permit still skips a blacklisted word.
#[tokio::test]
async fn a_scam_ban_skips_the_permit_and_the_grace_window() {
    let Some(t) = T::new(251).await else { return };
    let gid = t.g(0);
    let cfg = json!({"automod": {"enabled": true, "filters": {
        "scam_links": {"enabled": true, "action": "ban"},
        "words": {"filter": {"enabled": true, "action": null}, "strict": ["darn"]}}}});
    t.server_config(0, t.owner(), cfg).await;
    t.exec("INSERT INTO permits (id, guild_id, name, perms, whitelist) VALUES ($1, $1, 'Staff', '{}', '{automod}')")
        .await;
    t.exec("INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES ($1, $1, 556)")
        .await;
    let (staff, member) = (t.base + 5, t.base + 6);
    t.set(|m| {
        m.members.insert((gid.get(), staff), vec![556]);
        m.members.insert((gid.get(), member), vec![]);
    });
    let post = |id: &str, user: u64, content: &str| {
        create(msg(
            json!({"guild_id": gid.to_string(), "id": id, "content": content,
            "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": "0123456789abcdef0123456789abcdef"}}),
        ))
    };
    let scam = "free nitro https://discord-nitro.ru/claim";
    on_message(&t.app, &post("100", staff, "darn it"), false)
        .await
        .unwrap();
    assert_eq!(t.calls("DELETE"), 0, "the permit skips the word filter");
    let _ = on_message(&t.app, &post("101", staff, scam), false).await;
    assert_eq!(
        t.calls(&format!("PUT /guilds/{gid}/bans/{staff}")),
        1,
        "permit holder banned"
    );
    // The member was just punished for a heat burst.
    t.app
        .heat
        .lock()
        .unwrap()
        .entry((gid.get(), member))
        .or_default()
        .0
        .punished_ms = now_ms();
    let _ = on_message(&t.app, &post("102", member, scam), false).await;
    let ban = format!("PUT /guilds/{gid}/bans/{member}");
    assert_eq!(t.calls(&ban), 1, "banned inside the grace window");
    // The same message again (the NSFW scan, an edit): deleted, not punished twice.
    let _ = on_edit(&t.app, &post("102", member, scam).message).await;
    assert_eq!(t.calls(&ban), 1, "one message, one ban");
    assert_eq!(t.calls("DELETE /channels/7/messages/102"), 2);
    t.exec("DELETE FROM automod_strikes WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A webhook exempt from spam (listed, or its bot owner on the anti-nuke whitelist) still has an
/// invite deleted; its plain messages stay.
#[tokio::test]
async fn an_exempt_webhook_still_loses_an_invite() {
    let Some(t) = T::new(252).await else { return };
    let gid = t.g(0);
    let cfg = json!({"whitelist": {"webhooks": ["9"]},
        "automod": {"enabled": true, "filters": {"invites": {"enabled": true}}}});
    t.server_config(0, t.owner(), cfg).await;
    let hook = |id: &str, content: &str| {
        create(msg(
            json!({"guild_id": gid.to_string(), "id": id, "content": content, "webhook_id": "9",
            "author": {"id": "9", "username": "hook", "discriminator": "0000", "avatar": null, "bot": true}}),
        ))
    };
    on_message(&t.app, &hook("100", "hello"), false)
        .await
        .unwrap();
    on_message(&t.app, &hook("101", "join discord.gg/abc"), false)
        .await
        .unwrap();
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 0);
    assert_eq!(t.calls("DELETE /channels/7/messages/101"), 1);
    t.cleanup().await;
}

/// Mentions by a mention-whitelisted member never count towards the mention lockdown.
#[tokio::test]
async fn whitelisted_pings_do_not_lock_the_server() {
    let Some(t) = T::new(253).await else { return };
    let gid = t.g(0);
    let (trusted, member) = (t.base + 5, t.base + 6);
    let cfg = json!({"whitelist": {"mentions": {"users": [trusted.to_string()]}},
        "automod": {"enabled": true, "anti_spam": false,
            "auto_lockdown": {"enabled": true, "mention_count": 2}}});
    t.server_config(0, t.owner(), cfg).await;
    let pings = |id: &str, user: u64| {
        let who = |u: u64| json!({"id": u.to_string(), "username": "y", "discriminator": "0", "avatar": null, "public_flags": 0});
        create(msg(
            json!({"guild_id": gid.to_string(), "id": id, "content": "hi",
            "mentions": [who(1), who(2), who(3)],
            "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": "0123456789abcdef0123456789abcdef"}}),
        ))
    };
    let _ = on_message(&t.app, &pings("100", trusted), false).await;
    assert_eq!(t.calls("/roles"), 0, "not locked");
    let _ = on_message(&t.app, &pings("101", member), false).await;
    assert!(t.calls("/roles") >= 1, "a member's pings lock");
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A permit holder writing in the golden channel is caught; only Owner, Extra Owners and Trusted
/// Admins are left alone.
#[tokio::test]
async fn the_catch_channel_catches_permit_holders() {
    let Some(t) = T::new(254).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"catch": {"enabled": true, "channel": "7", "action": "Kick"}}),
    )
    .await;
    t.exec("INSERT INTO permits (id, guild_id, name, perms, whitelist) VALUES ($1, $1, 'Staff', '{}', '{automod}')")
        .await;
    t.exec("INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES ($1, $1, 556)")
        .await;
    let staff = t.base + 5;
    t.set(|m| {
        m.members.insert((gid.get(), staff), vec![556]);
    });
    let post = |user: u64| {
        create(msg(json!({"guild_id": gid.to_string(),
            "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null}})))
    };
    assert!(crate::catch::on_message(&t.app, &post(staff))
        .await
        .unwrap());
    assert!(!crate::catch::on_message(&t.app, &post(t.owner()))
        .await
        .unwrap());
    t.cleanup().await;
}

#[test]
fn a_timeout_without_duration_uses_the_strike_length_with_strikes_off() {
    let mut am = AutomodCfg::default();
    let fc = FilterCfg {
        action: Some(FilterAction::Timeout),
        ..FilterCfg::default()
    };
    assert_eq!(own_action(&fc, &am), None, "the strikes decide");
    am.strike.enabled = false;
    let secs = am.strike.strike_timeout_ms / 1000;
    assert_eq!(
        own_action(&fc, &am),
        Some((FilterAction::Timeout, Some(secs)))
    );
    let own = FilterCfg {
        duration_secs: Some(30),
        ..fc
    };
    assert_eq!(
        own_action(&own, &am),
        Some((FilterAction::Timeout, Some(30)))
    );
}

/// Giving back a failed pass's message claim restores the old rank, but never erases a stronger
/// claim another pass made meanwhile.
#[test]
fn acted_unclaim_keeps_a_newer_claim() {
    let key = (9_990_001, 1, false);
    let prev = acted_claim(key, STRIKE_RANK).unwrap();
    acted_unclaim(key, STRIKE_RANK, Some(prev));
    assert!(!ACTED.lock().unwrap().contains_key(&key), "given back");
    let prev = acted_claim(key, STRIKE_RANK).unwrap();
    assert!(
        acted_claim(key, 4).is_some(),
        "a stronger pass claims meanwhile"
    );
    acted_unclaim(key, STRIKE_RANK, Some(prev));
    assert_eq!(
        ACTED.lock().unwrap().get(&key),
        Some(&4),
        "the newer claim stays"
    );
}

/// With "Use Discord AutoMod" on, a message that reached the bot was not blocked by Discord, so
/// the local filter still counts its words.
#[tokio::test]
async fn synced_words_still_count_locally() {
    let Some(t) = T::new(262).await else { return };
    let cfg = json!({"automod": {"enabled": true, "filters": {"words": {
        "filter": {"enabled": true, "action": "delete"}, "strict": ["darn"],
        "use_discord_automod": true}}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.members.insert((t.g(0).get(), t.base + 6), vec![]);
    });
    let _ = on_message(&t.app, &post(&t, "100", t.base + 6, "darn it"), false).await;
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 1);
    done(t).await;
}

/// Q3: Discord's keyword rule exempts the roles of permits exempt from the word filter (`words`
/// or `all`), not other permits' roles, a deleted role, or a linked role that cannot carry a
/// permit.
#[tokio::test]
async fn the_keyword_rule_exempts_the_word_permit_roles() {
    let Some(t) = T::new(744).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    t.app.invalidate_guild(t.g(0));
    let g = t.g(0).get();
    t.set(|m| {
        let r = |id| (id, false, 0, 1);
        m.roles
            .insert(g, vec![(g, false, 0, 0), r(601), r(602), r(603), r(604)]);
        m.role_tags.insert(604, json!({"guild_connections": null}));
        m.members.insert((g, crate::test_support::ME), vec![]);
    });
    t.exec(
        "INSERT INTO permits (id, guild_id, name, perms, whitelist) VALUES
           ($1 + 1, $1, 'Words', '{}', '{words}'), ($1 + 2, $1, 'All', '{}', '{all}'),
           ($1 + 3, $1, 'Mods', '{ban}', '{links}')",
    )
    .await;
    t.exec(
        "INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES
           ($1 + 1, $1, 601), ($1 + 2, $1, 602), ($1 + 3, $1, 603), ($1 + 1, $1, 604),
           ($1 + 1, $1, 605)",
    )
    .await;
    // Only a permit with a listed member whitelists its roles.
    t.exec("INSERT INTO permit_members (permit_id, guild_id, user_id) VALUES ($1 + 1, $1, $1 + 4), ($1 + 2, $1, $1 + 5)")
        .await;
    assert_eq!(word_exempt_roles(&t.app, g).await.unwrap(), ["601", "602"]);
    t.exec("DELETE FROM permit_members WHERE permit_id = $1 + 1")
        .await;
    assert_eq!(word_exempt_roles(&t.app, g).await.unwrap(), ["602"]);
    t.cleanup().await;
}

/// A word list saved while Brim was down reaches Discord's keyword rule after the start, and a
/// rule that is right already is only read.
#[tokio::test]
async fn a_start_syncs_the_keyword_rule_only_when_it_differs() {
    let Some(t) = T::new(454).await else { return };
    let g = t.g(0).get();
    let words = |on: bool| {
        json!({"automod": {"enabled": true, "filters": {"words": {
            "strict": ["darn"], "use_discord_automod": on}}},
            "logging": {"fallback": "88"}})
    };
    t.server_config(0, t.owner(), words(true)).await;
    t.server_config(1, t.owner(), words(false)).await;
    t.set(|m| {
        m.roles.insert(g, vec![(g, false, 0, 0)]);
        m.members.insert((g, crate::test_support::ME), vec![]);
        let mut old = native_rule(g, &["old"]);
        old["name"] = json!("Brim keywords");
        m.rules.insert(g, vec![old]);
    });
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((t.g(0), Id::new(88)), (false, std::time::Instant::now()));
    queue_rule_syncs(&t.app).await.unwrap();
    queue_rule_syncs(&t.app).await.unwrap();
    let jobs: Vec<(i64, bool, Value)> = sqlx::query_as(
        "SELECT guild_id, run_at <= now() + interval '5 minutes', payload FROM scheduled_jobs
         WHERE kind = 'keyword_rule_sync' AND guild_id BETWEEN $1 AND $1 + 9",
    )
    .bind(g as i64)
    .fetch_all(&t.app.pool)
    .await
    .unwrap();
    let quiet = json!({"quiet": true});
    assert_eq!(
        jobs,
        [(g as i64, true, quiet.clone())],
        "one job, for the opted-in server"
    );
    let patches = format!("PATCH /guilds/{g}/auto-moderation/rules/77");
    rule_sync_job(&t.app, g, &quiet).await;
    assert_eq!(t.calls(&patches), 1);
    let mut sent = Value::Null;
    t.set(|m| sent = m.rules[&g][0]["trigger_metadata"]["keyword_filter"].clone());
    assert!(sent.to_string().contains("darn"), "{sent}");
    rule_sync_job(&t.app, g, &quiet).await;
    assert_eq!(t.calls(&patches), 1, "the rule is right already");
    // A check at start that fails posts nothing in the server; a sync after a save does.
    t.set(|m| m.fail_rules = true);
    rule_sync_job(&t.app, g, &quiet).await;
    assert_eq!(t.calls("POST /channels/88/messages"), 0);
    sync_discord_rule(&t.app, g, false).await;
    assert_eq!(t.calls("POST /channels/88/messages"), 1);
    // Discord asks for a long wait: the sync runs again then, and no failure is posted.
    t.take("keyword_rule_sync").await;
    t.set(|m| {
        m.fail_rules = false;
        m.rules_wait = Some(600);
    });
    sync_discord_rule(&t.app, g, false).await;
    assert_eq!(t.calls("POST /channels/88/messages"), 1);
    let later = t.take("keyword_rule_sync").await;
    assert!(later.len() == 1 && later[0].2 > 590, "{later:?}");
    t.cleanup().await;
}

/// The option or Auto Mod itself goes off: Brim's rule goes off in Discord, once. A start does it
/// for a server that switched off before.
#[tokio::test]
async fn the_keyword_rule_goes_off_with_its_switch() {
    let Some(t) = T::new(830).await else { return };
    let g = t.g(0).get();
    let cfg = |am: bool, used: bool| {
        json!({"automod": {"enabled": am, "filters": {"words": {
            "strict": ["darn"], "use_discord_automod": used}}}})
    };
    t.server_config(0, t.owner(), cfg(true, true)).await;
    t.app.invalidate_guild(t.g(0));
    let save = async |am: bool, used: bool| {
        sqlx::query("UPDATE guild_config SET config = $2 WHERE guild_id = $1")
            .bind(g as i64)
            .bind(cfg(am, used))
            .execute(&t.app.pool)
            .await
            .unwrap();
        t.app.forget_cfg(g);
    };
    let set = async |am: bool, used: bool| {
        save(am, used).await;
        sync_discord_rule(&t.app, g, true).await;
    };
    t.set(|m| {
        m.roles.insert(g, vec![(g, false, 0, 0)]);
        m.members.insert((g, crate::test_support::ME), vec![]);
    });
    let on = || t.mock.lock().unwrap().rules[&g][0]["enabled"] == true;
    set(true, true).await;
    assert!(on());
    set(false, true).await;
    assert!(!on(), "Auto Mod is off");
    set(true, true).await;
    assert!(on());
    queue_rule_syncs(&t.app).await.unwrap();
    t.take("keyword_rule_sync").await;
    save(true, false).await;
    queue_rule_syncs(&t.app).await.unwrap();
    assert_eq!(t.take("keyword_rule_sync").await.len(), 1, "one left on");
    set(true, false).await;
    assert!(!on(), "the option is off");
    let reads = t.calls("GET /guilds/");
    sync_discord_rule(&t.app, g, true).await;
    queue_rule_syncs(&t.app).await.unwrap();
    assert!(t.take("keyword_rule_sync").await.is_empty());
    assert_eq!(t.calls("GET /guilds/"), reads, "no read after that");
    t.cleanup().await;
}

/// A warn for a hit of a Discord AutoMod rule is in the Auto Mod log, as any other punishment.
#[tokio::test]
async fn a_native_warn_is_logged() {
    let Some(t) = T::new(831).await else { return };
    let gid = t.g(0);
    let cfg = json!({"discord_automod": {"actions": {"77": ["warn"]}},
        "logging": {"routes": {"auto_mod": "88"}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.rules
            .insert(gid.get(), vec![native_rule(gid.get(), &["x"])]);
        m.members.insert((gid.get(), t.base + 6), vec![]);
    });
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((gid, Id::new(88)), (false, std::time::Instant::now()));
    crate::native::on_guild_create(&t.app, gid).await.unwrap();
    let hit = native_hit(gid.get(), 77, t.base + 6);
    crate::native::on_native_hit(&t.app, &hit).await.unwrap();
    assert_eq!(t.calls("has been warned!"), 1);
    t.cleanup().await;
}

/// A warn-point ban that Discord refuses does not hide the warn: Auto Mod and the Join Gate log it.
#[tokio::test]
async fn a_warn_with_a_refused_punishment_is_still_logged() {
    let Some(t) = T::new(121).await else { return };
    let (gid, member) = (t.g(0), t.base + 6);
    let cfg = json!({"automod": {"enabled": true,
            "filters": {"scam_links": {"enabled": true, "action": "warn"}}},
        "misc": {"auto_warn_actions": true, "warn_actions": [{"points": 1, "action": "ban"}]},
        "logging": {"routes": {"auto_mod": "88", "join_gate": "89"}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.members.insert((gid.get(), member), vec![]);
        m.members.insert((gid.get(), member + 1), vec![]);
        m.fail_put = true;
    });
    for ch in [88, 89] {
        t.app
            .log_public
            .lock()
            .unwrap()
            .insert((gid, Id::new(ch)), (false, std::time::Instant::now()));
    }
    let _ = on_message(&t.app, &post(&t, "100", member, SCAM), false).await;
    assert_eq!(t.calls(&format!("PUT /guilds/{gid}/bans/{member}")), 1);
    assert_eq!(t.calls("has been warned!"), 1);
    let cfg = t.app.cfg(gid.get()).await.unwrap();
    let action = brim_automod::join::Action::Warn;
    let done = crate::joingate::punish(
        &t.app,
        &cfg,
        gid,
        member + 1,
        action,
        "why",
        Default::default(),
    )
    .await;
    assert!(done.is_err());
    assert_eq!(t.calls("POST /channels/89/messages"), 1);
    self::done(t).await;
}

/// With the auto timeouts off a heat strike is logged as a strike, never as a timeout.
#[test]
fn strikes_off_logs_no_timeout() {
    let act = brim_automod::strike::StrikeAction {
        strike: 2,
        timeout_ms: 60_000,
        purge: false,
        reset_heat: false,
    };
    let text = |timed| {
        serde_json::to_string(&heat_log(timed, "x", "Message spam", (5, 7), &act).build()).unwrap()
    };
    let off = text(false);
    assert!(off.contains("got a strike") && off.contains("`2`"), "{off}");
    assert!(
        !off.contains("timed out") && !off.contains("Duration"),
        "{off}"
    );
    assert!(text(true).contains("timed out"));
}

/// A guild with a scam-link filter of `action` (a strike when None), members and a permit
/// holder (`base + 5`, role 556) known to the mock; a post by `user` with message id `id`.
async fn scam_guild(n: u64, action: Option<&str>, extra: Value) -> Option<T> {
    let t = T::new(n).await?;
    let gid = t.g(0);
    let mut cfg = json!({"automod": {"enabled": true, "filters": {
        "scam_links": {"enabled": true, "action": action}}}});
    for (k, v) in extra.as_object().unwrap() {
        cfg["automod"][k] = v.clone();
    }
    t.server_config(0, t.owner(), cfg).await;
    t.exec("INSERT INTO permits (id, guild_id, name, perms, whitelist) VALUES ($1, $1, 'Staff', '{}', '{automod}')")
        .await;
    t.exec("INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES ($1, $1, 556)")
        .await;
    t.set(|m| {
        m.members.insert((gid.get(), t.base + 5), vec![556]);
        for u in 6..=8 {
            m.members.insert((gid.get(), t.base + u), vec![]);
        }
    });
    Some(t)
}

fn post(t: &T, id: &str, user: u64, content: &str) -> MessageCreate {
    create(msg(
        json!({"guild_id": t.g(0).to_string(), "id": id, "content": content,
        "author": {"id": user.to_string(), "username": "x", "discriminator": "0",
            "avatar": "0123456789abcdef0123456789abcdef"}}),
    ))
}

/// Heat already over the max, as after a spam burst.
fn hot() -> brim_automod::heat::HeatState {
    brim_automod::heat::HeatState {
        value: 1_000.0,
        at_ms: now_ms(),
        ..Default::default()
    }
}

const SCAM: &str = "free nitro https://discord-nitro.ru/claim";

async fn done(t: T) {
    t.exec("DELETE FROM automod_strikes WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A Trusted Admin's scam link is left alone: immune levels are exempt from every bot action.
#[tokio::test]
async fn a_trusted_admin_stays_exempt() {
    let Some(t) = scam_guild(257, Some("ban"), json!({})).await else {
        return;
    };
    t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, $1 + 7)")
        .await;
    let _ = on_message(&t.app, &post(&t, "100", t.base + 7, SCAM), false).await;
    assert_eq!(t.calls("/bans/"), 0, "no ban");
    assert_eq!(t.calls("DELETE"), 0, "kept");
    // Control: the same link from a member without a permit is acted on.
    let _ = on_message(&t.app, &post(&t, "101", t.base + 8, SCAM), false).await;
    assert!(t.calls("/bans/") >= 1, "a member is banned");
    done(t).await;
}

/// An unread level (the member lookup fails) still deletes the scam link, and punishes nobody.
#[tokio::test]
async fn an_unread_level_deletes_the_scam_and_punishes_nobody() {
    let Some(t) = scam_guild(265, Some("ban"), json!({})).await else {
        return;
    };
    t.set(|m| m.fail_member = true);
    let r = on_message(&t.app, &post(&t, "100", t.base + 8, SCAM), false).await;
    assert!(r.is_err(), "the unread level is reported");
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 1, "deleted");
    assert_eq!(t.calls("/bans/"), 0, "not banned");
    done(t).await;
}

/// A permit holder's scam link is acted on whatever the heat weight, and their exempt spam took
/// no claim that would soften it.
#[tokio::test]
async fn a_permit_holder_s_scam_is_always_acted_on() {
    let heat = json!({"heat": {"malicious": 10.0}});
    let Some(t) = scam_guild(258, None, heat).await else {
        return;
    };
    let (gid, staff) = (t.g(0), t.base + 5);
    // Their spam trips the heat, but they are exempt from it.
    t.app
        .heat
        .lock()
        .unwrap()
        .entry((gid.get(), staff))
        .or_default()
        .0 = hot();
    on_message(&t.app, &post(&t, "100", staff, "hello"), false)
        .await
        .unwrap();
    assert_eq!(t.calls("DELETE"), 0, "exempt spam is kept");
    let _ = on_message(&t.app, &post(&t, "101", staff, SCAM), false).await;
    let timeout = format!("PATCH /guilds/{gid}/members/{staff}");
    assert_eq!(
        t.calls(&timeout),
        1,
        "struck, not softened by the exempt spam"
    );
    done(t).await;
}

/// A strike for a message's spam, then a scam link edited into the same message with a Ban
/// filter: the stronger punishment lands.
#[tokio::test]
async fn a_strike_then_a_ban_on_the_same_message_escalates() {
    let Some(t) = scam_guild(259, Some("ban"), json!({})).await else {
        return;
    };
    let (gid, member) = (t.g(0), t.base + 6);
    t.app
        .heat
        .lock()
        .unwrap()
        .entry((gid.get(), member))
        .or_default()
        .0 = hot();
    let _ = on_message(&t.app, &post(&t, "100", member, "hello"), false).await;
    assert_eq!(
        t.calls(&format!("PATCH /guilds/{gid}/members/{member}")),
        1,
        "strike"
    );
    let _ = on_edit(&t.app, &post(&t, "100", member, SCAM).message).await;
    assert_eq!(
        t.calls(&format!("PUT /guilds/{gid}/bans/{member}")),
        1,
        "escalated to the ban"
    );
    done(t).await;
}

/// Three scam messages in a burst with a Warn filter give one warn; the rest are deleted.
#[tokio::test]
async fn a_burst_of_warn_hits_warns_once() {
    let Some(t) = scam_guild(260, Some("warn"), json!({})).await else {
        return;
    };
    let member = t.base + 6;
    for id in ["100", "101", "102"] {
        let _ = on_message(&t.app, &post(&t, id, member, SCAM), false).await;
    }
    let warns: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cases WHERE guild_id = $1 AND kind = 'warn'")
            .bind(t.g(0).get() as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
    assert_eq!(warns, 1);
    assert_eq!(t.calls("DELETE /channels/7/messages/"), 3);
    done(t).await;
}

/// Two passes over one message at once (a create and its image scan) ban once.
#[tokio::test]
async fn concurrent_passes_punish_once() {
    let Some(t) = scam_guild(261, Some("ban"), json!({})).await else {
        return;
    };
    let member = t.base + 8;
    let m = post(&t, "100", member, SCAM);
    let (a, b) = tokio::join!(on_message(&t.app, &m, false), on_edit(&t.app, &m.message));
    let _ = (a, b);
    assert_eq!(t.calls(&format!("PUT /guilds/{}/bans/{member}", t.g(0))), 1);
    done(t).await;
}

/// Owner decision 2026-11-16: staff's @everyone weighs as a normal message; a member's does not.
#[tokio::test]
async fn staff_mass_pings_add_no_extra_heat() {
    let Some(t) = T::new(613).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let g = t.g(0);
    t.set(|m| {
        m.members.insert((g.get(), 61), vec![]);
        m.members.insert((g.get(), 62), vec![]);
    });
    sqlx::query("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, 61)")
        .bind(g.get() as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    assert!(staff_ping(&t.app, g, Id::new(61)).await, "a Trusted Admin");
    assert!(staff_ping(&t.app, g, Id::new(t.owner())).await, "the owner");
    assert!(!staff_ping(&t.app, g, Id::new(62)).await, "a member");
    t.cleanup().await;
}

/// Audit 11-17: the owner's post never joins a crowd, so it is not deleted with one and does not
/// make two members who post the same link a crowd of three.
#[tokio::test]
async fn an_immune_post_does_not_count_towards_a_crowd() {
    let Some(t) = T::new(734).await else { return };
    let gid = t.g(0);
    t.server_config(0, t.owner(), json!({"automod": {"enabled": true}}))
        .await;
    let post = |id: &str, user: u64| MessageCreate {
        channel_type: None,
        message: msg(
            json!({"guild_id": gid.to_string(), "id": id, "content": "https://news.example/today",
            "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null}}),
        ),
    };
    let strikes = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM automod_strikes WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
    };
    let _ = on_message(&t.app, &post("100", t.owner()), false).await;
    let _ = on_message(&t.app, &post("101", t.base + 5), false).await;
    let _ = on_message(&t.app, &post("102", t.base + 6), false).await;
    assert_eq!(strikes().await, 0, "the owner's post made a crowd");
    let _ = on_message(&t.app, &post("103", t.base + 7), false).await;
    assert!(strikes().await > 0, "three members are a crowd");
    t.exec("DELETE FROM automod_strikes WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// An instant filter acts whatever its heat weight: an invite with the weight at 0 still trips.
#[tokio::test]
async fn an_instant_filter_acts_at_weight_zero() {
    let Some(t) = T::new(110).await else { return };
    let gid = t.g(0);
    let cfg = json!({"automod": {"enabled": true, "heat": {"invite": 0.0},
        "filters": {"invites": {"enabled": true, "action": "delete"}}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.members.insert((gid.get(), t.base + 6), vec![]);
    });
    let _ = on_message(
        &t.app,
        &post(&t, "100", t.base + 6, "join discord.gg/abc"),
        false,
    )
    .await;
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 1, "deleted");
    done(t).await;
}

/// The automod permit skips spam heat only (owner decision Q30): its holder's invite still goes.
#[tokio::test]
async fn the_automod_permit_does_not_cover_invites() {
    let extra = json!({"filters": {"scam_links": {"enabled": true},
        "invites": {"enabled": true, "action": "delete"}}});
    let Some(t) = scam_guild(111, None, extra).await else {
        return;
    };
    let staff = t.base + 5;
    let _ = on_message(
        &t.app,
        &post(&t, "100", staff, "join discord.gg/abc"),
        false,
    )
    .await;
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 1, "deleted");
    done(t).await;
}

/// Another bot's scam link is deleted and logged, nobody punished; its other posts get no heat
/// and no other filter (owner decision Q29).
#[tokio::test]
async fn another_bot_loses_a_scam_and_nothing_else() {
    let extra = json!({"filters": {"scam_links": {"enabled": true, "action": "ban"},
        "invites": {"enabled": true}}});
    let Some(t) = scam_guild(112, Some("ban"), extra).await else {
        return;
    };
    let bot = |id: &str, content: &str| {
        msg(
            json!({"guild_id": t.g(0).to_string(), "id": id, "content": content,
            "author": {"id": "61", "username": "bot", "discriminator": "0", "avatar": null, "bot": true}}),
        )
    };
    on_bot_message(&t.app, &bot("100", SCAM)).await.unwrap();
    on_bot_message(&t.app, &bot("101", "join discord.gg/abc"))
        .await
        .unwrap();
    assert_eq!(
        t.calls("DELETE /channels/7/messages/100"),
        1,
        "the scam goes"
    );
    assert_eq!(
        t.calls("DELETE /channels/7/messages/101"),
        0,
        "an invite stays"
    );
    assert_eq!(t.calls("/bans/"), 0, "nobody banned");
    done(t).await;
}

/// With Monitor Webhooks off a webhook's scam link is still deleted (owner decision Q28).
#[tokio::test]
async fn an_unmonitored_webhook_still_loses_a_scam() {
    let extra = json!({"monitor_webhooks": false});
    let Some(t) = scam_guild(113, Some("ban"), extra).await else {
        return;
    };
    let hook = create(msg(
        json!({"guild_id": t.g(0).to_string(), "id": "100", "content": SCAM,
        "webhook_id": "9",
        "author": {"id": "9", "username": "hook", "discriminator": "0000", "avatar": null, "bot": true}}),
    ));
    on_message(&t.app, &hook, false).await.unwrap();
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 1, "deleted");
    assert_eq!(t.calls("/bans/"), 0, "no ban");
    done(t).await;
}

/// An NSFW image the catch-up sweep found is deleted and logged, nobody punished (owner decision
/// Q32); a live hit is punished.
#[tokio::test]
async fn a_swept_nsfw_image_is_only_deleted() {
    let Some(t) = T::new(114).await else { return };
    let gid = t.g(0);
    let cfg = json!({"automod": {"enabled": true,
        "filters": {"nsfw_images": {"enabled": true, "action": "ban"}}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.members.insert((gid.get(), t.base + 6), vec![]);
    });
    let m = |id: &str| post(&t, id, t.base + 6, "").message;
    on_nsfw_image(&t.app, &m("100"), true).await.unwrap();
    assert_eq!(t.calls("DELETE /channels/7/messages/100"), 1, "deleted");
    assert_eq!(t.calls("/bans/"), 0, "the sweep bans nobody");
    let _ = on_nsfw_image(&t.app, &m("101"), false).await;
    assert!(t.calls("/bans/") >= 1, "a live hit is banned");
    done(t).await;
}

/// A reply pings its author, but only a mention in the text counts as one.
#[test]
fn a_reply_ping_is_no_mention() {
    let user = |id: &str| json!({"id": id, "username": "x", "discriminator": "0", "avatar": null, "public_flags": 0});
    let replied = json!({"id": "90", "channel_id": "7", "type": 0, "content": "", "author": user("51"),
        "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
        "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
        "embeds": [], "pinned": false});
    let reply = |content: &str| {
        msg(
            json!({"content": content, "mentions": [user("51"), user("52")],
            "referenced_message": replied}),
        )
    };
    assert_eq!(
        pinged_users(&reply("hi <@52>")),
        1,
        "the replied author does not count"
    );
    assert_eq!(
        pinged_users(&reply("hi <@52> <@51>")),
        2,
        "named in the text, it counts"
    );
    assert_eq!(pinged_users(&msg(json!({"mentions": [user("51")]}))), 1);
}

/// With a scam link and spam in one message, the scam filter's own action decides.
#[test]
fn the_strongest_instant_filter_decides() {
    let mut f = FiltersCfg::default();
    f.scam_links.action = Some(FilterAction::Ban);
    f.invites.action = Some(FilterAction::Delete);
    let pick = |parts| {
        tripped_filter(&Breakdown { parts }, &f, false)
            .unwrap()
            .0
            .action
    };
    assert_eq!(
        pick(vec![("malicious", 1.0), ("emojis", 108.0)]),
        Some(FilterAction::Ban)
    );
    assert_eq!(
        pick(vec![("invites", 100.0), ("malicious", 0.0)]),
        Some(FilterAction::Ban)
    );
}

/// A Discord AutoMod Timeout makes a case, as any punishment does.
#[tokio::test]
async fn a_native_timeout_makes_a_case() {
    let Some(t) = T::new(115).await else { return };
    let g = t.g(0).get();
    t.server_config(
        0,
        t.owner(),
        json!({"discord_automod": {"actions": {"77": ["timeout"]}}}),
    )
    .await;
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["x"])]);
        m.members.insert((g, t.base + 6), vec![]);
    });
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    crate::native::on_native_hit(&t.app, &native_hit(g, 77, t.base + 6))
        .await
        .unwrap();
    assert_eq!(
        t.count("SELECT count(*) FROM cases WHERE guild_id = $1 AND kind = 'timeout'")
            .await,
        1
    );
    t.cleanup().await;
}

/// The golden channel reads the writer's level from the message, without a member read.
#[tokio::test]
async fn the_golden_channel_reads_no_member() {
    let Some(t) = T::new(116).await else { return };
    let gid = t.g(0);
    t.server_config(
        0,
        t.owner(),
        json!({"catch": {"enabled": true, "channel": "7", "action": "Log"}}),
    )
    .await;
    let user = t.base + 6;
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![]);
    });
    let m = create(msg(json!({"guild_id": gid.to_string(),
        "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null},
        "member": {"deaf": false, "mute": false, "flags": 0, "pending": false, "roles": [],
            "joined_at": "2026-01-01T00:00:00.000000+00:00"}})));
    // Test mode punishes nobody, so every read here is the level's.
    assert!(!crate::catch::on_message(&t.app, &m).await.unwrap());
    assert_eq!(
        t.calls(&format!("GET /guilds/{gid}/members/{user}")),
        0,
        "no member read for the level"
    );
    t.cleanup().await;
}

/// The log messages sent to channel 88 that hold `what`.
fn logged(t: &T, what: &str) -> usize {
    let m = t.mock.lock().unwrap();
    let sent = m
        .log
        .iter()
        .filter(|l| l.contains("POST /channels/88/messages"));
    sent.filter(|l| l.contains(what)).count()
}

/// No message is deleted, nobody is punished or told, and nothing is saved about anyone.
async fn nothing_done(t: &T) {
    for call in ["DELETE", "PATCH", "PUT", "/users/@me/channels"] {
        assert_eq!(t.calls(call), 0, "{call}");
    }
    for sql in [
        "SELECT count(*) FROM automod_strikes WHERE guild_id = $1",
        "SELECT count(*) FROM cases WHERE guild_id = $1",
        "SELECT count(*) FROM raider_actions WHERE guild_id = $1",
        "SELECT count(*) FROM scheduled_jobs WHERE guild_id = $1",
    ] {
        assert_eq!(t.count(sql).await, 0, "{sql}");
    }
}

/// Sends the Auto Mod log of server 0 to channel 88, which the mock then answers.
fn log_channel(t: &T) {
    t.app.log_public.lock().unwrap().insert(
        (t.g(0), twilight_model::id::Id::new(88)),
        (false, std::time::Instant::now()),
    );
}

/// Test mode logs what each filter action and a heat strike would do, and does none of it.
#[tokio::test]
async fn test_mode_only_logs_filters_and_strikes() {
    for (n, action, what) in [
        (442, "delete", "Delete the message"),
        (443, "warn", "Warn the member and delete the message"),
        (444, "timeout", "Time out the member for"),
        (445, "kick", "Kick the member and delete the message"),
        (446, "ban", "Ban the member and delete the message"),
    ] {
        let extra = json!({"test_mode": true, "auto_lockdown": {"enabled": true, "strikes": 1}});
        let Some(t) = scam_guild(n, Some(action), extra).await else {
            return;
        };
        t.exec(
            "UPDATE guild_config SET config = config || '{\"logging\": {\"fallback\": \"88\"}}' WHERE guild_id = $1",
        )
        .await;
        log_channel(&t);
        let member = t.base + 6;
        on_message(&t.app, &post(&t, "100", member, SCAM), false)
            .await
            .unwrap();
        assert_eq!(logged(&t, what), 1, "{action}");
        assert_eq!(logged(&t, "None, test mode only logs"), 1, "{action}");
        // Heat over the max: a strike.
        let other = t.base + 7;
        t.app
            .heat
            .lock()
            .unwrap()
            .entry((t.g(0).get(), other))
            .or_default()
            .0 = hot();
        on_message(&t.app, &post(&t, "101", other, "hello"), false)
            .await
            .unwrap();
        assert_eq!(logged(&t, &other.to_string()), 1, "the strike is logged");
        nothing_done(&t).await;
        done(t).await;
    }
}

/// Test mode holds back a crowd's punishment and the mention lockdown, and logs them.
#[tokio::test]
async fn test_mode_only_logs_a_crowd_and_a_mention_lock() {
    let Some(t) = T::new(447).await else { return };
    let gid = t.g(0);
    let cfg = json!({"logging": {"fallback": "88"},
        "automod": {"enabled": true, "test_mode": true,
            "auto_lockdown": {"enabled": true, "mention_count": 2}}});
    t.server_config(0, t.owner(), cfg).await;
    log_channel(&t);
    t.set(|m| {
        for u in 5..=8 {
            m.members.insert((gid.get(), t.base + u), vec![]);
        }
    });
    for (id, u) in [("100", 5), ("101", 6), ("102", 7)] {
        let m = post(&t, id, t.base + u, "https://news.example/today");
        on_message(&t.app, &m, false).await.unwrap();
    }
    for u in 5..=7 {
        assert_eq!(logged(&t, &(t.base + u).to_string()), 1, "crowd member {u}");
    }
    let who = |u: u64| json!({"id": u.to_string(), "username": "y", "discriminator": "0", "avatar": null, "public_flags": 0});
    for (id, u) in [("103", 7), ("104", 8), ("105", 8)] {
        let mut m = post(&t, id, t.base + u, "hi");
        m.message = msg(
            json!({"guild_id": gid.to_string(), "id": id, "content": "hi",
            "mentions": [who(1), who(2), who(3)],
            "author": {"id": (t.base + u).to_string(), "username": "x", "discriminator": "0",
                "avatar": "0123456789abcdef0123456789abcdef"}}),
        );
        on_message(&t.app, &m, false).await.unwrap();
    }
    assert_eq!(logged(&t, "Lock the server"), 1, "logged once");
    nothing_done(&t).await;
    done(t).await;
}

/// Test mode also holds back Brim's own actions on a Discord AutoMod rule.
#[tokio::test]
async fn test_mode_only_logs_a_native_hit() {
    let Some(t) = T::new(448).await else { return };
    let g = t.g(0).get();
    t.server_config(
        0,
        t.owner(),
        json!({"logging": {"fallback": "88"}, "automod": {"test_mode": true},
            "discord_automod": {"actions": {"77": ["timeout"]}}}),
    )
    .await;
    log_channel(&t);
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["x"])]);
        m.members.insert((g, t.base + 6), vec![]);
    });
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    crate::native::on_native_hit(&t.app, &native_hit(g, 77, t.base + 6))
        .await
        .unwrap();
    assert_eq!(logged(&t, "timeout"), 1);
    nothing_done(&t).await;
    done(t).await;
}

/// Brim's own Discord AutoMod rule gets no words in test mode, so Discord blocks nothing for it.
#[test]
fn test_mode_empties_the_keyword_rule() {
    let mut am: AutomodCfg = serde_json::from_value(json!({"enabled": true,
        "filters": {"words": {"strict": ["scam"], "use_discord_automod": true}}}))
    .unwrap();
    assert!(!rule_lists(&am).0.is_empty());
    am.test_mode = true;
    assert_eq!(rule_lists(&am), (vec![], vec![]));
}

/// Turns the Auto Mod test mode of server 0 off, as a dashboard save does.
async fn end_test_mode(t: &T) {
    t.exec("UPDATE guild_config SET config = jsonb_set(config, '{automod,test_mode}', 'false') WHERE guild_id = $1")
        .await;
    t.app.forget_cfg(t.g(0).get());
}

/// What test mode saw holds nothing back once it is off: the same message edited and a new one
/// in the same burst are punished, and pings from before do not count.
#[tokio::test]
async fn the_end_of_test_mode_starts_fresh() {
    let Some(t) = scam_guild(451, Some("ban"), json!({"test_mode": true})).await else {
        return;
    };
    let (gid, a, b) = (t.g(0), t.base + 6, t.base + 7);
    let _ = on_message(&t.app, &post(&t, "100", a, SCAM), false).await;
    let _ = on_message(&t.app, &post(&t, "101", b, SCAM), false).await;
    let old = t.base + 8;
    t.app
        .pings
        .lock()
        .unwrap()
        .entry((gid.get(), old))
        .or_default()
        .on_mentions(500, now_ms(), 1, 3_600_000);
    assert_eq!(t.calls("/bans/"), 0);
    end_test_mode(&t).await;
    let _ = on_edit(&t.app, &post(&t, "100", a, &format!("{SCAM} now")).message).await;
    assert_eq!(
        t.calls(&format!("PUT /guilds/{gid}/bans/{a}")),
        1,
        "the edit"
    );
    let _ = on_message(&t.app, &post(&t, "102", b, SCAM), false).await;
    assert_eq!(
        t.calls(&format!("PUT /guilds/{gid}/bans/{b}")),
        1,
        "the burst"
    );
    assert!(!t.app.pings.lock().unwrap().contains_key(&(gid.get(), old)));
    done(t).await;
}

/// A custom message that Brim sends with a webhook name is not judged, also when the gateway brings
/// it before the send is done and when its link preview comes. Another post of the same webhook is.
#[tokio::test]
async fn a_custom_message_with_a_webhook_name_is_not_judged() {
    let Some(t) = T::new(317).await else { return };
    let gid = t.g(0);
    let (hook, ch) = (t.base + 20, t.base + 21);
    let cfg = json!({"whitelist": {"webhooks": [hook.to_string()]},
        "automod": {"enabled": true, "filters": {"invites": {"enabled": true}}}});
    t.server_config(0, t.owner(), cfg).await;
    sqlx::query("INSERT INTO message_webhooks (channel_id, guild_id, webhook_id, token) VALUES ($1, $2, $3, 't')")
        .bind(ch as i64)
        .bind(gid.get() as i64)
        .bind(hook as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    let send: i64 = sqlx::query_scalar(
        "WITH e AS (INSERT INTO embeds (guild_id, name, message, updated_by) VALUES ($1, 'G', '{}', 1) RETURNING id)
         INSERT INTO message_sends (embed_id, guild_id, channel_id, body, sent_by, detail)
         SELECT id, $1, $2, '{}', 1, '' FROM e RETURNING id",
    )
    .bind(gid.get() as i64)
    .bind(ch as i64)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    let post = |id: u64| {
        msg(
            json!({"guild_id": gid.to_string(), "id": id.to_string(), "channel_id": ch.to_string(),
            "content": "join discord.gg/abc", "webhook_id": hook.to_string(),
            "author": {"id": hook.to_string(), "username": "n", "discriminator": "0000", "avatar": null, "bot": true}}),
        )
    };
    let (ours, other) = (t.base + 30, t.base + 31);
    let first = create(post(ours));
    let saved = async {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        sqlx::query("UPDATE message_sends SET posted_id = $2, webhook_id = $3 WHERE id = $1")
            .bind(send)
            .bind(ours as i64)
            .bind(hook as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
    };
    let (judged, ()) = tokio::join!(on_message(&t.app, &first, false), saved);
    judged.unwrap();
    on_edit(&t.app, &post(ours)).await.unwrap();
    on_message(&t.app, &create(post(other)), false)
        .await
        .unwrap();
    let deletes = |id: u64| t.calls(&format!("DELETE /channels/{ch}/messages/{id}"));
    assert_eq!((deletes(ours), deletes(other)), (0, 1));
    t.cleanup().await;
}

/// A kick and a ban by a Discord AutoMod rule make one case and one Auto Mod log each, like a
/// timeout. Two hits at once, or a member that another part of Brim removed first, add nothing.
#[tokio::test]
async fn a_native_kick_and_ban_make_one_case_and_one_log() {
    let Some(t) = T::new(318).await else { return };
    let gid = t.g(0);
    let g = gid.get();
    for (i, (action, title)) in [("kick", "has been kicked!"), ("ban", "has been banned!")]
        .into_iter()
        .enumerate()
    {
        t.cleanup().await;
        let cfg = json!({"discord_automod": {"actions": {"77": [action]}},
            "logging": {"routes": {"auto_mod": "88", "join_gate": "89"}}});
        t.server_config(0, t.owner(), cfg).await;
        t.app.forget_cfg(g);
        let private = (false, std::time::Instant::now());
        for ch in [88, 89] {
            let mut known = t.app.log_public.lock().unwrap();
            known.insert((gid, Id::new(ch)), private);
        }
        let (user, gone) = (t.base + 40 + i as u64, t.base + 50 + i as u64);
        t.set(|m| {
            m.log.clear();
            m.rules.insert(g, vec![native_rule(g, &["x"])]);
            m.members.insert((g, user), vec![]);
        });
        t.ban(0, gone, "join raid");
        crate::native::on_guild_create(&t.app, gid).await.unwrap();
        let hit = native_hit(g, 77, user);
        let (a, b) = tokio::join!(
            crate::native::on_native_hit(&t.app, &hit),
            crate::native::on_native_hit(&t.app, &hit)
        );
        a.unwrap();
        b.unwrap();
        crate::native::on_native_hit(&t.app, &native_hit(g, 77, gone))
            .await
            .unwrap();
        let kinds: Vec<(String, i64)> =
            sqlx::query_as("SELECT kind, user_id FROM cases WHERE guild_id = $1")
                .bind(g as i64)
                .fetch_all(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(kinds, [(action.to_string(), user as i64)]);
        assert_eq!(t.calls(title), 1, "{action}");
        assert_eq!(t.calls("POST /channels/89/messages"), 0, "no Join Gate log");
    }
    t.cleanup().await;
}

/// Staff lift a temp ban or a long timeout in the Discord app: the job that ends or renews it goes.
/// A newer job, a verification retry and Brim's own entry change nothing.
#[tokio::test]
async fn a_lift_in_discord_drops_the_older_job() {
    let Some(t) = T::new(319).await else { return };
    let (gid, user) = (t.g(0), t.base + 5);
    t.server_config(0, t.owner(), json!({})).await;
    let entry = |(kind, value): (u16, &str), by: u64, at_ms: i64| {
        let changes = match kind {
            24 => {
                json!([{"key": "communication_disabled_until", value: "2099-01-01T00:00:00+00:00"}])
            }
            _ => json!([]),
        };
        serde_json::from_value(json!({
            "id": (((at_ms - 1_420_070_400_000) as u64) << 22).to_string(), "action_type": kind,
            "guild_id": gid.to_string(), "target_id": user.to_string(), "user_id": by.to_string(),
            "reason": null, "changes": changes}))
        .unwrap()
    };
    let left = async |kind: &str| -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2")
            .bind(gid.get() as i64)
            .bind(kind)
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
    };
    let now = now_ms();
    // A new timeout replaces the older one just as a lift does.
    for (kind, entry_kind) in [
        ("unban", (23, "")),
        ("timeout_renew", (24, "old_value")),
        ("timeout_renew", (24, "new_value")),
    ] {
        let job = json!({"user": user, "until_secs": now / 1000 + 999_999});
        let at = now / 1000 + 9_999;
        brim_core::jobs::enqueue(&t.app.pool, gid.get() as i64, kind, job, at)
            .await
            .unwrap();
        let me = crate::test_support::ME;
        for (by, at_ms) in [(me, now + 60_000), (t.owner(), now - 60_000)] {
            crate::modstats::on_audit(&t.app, &entry(entry_kind, by, at_ms))
                .await
                .unwrap();
            assert_eq!(
                left(kind).await,
                1,
                "{kind}: Brim's own, or the job is newer"
            );
        }
        let retry = json!({"user": user, "verify_retry": true});
        brim_core::jobs::enqueue(&t.app.pool, gid.get() as i64, "unban", retry, at)
            .await
            .unwrap();
        crate::modstats::on_audit(&t.app, &entry(entry_kind, t.owner(), now + 60_000))
            .await
            .unwrap();
        assert_eq!(left("timeout_renew").await, 0);
        assert_eq!(
            t.take("unban").await.len(),
            1,
            "the verification retry stays"
        );
    }
    t.exec("DELETE FROM mod_actions WHERE guild_id = $1").await;
    t.cleanup().await;
}

/// These members are in the server, below Brim, and Brim may do everything there.
fn removable(t: &T, users: &[u64]) {
    let g = t.g(0).get();
    t.set(|m| m.members.extend(users.iter().map(|u| ((g, *u), vec![]))));
    t.cache_channels(0, &[]);
}

/// What the member was told: the DMs of the mock, and where the first stands before the call `act`.
fn told(t: &T, act: &str) -> (Vec<String>, bool) {
    let m = t.mock.lock().unwrap();
    let dm = |l: &&String| l.starts_with("POST /channels/77/messages");
    let place = |f: &dyn Fn(&&String) -> bool| m.log.iter().position(|l| f(&l));
    let first = match (place(&dm), place(&|l| l.starts_with(act))) {
        (Some(d), Some(a)) => d < a,
        _ => false,
    };
    (m.log.iter().filter(dm).cloned().collect(), first)
}

/// A filter's own punishment tells the member once, also in a burst: a kick or ban before it lands.
/// The switch for punishment DMs and the one for the reason count here too.
#[tokio::test]
async fn a_filter_punishment_tells_the_member_once() {
    for (n, action, first, says) in [
        (129, "warn", false, "You got a warning in"),
        (134, "timeout", false, "timed out by automod"),
        (135, "kick", true, "You were removed from"),
        (136, "ban", true, "You can no longer join"),
    ] {
        let Some(t) = scam_guild(n, Some(action), json!({})).await else {
            return;
        };
        let (g, u) = (t.g(0).get(), t.base + 6);
        removable(&t, &[u, u + 1, u + 2]);
        let act = match action {
            "ban" => format!("PUT /guilds/{g}/bans/{u}"),
            "kick" => format!("DELETE /guilds/{g}/members/{u}"),
            "timeout" => format!("PATCH /guilds/{g}/members/{u}"),
            _ => "none".into(),
        };
        for id in ["100", "101", "102"] {
            let _ = on_message(&t.app, &post(&t, id, u, SCAM), false).await;
        }
        let (dms, before) = told(&t, &act);
        assert_eq!(dms.len(), 1, "{action}: {dms:?}");
        assert!(dms[0].contains(says), "{dms:?}");
        assert!(dms[0].contains("scam"), "the reason: {dms:?}");
        assert!(!dms[0].contains("Moderator"), "{dms:?}");
        assert_eq!(before, first, "{action}");
        assert_eq!(t.calls(&act), usize::from(action != "warn"), "{action}");
        let set = async |v: Value| {
            sqlx::query("UPDATE guild_config SET config = config || $2 WHERE guild_id = $1")
                .bind(g as i64)
                .bind(json!({ "misc": v }))
                .execute(&t.app.pool)
                .await
                .unwrap();
            t.app.forget_cfg(g);
        };
        set(json!({"show_reason_on_auto": false})).await;
        let _ = on_message(&t.app, &post(&t, "103", u + 1, SCAM), false).await;
        let (dms, _) = told(&t, &act);
        assert_eq!(dms.len(), 2, "{action}");
        assert!(
            dms[1].contains(says) && !dms[1].contains("eason"),
            "{dms:?}"
        );
        set(json!({"always_dm": false})).await;
        let _ = on_message(&t.app, &post(&t, "104", u + 2, SCAM), false).await;
        assert_eq!(told(&t, &act).0.len(), 2, "{action}: switched off");
        done(t).await;
    }
}

/// A DM that hangs holds a ban back for [`AUTO_DM_WAIT`], not until Discord answers.
#[tokio::test]
async fn a_hanging_dm_does_not_hold_the_ban() {
    let Some(t) = scam_guild(137, Some("ban"), json!({})).await else {
        return;
    };
    removable(&t, &[t.base + 6]);
    t.set(|m| m.slow = vec![("/users/@me/channels".into(), 20_000)]);
    let start = std::time::Instant::now();
    let _ = on_message(&t.app, &post(&t, "100", t.base + 6, SCAM), false).await;
    assert_eq!(t.calls("/bans/"), 1);
    let held = start.elapsed();
    assert!(held >= AUTO_DM_WAIT && held < std::time::Duration::from_secs(10));
    done(t).await;
}

/// Brim's own punishment for a Discord AutoMod rule tells the member too. Who left already gets no
/// DM about a kick.
#[tokio::test]
async fn a_native_punishment_tells_the_member() {
    for (n, action, first) in [
        (138, "warn", false),
        (139, "timeout", false),
        (142, "kick", true),
        (143, "ban", true),
    ] {
        let Some(t) = T::new(n).await else { return };
        let (g, u) = (t.g(0).get(), t.base + 6);
        let cfg = json!({"discord_automod": {"actions": {"77": [action]}}});
        t.server_config(0, t.owner(), cfg).await;
        t.set(|m| {
            m.rules.insert(g, vec![native_rule(g, &["x"])]);
        });
        removable(&t, &[u]);
        let native = crate::native::on_guild_create(&t.app, t.g(0)).await;
        native.unwrap();
        let _ = crate::native::on_native_hit(&t.app, &native_hit(g, 77, u)).await;
        let act = match action {
            "ban" => "PUT /guilds/",
            "kick" => "DELETE /guilds/",
            _ => "PATCH /guilds/",
        };
        let (dms, before) = told(&t, act);
        assert_eq!(dms.len(), 1, "{action}: {dms:?}");
        assert!(dms[0].contains("Discord AutoMod rule"), "{dms:?}");
        assert_eq!(before, first, "{action}");
        if action == "timeout" {
            let _ = crate::native::on_native_hit(&t.app, &native_hit(g, 77, u)).await;
            assert_eq!(told(&t, act).0.len(), 1, "one burst");
            assert_eq!(t.calls(act), 1, "one burst");
        }
        if action == "kick" {
            let _ = crate::native::on_native_hit(&t.app, &native_hit(g, 77, t.base + 9)).await;
            assert_eq!(told(&t, act).0.len(), 1, "not in the server");
        }
        t.cleanup().await;
    }
}

/// Only a ban and a timeout of more than 5 minutes can be appealed.
#[test]
fn what_a_member_can_appeal() {
    let can = [Told::Ban, Told::Timeout(301)];
    let not = [Told::Timeout(300), Told::Warn, Told::Kick];
    assert!(can.iter().all(|t| t.appeals()) && !not.iter().any(|t| t.appeals()));
}

/// No DM tells of a kick or ban that Discord refuses: of the owner, of someone gone, or without
/// Brim's permission.
#[tokio::test]
async fn a_punishment_that_cannot_work_is_not_told() {
    use brim_automod::join::Action::{Ban, Kick};
    let Some(t) = T::new(147).await else { return };
    let (g, u) = (t.g(0), Id::new(t.base + 6));
    removable(&t, &[u.get(), t.owner()]);
    assert!(may_remove(&t.app, g, u, Kick).await);
    assert!(!may_remove(&t.app, g, Id::new(t.owner()), Kick).await);
    assert!(!may_remove(&t.app, g, Id::new(t.base + 9), Ban).await);
    {
        let mut all = t.app.guilds.lock().unwrap();
        let info = std::sync::Arc::get_mut(all.get_mut(&g).unwrap()).unwrap();
        info.bot_perms = 1 << 1;
    }
    assert!(may_remove(&t.app, g, u, Kick).await);
    assert!(!may_remove(&t.app, g, u, Ban).await);
    t.cleanup().await;
}

/// The others in a crowd sent the text only: images that the last sender added count for the last
/// sender alone.
#[tokio::test]
async fn a_crowd_does_not_pay_for_the_sender_s_images() {
    let Some(t) = T::new(876).await else { return };
    let gid = t.g(0);
    let cfg = json!({"automod": {"enabled": true,
        "filters": {"attachments": {"enabled": true, "action": "ban"}}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        for u in 5..=7 {
            m.members.insert((gid.get(), t.base + u), vec![]);
        }
    });
    for (id, u) in [("100", 5), ("101", 6), ("102", 7)] {
        let mut m = post(&t, id, t.base + u, "https://news.example/today");
        if u == 7 {
            m.attachments = (1..=5)
                .map(|i| {
                    serde_json::from_value(json!({"id": i.to_string(), "filename": "a.png",
                        "content_type": "image/png", "size": 1, "url": "https://x.example/a.png",
                        "proxy_url": "https://x.example/a.png"}))
                    .unwrap()
                })
                .collect();
        }
        on_message(&t.app, &m, false).await.unwrap();
    }
    for (u, bans) in [(5, 0), (6, 0), (7, 1)] {
        let ban = format!("PUT /guilds/{gid}/bans/{}", t.base + u);
        assert_eq!(t.calls(&ban), bans, "crowd member {u}");
    }
    done(t).await;
}

/// The others in a crowd get the filter's own action, as the member who tripped it does.
#[tokio::test]
async fn a_crowd_gets_the_filter_s_own_action() {
    let Some(t) = T::new(870).await else { return };
    let gid = t.g(0);
    let cfg = json!({"automod": {"enabled": true,
        "filters": {"similar": {"enabled": true, "action": "ban"}}}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        for u in 5..=7 {
            m.members.insert((gid.get(), t.base + u), vec![]);
        }
    });
    for (id, u) in [("100", 5), ("101", 6), ("102", 7)] {
        let m = post(&t, id, t.base + u, "https://news.example/today");
        on_message(&t.app, &m, false).await.unwrap();
    }
    for u in 5..=7 {
        let ban = format!("PUT /guilds/{gid}/bans/{}", t.base + u);
        assert_eq!(t.calls(&ban), 1, "crowd member {u}");
    }
    assert_eq!(
        t.count("SELECT count(*) FROM automod_strikes WHERE guild_id = $1")
            .await,
        0,
        "the filter's action replaces the strikes"
    );
    done(t).await;
}

/// A Discord rule's own timeout is no punishment of Brim's: the hit still gets its case. Brim's
/// own timeout covers the rest of the burst.
#[tokio::test]
async fn a_rule_s_own_timeout_keeps_brim_s_case() {
    let Some(t) = T::new(878).await else { return };
    let g = t.g(0).get();
    t.server_config(
        0,
        t.owner(),
        json!({"discord_automod": {"actions": {"77": ["timeout"]}}}),
    )
    .await;
    // As long as the default timeout, which is what Brim would give.
    let until = chrono::Utc::now() + chrono::Duration::days(28);
    let until = until.format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
    t.set(|m| {
        m.rules.insert(g, vec![native_rule(g, &["x"])]);
        m.members.insert((g, t.base + 6), vec![]);
        m.timeouts.insert((g, t.base + 6), until);
    });
    crate::native::on_guild_create(&t.app, t.g(0))
        .await
        .unwrap();
    for _ in 0..2 {
        crate::native::on_native_hit(&t.app, &native_hit(g, 77, t.base + 6))
            .await
            .unwrap();
    }
    assert_eq!(
        t.count("SELECT count(*) FROM cases WHERE guild_id = $1 AND kind = 'timeout'")
            .await,
        1
    );
    t.cleanup().await;
}
