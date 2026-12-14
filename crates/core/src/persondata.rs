//! Where one person's data lives, for their own requests to see or delete it (security review,
//! s02:t-pv-rights-channel). The bot does a request after the bot owner approved it on the
//! dashboard; the dashboard shows the bot owner these counts first.
//!
//! Only data about the person as a member is deleted. Kept, and shown to them: the Raider List (it
//! has its own appeal), appeal and report blacklists (they stop abuse), staff lists (changed on the
//! Permits page) and a live quarantine (it ends with its release). What the person did as staff
//! (cases they gave, notes they wrote) is neither shown nor deleted here.

/// One table: `col` holds the person's user id.
pub struct Place {
    pub table: &'static str,
    pub col: &'static str,
    /// Columns left out of what the person is sent: other people (staff, reporters) and secrets.
    pub hide: &'static [&'static str],
    /// Extra SQL condition for the delete, e.g. open tickets stay.
    pub keep: Option<&'static str>,
    /// Extra SQL condition for the count, the file and the delete: which rows of `col` are the
    /// person's own (a column that also holds staff actions).
    pub only: Option<&'static str>,
    pub delete: bool,
    pub show: bool,
    /// `col` is a list of user ids (`$1 = ANY(col)`), not one.
    pub any: bool,
}

const fn p(table: &'static str, col: &'static str, hide: &'static [&'static str]) -> Place {
    Place {
        table,
        col,
        hide,
        keep: None,
        only: None,
        delete: true,
        show: true,
        any: false,
    }
}

/// A list of user ids (winners): kept and shown; [`ANONYMIZE`] takes the person out of it.
const fn listed(table: &'static str, col: &'static str, hide: &'static [&'static str]) -> Place {
    Place {
        any: true,
        ..kept(table, col, hide)
    }
}

/// Kept on a delete request, but shown.
const fn kept(table: &'static str, col: &'static str, hide: &'static [&'static str]) -> Place {
    Place {
        delete: false,
        ..p(table, col, hide)
    }
}

/// A `ticket_events` row of the ticket's own member.
const OWN_TICKET: &str = "EXISTS (SELECT 1 FROM tickets k WHERE k.guild_id = t.guild_id
            AND k.number = t.number AND k.user_id = t.actor_id)";

/// An event of a closed ticket: an open ticket keeps its history until it is closed.
const TICKET_CLOSED: &str = "EXISTS (SELECT 1 FROM tickets k WHERE k.guild_id = t.guild_id
            AND k.number = t.number AND k.closed_at IS NOT NULL)";

/// The delete condition of `cases`, shared by a request and by [`sweep_kept`].
const CASE_KEEP: &str = "case_no < (SELECT max(case_no) FROM cases m WHERE m.guild_id = t.guild_id)
            AND NOT COALESCE(active AND expires_at > now(), false)";

pub const PLACES: &[Place] = &[
    Place {
        // The server's newest case stays, without the person (see `ANONYMIZE`). Case numbers now
        // come from `case_counters`, so this rule is no longer needed for the numbers; it stays
        // until an older binary, which reads MAX(case_no), can no longer run.
        // A warn that still counts stays, with the person, until it ends (owner decision 2026-11-19:
        // "Warns stay until they expire"); `sweep_kept` removes it then.
        keep: Some(CASE_KEEP),
        // `proof`: the column from before migration 4037 (staff proof; the file leaves proofs out).
        ..p("cases", "user_id", &["mod_id", "proof"])
    },
    // The colours a person saved in the colour picker (their own list per server).
    p("user_saved_colours", "user_id", &[]),
    // Note text is left out of the file until owner decision decides (staff write notes privately).
    p("notes", "user_id", &["author_id", "text"]),
    Place {
        // A report staff have not handled yet stays until they do.
        keep: Some("status <> 'open'"),
        // The reporter's reason can name them.
        ..p("reports", "target_id", &["reporter_id", "handled_by", "reason"])
    },
    Place {
        keep: Some("status <> 'open'"),
        // What staff did to the other member is not the reporter's data.
        ..p("reports", "reporter_id", &["handled_by", "action"])
    },
    Place {
        // An appeal staff have not decided yet stays until they do.
        keep: Some("status <> 'open'"),
        ..p("appeals", "user_id", &["decided_by", "log_channel", "log_message"])
    },
    Place {
        // An open ticket still has its channel; it goes once closed. The newest stays, like cases.
        keep: Some("closed_at IS NOT NULL AND number < (SELECT max(number) FROM tickets m WHERE m.guild_id = t.guild_id)"),
        ..p("tickets", "user_id", &["closed_by", "claimed_by"])
    },
    Place {
        // What they did in their own tickets (opened, closed). A staff member's actions in other
        // members' tickets are staff actions. A deleted ticket takes its events with it, and the
        // newest ticket, which stays without the person, loses theirs by trigger
        // `ticket_forget_person` (migration 4320).
        only: Some(OWN_TICKET),
        keep: Some(TICKET_CLOSED),
        ..p("ticket_events", "actor_id", &[])
    },
    p("ticket_users", "user_id", &[]),
    p("automod_strikes", "user_id", &[]),
    p("member_roles", "user_id", &[]),
    p("invite_joins", "user_id", &["inviter_id"]),
    p("invite_members", "user_id", &["inviter_id"]),
    p("joingate_actions", "user_id", &["adder_id"]),
    // An alt row names the other members on the same network: never sent to this one.
    p("verify_actions", "user_id", &["same_network"]),
    // The row of another member that names this one: kept for that member, this one taken out.
    listed("verify_actions", "same_network", &["user_id", "same_network"]),
    p("raid_log", "user_id", &[]),
    p("giveaway_entries", "user_id", &[]),
    p("giveaway_claims", "user_id", &[]),
    p("giveaway_code_tries", "user_id", &[]),
    // All of them, also an application staff did not decide yet (forms plan). Anonymous ones
    // have no user ID, so Brim cannot find them.
    p("form_responses", "user_id", &["user_key", "decided_by", "review_msg"]),
    p("form_drafts", "user_id", &[]),
    p("rr_picks", "user_id", &[]),
    p("rr_given", "user_id", &[]),
    p("rr_held_roles", "user_id", &[]),
    p("verify_ips", "user_id", &["ip_hash"]),
    p("verify_timeouts", "user_id", &[]),
    Place {
        // A "Not NSFW" row is the server's allow for that image (PITFALLS: user decisions stay).
        keep: Some("feedback IS DISTINCT FROM 'fp'"),
        ..p("nsfw_scans", "user_id", &["sha256", "feedback_by"])
    },
    p("mod_actions", "target_id", &["mod_id", "audit_id"]),
    p("message_runs", "member_id", &[]),
    p("message_tag_runs", "member_id", &[]),
    Place {
        // A DM with a delete time stays until Brim deletes it (`ANONYMIZE` takes the person out).
        keep: Some("delete_at IS NULL"),
        // A message a button or rule sent them by DM (the Sent log).
        ..p("message_sends", "dm_user", &["sent_by", "hook_gone_by"])
    },
    // Their presses of counting buttons (migration 4120).
    p("button_presses", "user_id", &[]),
    // Invite links they made with the invites command.
    p("invite_links", "owner_id", &[]),
    // Who may join a temporary voice channel. The channel row ends with the channel.
    p("temp_voice_access", "user_id", &[]),
    kept("temp_voice_channels", "owner_id", &["creator_id"]),
    kept("temp_voice_channels", "creator_id", &["owner_id"]),
    // Giveaways they host, sponsor or won: the giveaway stays for the server, [`ANONYMIZE`] takes them out.
    kept("giveaways", "host_id", GIVEAWAY_HIDE),
    kept("giveaways", "sponsor_id", GIVEAWAY_HIDE),
    listed("giveaways", "winner_ids", GIVEAWAY_HIDE),
    listed("giveaways", "past_winners", GIVEAWAY_HIDE),
    kept("giveaway_plans", "host_id", &["created_by", "sponsor_id"]),
    kept("giveaway_plans", "sponsor_id", &["created_by", "host_id"]),
    // The last seen name and avatar, kept for the avatar and name change logs (migration 4044).
    p("profile_snapshot", "user_id", &[]),
    // Their dashboard logins. The bot's role may not delete them: the dashboard deletes them when
    // the bot owner approves the delete (`dashboard::datareq::decide`).
    Place {
        show: false,
        ..kept("dash_session", "user_id", &[])
    },
    // Recent wrong 2FA codes and rescue claim tries (an hour at most): deleting them lifts a lockout.
    Place {
        show: false,
        ..kept("dash_fails", "user_id", &[])
    },
    // A credential, not member data: deleting it would let whoever holds the Discord account
    // enrol a new authenticator by DM code and pass 2FA (security pass, batch 8).
    Place {
        show: false,
        ..kept("dash_totp", "user_id", &[])
    },
    kept("appeal_blacklist", "user_id", &["added_by"]),
    kept("report_blacklist", "user_id", &["added_by"]),
    kept("quarantines", "user_id", &[]),
    // The channel access a live quarantine took away; it ends with the release.
    kept("quarantine_overwrites", "user_id", &[]),
    // A ban that follows a ban on another server: a moderation record, like a case.
    kept("ban_sync_links", "user_id", &["actor_id", "mod_id"]),
    kept("extra_owners", "user_id", &[]),
    kept("trusted_admins", "user_id", &[]),
    kept("permit_members", "user_id", &["added_by"]),
    kept("raiders", "user_id", &["reviewed_by"]),
    kept(
        "raider_evidence",
        "user_id",
        // Which servers reported them stays hidden, as on the Raider List status page.
        &["source_owner", "source_guild", "ref", "reporter_id", "note", "detail"],
    ),
    kept("raider_appeals", "user_id", &["decided_by"]),
    kept("raider_actions", "user_id", &[]),
    // What anti-nuke and moderation did to them: kept, so a revert still finds the action.
    kept("action_log", "target_id", &["actor_id", "audit_id"]),
    kept("raider_reviews", "user_id", &["actor", "note"]),
    kept("raider_allow", "user_id", &["by"]),
];

/// Other people in a giveaway row: who made it, the other winners, the entry code.
const GIVEAWAY_HIDE: &[&str] = &[
    "created_by",
    "host_id",
    "sponsor_id",
    "winner_ids",
    "past_winners",
    "code_hash",
];

/// Columns that hold a user id but are not in [`PLACES`], and why. The test
/// `every_member_column_is_listed` fails for a new one that is in neither list.
pub const NOT_ASKED: &[(&str, &str, &str)] = &[
    (
        "app_owner",
        "user_id",
        "the owner of the Discord application",
    ),
    ("guild_owners", "owner_id", "server owners, as Discord says"),
    ("rescue_owners", "user_id", "who holds a server's ownership"),
    (
        "rescue_owners",
        "discord_owner",
        "who holds a server's ownership",
    ),
    (
        "owner_handovers",
        "new_owner",
        "a server's ownership change",
    ),
    (
        "owner_handovers",
        "old_owner",
        "a server's ownership change",
    ),
    (
        "data_requests",
        "user_id",
        "the request itself, kept as the record that it was done",
    ),
    (
        "invite_joins",
        "inviter_id",
        "the inviter of another member, part of that member's record",
    ),
    (
        "invite_members",
        "inviter_id",
        "the inviter of another member, part of that member's record",
    ),
    (
        "joingate_actions",
        "adder_id",
        "who added a bot, a staff action",
    ),
    (
        "raider_evidence",
        "source_owner",
        "the owner of the server that reported, a staff action",
    ),
    (
        "panic_hits",
        "user_id",
        "the count towards panic mode, minutes long",
    ),
    (
        "command_cooldowns",
        "user_id",
        "a command cooldown, an hour long at most",
    ),
    (
        "heat_panic",
        "raiders",
        "the accounts of a running raid, minutes long",
    ),
    (
        "permit_strip",
        "user_id",
        "a permit removal that is waiting, a staff action",
    ),
    (
        "raider_evidence",
        "reporter_id",
        "the staff member who reported, a staff action",
    ),
    (
        "dashboard_audit",
        "user_id",
        "who changed settings on the dashboard, a staff action",
    ),
    ("role_give_runs", "raiders", "a count, not a user id"),
    (
        "member_reads",
        "after",
        "the last member a member list read reached, cleared when the read ends",
    ),
    (
        "role_give_runs",
        "after",
        "the last member a role give run reached, a staff action",
    ),
    (
        "owner_handovers",
        "extra_owners",
        "a server's ownership change: the staff it removed",
    ),
    (
        "owner_handovers",
        "trusted_admins",
        "a server's ownership change: the staff it removed",
    ),
    (
        "owner_handovers",
        "quarantine_whitelist",
        "a server's ownership change: the staff it removed",
    ),
    (
        "command_uses",
        "actor_id",
        "a staff member's command count, an hour long",
    ),
    (
        "bot_profile_ops",
        "actor_id",
        "an owner's change of the bot's profile, a staff action",
    ),
    (
        "ban_sync_links",
        "actor_id",
        "who banned on the first server, a staff action",
    ),
    (
        "action_log",
        "actor_id",
        "who did a counted anti-nuke action, kept 90 days so a revert finds it",
    ),
];

/// Names of number columns that never hold a person: ids of servers, channels, messages, roles and
/// Brim's own rows, counts and times. Every other number column of the schema must be in
/// [`PLACES`], [`STAFF_COLUMNS`] or [`NOT_ASKED`] (test `every_person_column_is_listed`).
pub const NOT_A_PERSON: &[&str] = &[
    "id",
    "guild_id",
    "channel_id",
    "message_id",
    "role_id",
    "category_id",
    "parent_id",
    "thread_id",
    "webhook_id",
    "audit_id",
    "entry_id",
    "last_id",
    "case_no",
    "number",
    "version",
    "execution_time",
    "after_guild",
    "source_guild",
    "server_id",
    "last_guild",
    "step_up_guild",
    "allow",
    "deny",
    "roles",
    "saved_roles",
    "with_role",
    "ping_role",
    "channel_panel",
    "message_channel",
    "log_channel",
    "log_channel_id",
    "log_message",
    "log_message_id",
    "review_channel",
    "review_msg",
    "panel_msg",
    "post_id",
    "posted_id",
    "embed_id",
    "send_id",
    "rule_id",
    "feed_id",
    "form_id",
    "forms",
    "forms_upto",
    "responses_upto",
    "giveaway_id",
    "plan_id",
    "permit_id",
    "note_id",
    "token_id",
    "nonce",
    "run",
    "made",
    "touched",
    "n",
    "no",
    "total",
    "seen",
    "given",
    "had",
    "quarantined",
    "refused",
    "members",
    "until",
    "raid_ms",
    "duration_s",
    "cap_end_ms",
    "last_cap_duration_ms",
    "last_strike_ms",
    "last_step",
];

/// Names of columns that hold the staff member who did something. What a person did as staff is
/// neither shown nor deleted by a data request (see the top of this file).
pub const STAFF_COLUMNS: &[&str] = &[
    "mod_id",
    "actor",
    "added_by",
    "approved_by",
    "author_id",
    "by",
    "changed_by",
    "claimed_by",
    "closed_by",
    "created_by",
    "decided_by",
    "done_by",
    "editor_id",
    "feedback_by",
    "handled_by",
    "hook_gone_by",
    "made_by",
    "posted_by",
    "pushing_by",
    "requested_by",
    "reviewed_by",
    "sent_by",
    "started_by",
    "updated_by",
];

/// The condition that finds the person's rows; $1 the user id.
fn is_them(p: &Place) -> String {
    let only = p.only.map(|o| format!(" AND {o}")).unwrap_or_default();
    if p.any {
        format!("$1 = ANY({}){only}", p.col)
    } else {
        format!("{} = $1{only}", p.col)
    }
}

/// `SELECT count(*)` of the rows a request would touch; $1 the user id.
pub fn count_sql(p: &Place) -> String {
    format!("SELECT count(*) FROM {} t WHERE {}", p.table, is_them(p))
}

/// The person's rows as JSON without the hidden columns; $1 the user id. At most 5,000 per table.
pub fn show_sql(p: &Place) -> String {
    let hide: String = p.hide.iter().map(|c| format!(" - '{c}'")).collect();
    format!(
        "SELECT COALESCE(jsonb_agg(r), '[]') FROM (SELECT to_jsonb(t){hide} AS r FROM {} t WHERE {} LIMIT 5000) x",
        p.table,
        is_them(p)
    )
}

/// The DELETE for a deleted place; $1 the user id.
pub fn delete_sql(p: &Place) -> Option<String> {
    p.delete.then(|| {
        let keep = p.keep.map(|k| format!(" AND {k}")).unwrap_or_default();
        format!("DELETE FROM {} t WHERE {}{keep}", p.table, is_them(p))
    })
}

/// Run after the deletes: the rows a delete keeps for their number or as a user decision lose the
/// person; $1 the user id.
pub const ANONYMIZE: &[&str] = &[
    // The case's proofs and edit history go with the person: trigger `case_forget_person` (4037).
    // Not a warn that still counts: without the person its points would be gone at once.
    "UPDATE cases SET user_id = 0, reason = NULL, proof = NULL WHERE user_id = $1
     AND NOT COALESCE(active AND expires_at > now(), false)",
    // `user_id = 0` means "deleted by request": trigger `ticket_forget_person` then deletes the
    // member's own events of the ticket. Only this line and `sweep_kept` may set it.
    "UPDATE tickets SET user_id = 0 WHERE user_id = $1 AND closed_at IS NOT NULL",
    // A "Not NSFW" row stays as the server's allow for that image.
    "UPDATE nsfw_scans SET user_id = NULL WHERE user_id = $1",
    // A repeating plan would copy the person into every new giveaway.
    "UPDATE giveaway_plans SET host_id = NULL WHERE host_id = $1",
    "UPDATE giveaway_plans SET sponsor_id = NULL WHERE sponsor_id = $1",
    "UPDATE giveaways SET host_id = NULL WHERE host_id = $1",
    "UPDATE giveaways SET sponsor_id = NULL WHERE sponsor_id = $1",
    "UPDATE giveaways SET winner_ids = array_remove(winner_ids, $1) WHERE $1 = ANY(winner_ids)",
    "UPDATE giveaways SET past_winners = array_remove(past_winners, $1) WHERE $1 = ANY(past_winners)",
    "UPDATE message_sends SET dm_user = NULL WHERE dm_user = $1",
    "UPDATE verify_actions SET same_network = array_remove(same_network, $1) WHERE $1 = ANY(same_network)",
];

/// Older config versions name the person (a removed staff member, a blocked ticket user): their id
/// becomes "0" there. The current version stays, so nothing changes in what the bot does; $1 the
/// id as text with its quotes, e.g. `"123"`.
pub const SCRUB_CONFIG_HISTORY: &str =
    "UPDATE guild_config c SET config = replace(c.config::text, $1, '\"0\"')::jsonb
     WHERE strpos(c.config::text, $1) > 0
       AND c.version < (SELECT max(version) FROM guild_config m WHERE m.guild_id = c.guild_id)";

/// What a delete request keeps until it ends, with the column that says when the row was made:
/// a warn that still counts, an open report or appeal, an open ticket.
const KEPT_UNTIL_ENDED: &[(&str, &str, &str)] = &[
    ("cases", "user_id", "created_at"),
    ("reports", "target_id", "created_at"),
    ("reports", "reporter_id", "created_at"),
    ("appeals", "user_id", "created_at"),
    ("tickets", "user_id", "opened_at"),
];

/// Finishes done delete requests (owner decision 2026-11-19): a row the request kept until it ended (see
/// [`KEPT_UNTIL_ENDED`]) is deleted once it has ended, with the request's own keep condition, and
/// a server's newest case or ticket then loses the person, as [`ANONYMIZE`] does. Only rows from
/// before the request: later ones are new data. Every done request, with no time window: a
/// restored backup or a long stop can bring an ended row back long after its request. Migration
/// 4040 has the indexes that find the rows.
pub async fn sweep_kept(pool: &sqlx::PgPool) -> sqlx::Result<u64> {
    let asked = |col: &str, made: &str| {
        format!(
            "EXISTS (SELECT 1 FROM data_requests r WHERE r.kind = 'delete' AND r.status = 'done'
                     AND r.user_id = t.{col} AND t.{made} < r.done_at)"
        )
    };
    let mut sql = vec![];
    for (table, col, made) in KEPT_UNTIL_ENDED {
        let place = PLACES.iter().find(|p| p.table == *table && p.col == *col);
        let keep = place
            .and_then(|p| p.keep)
            .expect("a kept place has a keep condition");
        let asked = asked(col, made);
        sql.push(format!("DELETE FROM {table} t WHERE {asked} AND {keep}"));
    }
    sql.push(format!(
        "UPDATE cases t SET user_id = 0, reason = NULL, proof = NULL WHERE {}
         AND NOT COALESCE(active AND expires_at > now(), false)",
        asked("user_id", "created_at")
    ));
    sql.push(format!(
        "UPDATE tickets t SET user_id = 0 WHERE {} AND closed_at IS NOT NULL",
        asked("user_id", "opened_at")
    ));
    let mut tx = pool.begin().await?;
    let mut n = 0;
    for q in sql {
        n += sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&mut *tx)
            .await?
            .rows_affected();
    }
    tx.commit().await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_is_built_from_the_list_only() {
        let t = PLACES.iter().find(|p| p.table == "tickets").unwrap();
        assert_eq!(
            delete_sql(t).unwrap(),
            "DELETE FROM tickets t WHERE user_id = $1 AND closed_at IS NOT NULL AND number < (SELECT max(number) FROM tickets m WHERE m.guild_id = t.guild_id)"
        );
        assert!(show_sql(&PLACES[0]).contains("to_jsonb(t) - 'mod_id' - 'proof' AS r"));
        assert!(PLACES
            .iter()
            .filter(|p| p.table.starts_with("raider") || p.table.ends_with("blacklist"))
            .all(|p| delete_sql(p).is_none()));
        let w = PLACES.iter().find(|p| p.col == "winner_ids").unwrap();
        assert!(count_sql(w).ends_with("WHERE $1 = ANY(winner_ids)"));
    }

    /// Every number column of the migrated schema is a person in a data request (`PLACES`), a staff
    /// column, named in `NOT_ASKED` with a reason, or a known non-person name, so a new table or
    /// column with a person in it cannot be left out of the delete and the file unseen.
    #[tokio::test]
    async fn every_person_column_is_listed() {
        let Ok(url) = crate::db::test_url() else {
            return;
        };
        let pool = crate::db::connect(&url).await.unwrap();
        let cols: Vec<(String, String)> = sqlx::query_as(
            "SELECT c.table_name::text, c.column_name::text FROM information_schema.columns c
             JOIN information_schema.tables t USING (table_schema, table_name)
             WHERE c.table_schema = 'public' AND t.table_type = 'BASE TABLE'
               AND c.udt_name IN ('int8', '_int8') AND c.table_name <> '_sqlx_migrations'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(cols.len() > 200, "{}", cols.len());
        let missing: Vec<_> = cols
            .iter()
            .filter(|(t, c)| {
                !NOT_A_PERSON.contains(&c.as_str())
                    && !STAFF_COLUMNS.contains(&c.as_str())
                    && !PLACES.iter().any(|p| p.table == t && p.col == c)
                    && !NOT_ASKED.iter().any(|n| n.0 == t && n.1 == c)
            })
            .collect();
        assert!(
            missing.is_empty(),
            "add these to persondata PLACES (and PRIVACY.md), to NOT_ASKED with a reason, or, for a column that is never a person, to NOT_A_PERSON: {missing:?}"
        );
        for (t, c) in NOT_ASKED.iter().map(|n| (n.0, n.1)) {
            assert!(
                cols.iter().any(|(a, b)| a == t && b == c),
                "NOT_ASKED names {t}.{c}, which is gone"
            );
        }
        // And no stale entry: each named column exists.
        for p in PLACES {
            sqlx::query(sqlx::AssertSqlSafe(count_sql(p)))
                .bind(0_i64)
                .fetch_one(&pool)
                .await
                .unwrap_or_else(|e| panic!("{}.{}: {e}", p.table, p.col));
        }
        for q in ANONYMIZE {
            let mut tx = pool.begin().await.unwrap();
            sqlx::query(*q).bind(0_i64).execute(&mut *tx).await.unwrap();
            tx.rollback().await.unwrap();
        }
    }
}
