use super::*;
use crate::test_support::{ME, T};
use brim_core::reaction_roles::{Item, Pick};
use serde_json::json;

const POST_MSG: u64 = 700;
const USER: u64 = 4_000;

fn item(role: u64, emoji: &str) -> Item {
    Item {
        role: Id::new(role),
        label: String::new(),
        description: String::new(),
        emoji: emoji.into(),
    }
}

fn menu(style: Style, roles: &[u64]) -> Menu {
    Menu {
        style,
        items: roles.iter().map(|r| item(*r, "")).collect(),
        ..Menu::default()
    }
}

/// Server 0 with the module on, a few roles (13 may do anything), the bot above them, and `USER`.
async fn setup(t: &T, cfg: Value, style: Style, roles: &[u64], member: &[u64]) -> i64 {
    let g = t.g(0).get();
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.roles.insert(
            g,
            vec![
                (g, false, 0, 0),
                (100, false, 8, 10),
                (11, false, 0, 2),
                (12, false, 0, 3),
                (13, false, 8, 4),
                (50, false, 0, 1),
            ],
        );
        m.members.insert((g, ME), vec![100]);
        m.members.insert((g, USER), member.to_vec());
    });
    t.app.invalidate_guild(t.g(0));
    let mut m = menu(style, roles);
    if style == Style::Reaction {
        m.items = vec![item(roles[0], "🎫"), item(roles[1], "🎮")];
    }
    let id = store::save(&t.app.pool, g as i64, None, "Roles", None, &[m])
        .await
        .unwrap()
        .unwrap();
    store::record_post(&t.app.pool, g as i64, id, 5, POST_MSG as i64)
        .await
        .unwrap();
    id
}

fn on() -> Value {
    json!({"reaction_roles": {"enabled": true}})
}

fn message(id: &str) -> Value {
    json!({"id": POST_MSG.to_string(), "channel_id": "5", "author": {"id": "1", "username": "u", "discriminator": "0", "avatar": null},
        "content": "", "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
        "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
        "embeds": [], "pinned": false, "type": 0,
        "components": [{"type": 1, "components": [{"type": 2, "style": 1, "label": "x", "custom_id": id}]}]})
}

fn who(roles: &[u64]) -> Value {
    json!({"user": {"id": USER.to_string(), "username": "u", "discriminator": "0", "avatar": null},
        "roles": roles.iter().map(|r| r.to_string()).collect::<Vec<_>>(),
        "joined_at": "2020-01-01T00:00:00.000000+00:00", "deaf": false, "mute": false, "flags": 0})
}

fn press_on(t: &T, id: &str, values: &[&str], roles: &[u64]) -> Interaction {
    serde_json::from_value(json!({"id": "1", "application_id": "1", "type": 3, "token": "x", "version": 1,
        "attachment_size_limit": 0, "authorizing_integration_owners": {}, "entitlements": [],
        "guild_id": t.g(0).get().to_string(), "member": who(roles), "message": message(id),
        "data": {"custom_id": id, "component_type": if id.starts_with("rr:o") { 2 } else { 3 }, "values": values}}))
    .unwrap()
}

fn reaction(t: &T, emoji: &str, roles: &[u64]) -> Value {
    json!({"user_id": USER.to_string(), "channel_id": "5", "message_id": POST_MSG.to_string(),
        "emoji": {"id": null, "name": emoji}, "guild_id": t.g(0).get().to_string(), "member": who(roles),
        "burst": false, "burst_colors": []})
}

/// Waits for the queue (it paces its role calls) until `what` shows in the mock's log.
async fn seen(t: &T, what: &str) -> bool {
    for _ in 0..100 {
        if t.calls(what) > 0 {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    eprintln!("MOCKLOG {what}: {:#?}", t.mock.lock().unwrap().log);
    false
}

fn put(t: &T, user: u64, role: u64) -> String {
    format!("PUT /guilds/{}/members/{user}/roles/{role}", t.g(0).get())
}

fn del(t: &T, user: u64, role: u64) -> String {
    format!(
        "DELETE /guilds/{}/members/{user}/roles/{role}",
        t.g(0).get()
    )
}

#[tokio::test]
async fn the_button_opens_a_private_list_with_held_roles_ticked() {
    let Some(t) = T::new(960).await else { return };
    setup(&t, on(), Style::Button, &[11, 12], &[12]).await;
    let i = press_on(&t, "rr:o:0", &[], &[12]);
    assert!(handle(&t.app, &i).await.unwrap());
    assert_eq!(t.calls("/callback"), 1);
    let body = t.mock.lock().unwrap().log.join("\n");
    assert!(body.contains(&format!("rr:l:{POST_MSG}:0")), "{body}");
    assert!(body.contains("\"default\":true"), "the held role is ticked");
    t.cleanup().await;
}

#[tokio::test]
async fn a_submitted_list_gives_and_takes_roles_through_the_queue() {
    let Some(t) = T::new(961).await else { return };
    setup(&t, on(), Style::Button, &[11, 12], &[12]).await;
    let id = format!("rr:l:{POST_MSG}:0");
    handle(&t.app, &press_on(&t, &id, &["11"], &[12]))
        .await
        .unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    assert!(seen(&t, &del(&t, USER, 12)).await);
    assert!(seen(&t, "/messages/@original").await || t.calls("callback") > 0);
    t.cleanup().await;
}

#[tokio::test]
async fn a_dangerous_role_is_skipped_at_the_pick() {
    let Some(t) = T::new(962).await else { return };
    setup(&t, on(), Style::Button, &[11, 13], &[]).await;
    let id = format!("rr:l:{POST_MSG}:0");
    handle(&t.app, &press_on(&t, &id, &["11", "13"], &[]))
        .await
        .unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    assert_eq!(t.calls(&put(&t, USER, 13)), 0);
    t.cleanup().await;
}

#[tokio::test]
async fn nothing_changes_while_the_module_is_off_or_the_post_is_forged() {
    let Some(t) = T::new(963).await else { return };
    setup(&t, json!({}), Style::Button, &[11], &[]).await;
    let id = format!("rr:l:{POST_MSG}:0");
    handle(&t.app, &press_on(&t, &id, &["11"], &[]))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(t.calls("/roles/11"), 0);
    // A list that names a message that is no post.
    t.server_config(1, t.owner(), on()).await;
    let forged = "rr:l:999:0".to_string();
    handle(&t.app, &press_on(&t, &forged, &["11"], &[]))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(t.calls("/roles/11"), 0);
    t.cleanup().await;
}

#[tokio::test]
async fn a_press_from_another_message_changes_nothing() {
    let Some(t) = T::new(903).await else { return };
    setup(&t, on(), Style::Button, &[11], &[]).await;
    // The list's id on a message that does not hold it.
    let id = format!("rr:l:{POST_MSG}:0");
    let mut i = press_on(&t, &id, &["11"], &[]);
    i.message = serde_json::from_value(message("rr:o:0")).ok();
    handle(&t.app, &i).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(t.calls(&put(&t, USER, 11)), 0);
    // From the list itself, the same pick goes through.
    handle(&t.app, &press_on(&t, &id, &["11"], &[]))
        .await
        .unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    t.cleanup().await;
}

#[tokio::test]
async fn an_unverified_member_may_not_pick() {
    let Some(t) = T::new(964).await else { return };
    let cfg = json!({"reaction_roles": {"enabled": true}, "verification": {"enabled": true, "roles": ["50"]}});
    setup(&t, cfg, Style::Button, &[11], &[]).await;
    let id = format!("rr:l:{POST_MSG}:0");
    handle(&t.app, &press_on(&t, &id, &["11"], &[]))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(t.calls(&put(&t, USER, 11)), 0);
    // Verified: the same pick goes through.
    t.set(|m| {
        m.members.insert((t.g(0).get(), USER), vec![50]);
    });
    handle(&t.app, &press_on(&t, &id, &["11"], &[50]))
        .await
        .unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    t.cleanup().await;
}

#[tokio::test]
async fn a_reaction_gives_the_role_and_taking_it_back_takes_the_role() {
    let Some(t) = T::new(965).await else { return };
    let id = setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    let add: ReactionAdd = serde_json::from_value(reaction(&t, "🎫", &[])).unwrap();
    on_reaction_add(&t.app, &add).await.unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    // The pick is recorded just after the role call: wait for it.
    for _ in 0..100 {
        if store::picked(&t.app.pool, id, 11)
            .await
            .is_ok_and(|s| !s.is_empty())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The member's reaction stays: taken off, it would take the role with it.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(t.calls("DELETE /channels/5/messages/700/reactions"), 0);
    let gone: ReactionRemove = serde_json::from_value(reaction(&t, "🎫", &[11])).unwrap();
    on_reaction_remove(&t.app, &gone).await.unwrap();
    assert!(seen(&t, &del(&t, USER, 11)).await);
    // An emoji that is no item changes nothing.
    let other: ReactionAdd = serde_json::from_value(reaction(&t, "🍕", &[])).unwrap();
    on_reaction_add(&t.app, &other).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(t.calls("/roles/12"), 0);
    t.cleanup().await;
}

#[tokio::test]
async fn a_refused_reaction_is_taken_back() {
    let Some(t) = T::new(966).await else { return };
    let cfg = json!({"reaction_roles": {"enabled": true}, "verification": {"enabled": true, "roles": ["50"]}});
    setup(&t, cfg, Style::Reaction, &[11, 12], &[]).await;
    let add: ReactionAdd = serde_json::from_value(reaction(&t, "🎫", &[])).unwrap();
    on_reaction_add(&t.app, &add).await.unwrap();
    assert!(seen(&t, "DELETE /channels/5/messages/700/reactions").await);
    assert_eq!(t.calls(&put(&t, USER, 11)), 0);
    t.cleanup().await;
}

#[tokio::test]
async fn the_catch_up_gives_the_role_to_reactions_made_while_brim_was_down() {
    let Some(t) = T::new(967).await else { return };
    let id = setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    t.set(|m| m.reacted = vec![USER]);
    catchup_job(&t.app, t.g(0), &row(json!({}))).await.unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    // The pick is kept, so a member who no longer reacts loses the role at the next catch-up.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(store::picked(&t.app.pool, id, 11)
        .await
        .unwrap()
        .contains(&(USER as i64)));
    t.set(|m| m.reacted = vec![]);
    catchup_job(&t.app, t.g(0), &row(json!({}))).await.unwrap();
    assert!(seen(&t, &del(&t, USER, 11)).await);
    // The reaction is not there, so none is taken off.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(t.calls("DELETE /channels/5/messages/700/reactions"), 0);
    t.cleanup().await;
}

/// A catch-up job with this payload and no row to save its place in.
fn row(payload: Value) -> brim_core::jobs::Job {
    brim_core::jobs::Job {
        id: 0,
        guild_id: 0,
        kind: CATCHUP_JOB.into(),
        payload,
        attempts: 1,
    }
}

/// A try after a failure goes on after the last emoji it finished (P11), not from the first.
#[tokio::test]
async fn the_catch_up_goes_on_from_its_saved_place() {
    let Some(t) = T::new(946).await else { return };
    let id = setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    t.set(|m| m.reacted = vec![USER]);
    catchup_job(&t.app, t.g(0), &row(json!({"post": id, "item": 0})))
        .await
        .unwrap();
    assert!(seen(&t, &put(&t, USER, 12)).await);
    assert_eq!(t.calls(&put(&t, USER, 11)), 0);
    t.cleanup().await;
}

#[tokio::test]
async fn join_question_roles_wait_until_the_member_verifies() {
    let Some(t) = T::new(968).await else { return };
    let cfg = json!({"verification": {"enabled": true, "roles": ["50"]}});
    t.server_config(0, t.owner(), cfg).await;
    let g = t.g(0).get();
    t.set(|m| {
        m.roles.insert(
            g,
            vec![
                (g, false, 0, 0),
                (100, false, 8, 10),
                (11, false, 0, 2),
                (50, false, 0, 1),
            ],
        );
        m.members.insert((g, ME), vec![100]);
        m.members.insert((g, USER), vec![11]);
    });
    t.app.invalidate_guild(t.g(0));
    sqlx::query(
        "INSERT INTO unpermittable_roles (guild_id, role_id, source) VALUES ($1, 11, 'onboarding')",
    )
    .bind(g as i64)
    .execute(&t.app.pool)
    .await
    .unwrap();
    hold_join_roles(&t.app, t.g(0), Id::new(USER), false, &[Id::new(11)])
        .await
        .unwrap();
    assert_eq!(t.calls(&del(&t, USER, 11)), 1);
    give_back(&t.app, t.g(0), Id::new(USER)).await.unwrap();
    assert_eq!(t.calls(&put(&t, USER, 11)), 1);
    // Nothing is held twice.
    give_back(&t.app, t.g(0), Id::new(USER)).await.unwrap();
    assert_eq!(t.calls(&put(&t, USER, 11)), 1);
    t.cleanup().await;
}

#[tokio::test]
async fn held_join_question_roles_stay_when_the_role_check_fails() {
    let Some(t) = T::new(663).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let g = t.g(0).get();
    sqlx::query("INSERT INTO rr_held_roles (guild_id, user_id, roles) VALUES ($1, $2, '{11}')")
        .bind(g as i64)
        .bind(USER as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    t.set(|m| m.fail_at = Some(format!("GET /guilds/{g}")));
    assert!(give_back(&t.app, t.g(0), Id::new(USER)).await.is_err());
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM rr_held_roles WHERE guild_id = $1")
        .bind(g as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(held, 1);
    t.cleanup().await;
}

/// 10,000 picks in one server: the queue stays under its bound and answers the rest as busy.
#[tokio::test]
async fn a_flood_of_picks_stays_inside_the_queue_bound() {
    let Some(t) = T::new(969).await else { return };
    let id = setup(&t, on(), Style::Button, &[11], &[]).await;
    let gid = t.g(0);
    let (mut taken, mut refused) = (0, 0);
    for u in 0..10_000u64 {
        let job = Job {
            gid,
            user: Id::new(10_000 + u),
            post: id,
            menu: 0,
            want: Want::Add(Id::new(11)),
            have: None,
            answer: Answer::Quiet,
            reaction: None,
        };
        // A parked worker would drain it; the bound is what is under test.
        match push(&t.app, job) {
            Ok(()) => taken += 1,
            Err(_) => refused += 1,
        }
        assert!(queue_len(gid.get()) <= MAX_QUEUE);
    }
    assert_eq!(taken + refused, 10_000);
    assert!(taken >= 1);
    t.cleanup().await;
}

#[tokio::test]
async fn a_role_from_another_source_stays_when_the_reaction_goes() {
    let Some(t) = T::new(968).await else { return };
    setup(&t, on(), Style::Reaction, &[11, 12], &[11]).await;
    // The member holds the role, but Brim never gave it through this reaction.
    let gone: ReactionRemove = serde_json::from_value(reaction(&t, "🎫", &[11])).unwrap();
    on_reaction_remove(&t.app, &gone).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(t.calls(&del(&t, USER, 11)), 0);
    t.cleanup().await;
}

#[tokio::test]
async fn a_role_with_a_dangerous_channel_overwrite_is_refused_at_the_pick() {
    let Some(t) = T::new(969).await else { return };
    setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    // Mention Everyone (bit 17) in a channel, given to role 11 after the menu was saved.
    let g = t.g(0).get();
    t.set(|m| {
        m.channels.insert(g, json!([{"id": "700", "type": 0, "guild_id": g.to_string(), "name": "news", "position": 0,
            "permission_overwrites": [{"id": "11", "type": 0, "allow": (1u64 << 17).to_string(), "deny": "0"}]}]));
    });
    let add: ReactionAdd = serde_json::from_value(reaction(&t, "🎫", &[])).unwrap();
    on_reaction_add(&t.app, &add).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(t.calls(&put(&t, USER, 11)), 0);
    t.cleanup().await;
}

#[tokio::test]
async fn the_strip_job_only_takes_a_role_that_left_the_menus() {
    let Some(t) = T::new(970).await else { return };
    setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    t.set(|m| {
        m.members.insert((t.g(0).get(), USER), vec![50]);
    });
    // Role 50 never was on a menu: nothing may be stripped.
    strip_job(&t.app, t.g(0), &json!({"role": 50}))
        .await
        .unwrap();
    assert_eq!(t.calls(&del(&t, USER, 50)), 0);
    t.cleanup().await;
}

/// The strip takes a left-over role only from the members a menu gave it to: a member who got it
/// another way keeps it.
#[tokio::test]
async fn the_strip_job_takes_the_role_only_from_its_pickers() {
    let Some(t) = T::new(904).await else { return };
    setup(&t, on(), Style::Button, &[11], &[]).await;
    let (g, other) = (t.g(0).get(), USER + 1);
    t.set(|m| {
        m.members.insert((g, USER), vec![60]);
        m.members.insert((g, other), vec![60]);
    });
    t.exec("INSERT INTO rr_dropped_roles (guild_id, role_id) VALUES ($1, 60)")
        .await;
    store::note_given(&t.app.pool, g as i64, USER as i64, 60, true)
        .await
        .unwrap();
    // In quarantine: the release must not give the role back.
    t.exec("INSERT INTO quarantines (guild_id, user_id, saved_roles) SELECT $1, user_id, '{60,61}' FROM rr_given WHERE guild_id = $1")
        .await;
    strip_job(&t.app, t.g(0), &json!({"role": 60}))
        .await
        .unwrap();
    let saved = "SELECT saved_roles[1] + 100 * cardinality(saved_roles)::bigint FROM quarantines WHERE guild_id = $1";
    assert_eq!(t.count(saved).await, 161, "only 61 is left");
    assert_eq!(t.calls(&del(&t, USER, 60)), 1, "the picker loses it");
    assert_eq!(t.calls(&del(&t, other, 60)), 0, "the other member keeps it");
    let left = t
        .count("SELECT count(*) FROM rr_given WHERE guild_id = $1")
        .await;
    assert_eq!(left, 0);
    t.exec("DELETE FROM rr_dropped_roles WHERE guild_id = $1")
        .await;
    t.cleanup().await;
}

/// A refusal keeps who got the role, so the strip can run again. One refused member does not stop
/// the others, and a member who left is cleaned up.
#[tokio::test]
async fn a_refused_strip_keeps_the_members_it_could_not_touch() {
    let Some(t) = T::new(788).await else { return };
    setup(&t, on(), Style::Button, &[11], &[]).await;
    let g = t.g(0).get();
    t.set(|m| {
        m.members.insert((g, USER), vec![60]);
        m.members.insert((g, USER + 1), vec![60]);
        m.refuse_member = Some(USER);
    });
    t.exec("INSERT INTO rr_dropped_roles (guild_id, role_id) VALUES ($1, 60)")
        .await;
    // The third member has left.
    for u in [USER, USER + 1, USER + 2] {
        store::note_given(&t.app.pool, g as i64, u as i64, 60, true)
            .await
            .unwrap();
    }
    let run = strip_job(&t.app, t.g(0), &json!({"role": 60})).await;
    assert!(run.is_err(), "the job says that it could not");
    assert_eq!(t.calls(&del(&t, USER + 1, 60)), 1);
    let left = store::given_to(&t.app.pool, g as i64, 60, 9).await.unwrap();
    assert_eq!(left, [USER as i64]);
    let dropped = store::dropped(&t.app.pool, g as i64).await.unwrap();
    assert_eq!(dropped, [60], "the Overview row stays");
    t.set(|m| m.refuse_member = None);
    strip_job(&t.app, t.g(0), &json!({"role": 60}))
        .await
        .unwrap();
    let dropped = store::dropped(&t.app.pool, g as i64).await.unwrap();
    assert!(dropped.is_empty());
    t.cleanup().await;
}

/// Reactions made while Reaction roles was off are caught up when it is turned on, not only at the
/// next start.
#[tokio::test]
async fn turning_reaction_roles_on_queues_the_catch_up() {
    let Some(t) = T::new(789).await else { return };
    t.server_config(0, t.owner(), json!({"reaction_roles": {"enabled": false}}))
        .await;
    let jobs = "SELECT count(*) FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'rr_catchup'";
    on_saved(&t.app, t.g(0), Some(1)).await.unwrap();
    assert_eq!(t.count(jobs).await, 0);
    t.exec("INSERT INTO guild_config (guild_id, version, config) SELECT guild_id, 2, '{\"reaction_roles\": {\"enabled\": true}}' FROM guild_config WHERE guild_id = $1")
        .await;
    on_saved(&t.app, t.g(0), Some(2)).await.unwrap();
    assert_eq!(t.count(jobs).await, 1);
    t.cleanup().await;
}

#[tokio::test]
async fn a_rejoin_gets_no_role_back_from_an_old_reaction() {
    let Some(t) = T::new(909).await else { return };
    let id = setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    let add: ReactionAdd = serde_json::from_value(reaction(&t, "🎫", &[])).unwrap();
    on_reaction_add(&t.app, &add).await.unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    for _ in 0..100 {
        if !store::picked(&t.app.pool, id, 11).await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // They leave and join again without the role. The reaction is still on the message.
    on_leave(&t.app, t.g(0), Id::new(USER)).await.unwrap();
    t.set(|m| m.reacted = vec![USER]);
    catchup_job(&t.app, t.g(0), &row(json!({}))).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(t.calls(&put(&t, USER, 11)), 1);
    // Untick, then tick: the role is given again.
    let gone: ReactionRemove = serde_json::from_value(reaction(&t, "🎫", &[])).unwrap();
    on_reaction_remove(&t.app, &gone).await.unwrap();
    for _ in 0..100 {
        if store::picked(&t.app.pool, id, 11).await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    on_reaction_add(&t.app, &add).await.unwrap();
    for _ in 0..100 {
        if t.calls(&put(&t, USER, 11)) == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(t.calls(&put(&t, USER, 11)), 2);
    t.cleanup().await;
}

/// Reacts with the first emoji and waits until the pick is kept.
async fn picked_one(t: &T, id: i64) {
    let add: ReactionAdd = serde_json::from_value(reaction(t, "🎫", &[])).unwrap();
    on_reaction_add(&t.app, &add).await.unwrap();
    for _ in 0..100 {
        if !store::picked(&t.app.pool, id, 11).await.unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the pick was not kept");
}

#[tokio::test]
async fn a_kept_pick_does_not_count_for_one_role_or_a_limit() {
    for (n, pick, max) in [
        (910, brim_core::reaction_roles::Pick::One, 0),
        (911, brim_core::reaction_roles::Pick::Any, 1),
    ] {
        let Some(t) = T::new(n).await else { return };
        let id = setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
        let mut m = menu(Style::Reaction, &[11, 12]);
        m.items = vec![item(11, "🎫"), item(12, "🎮")];
        (m.pick, m.max) = (pick, max);
        store::save(
            &t.app.pool,
            t.g(0).get() as i64,
            Some(id),
            "Roles",
            None,
            &[m],
        )
        .await
        .unwrap()
        .unwrap();
        picked_one(&t, id).await;
        // Left and back without the role: the other role is free to take.
        on_leave(&t.app, t.g(0), Id::new(USER)).await.unwrap();
        let g = t.g(0).get();
        t.set(|m| {
            m.members.insert((g, USER), vec![]);
        });
        let other: ReactionAdd = serde_json::from_value(reaction(&t, "🎮", &[])).unwrap();
        on_reaction_add(&t.app, &other).await.unwrap();
        assert!(seen(&t, &put(&t, USER, 12)).await);
        assert_eq!(t.calls(&del(&t, USER, 11)), 0);
        t.cleanup().await;
    }
}

#[tokio::test]
async fn a_pick_goes_with_its_reaction() {
    let Some(t) = T::new(912).await else { return };
    let id = setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    let g = t.g(0).get() as i64;
    let kept = || store::picked(&t.app.pool, id, 11);
    let again = || store::pick(&t.app.pool, id, g, USER as i64, 11);
    // The message is deleted.
    again().await.unwrap();
    store::mark_gone(&t.app.pool, g, &[POST_MSG as i64])
        .await
        .unwrap();
    assert!(kept().await.unwrap().is_empty());
    // The channel is deleted.
    again().await.unwrap();
    store::forget_channel_picks(&t.app.pool, g, 5)
        .await
        .unwrap();
    assert!(kept().await.unwrap().is_empty());
    // A member who left no longer reacts.
    store::record_post(&t.app.pool, g, id, 5, POST_MSG as i64)
        .await
        .unwrap();
    again().await.unwrap();
    t.set(|m| {
        m.members.remove(&(g as u64, USER));
        m.reacted = vec![];
    });
    catchup_job(&t.app, t.g(0), &row(json!({}))).await.unwrap();
    for _ in 0..100 {
        if kept().await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(kept().await.unwrap().is_empty());
    // The role is taken off the menu.
    again().await.unwrap();
    store::take_off(&t.app.pool, g, 11).await.unwrap();
    assert!(kept().await.unwrap().is_empty());
    t.cleanup().await;
}

/// "One": the new role is on record also when taking the old one fails, so its reaction can take
/// it back.
#[tokio::test]
async fn a_new_pick_is_kept_when_taking_the_old_role_fails() {
    let Some(t) = T::new(179).await else { return };
    let id = setup(&t, on(), Style::Reaction, &[11, 12], &[11]).await;
    let g = t.g(0).get() as i64;
    let mut one = menu(Style::Reaction, &[]);
    one.items = vec![item(11, "🎫"), item(12, "🎮")];
    one.pick = Pick::One;
    store::save(&t.app.pool, g, Some(id), "Roles", None, &[one])
        .await
        .unwrap()
        .unwrap();
    t.set(|m| m.fail_at = Some(del(&t, USER, 11)));
    let add: ReactionAdd = serde_json::from_value(reaction(&t, "🎮", &[11])).unwrap();
    on_reaction_add(&t.app, &add).await.unwrap();
    assert!(seen(&t, &del(&t, USER, 11)).await);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!store::picked(&t.app.pool, id, 12).await.unwrap().is_empty());
    t.cleanup().await;
}

/// The removal of a reaction can come before the queue gave the role for it.
#[tokio::test]
async fn a_reaction_taken_back_at_once_leaves_no_role() {
    let Some(t) = T::new(524).await else { return };
    setup(&t, on(), Style::Reaction, &[11, 12], &[]).await;
    let add: ReactionAdd = serde_json::from_value(reaction(&t, "🎫", &[])).unwrap();
    let gone: ReactionRemove = serde_json::from_value(reaction(&t, "🎫", &[])).unwrap();
    on_reaction_add(&t.app, &add).await.unwrap();
    on_reaction_remove(&t.app, &gone).await.unwrap();
    assert!(seen(&t, &put(&t, USER, 11)).await);
    assert!(seen(&t, &del(&t, USER, 11)).await);
    t.cleanup().await;
}
