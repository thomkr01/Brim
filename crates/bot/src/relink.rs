//! A channel or role that a restore made again has a new id. Every place the config (and the
//! permit roles) named the old id gets the new one, as a config version, so log, catch,
//! ticket, appeal and report channels and the quarantine and main roles keep working.
use anyhow::Result;
use brim_antinuke::Image;
use brim_logging::LogConfig;
use serde_json::Value;
use std::collections::HashMap;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::app::App;

/// Swaps old ids for new ones; only logs a failure, since the restore itself is done.
pub async fn relink(app: &App, gid: Id<GuildMarker>, map: &HashMap<u64, u64>, image: &Image) {
    let map: HashMap<u64, u64> = map
        .iter()
        .filter(|(o, n)| o != n)
        .map(|(o, n)| (*o, *n))
        .collect();
    let channels = channels(&map, image);
    move_ids(app, gid, &map, &channels).await;
}

/// Channels that a Discard of Edit in Discord made again: what [`relink`] moves, and their locks.
pub async fn made_again(app: &App, gid: Id<GuildMarker>, map: &HashMap<u64, u64>) {
    let channels: Vec<u64> = map.keys().copied().collect();
    move_ids(app, gid, map, &channels).await;
    crate::lockdown::relink_channels(app, gid, map).await;
    // A log channel made again is closed to members again.
    crate::protected::lock_guild(app, gid).await;
}

async fn move_ids(app: &App, gid: Id<GuildMarker>, map: &HashMap<u64, u64>, channels: &[u64]) {
    if map.is_empty() {
        return;
    }
    crate::msgrules::relink(app, gid, map).await;
    crate::giveaways::relink(app, gid, map).await;
    crate::tickets::relink(app, gid, map).await;
    if let Err(e) = crate::feeds::relink(app, gid, map).await {
        tracing::warn!(?e, %gid, "moving feeds to recreated channels failed");
    }
    given_roles(app, gid, map).await;
    match run(app, gid, map, channels).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(%gid, n, "config ids moved to recreated objects"),
        Err(e) => tracing::warn!(?e, %gid, "moving config ids to recreated objects failed"),
    }
}

/// Points the config at a channel made again in place of `old`; errors are the caller's.
pub async fn swap_ids(app: &App, gid: Id<GuildMarker>, old: u64, new: u64) -> Result<usize> {
    run(app, gid, &HashMap::from([(old, new)]), &[]).await
}

async fn run(
    app: &App,
    gid: Id<GuildMarker>,
    map: &HashMap<u64, u64>,
    channels: &[u64],
) -> Result<usize> {
    let g = gid.get() as i64;
    let (mut tx, version, mut doc) = crate::settings::locked(app, gid).await?;
    let mut n = swap(&mut doc, map);
    // A deleted log channel already left `logging` when it was deleted (`forget_log_channel`, one
    // bot version per channel): each channel's routes come back from the version just before its
    // own deletion version, never from an older one, so a route staff removed on purpose stays
    // removed (R-h3 7), and a nuke that deleted several log channels gets all of them back.
    // Only channels: a role is never a log route, so it needs no query (R-h3 round 3).
    for old in channels {
        let o = old.to_string();
        let before: Option<Value> = sqlx::query_scalar(
            "SELECT p.config->'logging' FROM guild_config c
             JOIN guild_config p ON p.guild_id = c.guild_id AND p.version = c.version - 1
             WHERE c.guild_id = $1 AND c.changed_by = $3
               AND strpos((p.config->'logging')::text, '\"' || $2 || '\"') > 0
               AND strpos(coalesce((c.config->'logging')::text, ''), '\"' || $2 || '\"') = 0
             ORDER BY c.version DESC LIMIT 1",
        )
        .bind(g)
        .bind(&o)
        .bind(app.me.get() as i64)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(before) = before {
            // Only this channel's routes: the others come from their own deletion versions.
            let one = HashMap::from([(*old, map[old])]);
            n += relink_logs(&mut doc, &before, &one);
        }
    }
    let mut permit_roles = 0;
    for (old, new) in map {
        permit_roles += sqlx::query(
            "UPDATE permit_roles SET role_id = $3, missing_since = NULL WHERE guild_id = $1 AND role_id = $2",
        )
        .bind(g)
        .bind(*old as i64)
        .bind(*new as i64)
        .execute(&mut *tx)
        .await?
        .rows_affected() as usize;
        let levels: Vec<String> = sqlx::query_scalar(
            "UPDATE level_roles SET role_id = $3 WHERE guild_id = $1 AND role_id = $2 RETURNING level",
        )
        .bind(g)
        .bind(*old as i64)
        .bind(*new as i64)
        .fetch_all(&mut *tx)
        .await?;
        permit_roles += levels.len();
        // An older image could make the old Staff role again under another name, unguarded.
        if levels.iter().any(|l| l == brim_core::permits::STAFF) {
            brim_core::permits::was_staff_role(&mut *tx, g, *old as i64).await?;
        }
    }
    n += permit_roles;
    if n == 0 {
        tx.commit().await?;
        return Ok(0);
    }
    if permit_roles > 0 {
        // The members get the new role ids from the sync.
        let now = crate::app::now_secs();
        brim_core::jobs::enqueue_once(&mut *tx, g, "permit_sync", now).await?;
    }
    crate::settings::append(app, tx, gid, version, &mut doc, app.me.get()).await?;
    app.forget_cfg(gid.get());
    Ok(n)
}

/// The roles Brim gives or gives back name the new ids: reaction role menus, the roles of forms,
/// quarantine's saved roles, the roles held for verification, sticky roles, the roles of a trigger and
/// roles that wait in a job, and the texts that mention them. A job's payload holds numbers, so it
/// is rebuilt.
async fn given_roles(app: &App, gid: Id<GuildMarker>, map: &HashMap<u64, u64>) {
    let g = gid.get() as i64;
    for (old, new) in map {
        let (o, n) = (*old as i64, *new as i64);
        if let Err(e) = brim_core::roles::move_in_rows(&app.pool, g, *old, *new).await {
            tracing::warn!(?e, %gid, "moving the ids in saved rows and texts failed");
        }
        // After the forms' bodies above, so the job reads the new picked channel.
        if let Err(e) = brim_core::forms::moved(&app.pool, g, o, n).await {
            tracing::warn!(?e, %gid, "moving a form to its recreated channel failed");
        }
        // Each move alone: one failed move must not keep the others from running.
        for q in [
            "UPDATE quarantines SET saved_roles = array_replace(saved_roles, $2, $3) WHERE guild_id = $1",
            "UPDATE rr_held_roles SET roles = array_replace(roles, $2, $3) WHERE guild_id = $1",
            "UPDATE member_roles SET roles = array_replace(roles, $2, $3) WHERE guild_id = $1",
            "UPDATE scheduled_jobs SET payload = jsonb_set(payload, '{roles}',
                 to_jsonb(array_replace(ARRAY(SELECT jsonb_array_elements_text(payload->'roles')::bigint), $2, $3)))
             WHERE guild_id = $1 AND kind IN ('restore_main_roles', 'sticky_restore')
                 AND payload->'roles' @> to_jsonb($2::bigint)",
            // A winner's role that ends later.
            "UPDATE scheduled_jobs SET payload = jsonb_set(payload, '{role}', to_jsonb($3::bigint))
             WHERE guild_id = $1 AND kind = 'giveaway_role_off' AND payload->'role' = to_jsonb($2::bigint)",
            // Else the new id looks like another verification role, and the bot reads every member again.
            "UPDATE verify_started SET roles = array_replace(roles, $2, $3),
                 pass_roles = array_replace(pass_roles, $2, $3)
             WHERE guild_id = $1 AND ($2 = ANY(roles) OR $2 = ANY(pass_roles))",
            "UPDATE embeds SET channel_id = $3 WHERE guild_id = $1 AND channel_id = $2",
            // The create channel of an open temporary channel: its buttons take the rights from it.
            "UPDATE temp_voice_channels SET creator_id = $3 WHERE guild_id = $1 AND creator_id = $2",
            "WITH o AS (DELETE FROM rr_picks WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_picks SELECT post_id, guild_id, user_id, $3 FROM o ON CONFLICT DO NOTHING",
            "WITH o AS (DELETE FROM rr_given WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_given SELECT guild_id, $3, user_id FROM o ON CONFLICT DO NOTHING",
            "WITH o AS (DELETE FROM rr_made_roles WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_made_roles SELECT guild_id, $3 FROM o ON CONFLICT DO NOTHING",
            "WITH o AS (DELETE FROM rr_dropped_roles WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_dropped_roles SELECT guild_id, $3 FROM o ON CONFLICT DO NOTHING",
        ] {
            let r = sqlx::query(q).bind(g).bind(o).bind(n).execute(&app.pool).await;
            if let Err(e) = r {
                tracing::warn!(?e, %gid, "moving a given role to its recreated role failed");
            }
        }
    }
    // After the rows above, so the job reads the new ids.
    let new: Vec<u64> = map.values().copied().collect();
    if let Err(e) = brim_core::reaction_roles::redraw(&app.pool, g, &new).await {
        tracing::warn!(?e, %gid, "queueing the edit of reaction role posts failed");
    }
}

/// The old ids in `map` that were channels in the image.
fn channels(map: &HashMap<u64, u64>, image: &Image) -> Vec<u64> {
    image
        .channels
        .iter()
        .map(|c| c.id)
        .filter(|c| map.contains_key(c))
        .collect()
}

/// See [`brim_core::layout_file::swap_ids`].
fn swap(v: &mut Value, map: &HashMap<u64, u64>) -> usize {
    brim_core::layout_file::swap_ids(v, map)
}

/// Puts back the log routes `before` sent to a recreated channel, where the slot is still free.
fn relink_logs(doc: &mut Value, before: &Value, map: &HashMap<u64, u64>) -> usize {
    let (Ok(old), Ok(mut now)) = (
        serde_json::from_value::<LogConfig>(before.clone()),
        serde_json::from_value::<LogConfig>(doc["logging"].clone()),
    ) else {
        return 0;
    };
    let new = |c: &Id<_>| map.get(&c.get()).map(|n| Id::new(*n));
    let mut n = 0;
    if let Some(f) = old
        .fallback
        .as_ref()
        .and_then(new)
        .filter(|_| now.fallback.is_none())
    {
        now.fallback = Some(f);
        n += 1;
    }
    if let Some(f) = old
        .config_changes
        .as_ref()
        .and_then(new)
        .filter(|_| now.config_changes.is_none())
    {
        now.config_changes = Some(f);
        n += 1;
    }
    for (k, c) in &old.routes {
        if let Some(c) = new(c).filter(|_| !now.routes.contains_key(k)) {
            now.routes.insert(*k, c);
            n += 1;
        }
    }
    for (k, c) in &old.events {
        if let Some(c) = new(c).filter(|_| !now.events.contains_key(k)) {
            now.events.insert(*k, c);
            n += 1;
        }
    }
    for c in &old.custom {
        if let Some(ch) = new(&c.channel).filter(|ch| !now.custom.iter().any(|x| x.channel == *ch))
        {
            now.custom.push(brim_logging::CustomLog {
                events: c.events.clone(),
                channel: ch,
            });
            n += 1;
        }
    }
    if n > 0 {
        // Merged in, so keys LogConfig does not model survive.
        if let (Some(o), Ok(Value::Object(new))) = (
            doc["logging"].as_object_mut(),
            serde_json::to_value(now.clone()),
        ) {
            o.extend(new);
        } else if let Ok(v) = serde_json::to_value(now) {
            doc["logging"] = v;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An image whose channels are `ids`.
    fn img(ids: &[u64]) -> Image {
        let ch = |id| brim_antinuke::ChannelImg {
            more: Default::default(),
            id,
            name: "c".into(),
            kind: 0,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        };
        Image {
            channels: ids.iter().copied().map(ch).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn every_id_moves_and_forgotten_log_routes_come_back() {
        let (old_ch, new_ch, old_role, new_role) = (
            111_111_111_111_111_111u64,
            222_222_222_222_222_222u64,
            333_333_333_333_333_333u64,
            444_444_444_444_444_444u64,
        );
        let map = HashMap::from([(old_ch, new_ch), (old_role, new_role)]);
        let mut doc = json!({
            "catch": {"channel": old_ch.to_string()},
            "tickets": {"category": old_ch.to_string()},
            "antinuke": {"quarantine_role": old_role.to_string()},
            "lockdown": {"main_roles": [old_role.to_string(), "5"]},
            "whitelist": {"roles": {old_role.to_string(): ["x"]}},
            "misc": {"count": 7},
            "logging": {"fallback": "9", "config_changes": "8"}
        });
        assert_eq!(
            channels(&map, &img(&[old_ch, 5])),
            [old_ch],
            "no log query for a role"
        );
        assert_eq!(swap(&mut doc, &map), 5);
        assert_eq!(doc["catch"]["channel"], json!(new_ch.to_string()));
        assert_eq!(
            doc["lockdown"]["main_roles"],
            json!([new_role.to_string(), "5"])
        );
        assert!(doc["whitelist"]["roles"]
            .get(new_role.to_string())
            .is_some());
        assert_eq!(doc["misc"]["count"], json!(7));
        let before =
            json!({"fallback": "9", "routes": {"anti_nuke": old_ch.to_string(), "panic": "10"}});
        assert_eq!(relink_logs(&mut doc, &before, &map), 1);
        assert_eq!(
            doc["logging"]["routes"]["anti_nuke"],
            json!(new_ch.to_string())
        );
        assert!(
            doc["logging"]["routes"].get("panic").is_none(),
            "only routes to the recreated channel"
        );
        assert_eq!(
            doc["logging"]["config_changes"],
            json!("8"),
            "a set config changes channel stays"
        );
        assert_eq!(
            relink_logs(&mut doc, &before, &map),
            0,
            "a taken slot stays"
        );
        // A forgotten config changes channel comes back like a route.
        let mut doc = json!({"logging": {"fallback": "9"}});
        let before = json!({"config_changes": old_ch.to_string()});
        assert_eq!(relink_logs(&mut doc, &before, &map), 1);
        assert_eq!(doc["logging"]["config_changes"], json!(new_ch.to_string()));
    }

    /// Each column that can hold the id of a role or a channel: a restore moves it, or it stays for the
    /// reason here. A new column fails this test until somebody decides.
    #[tokio::test]
    async fn every_column_with_an_id_is_decided() {
        let Some(t) = crate::test_support::T::new(340).await else {
            return;
        };
        // Moved by `relink` or by what it calls, by `lockdown::relink_*`, or read again after it.
        let moved = "embeds.channel_id embeds.message bot_messages.message feeds.channel_id feeds.ping_role \
            feeds.routes forms.body forms.channel_id giveaway_plans.channel_id giveaway_plans.req giveaway_plans.extras \
            giveaways.channel_id giveaways.req giveaways.extras guild_config.config level_roles.role_id \
            lock_snapshots.snapshot member_roles.roles message_rules.channel_id message_rules.spec \
            permit_roles.role_id quarantines.saved_roles reaction_posts.menus reaction_posts.message form_panels.message rr_dropped_roles.role_id \
            rr_given.role_id rr_held_roles.roles rr_made_roles.role_id rr_picks.role_id \
            scheduled_jobs.payload sticky_msgs.channel_id sticky_runs.channel_id tickets.channel_id \
            former_staff_roles.role_id verify_started.roles verify_started.pass_roles temp_voice_channels.creator_id";
        let stays = [
            ("the message in Discord went with its channel", "form_panels.channel_id \
                message_sends.channel_id message_sends.body message_webhooks.channel_id giveaways.thread_id \
                message_runs.channel_id message_tag_runs.channel_id embeds.message_channel embeds.published \
                reaction_posts.channel_id ticket_panel_posts.channel_id \
                message_new_channels.channel_id temp_voice_channels.channel_id auto_slowmode.channel_id \
                invite_links.channel_id nsfw_scans.channel_id"),
            ("a record of what was", "action_log.target_id action_log.inverse appeals.log_channel \
                appeals.answers case_proofs.channel_id form_responses.review_channel form_responses.answers \
                joingate_actions.filters mod_actions.target_id nuke_incidents.data jobs_given_up.payload \
                reports.target_id reports.channel_id reports.log_channel_id ticket_events.details \
                ticket_transcripts.log_channel_id backups.image backups.messages bot_messages_undo.message \
                owner_handovers.paused_roles mcp_writes.target mcp_writes.body verify_actions.same_network"),
            ("a run that ends with an error or is asked again", "discord_edit.touched discord_edit.made \
                discord_edit.role_id discord_edit.role_held layout_imports.file layout_imports.parts \
                layout_imports.report pending_confirms.action role_give_runs.role_id \
                role_give_runs.with_role auto_setup_runs.steps auto_setup_runs.made \
                auto_setup_runs.choices auto_setup_runs.plan auto_setup_runs.progress \
                auto_setup_runs.works auto_setup_runs.todo"),
            ("matched with the live server by name when it is read", "channel_drafts.draft \
                channel_drafts.pushing channel_drafts.push_state server_layouts.image server_layouts.rules"),
            ("made again from what Discord says", "unpermittable_roles.role_id quarantine_overwrites.channel_id"),
            ("no role and no channel", "embeds.webhook embeds.category_id feeds.target feeds.message \
                feeds.last_post feeds.route_errors form_panels.forms form_templates.body \
                forms.channel_made forms.channel_panel forms.channel_issue giveaway_claims.place \
                giveaway_plans.spec giveaways.winner_ids giveaways.past_winners giveaways.needs_repost \
                heat_panic.raiders message_sends.posted_id owner_handovers.extra_owners \
                owner_handovers.trusted_admins owner_handovers.quarantine_whitelist permits.limits \
                rr_picks.post_id stat_layout.cards sticky_msgs.posted_id ticket_panel_posts.posted_by \
                ticket_panel_posts.posted_at"),
        ];
        let known: std::collections::BTreeSet<&str> = stays
            .iter()
            .map(|(_, l)| *l)
            .chain([moved])
            .flat_map(str::split_whitespace)
            .collect();
        // Column names that hold a server, a person, a message or a row of Brim in every table.
        let never = "guild_id user_id actor_id mod_id author_id editor_id member_id owner_id reporter_id \
            inviter_id host_id sponsor_id adder_id other_id audit_id entry_id last_id message_id \
            log_message_id session_id token_id webhook_id permit_id rule_id embed_id form_id feed_id \
            giveaway_id plan_id backup_id note_id short_id case_id row_id send_id";
        let live: Vec<String> = sqlx::query_scalar(
            "SELECT c.table_name || '.' || c.column_name FROM information_schema.columns c
             JOIN information_schema.tables t USING (table_schema, table_name)
             WHERE c.table_schema = 'public' AND t.table_type = 'BASE TABLE'
               AND (c.udt_name IN ('jsonb', 'json', '_int8')
                    OR c.column_name ~ 'role|channel|category|parent|target|thread|place|post|creator|_ids?$')
               AND c.column_name <> ALL(string_to_array($1, ' '))
               AND EXISTS (SELECT 1 FROM information_schema.columns g
                           WHERE g.table_schema = 'public' AND g.table_name = c.table_name
                             AND g.column_name = 'guild_id')",
        )
        .bind(never.split_whitespace().collect::<Vec<_>>().join(" "))
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
        let live: std::collections::BTreeSet<&str> = live.iter().map(String::as_str).collect();
        let new: Vec<_> = live.difference(&known).collect();
        assert!(new.is_empty(), "say if a restore moves these: {new:?}");
        let gone: Vec<_> = known.difference(&live).collect();
        assert!(gone.is_empty(), "these are gone: {gone:?}");
        t.cleanup().await;
    }

    /// A trigger for one role, a winner's role that ends later, the verification pass and a saved text
    /// name the new ids.
    #[tokio::test]
    async fn a_relink_moves_triggers_winner_roles_and_texts() {
        let Some(t) = crate::test_support::T::new(341).await else {
            return;
        };
        let g = t.g(0);
        let id = g.get() as i64;
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(0, t.owner(), json!({})).await;
        for q in [
            "DELETE FROM embeds WHERE guild_id = $1",
            "DELETE FROM verify_started WHERE guild_id = $1",
            "INSERT INTO verify_started (guild_id, granted, roles) VALUES ($1, true, ARRAY[$1 * 100 + 1])",
            "WITH e AS (INSERT INTO embeds (guild_id, name, updated_by, channel_id, message)
                        VALUES ($1, 'Rules', 1, $1 * 100 + 1,
                                jsonb_build_object('content', 'See <#' || ($1 * 100 + 1) || '>')) RETURNING id)
             INSERT INTO message_rules (guild_id, embed_id, kind, spec, created_by, updated_by)
             SELECT $1, id, 'trigger', jsonb_build_object('channels', '[]'::jsonb, 'roles',
                    jsonb_build_object('mode', 'only', 'ids', jsonb_build_array(($1 * 100 + 1)::text))), 1, 1 FROM e",
        ] {
            t.exec(q).await;
        }
        let job = json!({"id": 1, "user": 5, "role": old});
        let at = crate::app::now_secs() + 3600;
        let kind = brim_core::giveaways::ROLE_OFF_JOB;
        brim_core::jobs::enqueue(&t.app.pool, id, kind, job, at)
            .await
            .unwrap();
        t.exec(
            "INSERT INTO temp_voice_channels (channel_id, guild_id, creator_id, owner_id)
             VALUES ($1 * 100 + 9, $1, $1 * 100 + 1, 5)",
        )
        .await;
        relink(&t.app, g, &HashMap::from([(old, new)]), &img(&[old])).await;
        let creator: i64 =
            sqlx::query_scalar("SELECT creator_id FROM temp_voice_channels WHERE guild_id = $1")
                .bind(id)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(creator, new as i64, "the create channel made again");
        let (roles, text, channel): (Value, String, i64) = sqlx::query_as(
            "SELECT r.spec->'roles'->'ids', e.message->>'content', e.channel_id
             FROM message_rules r JOIN embeds e ON e.id = r.embed_id WHERE r.guild_id = $1",
        )
        .bind(id)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(roles, json!([new.to_string()]));
        assert_eq!((text, channel), (format!("See <#{new}>"), new as i64));
        assert_eq!(t.take(kind).await[0].1["role"], json!(new));
        let kept: Vec<i64> =
            sqlx::query_scalar("SELECT roles FROM verify_started WHERE guild_id = $1")
                .bind(id)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(kept, [new as i64]);
        t.exec("DELETE FROM embeds WHERE guild_id = $1").await;
        t.exec("DELETE FROM verify_started WHERE guild_id = $1")
            .await;
        t.exec("DELETE FROM temp_voice_channels WHERE guild_id = $1")
            .await;
        t.cleanup().await;
    }

    /// A form takes its channel made again, the picked one too: the job posts the button there.
    #[tokio::test]
    async fn a_relink_moves_the_channel_of_a_form() {
        use brim_core::forms::{self as store, Choice, Mode};
        let Some(t) = crate::test_support::T::new(705).await else {
            return;
        };
        let g = t.g(0);
        let id = g.get() as i64;
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(0, t.owner(), json!({})).await;
        for mode in [Mode::Made, Mode::Pick] {
            let mut s = store::Starter::StaffApplication.setup();
            let pick = (mode == Mode::Pick).then(|| Id::new(old));
            s.body.channel = Choice { mode, id: pick };
            let form = store::create(&t.app.pool, id, 9, &s)
                .await
                .unwrap()
                .unwrap();
            let made = mode == Mode::Made;
            store::record(&t.app.pool, form, Some(old as i64), made, Some(7))
                .await
                .unwrap();
            t.take(store::CHANNEL_JOB).await;
            relink(&t.app, g, &HashMap::from([(old, new)]), &img(&[old])).await;
            let f = store::get(&t.app.pool, id, form).await.unwrap().unwrap();
            assert_eq!(
                (f.channel_id, f.channel_made, f.channel_panel),
                (Some(new as i64), made, None),
                "{mode:?}"
            );
            assert_eq!(f.body.channel.id, pick.map(|_| Id::new(new)));
            let jobs = t.take(store::CHANNEL_JOB).await;
            assert_eq!(jobs.len(), 1, "{mode:?}");
            assert_eq!(jobs[0].1["id"], json!(form));
            assert!(store::delete(&t.app.pool, id, form)
                .await
                .unwrap()
                .is_some());
            t.take(store::CHANNEL_JOB).await;
        }
        t.cleanup().await;
    }

    /// The posted message of a drop-down menu gets the new role: its options hold role ids.
    #[tokio::test]
    async fn a_relink_edits_a_posted_drop_down_menu() {
        use brim_core::reaction_roles::{self as store, Item, Menu, Style};
        let Some(t) = crate::test_support::T::new(708).await else {
            return;
        };
        let g = t.g(0);
        let id = g.get() as i64;
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(0, t.owner(), json!({})).await;
        t.exec("DELETE FROM reaction_posts WHERE guild_id = $1")
            .await;
        let menu = Menu {
            style: Style::Menu,
            items: vec![Item {
                role: Id::new(old),
                label: "A".into(),
                description: String::new(),
                emoji: String::new(),
            }],
            ..Default::default()
        };
        let look = json!({"content": format!("Pick <@&{old}>")});
        let mut posts = vec![];
        // The second post's channel was deleted: Discord does not know its message.
        for (name, message) in [("one", 11), ("two", 12)] {
            let post = store::save(
                &t.app.pool,
                id,
                None,
                name,
                Some(&look),
                std::slice::from_ref(&menu),
            )
            .await
            .unwrap()
            .unwrap();
            store::record_post(&t.app.pool, id, post, 500 + message, message)
                .await
                .unwrap();
            posts.push(post);
        }
        t.set(|m| m.gone_messages.push(12));
        relink(&t.app, g, &HashMap::from([(old, new)]), &img(&[])).await;
        let jobs = t.take(store::POST_JOB).await;
        assert_eq!(jobs.len(), 2);
        for (_, p, _) in jobs {
            crate::reaction_roles::react_job(&t.app, g, &p)
                .await
                .unwrap();
        }
        assert_eq!(t.calls("PATCH /channels/511/messages/11"), 1);
        // The option, and the text's mention.
        assert_eq!(t.calls(&format!("\"value\":\"{new}\"")), 2);
        assert_eq!(t.calls(&format!("Pick <@&{new}>")), 2);
        let gone = store::post(&t.app.pool, id, posts[1]).await.unwrap();
        assert!(gone.unwrap().gone, "the Overview says it");
        t.exec("DELETE FROM reaction_posts WHERE guild_id = $1")
            .await;
        t.cleanup().await;
    }

    /// Sticky roles and a waiting main role restore name the role made again.
    #[tokio::test]
    async fn a_relink_moves_sticky_roles_and_waiting_restores() {
        let Some(t) = crate::test_support::T::new(39).await else {
            return;
        };
        let g = t.g(0);
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(0, t.owner(), json!({})).await;
        t.exec("DELETE FROM member_roles WHERE guild_id = $1").await;
        t.exec("INSERT INTO member_roles (guild_id, user_id, roles, joined_at) VALUES ($1, 5, ARRAY[$1 * 100 + 1, 9], now())")
            .await;
        let job = json!({"user": 5, "roles": [old, 9], "joined_at": 1});
        let at = crate::app::now_secs() + 3600;
        brim_core::jobs::enqueue(&t.app.pool, g.get() as i64, "restore_main_roles", job, at)
            .await
            .unwrap();
        relink(&t.app, g, &HashMap::from([(old, new)]), &img(&[old])).await;
        let kept: Vec<i64> =
            sqlx::query_scalar("SELECT roles FROM member_roles WHERE guild_id = $1")
                .bind(g.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(kept, [new as i64, 9]);
        let waiting = t.take("restore_main_roles").await;
        assert_eq!(waiting[0].1["roles"], json!([new, 9]));
        assert_eq!(waiting[0].1["joined_at"], json!(1));
        t.exec("DELETE FROM member_roles WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_relink_is_a_config_version_with_the_permit_roles() {
        let Some(t) = crate::test_support::T::new(203).await else {
            return;
        };
        let g = t.g(0);
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(
            0,
            t.owner(),
            json!({"logging": {"routes": {"anti_nuke": old.to_string()}}}),
        )
        .await;
        // Version 2 is the bot's forget_log_channel after the channel was deleted.
        sqlx::query("INSERT INTO guild_config (guild_id, version, config, changed_by) VALUES ($1, 2, $2, $3)")
            .bind(g.get() as i64)
            .bind(json!({"logging": {}, "catch": {"channel": old.to_string()}}))
            .bind(t.app.me.get() as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        let pid: i64 = sqlx::query_scalar(
            "INSERT INTO permits (guild_id, name) VALUES ($1, 'Admins') RETURNING id",
        )
        .bind(g.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO permit_roles (permit_id, guild_id, role_id, missing_since) VALUES ($1, $2, $3, now() - interval '8 days')")
            .bind(pid)
            .bind(g.get() as i64)
            .bind(old as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        relink(&t.app, g, &HashMap::from([(old, new)]), &img(&[old])).await;
        let (v, c): (i32, Value) = sqlx::query_as(
            "SELECT version, config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(g.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(v, 3);
        assert_eq!(c["catch"]["channel"], json!(new.to_string()));
        assert_eq!(c["logging"]["routes"]["anti_nuke"], json!(new.to_string()));
        let role: i64 = sqlx::query_scalar("SELECT role_id FROM permit_roles WHERE permit_id = $1")
            .bind(pid)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        assert_eq!(role, new as i64);
        let missing: bool = sqlx::query_scalar(
            "SELECT missing_since IS NOT NULL FROM permit_roles WHERE permit_id = $1",
        )
        .bind(pid)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert!(
            !missing,
            "the restored role is not missing: the sweep must not drop it"
        );
        assert_eq!(
            t.take("permit_sync").await.len(),
            1,
            "the members get the new role"
        );
        // R-h3 7: a route staff removed before the deletion stays removed, and with no deletion
        // version by the bot nothing comes back from an old version.
        let routes = |r: Value| json!({"logging": {"routes": r}});
        let o = old.to_string();
        for (i, versions, want) in [
            (
                1,
                vec![
                    (routes(json!({"anti_nuke": o, "panic": o})), None),
                    (routes(json!({"panic": o})), Some(t.owner())),
                    (routes(json!({})), Some(t.app.me.get())),
                ],
                json!({"panic": new.to_string()}),
            ),
            (
                2,
                vec![
                    (routes(json!({"anti_nuke": o})), None),
                    (routes(json!({})), Some(t.owner())),
                ],
                json!({}),
            ),
        ] {
            let gi = t.g(i).get() as i64;
            for (v, (c, by)) in versions.into_iter().enumerate() {
                sqlx::query("INSERT INTO guild_config (guild_id, version, config, changed_by) VALUES ($1, $2, $3, $4)")
                    .bind(gi)
                    .bind(v as i32 + 1)
                    .bind(c)
                    .bind(by.map(|b| b as i64))
                    .execute(&t.app.pool)
                    .await
                    .unwrap();
            }
            relink(&t.app, t.g(i), &HashMap::from([(old, new)]), &img(&[old])).await;
            let c: Value = sqlx::query_scalar(
                "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
            )
            .bind(gi)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
            assert_eq!(c["logging"]["routes"], want, "server {i}");
        }
        // R-h3 round 2, 1: a nuke deleted two log channels, one bot version each; both come back.
        let (o2, n2) = (old + 10, new + 10);
        let gi = t.g(3).get() as i64;
        for (v, (r, by)) in [
            (
                json!({"anti_nuke": old.to_string(), "panic": o2.to_string()}),
                None,
            ),
            (json!({"panic": o2.to_string()}), Some(t.app.me.get())),
            (json!({}), Some(t.app.me.get())),
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query("INSERT INTO guild_config (guild_id, version, config, changed_by) VALUES ($1, $2, $3, $4)")
                .bind(gi)
                .bind(v as i32 + 1)
                .bind(routes(r))
                .bind(by.map(|b| b as i64))
                .execute(&t.app.pool)
                .await
                .unwrap();
        }
        relink(
            &t.app,
            t.g(3),
            &HashMap::from([(old, new), (o2, n2)]),
            &img(&[old, o2]),
        )
        .await;
        let c: Value = sqlx::query_scalar(
            "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(gi)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(
            c["logging"]["routes"],
            json!({"anti_nuke": new.to_string(), "panic": n2.to_string()})
        );
        t.cleanup().await;
    }
}
