//! The dashboard's side of the one rule "may Brim give this role" (`brim_core::give_role`): the
//! saves of reaction roles, giveaways and forms and the Overview ask [`Know`].
use crate::{giveaways::bad, ops::Live, ApiError, AppState};
use brim_core::give_role::{self as rule, For, Tied, Why, CHANNEL_DANGER};
use serde_json::Value;
use std::collections::HashMap;

/// The live roles of the server, with the rule that says which Brim may give.
pub(crate) struct Know<'a> {
    guild: i64,
    l: &'a Live,
    ranks: HashMap<u64, i64>,
    bot_top: i64,
    tied: Tied,
}

impl<'a> Know<'a> {
    pub(crate) async fn new(
        st: &AppState,
        guild: i64,
        config: &Value,
        l: &'a Live,
    ) -> Result<Self, ApiError> {
        let ranks = brim_core::roles::ranks(
            l.image.roles.iter().map(|r| (r.id, r.position)),
            guild as u64,
        );
        let bot_top = l
            .setup
            .bot_roles
            .iter()
            .filter_map(|r| ranks.get(r).copied())
            .max()
            .unwrap_or(0);
        Ok(Self {
            guild,
            l,
            ranks,
            bot_top,
            tied: Tied::read(&st.db, guild, config).await?,
        })
    }

    pub(crate) fn name(&self, role: u64) -> String {
        self.l
            .image
            .roles
            .iter()
            .find(|r| r.id == role)
            .map_or_else(|| "a deleted role".into(), |r| r.name.clone())
    }

    /// The first channel where an overwrite gives this role a dangerous permission.
    fn channel_of(&self, role: u64) -> Option<&str> {
        self.l
            .image
            .channels
            .iter()
            .find(|c| {
                c.overwrites
                    .iter()
                    .any(|o| o.is_role && o.target == role && o.allow & CHANNEL_DANGER != 0)
            })
            .map(|c| c.name.as_str())
    }

    /// Why a menu may not offer this role, with the channel when that is the reason.
    fn why(&self, role: u64, user: For) -> Option<(Why, Option<String>)> {
        let chan = self.channel_of(role).map(str::to_string);
        let facts = self
            .l
            .image
            .roles
            .iter()
            .find(|r| r.id == role)
            .map(|r| rule::Facts {
                managed: r.managed,
                rank: self.ranks.get(&role).copied().unwrap_or(0),
                perms: r.permissions,
                channel: chan.is_some(),
            });
        let why = rule::refusal(
            self.guild as u64,
            role,
            facts.as_ref(),
            self.bot_top,
            &self.tied,
            brim_antinuke::DANGEROUS_PERMS,
            user,
        )?;
        Some((why, (why == Why::Channel).then_some(chan).flatten()))
    }

    pub(crate) fn reason(&self, role: u64, user: For) -> Option<String> {
        let (why, chan) = self.why(role, user)?;
        Some(match chan {
            Some(c) => format!("{}: #{c}", why.text()),
            None => why.text().to_string(),
        })
    }
}

/// Refuses a save that names a role Brim may not give for `user` (`what` names the field).
pub(crate) async fn check(
    st: &AppState,
    guild: i64,
    list: &[i64],
    what: &str,
    user: For,
) -> Result<(), ApiError> {
    if list.is_empty() {
        return Ok(());
    }
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let l = crate::ops::live(st, guild, &config).await?;
    if l.image.roles.is_empty() {
        return Err(bad("Brim could not read the server's roles. Try again."));
    }
    let know = Know::new(st, guild, &config, &l).await?;
    for r in list {
        if let Some(why) = know.reason(*r as u64, user) {
            return Err(bad(format!(
                "Brim cannot give the {what} {}: {why}.",
                know.name(*r as u64)
            )));
        }
    }
    Ok(())
}

/// Refuses a list of roles (who may enter or answer) that names a role of another server or
/// a deleted one: nobody could ever match it.
pub(crate) async fn own_roles(st: &AppState, guild: i64, list: &[i64]) -> Result<(), ApiError> {
    if list.is_empty() {
        return Ok(());
    }
    let (roles, _) = crate::ops::roles_and_bot_pos(st, guild).await?;
    if let Some(r) = list
        .iter()
        .find(|r| !roles.iter().any(|x| x.id == r.to_string()))
    {
        return Err(bad(format!("the role {r} is not a role of this server")));
    }
    Ok(())
}
