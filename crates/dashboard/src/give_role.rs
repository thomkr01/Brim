//! The dashboard's side of the one rule "may Brim give this role" (`brim_core::give_role`): the
//! saves of reaction roles, giveaways and forms and the Overview ask [`Know`].
use crate::{giveaways::bad, ops::Live, ApiError, AppState};
use brim_antinuke::Image;
use brim_core::give_role::{self as rule, For, Tied, Why, CHANNEL_DANGER};
use serde_json::Value;
use std::collections::HashMap;

/// The live roles of the server, with the rule that says which Brim may give.
pub(crate) struct Know<'a> {
    guild: i64,
    img: &'a Image,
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
        Self::of(st, guild, config, &l.image, &l.setup.bot_roles).await
    }

    /// [`Self::new`] for a server read by the caller; `mine`: Brim's own roles.
    pub(crate) async fn of(
        st: &AppState,
        guild: i64,
        config: &Value,
        img: &'a Image,
        mine: &[u64],
    ) -> Result<Self, ApiError> {
        let ranks =
            brim_core::roles::ranks(img.roles.iter().map(|r| (r.id, r.position)), guild as u64);
        let bot_top = mine.iter().filter_map(|r| ranks.get(r).copied()).max();
        Ok(Self {
            guild,
            img,
            ranks,
            bot_top: bot_top.unwrap_or(0),
            tied: Tied::read(&st.db, guild, config).await?,
        })
    }

    pub(crate) fn name(&self, role: u64) -> String {
        self.img
            .roles
            .iter()
            .find(|r| r.id == role)
            .map_or_else(|| "a deleted role".into(), |r| r.name.clone())
    }

    /// The first channel where an overwrite gives this role a dangerous permission.
    fn channel_of(&self, role: u64) -> Option<&str> {
        self.img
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
            .img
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

    /// Why verification may not give this role, and the one thing to do about it, in plain words.
    pub(crate) fn verified(&self, role: u64) -> Option<(String, String)> {
        let (why, chan) = self.why(role, For::Verification)?;
        let name = self.name(role);
        let live = self.img.roles.iter().find(|r| r.id == role);
        let held = brim_antinuke::dangerous_names(live.map_or(0, |r| r.permissions));
        let todo = match (why, chan) {
            (Why::Dangerous, _) => format!(
                "In Discord, open Server Settings, then Roles, and take {} off the role {name}. Or pick another role.",
                held.join(", ")
            ),
            (Why::Above, _) => format!(
                "In Discord, open Server Settings, then Roles, and drag Brim's role above the role {name}."
            ),
            (Why::Channel, Some(c)) => {
                format!("In Discord, open the permissions of #{c} and take the role {name} out.")
            }
            _ => "Pick another role.".into(),
        };
        let why = self.reason(role, For::Verification)?;
        Some((
            format!("Brim cannot give members the role {name}: {why}."),
            todo,
        ))
    }
}

/// Of `roles`, which verification may not give, as [`Know::verified`]. From what Brim knows of the
/// server, or from the plan of a setup.
pub(crate) async fn unfit(
    st: &AppState,
    guild: i64,
    config: &Value,
    roles: &[u64],
) -> Result<Vec<(String, String)>, ApiError> {
    if roles.is_empty() {
        return Ok(vec![]);
    }
    let me = st.discord.bot_id().await?;
    let (all, chans) = (
        st.discord.known(&format!("/guilds/{guild}/roles")).await?,
        st.discord
            .known(&format!("/guilds/{guild}/channels"))
            .await?,
    );
    let member = st.discord.known_member(guild, &me).await?;
    let mine = member["roles"].as_array().into_iter().flatten();
    let mine: Vec<u64> = mine.filter_map(|r| r.as_str()?.parse().ok()).collect();
    let img = crate::recovery::live_image(guild, &all, &chans);
    let know = Know::of(st, guild, config, &img, &mine).await?;
    Ok(roles.iter().filter_map(|r| know.verified(*r)).collect())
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
