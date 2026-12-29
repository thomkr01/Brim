use std::{cmp::Reverse, collections::HashMap};

/// Each role's place in Discord's role order, as a dense position with @everyone at 0. Discord
/// breaks a position tie by id, the older (lower) id ranking higher. Every role on a server whose
/// roles were never reordered sits at position 1, so comparing raw positions there is wrong.
pub fn ranks(roles: impl IntoIterator<Item = (u64, i64)>, everyone: u64) -> HashMap<u64, i64> {
    let mut v: Vec<_> = roles.into_iter().collect();
    v.sort_by_key(|&(id, pos)| (id != everyone, pos, Reverse(id)));
    v.into_iter()
        .enumerate()
        .map(|(i, (id, _))| (id, i as i64))
        .collect()
}

/// Why `role` cannot be the quarantine role or a main role, which the bot edits and hands out:
/// @everyone, a managed (bot, booster, integration) role, or one not below the bot's top role.
/// `rank` and `bot_top` are [`ranks`] positions.
pub fn unfit(
    guild: u64,
    role: u64,
    managed: bool,
    rank: i64,
    bot_top: i64,
) -> Option<&'static str> {
    if role == guild {
        Some("it is @everyone (leave the main roles empty to use @everyone)")
    } else if managed {
        Some("Discord manages it (a bot, booster or integration role)")
    } else if rank >= bot_top {
        Some("it is not below Brim's highest role")
    } else {
        None
    }
}

/// What to send so that roles below the bot stand in a wanted order.
#[derive(Debug, PartialEq, Eq)]
pub enum Order {
    /// They stand in that order already: send nothing.
    Right,
    /// The one position list to send, lowest first: (role, position).
    Send(Vec<(u64, i64)>),
}

/// The one rule that sets role places. `raw` holds every role with Discord's own position, not
/// [`ranks`]; `bot_top` is the bot's highest role; `want` the roles below it, highest first (one it
/// lacks goes next to its neighbour of now, one that is not below the bot is left out).
///
/// Every role gets a place of its own, never a tie. When fewer numbers than roles are free below
/// the bot, as on a server nobody sorted, the list holds every role but @everyone: the bot's and
/// those above it in the order of now, which Discord takes, as nothing there moves.
pub fn order(raw: &HashMap<u64, i64>, everyone: u64, bot_top: u64, want: &[u64]) -> Order {
    let now = below(raw, everyone, bot_top);
    let mut want: Vec<u64> = want.iter().filter(|r| now.contains(r)).copied().collect();
    want = weave(&want, &now);
    if want == now {
        return Order::Right;
    }
    want.reverse();
    if want.len() as i64 >= raw.get(&bot_top).copied().unwrap_or(0) {
        let rank = ranks(raw.iter().map(|(&i, &p)| (i, p)), everyone);
        let mut rest: Vec<u64> = raw.keys().copied().collect();
        rest.retain(|r| *r != everyone && !now.contains(r));
        rest.sort_by_key(|r| rank[r]);
        want.extend(rest);
    }
    Order::Send(want.into_iter().zip(1..).collect())
}

/// The body of `PATCH /guilds/{id}/roles` for the list of [`Order::Send`].
pub fn order_body(list: &[(u64, i64)]) -> serde_json::Value {
    let one = |(id, at): &(u64, i64)| serde_json::json!({"id": id.to_string(), "position": at});
    list.iter().map(one).collect()
}

/// Said by [`refused`] to a bot that may move roles.
pub const NO_ROOM: &str = "Discord did not let Brim put the roles in order. In Discord, open Server Settings, then Roles, drag Brim's role to the top and save. When it is at the top already, move any other role one place. Then try again.";

/// Said by [`refused`] to a bot that may not.
pub const NO_MANAGE: &str = "Brim does not have the Manage Roles permission, so it cannot put the roles in order. In Discord, open Server Settings, then Roles, pick Brim's role, turn on Manage Roles and save. Then try again.";

/// What to tell a person when Discord refuses the list of [`Order::Send`] with "missing
/// permissions". `may` is what the bot's roles and @everyone give it on the server.
pub fn refused(may: u64) -> &'static str {
    const ADMINISTRATOR: u64 = 1 << 3;
    const MANAGE_ROLES: u64 = 1 << 28;
    match may & (ADMINISTRATOR | MANAGE_ROLES) {
        0 => NO_MANAGE,
        _ => NO_ROOM,
    }
}

/// The bot's highest role of `mine`, the roles it holds. @everyone when it holds none.
pub fn top_of(raw: &HashMap<u64, i64>, everyone: u64, mine: &[u64]) -> u64 {
    let rank = ranks(raw.iter().map(|(&i, &p)| (i, p)), everyone);
    let top = mine.iter().filter(|r| rank.contains_key(r));
    top.max_by_key(|r| rank[r]).copied().unwrap_or(everyone)
}

/// The roles below `bot_top` but @everyone, highest first, as they stand: the start of a `want`
/// for [`order`].
pub fn below(raw: &HashMap<u64, i64>, everyone: u64, bot_top: u64) -> Vec<u64> {
    let rank = ranks(raw.iter().map(|(&i, &p)| (i, p)), everyone);
    let top = rank.get(&bot_top).copied().unwrap_or(0);
    let under = |r: &&u64| **r != everyone && rank[r] < top;
    let mut v: Vec<u64> = raw.keys().filter(under).copied().collect();
    v.sort_by_key(|r| Reverse(rank[r]));
    v
}

/// `base` in its order, with each id of `other` it lacks put in right below its nearest higher
/// neighbour in `other`, or right above its nearest lower one. Both highest first.
pub fn weave(base: &[u64], other: &[u64]) -> Vec<u64> {
    let mut out = base.to_vec();
    for (i, id) in other.iter().enumerate() {
        if out.contains(id) {
            continue;
        }
        let find = |x: &u64| out.iter().position(|o| o == x);
        let above = other[..i].iter().rev().find_map(find).map(|p| p + 1);
        let at = above.or_else(|| other[i + 1..].iter().find_map(find));
        out.insert(at.unwrap_or(out.len()), *id);
    }
    out
}

/// A role (or channel) that was made again: the rows that hold its id name the new one, in JSON,
/// saved texts, saved roles and waiting jobs. The bot calls it after a restore, the dashboard after a Fix that makes a level
/// role again. A failed step keeps no other from running.
pub async fn move_in_rows(pool: &sqlx::PgPool, guild: i64, old: u64, new: u64) -> sqlx::Result<()> {
    // A saved id is a quoted string, so a text swap cannot hit another number.
    let (quoted, plain) = (
        [format!("\"{old}\""), format!("\"{new}\"")],
        [old.to_string(), new.to_string()],
    );
    let mut res = Ok(());
    for (table, column, ids) in [
        ("reaction_posts", "menus", &quoted),
        ("forms", "body", &quoted),
        // The own texts of the reaction role posts and form panels.
        ("reaction_posts", "message", &plain),
        ("form_panels", "message", &plain),
        // The questions and texts of a form.
        ("forms", "body", &plain),
        ("form_templates", "body", &plain),
        ("feeds", "message", &plain),
        // The roles that may use a trigger, or not.
        ("message_rules", "spec", &quoted),
        // Mentions in texts (`<#id>`, `<@&id>`, a link to the channel).
        ("embeds", "message", &plain),
        ("bot_messages", "message", &plain),
    ] {
        // The first channel of an old server has the id of the server, which stands in links too.
        if ids == &plain && old as i64 == guild {
            continue;
        }
        let r = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET {column} = replace({column}::text, $2, $3)::jsonb
             WHERE guild_id = $1 AND strpos({column}::text, $2) > 0"
        )))
        .bind(guild)
        .bind(&ids[0])
        .bind(&ids[1])
        .execute(pool)
        .await;
        res = res.and(r.map(drop));
    }
    for q in [
        // Roles that Brim gives or gives back. A job's payload holds numbers, so it is rebuilt.
        "UPDATE quarantines SET saved_roles = array_replace(saved_roles, $2, $3) WHERE guild_id = $1",
        "UPDATE rr_held_roles SET roles = array_replace(roles, $2, $3) WHERE guild_id = $1",
        "UPDATE feeds SET ping_role = $3 WHERE guild_id = $1 AND ping_role = $2",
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
        "UPDATE forms SET description = replace(description, ($2::bigint)::text, ($3::bigint)::text)
         WHERE guild_id = $1 AND $2 <> $1",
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
        let r = sqlx::query(q)
            .bind(guild)
            .bind(old as i64)
            .bind(new as i64)
            .execute(pool)
            .await;
        res = res.and(r.map(drop));
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_managed_and_high_roles_are_unfit() {
        assert!(unfit(1, 1, false, 0, 5).is_some());
        assert!(unfit(1, 2, true, 2, 5).is_some());
        assert!(unfit(1, 2, false, 5, 5).is_some());
        assert_eq!(unfit(1, 2, false, 4, 5), None);
    }

    #[test]
    fn ties_rank_the_older_id_higher() {
        let r = ranks([(9, 1), (3, 1), (5, 1), (1, 0)], 1);
        assert_eq!((r[&1], r[&9], r[&5], r[&3]), (0, 1, 2, 3));
    }

    #[test]
    fn every_role_gets_a_place_of_its_own() {
        // Never sorted: all share position 1, and the ids already give the order.
        let new = HashMap::from([(1, 0), (10, 1), (11, 1), (12, 1)]);
        assert_eq!(order(&new, 1, 10, &[11, 12]), Order::Right);
        // Another order needs numbers that are not free: the list names Brim's role 10 too.
        assert_eq!(
            order(&new, 1, 10, &[12, 11]),
            Order::Send(vec![(11, 1), (12, 2), (10, 3)])
        );
        // Room enough: only the roles below Brim's, whatever their ids are.
        let sorted = HashMap::from([(1, 0), (10, 4), (11, 3), (12, 2), (13, 1)]);
        assert_eq!(
            order(&sorted, 1, 10, &[13, 11, 12]),
            Order::Send(vec![(12, 1), (11, 2), (13, 3)])
        );
        // A role that the caller does not name is in the list too.
        assert_eq!(
            order(&sorted, 1, 10, &[13, 11]),
            Order::Send(vec![(12, 1), (11, 2), (13, 3)])
        );
        // The bot has no role: nothing is below it.
        assert_eq!(order(&sorted, 1, 1, &[13, 11]), Order::Right);
    }

    #[test]
    fn roles_above_the_bot_keep_their_order() {
        // 20 and 30 stand above Brim's 25, 5 too: it is older than Brim on the same place. Three
        // new roles share place 1 with what was there.
        let raw = HashMap::from([
            (1, 0),
            (20, 4),
            (30, 4),
            (5, 2),
            (25, 2),
            (40, 1),
            (50, 1),
            (60, 1),
        ]);
        assert_eq!(
            order(&raw, 1, 25, &[60, 50, 40, 30]),
            Order::Send(vec![
                (40, 1),
                (50, 2),
                (60, 3),
                (25, 4),
                (5, 5),
                (30, 6),
                (20, 7)
            ])
        );
    }

    #[test]
    fn a_refused_order_names_what_is_missing() {
        assert_eq!(refused(0), NO_MANAGE);
        assert_eq!(refused(1 << 4), NO_MANAGE);
        assert_eq!(refused(1 << 28), NO_ROOM);
        assert_eq!(
            refused(1 << 3),
            NO_ROOM,
            "Administrator holds every permission"
        );
    }

    #[test]
    fn a_role_goes_back_between_its_neighbours() {
        assert_eq!(weave(&[5, 3, 9], &[5, 4, 3]), [5, 4, 3, 9]);
        assert_eq!(weave(&[5, 3], &[6, 5, 3]), [6, 5, 3]);
        assert_eq!(weave(&[5], &[7, 8]), [5, 7, 8]);
        // Never sorted: the bot's role 2 stands above the newer roles, whatever position 1 says.
        let raw: HashMap<u64, i64> = [(1, 0), (2, 1), (3, 1), (4, 1)].into();
        assert_eq!(top_of(&raw, 1, &[2, 4]), 2);
        assert_eq!(below(&raw, 1, 2), [3, 4]);
    }

    #[test]
    fn untied_positions_keep_their_order() {
        let r = ranks([(1, 0), (7, 2), (8, 1), (2, 3)], 1);
        assert_eq!((r[&1], r[&8], r[&7], r[&2]), (0, 1, 2, 3));
    }
}
