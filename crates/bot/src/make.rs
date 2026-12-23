//! The one place where the bot makes a role or a channel: the body comes from `brim_core::make`,
//! so its permissions are always named, and a channel has the quarantine role's overwrite from the
//! start (else `setup::sanitize` puts it on with a second call).
use anyhow::{Context, Result};
use brim_antinuke::QUARANTINE_DENY;
use brim_core::make::{self, Access};
use serde_json::{json, Value};
use std::collections::HashMap;
use twilight_http::{
    request::{Method, RequestBuilder},
    Client,
};
use twilight_model::{
    channel::{permission_overwrite::PermissionOverwrite, ChannelType},
    id::{
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

use crate::app::App;

/// Overwrites in twilight's type, as [`Access::Own`].
pub(crate) fn own(list: &[PermissionOverwrite]) -> Access {
    Access::Own(list.iter().map(|o| json!(o)).collect())
}

/// Makes a role. `more` holds the fields besides name and permissions (color, hoist).
pub(crate) async fn role(
    http: &Client,
    gid: Id<GuildMarker>,
    name: &str,
    permissions: u64,
    more: Value,
) -> Result<Id<RoleMarker>> {
    let body = make::role(name, permissions, more);
    made(http, format!("guilds/{gid}/roles"), &body).await
}

/// Makes a channel. `more` holds the fields besides name, kind and overwrites (parent_id, topic,
/// position). While Brim keeps the quarantine role out of every channel, a channel with overwrites
/// of its own gets that one too; one with its category's gets it from there.
pub(crate) async fn channel(
    app: &App,
    gid: Id<GuildMarker>,
    name: &str,
    kind: ChannelType,
    access: Access,
    more: Value,
) -> Result<Id<ChannelMarker>> {
    let cfg = app.cfg(gid.get()).await?;
    let q = cfg
        .antinuke
        .quarantine_role
        .filter(|_| cfg.misc.enforce_quarantine_perms);
    let kind = u8::from(kind);
    if let (Access::Own(list), Some(q)) = (&access, q) {
        let id = json!(q.to_string());
        if !list.iter().any(|o| o["id"] == id) {
            let mut all = list.clone();
            all.push(
                json!({"id": id, "type": 0, "allow": "0", "deny": QUARANTINE_DENY.to_string()}),
            );
            let body = make::channel(name, kind, Access::Own(all), more.clone());
            match send_channel(&app.http, gid, &body).await {
                // Brim may lack a right that overwrite denies: the channel matters more.
                Err(e) if crate::http_err::code(&e) == Some(50013) => {}
                r => return r,
            }
        }
    }
    send_channel(&app.http, gid, &make::channel(name, kind, access, more)).await
}

/// Sends a body of `brim_core::make` or `brim_core::shapes` as it is (a restore names every
/// overwrite itself).
pub(crate) async fn send_channel(
    http: &Client,
    gid: Id<GuildMarker>,
    body: &Value,
) -> Result<Id<ChannelMarker>> {
    made(http, format!("guilds/{gid}/channels"), body).await
}

/// Sends the create and reads only the new id: an answer with a part twilight cannot read must not
/// pass for a failed create, or a retry makes a second one.
async fn made<T>(http: &Client, path: String, body: &Value) -> Result<Id<T>> {
    let req = RequestBuilder::raw(Method::Post, path).json(body);
    let answer = http.request::<()>(req.build()?).await?.bytes().await?;
    let id = serde_json::from_slice::<Value>(&answer)?["id"]
        .as_str()
        .and_then(|i| i.parse().ok());
    id.and_then(Id::new_checked)
        .context("Discord returned no id")
}

/// Sends the role places [`brim_core::roles::order`] gave: the one role order call of the bot.
pub(crate) async fn role_places(
    http: &Client,
    gid: Id<GuildMarker>,
    list: &[(u64, i64)],
) -> Result<()> {
    let body = brim_core::roles::order_body(list);
    let req = RequestBuilder::raw(Method::Patch, format!("guilds/{gid}/roles")).json(&body);
    http.request::<()>(req.build()?).await?;
    Ok(())
}

/// What a role order is worked out from.
pub(crate) struct Places {
    /// Every role with Discord's own position.
    pub raw: HashMap<u64, i64>,
    /// The bot's roles.
    pub mine: Vec<u64>,
    /// What they and @everyone give the bot on the server, for `brim_core::roles::refused`.
    pub may: u64,
}

/// Reads [`Places`] from Discord.
pub(crate) async fn places(
    http: &Client,
    gid: Id<GuildMarker>,
    me: Id<UserMarker>,
) -> Result<Places> {
    let roles = http.roles(gid).await?.models().await?;
    let me = http.guild_member(gid, me).await?.model().await?;
    let mine: Vec<u64> = me.roles.iter().map(|r| r.get()).collect();
    let held = roles
        .iter()
        .filter(|r| r.id.cast() == gid || mine.contains(&r.id.get()));
    Ok(Places {
        may: held.fold(0, |p, r| p | r.permissions.bits()),
        raw: roles.iter().map(|r| (r.id.get(), r.position)).collect(),
        mine,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Live, T};

    /// A new channel has the quarantine role's deny from its first call, and a ticket log is
    /// locked from its first call.
    #[tokio::test]
    async fn a_channel_is_made_whole_in_one_call() {
        let Some(t) = T::new(911).await else { return };
        let g = t.g(0).get();
        let cfg = json!({"antinuke": {"quarantine_role": "600"}});
        t.server_config(0, t.owner(), cfg).await;
        t.set(|m| {
            m.live.insert(g, Live::new(g, t.owner(), 8));
        });
        let kind = ChannelType::GuildText;
        let own = Access::Own(vec![]);
        channel(&t.app, t.g(0), "a", kind, own, json!({}))
            .await
            .unwrap();
        crate::tickets::make_log(&t.app, t.g(0), &[]).await.unwrap();
        let live = t.mock.lock().unwrap().live[&g].clone();
        let ow = |name: &str, id: u64| {
            let all = live.named(name).unwrap()["permission_overwrites"].clone();
            let one = all.as_array().unwrap().iter();
            one.filter(|o| o["id"].as_str() == Some(&*id.to_string()))
                .map(|o| o["deny"].as_str().unwrap().parse::<u64>().unwrap())
                .next()
        };
        assert_eq!(ow("a", 600), Some(QUARANTINE_DENY));
        let lock = brim_antinuke::security::LOG_LOCK;
        assert_eq!(ow("ticket-logs", g).map(|d| d & lock), Some(lock));
        assert_eq!(t.calls("PUT /channels/"), 0, "corrected after it was made");
        t.cleanup().await;
    }
}
