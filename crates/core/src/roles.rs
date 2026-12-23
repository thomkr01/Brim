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
    /// The one position list to send, lowest first: (role, raw position).
    Send(Vec<(u64, i64)>),
    /// Too few raw positions lie below the bot's highest role: Discord would refuse the list.
    NoRoom,
}

/// The one rule that sets role places. `raw` holds every role with Discord's own position, not
/// [`ranks`]; `bot_top` is the bot's highest role; `want` holds every role below it but @everyone,
/// highest first. Roles may share a position when their ids already put them in the wanted order,
/// so the list needs as few positions as possible, and none at or above the bot's.
pub fn order(raw: &HashMap<u64, i64>, everyone: u64, bot_top: u64, want: &[u64]) -> Order {
    let rank = ranks(raw.iter().map(|(&i, &p)| (i, p)), everyone);
    let of = |id: &u64| rank.get(id).copied().unwrap_or(-1);
    if want.windows(2).all(|w| of(&w[0]) > of(&w[1])) {
        return Order::Right;
    }
    let top = raw.get(&bot_top).copied().unwrap_or(0);
    let mut out: Vec<(u64, i64)> = Vec::with_capacity(want.len());
    for &id in want.iter().rev() {
        let at = match out.last() {
            None => 1,
            // The older (lower) id stands higher on a shared position.
            Some(&(below, at)) => at + i64::from(id > below),
        };
        out.push((id, at));
    }
    match out.last() {
        Some(&(_, at)) if at >= top => Order::NoRoom,
        _ => Order::Send(out),
    }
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
    fn order_uses_raw_positions_and_ties() {
        let raw = |l: &[(u64, i64)]| l.iter().copied().collect::<HashMap<_, _>>();
        // Never sorted: all share position 1, and the ids already give the order.
        let new = raw(&[(1, 0), (10, 1), (11, 1), (12, 1)]);
        assert_eq!(order(&new, 1, 10, &[11, 12]), Order::Right);
        // Another order would need position 2, at or above the bot's 1.
        assert_eq!(order(&new, 1, 10, &[12, 11]), Order::NoRoom);
        let sorted = raw(&[(1, 0), (10, 4), (11, 3), (12, 2), (13, 1)]);
        assert_eq!(
            order(&sorted, 1, 10, &[13, 11, 12]),
            Order::Send(vec![(12, 1), (11, 1), (13, 2)])
        );
    }

    #[test]
    fn untied_positions_keep_their_order() {
        let r = ranks([(1, 0), (7, 2), (8, 1), (2, 3)], 1);
        assert_eq!((r[&1], r[&8], r[&7], r[&2]), (0, 1, 2, 3));
    }
}
