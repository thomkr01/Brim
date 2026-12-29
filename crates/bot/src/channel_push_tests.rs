use super::*;
use crate::test_support::{ME, T};
use brim_core::push::channels::{Draft, Item};

/// Server 0 of test `n`: @everyone and Brim's role, text channels 20 and 21, and a draft that
/// renames 20, makes #news, deletes 21 and renames 22 (deleted in Discord before the push).
async fn server(n: u64) -> Option<(T, i64)> {
    let t = T::new(n).await?;
    let g = t.g(0).get();
    t.server_config(0, t.owner(), json!({})).await;
    let chans = json!([
        {"id": "20", "name": "old", "type": 0, "position": 0, "permission_overwrites": []},
        {"id": "21", "name": "bye", "type": 0, "position": 1, "permission_overwrites": []},
    ]);
    t.set(|m| {
        m.roles.insert(g, vec![(g, false, 0, 0), (900, true, 8, 5)]);
        m.members.insert((g, ME), vec![900]);
        m.channels.insert(g, chans);
        m.next_channel = t.base + 700;
    });
    let item = |f: fn(&mut Item)| {
        let mut i = Item::default();
        f(&mut i);
        i
    };
    let mut d = Draft::default();
    d.items
        .insert("20".into(), item(|i| i.name = Some("new".into())));
    d.items.insert("21".into(), item(|i| i.delete = true));
    d.items
        .insert("22".into(), item(|i| i.name = Some("gone".into())));
    d.items.insert(
        "new-0".into(),
        item(|i| {
            i.kind = Some(0);
            i.name = Some("news".into())
        }),
    );
    let guild = g as i64;
    for sql in [
        "DELETE FROM channel_drafts WHERE guild_id = $1",
        "DELETE FROM dashboard_audit WHERE guild_id = $1",
        "DELETE FROM backups WHERE guild_id = $1",
    ] {
        sqlx::query(sql)
            .bind(guild)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    // The push job's row: a push without one is ended at start (`end_lost`, also by other tests).
    jobs::enqueue(&t.app.pool, guild, KIND, json!({}), now_secs() + 86_400)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channel_drafts (guild_id, draft, updated_by) VALUES ($1, $2, 1)")
        .bind(guild)
        .bind(sqlx::types::Json(&d))
        .execute(&t.app.pool)
        .await
        .unwrap();
    Some((t, guild))
}

/// The push job as the dashboard queues it: the run reads its payload from the row.
async fn job_of(t: &T, guild: i64, twofa_at: i64) -> Job {
    let payload = json!({"by": t.owner().to_string(), "twofa_at": twofa_at});
    let id = jobs::enqueue(
        &t.app.pool,
        guild,
        KIND,
        payload.clone(),
        now_secs() + 86_400,
    )
    .await
    .unwrap();
    Job {
        id,
        guild_id: guild,
        kind: KIND.into(),
        payload,
        attempts: 1,
    }
}

async fn state(t: &T, guild: i64) -> (Value, Value, bool) {
    let (draft, state, pushing): (Value, Value, bool) = sqlx::query_as(
        "SELECT draft, coalesce(push_state, '{}'), pushing IS NOT NULL FROM channel_drafts WHERE guild_id = $1",
    )
    .bind(guild)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    (draft, state, pushing)
}

async fn history(t: &T, guild: i64) -> Vec<String> {
    sqlx::query_scalar("SELECT text FROM dashboard_audit WHERE guild_id = $1 ORDER BY id")
        .bind(guild)
        .fetch_all(&t.app.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_push_goes_on_after_a_failure_and_never_makes_a_channel_twice() {
    let Some((t, guild)) = server(801).await else {
        return;
    };
    let j = job_of(&t, guild, now_secs()).await;
    // Discord fails the delete: the job line tries again later.
    t.set(|m| m.fail_delete_channel = true);
    assert!(job(&t.app, t.g(0), &j).await.is_err());
    assert_eq!(t.calls("POST /guilds/"), 1);
    let (_, st, pushing) = state(&t, guild).await;
    assert!(pushing && st["started"] == true, "{st}");
    // The made channel's id is in the copy it sends, so the next try does not make it again.
    t.set(|m| {
        m.fail_delete_channel = false;
        // Discord now has the made channel and the renamed one.
        let g = t.g(0).get();
        m.channels.insert(
            g,
            json!([
                {"id": "20", "name": "new", "type": 0, "position": 0, "permission_overwrites": []},
                {"id": "21", "name": "bye", "type": 0, "position": 1, "permission_overwrites": []},
                {"id": (t.base + 700).to_string(), "name": "news", "type": 0, "position": 2, "permission_overwrites": []},
            ]),
        );
    });
    job(&t.app, t.g(0), &j).await.unwrap();
    assert_eq!(t.calls("POST /guilds/"), 1, "made twice");
    assert_eq!(t.calls("PATCH /channels/20"), 1, "renamed twice");
    assert_eq!(t.calls("DELETE /channels/21"), 2);
    let (draft, st, pushing) = state(&t, guild).await;
    assert!(!pushing);
    assert_eq!(st["phase"], "done");
    assert_eq!(draft["items"], json!({}), "{draft}");
    // One backup, taken before the first step only.
    let backups: i64 = sqlx::query_scalar("SELECT count(*) FROM backups WHERE guild_id = $1")
        .bind(guild)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(backups, 1);
    let h = history(&t, guild).await;
    assert!(
        h[0].contains("cancelled what no longer applies: #22 was deleted in Discord"),
        "{h:?}"
    );
    assert!(
        h.iter()
            .filter(|l| l.contains("started a channel setup push"))
            .count()
            == 1
    );
    assert!(
        h.last().unwrap().contains("pushed the channel setup"),
        "{h:?}"
    );
}

#[tokio::test]
async fn protection_goes_first_and_the_push_waits_without_a_try() {
    let Some((t, guild)) = server(802).await else {
        return;
    };
    sqlx::query("INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at) VALUES ($1, 'backup_load', '{}', now())")
        .bind(guild)
        .execute(&t.app.pool)
        .await
        .unwrap();
    let j = job_of(&t, guild, now_secs()).await;
    let e = job(&t.app, t.g(0), &j).await.unwrap_err();
    assert!(e.is::<Held>());
    assert_eq!(t.calls("POST /guilds/") + t.calls("PATCH /channels"), 0);
    let (_, st, pushing) = state(&t, guild).await;
    assert!(pushing);
    assert_eq!(st["phase"], "paused");
}

/// Discord allows two new names of a channel in 10 minutes. The push says when it goes on and gives
/// its place back; it does not stand still for that time.
#[tokio::test]
async fn a_long_wait_of_discord_gives_the_place_back() {
    let Some((t, guild)) = server(804).await else {
        return;
    };
    t.set(|m| m.held = Some(("PATCH /channels/20".into(), 600)));
    let j = job_of(&t, guild, now_secs()).await;
    let run = job(&t.app, t.g(0), &j);
    let run = tokio::time::timeout(Duration::from_secs(20), run).await;
    let e = run.expect("the push stands still").unwrap_err();
    assert!(e.is::<Held>(), "{e:?}");
    let (_, st, pushing) = state(&t, guild).await;
    assert!(pushing);
    assert_eq!(st["phase"], "wait");
    let left = st["until"].as_i64().unwrap() - now_secs();
    assert!((570..=601).contains(&left), "{st}");
    assert_eq!(t.mock.lock().unwrap().too_many, 1);
}

/// What nothing does again later waits however long Discord says, also inside a job that gives long
/// waits back: the log line of a push, and the role a quarantined member got during a give.
#[tokio::test]
async fn what_nothing_repeats_waits_for_discord() {
    let Some((t, guild)) = server(805).await else {
        return;
    };
    let max = Duration::from_millis(100);
    let still = Duration::from_secs(2);
    let logging = json!({"logging": {"config_changes": "20"}});
    sqlx::query("UPDATE guild_config SET config = $2 WHERE guild_id = $1")
        .bind(guild)
        .bind(logging)
        .execute(&t.app.pool)
        .await
        .unwrap();
    let log = (t.g(0), Id::new(20));
    let public = (false, std::time::Instant::now());
    t.app.log_public.lock().unwrap().insert(log, public);
    t.set(|m| m.held = Some(("POST /channels/20/messages".into(), 600)));
    let line = pace::hand_back(max, super::history(&t.app, guild, 1, "a line"));
    assert!(tokio::time::timeout(still, line).await.is_err());
    assert_eq!(t.mock.lock().unwrap().too_many, 1);

    let user = Id::new(t.base + 50);
    sqlx::query("INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, $2, '{}') ON CONFLICT DO NOTHING")
        .bind(guild)
        .bind(user.get() as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    t.set(|m| m.held = Some(("DELETE /guilds/".into(), 600)));
    let role = [Id::new(31)];
    let undo = crate::permit_sync::undo_if_held(&t.app, t.g(0), user, &role);
    let undo = tokio::time::timeout(still, pace::hand_back(max, undo)).await;
    assert!(undo.is_err());
    assert_eq!(t.mock.lock().unwrap().too_many, 2);
}

#[tokio::test]
async fn a_push_does_not_start_an_hour_after_the_2fa_check() {
    let Some((t, guild)) = server(803).await else {
        return;
    };
    let j = job_of(&t, guild, now_secs() - 3700).await;
    job(&t.app, t.g(0), &j).await.unwrap();
    assert_eq!(t.calls("POST /guilds/") + t.calls("PATCH /channels"), 0);
    let (draft, st, pushing) = state(&t, guild).await;
    assert!(!pushing);
    assert_eq!(st["phase"], "2fa");
    // Every change stays for the next Push.
    assert_eq!(draft["items"].as_object().unwrap().len(), 4);
}

/// Roles 31, 32 and 33 below Brim's role, and a draft that wants them the other way round.
async fn role_push(t: &T, guild: i64, places: [i64; 4], may: &str) -> Value {
    use crate::test_support::Live;
    let g = guild as u64;
    t.set(|m| {
        let mut l = Live::new(g, t.owner(), 0);
        for (id, at) in [30u64, 31, 32, 33].into_iter().zip(places) {
            let (perms, tags) = match id {
                30 => (may, json!({"bot_id": ME.to_string()})),
                _ => ("0", json!({})),
            };
            l.role(
                id,
                json!({"name": format!("r{id}"), "position": at, "permissions": perms, "tags": tags}),
            );
        }
        m.live.insert(g, l);
        m.members.insert((g, ME), vec![30]);
        m.log.clear();
    });
    let d = json!({"role_order": ["33", "32", "31"]});
    sqlx::query("UPDATE channel_drafts SET draft = $2, pushing = NULL, push_state = NULL WHERE guild_id = $1")
        .bind(guild)
        .bind(d)
        .execute(&t.app.pool)
        .await
        .unwrap();
    let j = job_of(t, guild, now_secs()).await;
    job(&t.app, t.g(0), &j).await.unwrap();
    state(t, guild).await.1
}

#[tokio::test]
async fn a_role_order_gives_each_role_its_own_place() {
    let Some((t, guild)) = server(917).await else {
        return;
    };
    // Never sorted: Discord gives every role position 1, so Brim's own role is in the list too.
    let st = role_push(&t, guild, [1, 1, 1, 1], "8").await;
    assert_eq!(st["phase"], "done", "{st}");
    t.set(|m| {
        let l = &m.live[&(guild as u64)].roles;
        let mut l: Vec<_> = l
            .iter()
            .map(|r| (r["position"].as_i64(), r["id"].clone()))
            .collect();
        l.sort_by_key(|x| x.0);
        let l: Vec<_> = l.into_iter().skip(1).map(|x| x.1).collect();
        assert_eq!(json!(l), json!(["31", "32", "33", "30"]));
    });
    // Only when Discord refuses the list is there something to do in Discord.
    for (may, say) in [
        ("8", brim_core::roles::NO_ROOM),
        ("0", brim_core::roles::NO_MANAGE),
    ] {
        t.set(|m| m.fail_writes = Some((0, 1, 403)));
        let st = role_push(&t, guild, [1, 1, 1, 1], may).await;
        assert_eq!(st["why"], say, "{st}");
    }
    t.set(|m| m.fail_writes = None);
    // Room for the list: the numbers are Discord's own, below Brim's 9.
    let st = role_push(&t, guild, [9, 5, 5, 5], "8").await;
    assert_eq!(st["phase"], "done", "{st}");
    t.set(|m| {
        let sent = m.log.iter().find(|l| l.starts_with("PATCH /guilds/"));
        let body = sent.unwrap().split_once(' ').unwrap().1.split_once(' ').unwrap().1;
        let list: Value = serde_json::from_str(body).unwrap();
        assert_eq!(
            list,
            json!([{"id": "31", "position": 1}, {"id": "32", "position": 2}, {"id": "33", "position": 3}])
        );
    });
}

/// The picked Config changes channel gets the changes that warn and one note about it; an ordinary
/// change and what was done with a giveaway show on the History page only.
#[tokio::test]
async fn ordinary_changes_show_only_on_the_history_page() {
    let Some((t, guild)) = server(806).await else {
        return;
    };
    let pick = async |logging: Value| {
        sqlx::query("UPDATE guild_config SET config = $2 WHERE guild_id = $1")
            .bind(guild)
            .bind(json!({ "logging": logging }))
            .execute(&t.app.pool)
            .await
            .unwrap();
    };
    pick(json!({"config_changes": "20", "fallback": "21"})).await;
    let private = (false, std::time::Instant::now());
    for ch in [20, 21] {
        let key = (t.g(0), Id::new(ch));
        t.app.log_public.lock().unwrap().insert(key, private);
    }
    let posts = || {
        let to = |c: u64| t.calls(&format!("POST /channels/{c}/messages"));
        (to(20), to(21))
    };
    for quiet in [
        "started the giveaway #4 “Nitro”",
        "rerolled the giveaway #4 “Nitro”: 1 new winner",
        "accepted response #2 of the form “Staff”",
        "opened a ticket for response #2 of the form “Staff”",
    ] {
        super::history(&t.app, guild, 7, &format!("<@7> (7) {quiet}")).await;
    }
    assert_eq!(posts(), (0, 0));
    assert_eq!(history(&t, guild).await.len(), 4);
    super::history(&t.app, guild, 7, "<@7> (7) deleted backup #1").await;
    assert_eq!(posts(), (1, 0));
    super::change_log_notice(&t.app, t.g(0)).await.unwrap();
    assert_eq!(posts(), (2, 0));
    // Not picked any more: the note goes nowhere.
    pick(json!({"config_changes": "", "fallback": "21"})).await;
    super::change_log_notice(&t.app, t.g(0)).await.unwrap();
    assert_eq!(posts(), (2, 0));
}

/// Staff locked one channel alone: a push that writes its access is refused and changes nothing. A
/// push that does not touch its access goes out.
#[tokio::test]
async fn a_push_does_not_write_over_the_lock_of_one_channel() {
    let Some((t, guild)) = server(322).await else {
        return;
    };
    sqlx::query(
        "INSERT INTO lock_snapshots (guild_id, kind, state, snapshot)
         VALUES ($1, 'Some(Channel(20))', 'locked', '{\"kind\": {\"Channel\": 20}, \"role_perms\": [],
           \"channel_denies\": [], \"join_lock\": false, \"invites_paused\": false}')",
    )
    .bind(guild)
    .execute(&t.app.pool)
    .await
    .unwrap();
    let mut d = Draft::default();
    let limited = json!({"access": {"roles": [], "staff": true, "limited": true}});
    d.items
        .insert("20".into(), serde_json::from_value(limited).unwrap());
    sqlx::query("UPDATE channel_drafts SET draft = $2 WHERE guild_id = $1")
        .bind(guild)
        .bind(sqlx::types::Json(&d))
        .execute(&t.app.pool)
        .await
        .unwrap();
    let j = job_of(&t, guild, now_secs()).await;
    job(&t.app, t.g(0), &j).await.unwrap();
    let (_, st, pushing) = state(&t, guild).await;
    assert!(
        !pushing && st["why"].as_str().unwrap().contains("unlock it first"),
        "{st}"
    );
    assert_eq!(t.calls("/channels/20/permissions"), 0);
    t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
        .await;
    t.cleanup().await;
}

/// The backup a push takes is a restore source like any other: no open temporary voice channel
/// goes into it.
#[tokio::test]
async fn the_backup_of_a_push_leaves_temporary_channels_out() {
    let Some((t, guild)) = server(47).await else {
        return;
    };
    // A channel id of this test's own: the table keys on it alone.
    let temp = t.base + 21;
    t.set(|m| {
        let all = m.channels.get_mut(&t.g(0).get()).unwrap();
        all.as_array_mut()
            .unwrap()
            .push(json!({"id": temp.to_string(), "name": "temp", "type": 2,
            "position": 2, "permission_overwrites": []}));
    });
    t.exec("DELETE FROM temp_voice_channels WHERE guild_id = $1")
        .await;
    let made = brim_core::temp_voice::insert(&t.app.pool, guild, temp as i64, 5, 5).await;
    assert!(made.unwrap());
    let j = job_of(&t, guild, now_secs()).await;
    job(&t.app, t.g(0), &j).await.unwrap();
    let image: sqlx::types::Json<brim_antinuke::Image> =
        sqlx::query_scalar("SELECT image FROM backups WHERE guild_id = $1")
            .bind(guild)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
    let ids: Vec<u64> = image.0.channels.iter().map(|c| c.id).collect();
    assert_eq!(ids, [20, 21]);
    t.exec("DELETE FROM temp_voice_channels WHERE guild_id = $1")
        .await;
    t.cleanup().await;
}

/// A load of a backup must not lock a channel again, with nothing to lift it: the backup of a push
/// holds a locked channel as it was before the lock.
#[tokio::test]
async fn the_backup_of_a_push_holds_a_locked_channel_as_it_was() {
    let Some((t, guild)) = server(48).await else {
        return;
    };
    // The lock denied writing for two roles: 7 had an overwrite before it, 8 had none.
    let ow = |id: u64, deny: u64| json!({"id": id.to_string(), "type": 0, "allow": "0", "deny": deny.to_string()});
    t.set(|m| {
        let all = m.channels.get_mut(&t.g(0).get()).unwrap();
        let locked = all
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|c| c["id"] == "20");
        locked.unwrap()["permission_overwrites"] = json!([ow(7, 2048), ow(8, 2048)]);
    });
    sqlx::query(
        "INSERT INTO lock_snapshots (guild_id, kind, state, snapshot)
         VALUES ($1, 'Some(Channel(20))', 'locked', '{\"kind\": {\"Channel\": 20}, \"role_perms\": [],
           \"channel_denies\": [[20, 7], [20, 8]], \"prior\": [[20, 7, 1024, 0]], \"join_lock\": false, \"invites_paused\": false}')",
    )
    .bind(guild)
    .execute(&t.app.pool)
    .await
    .unwrap();
    let mut d = Draft::default();
    let news = json!({"kind": 0, "name": "news"});
    d.items
        .insert("new-0".into(), serde_json::from_value(news).unwrap());
    sqlx::query("UPDATE channel_drafts SET draft = $2 WHERE guild_id = $1")
        .bind(guild)
        .bind(sqlx::types::Json(&d))
        .execute(&t.app.pool)
        .await
        .unwrap();
    let j = job_of(&t, guild, now_secs()).await;
    job(&t.app, t.g(0), &j).await.unwrap();
    assert_eq!(state(&t, guild).await.1["phase"], "done");
    let image: sqlx::types::Json<brim_antinuke::Image> =
        sqlx::query_scalar("SELECT image FROM backups WHERE guild_id = $1")
            .bind(guild)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
    let locked = image.0.channels.iter().find(|c| c.id == 20).unwrap();
    let kept: Vec<_> = locked
        .overwrites
        .iter()
        .map(|o| (o.target, o.allow, o.deny))
        .collect();
    assert_eq!(kept, [(7, 1024, 0)]);
    t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
        .await;
    t.cleanup().await;
}

/// A Discard of Edit in Discord: the settings of a channel made again name its new id, also of one
/// that a push made before it stopped.
#[tokio::test]
async fn a_channel_that_discard_makes_again_takes_the_settings() {
    let Some((t, guild)) = server(706).await else {
        return;
    };
    sqlx::query(
        "INSERT INTO guild_config (guild_id, version, config, changed_by) VALUES ($1, 2, $2, 1)",
    )
    .bind(guild)
    .bind(json!({"catch": {"channel": "555"}, "welcome": {"channel": "556"}}))
    .execute(&t.app.pool)
    .await
    .unwrap();
    // "20" stands for the one an earlier push made.
    sqlx::query(
        "UPDATE channel_drafts SET draft = jsonb_set(jsonb_set(draft,
           '{items,new-0,was}', '555'), '{items,20,was}', '556') WHERE guild_id = $1",
    )
    .bind(guild)
    .execute(&t.app.pool)
    .await
    .unwrap();
    let config = || async {
        sqlx::query_scalar::<_, Value>(
            "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(guild)
        .fetch_one(&t.app.pool)
        .await
        .unwrap()
    };
    // The first push stops before a step: the 2FA is too old. The channel not made yet keeps its
    // mark for the next push.
    let j = job_of(&t, guild, now_secs() - run::START_SECS - 60).await;
    job(&t.app, t.g(0), &j).await.unwrap();
    let c = config().await;
    assert_eq!(c["welcome"]["channel"], json!("20"));
    assert_eq!(c["catch"]["channel"], json!("555"));
    let (draft, ..) = state(&t, guild).await;
    assert_eq!(draft["items"]["new-0"]["was"], json!(555));
    assert_eq!(draft["items"]["20"]["was"], Value::Null);
    let j = job_of(&t, guild, now_secs()).await;
    job(&t.app, t.g(0), &j).await.unwrap();
    let made = json!((t.base + 700).to_string());
    assert_eq!(config().await["catch"]["channel"], made);
    let (draft, ..) = state(&t, guild).await;
    assert_eq!(draft["items"], json!({}));
}
