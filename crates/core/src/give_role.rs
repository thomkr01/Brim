//! The one rule "may Brim give this role": which roles verification, forms, giveaways and
//! reaction roles may hand out. The dashboard save, the Overview and every give in the bot ask
//! [`refusal`], so the checks never disagree.
use anyhow::Result;
use serde_json::Value;
use sqlx::PgPool;
use std::collections::HashMap;

/// Why Brim may not give a role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Gone,
    Everyone,
    Managed,
    Above,
    Dangerous,
    Channel,
    Permit,
    Verification,
    Quarantine,
    Winner,
}

impl Why {
    pub fn text(self) -> &'static str {
        match self {
            Why::Gone => "the role is not in this server any more",
            Why::Everyone => "it is @everyone",
            Why::Managed => "Discord manages it (a bot, booster or integration role)",
            Why::Above => "it is not below Brim's highest role",
            Why::Dangerous => "it has a dangerous permission",
            Why::Channel => "it has a dangerous permission in a channel",
            Why::Permit => "it is a permit or staff role",
            Why::Verification => "it is a verification role",
            Why::Quarantine => "it is a quarantine, warned or timeout role",
            Why::Winner => "it is a giveaway winner role",
        }
    }
}

/// What Discord says about one role.
pub struct Facts {
    pub managed: bool,
    pub rank: i64,
    pub perms: u64,
    /// A dangerous permission ([`CHANNEL_DANGER`]) that a channel overwrite gives this role.
    pub channel: bool,
}

/// A permission a channel overwrite must not give a role that Brim gives: Manage Channel,
/// Manage Messages, Mention Everyone, Manage Webhooks, Manage Threads.
pub const CHANNEL_DANGER: u64 = (1 << 4) | (1 << 13) | (1 << 17) | (1 << 29) | (1 << 34);

/// Roles that Brim's own settings tie to something: Brim gives them only through their own
/// feature (see [`For`]).
#[derive(Default)]
pub struct Tied(pub HashMap<i64, Why>);

/// The roles verification gives: its own roles, else the main roles; none while it is off, so
/// the dashboard and the bot tie the same roles.
pub fn verification_roles(enabled: bool, own: &[i64], main: &[i64]) -> Vec<i64> {
    match enabled {
        true => brim_automod::join::verify_roles(own, main).to_vec(),
        false => vec![],
    }
}

impl Tied {
    /// The roles the dashboard's saved settings tie to something.
    pub async fn read(pool: &PgPool, guild: i64, config: &Value) -> Result<Self> {
        let ids = |v: &Value| -> Vec<i64> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str()?.parse().ok())
                .collect()
        };
        let verification = verification_roles(
            config["verification"]["enabled"] == true,
            &ids(&config["verification"]["roles"]),
            &ids(&config["lockdown"]["main_roles"]),
        );
        let mut listed: Vec<(i64, Why)> = verification
            .into_iter()
            .map(|r| (r, Why::Verification))
            .collect();
        if let Some(r) = config["antinuke"]["quarantine_role"]
            .as_str()
            .and_then(|r| r.parse().ok())
        {
            listed.push((r, Why::Quarantine));
        }
        let warned = ids(&config["panic"]["warned_roles"])
            .into_iter()
            .chain(ids(&config["joinraid"]["warned_roles"]));
        listed.extend(warned.map(|r| (r, Why::Quarantine)));
        Self::with(pool, guild, listed).await
    }

    /// The roles in `listed`, and the permit, level and giveaway winner roles of the server.
    /// The bot passes what its parsed settings tie. A role tied twice keeps the stronger tie
    /// (permit, then quarantine, then verification, then winner), so a feature that may give
    /// its own roles never gives a permit role.
    pub async fn with(pool: &PgPool, guild: i64, listed: Vec<(i64, Why)>) -> Result<Self> {
        let winners: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT (extras->>'winner_role')::bigint FROM giveaways
             WHERE guild_id = $1 AND extras->>'winner_role' IS NOT NULL
             UNION SELECT (extras->>'winner_role')::bigint FROM giveaway_plans
             WHERE guild_id = $1 AND extras->>'winner_role' IS NOT NULL",
        )
        .bind(guild)
        .fetch_all(pool)
        .await?;
        let mut m: HashMap<i64, Why> = winners.into_iter().map(|r| (r, Why::Winner)).collect();
        let mut listed = listed;
        // Verification first, so a quarantine tie of the same role wins.
        listed.sort_by_key(|(_, w)| *w != Why::Verification);
        m.extend(listed);
        for r in crate::permits::permit_roles(pool, guild).await? {
            m.insert(r, Why::Permit);
        }
        Ok(Self(m))
    }
}

/// The feature that gives the role. A feature may give the roles tied to itself: verification
/// its own roles, a giveaway a winner role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    Verification,
    Giveaway,
    Form,
    Menu,
    /// "Give a role to everyone": no tied role is its own.
    Everyone,
}

impl For {
    fn own(self, w: Why) -> bool {
        matches!(
            (self, w),
            (For::Verification, Why::Verification) | (For::Giveaway, Why::Winner)
        )
    }
}

/// Why Brim may not give `role` of `guild` for `user`, or none: the one rule of every feature
/// that gives a role (verification, forms, giveaways, reaction roles), on the dashboard save, the
/// Overview and each give. `facts` is none for a role Discord does not list. `bot_top` is Brim's
/// highest role, as a [`crate::roles::ranks`] position.
pub fn refusal(
    guild: u64,
    role: u64,
    facts: Option<&Facts>,
    bot_top: i64,
    tied: &Tied,
    dangerous: u64,
    user: For,
) -> Option<Why> {
    let Some(f) = facts else {
        return Some(Why::Gone);
    };
    if role == guild {
        return Some(Why::Everyone);
    }
    if f.managed {
        return Some(Why::Managed);
    }
    if f.rank >= bot_top {
        return Some(Why::Above);
    }
    if let Some(w) = tied.0.get(&(role as i64)).filter(|w| !user.own(**w)) {
        return Some(*w);
    }
    if f.perms & dangerous != 0 {
        return Some(Why::Dangerous);
    }
    f.channel.then_some(Why::Channel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_the_settings_tie_is_refused() {
        let f = Facts {
            managed: false,
            rank: 1,
            perms: 0,
            channel: false,
        };
        let mut tied = Tied::default();
        tied.0.insert(5, Why::Verification);
        tied.0.insert(6, Why::Winner);
        let d = 1u64 << 3;
        let no = |role: u64, f: Option<&Facts>| refusal(100, role, f, 10, &tied, d, For::Menu);
        assert_eq!(no(4, Some(&f)), None);
        assert_eq!(no(5, Some(&f)), Some(Why::Verification));
        assert_eq!(no(6, Some(&f)), Some(Why::Winner));
        assert_eq!(no(4, None), Some(Why::Gone));
        assert_eq!(no(100, Some(&f)), Some(Why::Everyone));
        assert_eq!(
            no(4, Some(&Facts { managed: true, ..f })),
            Some(Why::Managed)
        );
        assert_eq!(no(4, Some(&Facts { rank: 10, ..f })), Some(Why::Above));
        assert_eq!(no(4, Some(&Facts { perms: d, ..f })), Some(Why::Dangerous));
        assert_eq!(
            no(4, Some(&Facts { channel: true, ..f })),
            Some(Why::Channel)
        );
    }

    #[test]
    fn a_feature_gives_its_own_tied_roles_only() {
        let f = Facts {
            managed: false,
            rank: 1,
            perms: 0,
            channel: false,
        };
        let mut tied = Tied::default();
        tied.0.insert(5, Why::Verification);
        tied.0.insert(6, Why::Winner);
        tied.0.insert(7, Why::Quarantine);
        let no = |role: u64, user: For| refusal(100, role, Some(&f), 10, &tied, 0, user);
        assert_eq!(no(5, For::Verification), None);
        assert_eq!(no(6, For::Verification), Some(Why::Winner));
        assert_eq!(no(6, For::Giveaway), None);
        assert_eq!(no(5, For::Giveaway), Some(Why::Verification));
        assert_eq!(no(5, For::Form), Some(Why::Verification));
        assert_eq!(no(5, For::Everyone), Some(Why::Verification));
        assert_eq!(no(6, For::Everyone), Some(Why::Winner));
        assert_eq!(no(7, For::Verification), Some(Why::Quarantine));
        assert_eq!(no(7, For::Giveaway), Some(Why::Quarantine));
        // A channel overwrite with a dangerous permission is refused for every feature.
        let c = Facts { channel: true, ..f };
        assert_eq!(
            refusal(100, 5, Some(&c), 10, &tied, 0, For::Verification),
            Some(Why::Channel)
        );
    }

    #[test]
    fn verification_ties_roles_only_while_it_is_on() {
        assert!(verification_roles(false, &[1], &[2]).is_empty());
        assert_eq!(verification_roles(true, &[1], &[2]), vec![1]);
        assert_eq!(verification_roles(true, &[], &[2]), vec![2]);
    }
}
