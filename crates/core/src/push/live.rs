//! The live server as Channel Setup and the security score read it, from Discord's REST JSON and
//! Brim's own records.
use brim_antinuke::{
    security::{GuildSafety, Setup, MODULES},
    ChannelImg, Image, OverwriteImg, RoleImg,
};
use serde_json::{json, Value};
use sqlx::PgPool;

/// What the security score reads from Discord, fetched once for the check and its fixes.
pub struct Live {
    pub safety: GuildSafety,
    pub setup: Setup,
    pub bot_pos: i64,
    pub image: brim_antinuke::Image,
    /// Raw role and channel JSON, kept for the backup a fix takes first.
    pub roles: Value,
    pub channels: Value,
    /// Raw guild JSON (`GET /guilds/{id}`), for the server settings of a saved layout.
    pub guild: Value,
}

/// What one `live` reads from Discord: the guild, its roles and channels, and the bot's own role ids.
#[derive(Clone)]
pub struct Reads {
    pub g: Value,
    pub roles: Value,
    pub channels: Value,
    pub me: String,
    pub mine: Vec<String>,
}

/// The live server from one [`Reads`] and the settings `config`.
pub async fn live_from(
    db: &PgPool,
    guild: i64,
    config: &Value,
    Reads {
        g,
        roles,
        channels,
        me,
        mine,
    }: Reads,
) -> sqlx::Result<Live> {
    let image = live_image(guild, &roles, &channels);
    let bot_pos = image
        .roles
        .iter()
        .filter(|r| mine.contains(&r.id.to_string()))
        .map(|r| r.position)
        .max()
        .unwrap_or(0);
    let extra: Vec<i64> =
        sqlx::query_scalar("select user_id from extra_owners where guild_id = $1")
            .bind(guild)
            .fetch_all(db)
            .await?;
    let id = |v: &Value| v.as_str().and_then(|x| x.parse::<u64>().ok());
    let n = |k: &str| g[k].as_u64().unwrap_or(0) as u8;
    Ok(Live {
        safety: GuildSafety {
            id: guild as u64,
            mfa: n("mfa_level"),
            verification: n("verification_level"),
            content_filter: n("explicit_content_filter"),
            notifications: n("default_message_notifications"),
        },
        setup: Setup {
            quarantine_role: id(&config["antinuke"]["quarantine_role"]),
            log_fallback: config["logging"]["fallback"]
                .as_str()
                .is_some_and(|f| !f.is_empty()),
            unwhitelisted_staff: crate::permits::unwhitelisted_staff(db, guild).await?,
            bot_roles: mine.iter().filter_map(|r| r.parse().ok()).collect(),
            mod_log: config["logging"]["routes"]["mod_command"].is_string(),
            modules: modules(config),
            main_roles: config["lockdown"]["main_roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(id)
                .collect(),
            mod_roles: crate::permits::mod_roles(db, guild)
                .await?
                .into_iter()
                .map(|r| r as u64)
                .collect(),
            trusted: extra
                .into_iter()
                .map(|u| u as u64)
                .chain(id(&g["owner_id"]))
                .chain(me.parse().ok())
                .collect(),
            log_channels: log_channel_ids(config),
            bot: me.parse().unwrap_or_default(),
            verification_channel: id(&config["verification"]["channel"]),
            quarantine_channel: id(&config["antinuke"]["quarantine_channel"]),
            // Not set is on, as `MiscCfg`'s default.
            enforce_quarantine: config["misc"]["enforce_quarantine_perms"] != false,
            verification_roles: config["verification"]["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(id)
                .collect(),
            staff_roles: crate::permits::all_staff_roles(db, guild)
                .await?
                .into_iter()
                .map(|r| r as u64)
                .collect(),
        },
        bot_pos,
        image,
        roles,
        channels,
        guild: g,
    })
}

/// The protection parts and whether each one runs: not set is off, except `modules.protection`. That
/// module covers Panic Mode, so its own row says it for both.
fn modules(config: &Value) -> Vec<(&'static str, bool)> {
    let of = |k: &str| crate::sections::module_of(k).is_none_or(|m| config["modules"][m] != false);
    MODULES
        .iter()
        .filter(|(_, k, _)| *k != "panic" || of(k))
        .map(|(name, k, _)| (*name, crate::sections::part_on(k, &config[k]) && of(k)))
        .chain([(
            brim_antinuke::security::PROTECTION.0,
            config["modules"]["protection"] != false,
        )])
        .collect()
}

/// Every channel a log goes to: the log routes, appeals and the ticket log.
pub fn log_channel_ids(config: &Value) -> Vec<u64> {
    let id = |v: &Value| v.as_str().and_then(|x| x.parse::<u64>().ok());
    serde_json::from_value::<brim_logging::LogConfig>(config["logging"].clone())
        .unwrap_or_default()
        .channels()
        .iter()
        .map(|c| c.get())
        .chain(id(&config["appeals"]["channel"]))
        .chain(id(&config["tickets"]["log_channel"]))
        .collect()
}

/// The body of Discord's edit-channel-permissions call.
pub fn overwrite_body(o: &brim_antinuke::OverwriteImg) -> Value {
    json!({"type": if o.is_role { 0 } else { 1 }, "allow": o.allow.to_string(), "deny": o.deny.to_string()})
}

fn num<T: std::str::FromStr + Default>(v: &Value) -> T {
    v.as_str().and_then(|s| s.parse().ok()).unwrap_or_default()
}

/// Roles and channels as Discord's REST API returns them, in the shape backups use.
pub fn live_image(guild: i64, roles: &Value, channels: &Value) -> Image {
    let items = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut img = Image {
        guild: guild as u64,
        name: String::new(),
        settings: None,
        webhooks: None,
        roles: items(roles)
            .iter()
            .map(|r| RoleImg {
                more: brim_antinuke::more_of(r, brim_antinuke::ROLE_MORE),
                id: num(&r["id"]),
                name: r["name"].as_str().unwrap_or("").into(),
                color: r["color"].as_u64().unwrap_or(0) as u32,
                permissions: num(&r["permissions"]),
                position: r["position"].as_i64().unwrap_or(0),
                hoist: r["hoist"].as_bool().unwrap_or(false),
                mentionable: r["mentionable"].as_bool().unwrap_or(false),
                managed: r["managed"].as_bool().unwrap_or(false),
                bot: r["tags"]["bot_id"].is_string(),
            })
            .collect(),
        channels: items(channels)
            .iter()
            .map(|c| ChannelImg {
                more: brim_antinuke::more_of(c, brim_antinuke::CHANNEL_MORE),
                id: num(&c["id"]),
                name: c["name"].as_str().unwrap_or("").into(),
                kind: c["type"].as_u64().unwrap_or(0) as u8,
                parent: c["parent_id"].as_str().and_then(|p| p.parse().ok()),
                position: c["position"].as_i64().unwrap_or(0),
                topic: c["topic"].as_str().map(String::from),
                nsfw: c["nsfw"].as_bool().unwrap_or(false),
                overwrites: items(&c["permission_overwrites"])
                    .iter()
                    .map(|o| OverwriteImg {
                        target: num(&o["id"]),
                        is_role: o["type"].as_u64() == Some(0),
                        allow: num(&o["allow"]),
                        deny: num(&o["deny"]),
                    })
                    .collect(),
            })
            .collect(),
    };
    let rank = crate::roles::ranks(img.roles.iter().map(|r| (r.id, r.position)), guild as u64);
    for r in &mut img.roles {
        r.position = rank[&r.id];
    }
    img
}

/// Brim protects the server in a way that changes it (all but a raid): that state must not become
/// the newest backup, which anti-nuke restores from. The one rule is `crate::protect::why`.
pub async fn no_backup_now(db: &PgPool, guild: i64) -> sqlx::Result<bool> {
    Ok(!crate::protect::Why::backup_ok(
        crate::protect::why(db, guild).await?,
    ))
}

/// Makes a live `image` fit to save as the backup before a push or a Fix. False: take none now,
/// as [`no_backup_now`] says. A locked channel goes in as it was before its lock (a load would lock
/// it again, with nothing to lift it), and open temporary voice channels stay out: they go by
/// themselves.
pub async fn backup_image(db: &PgPool, guild: i64, image: &mut Image) -> anyhow::Result<bool> {
    if no_backup_now(db, guild).await? {
        return Ok(false);
    }
    own_slowmode(image, &slowed(db, guild).await?);
    without_locks(image, &brim_automod::store::locks(db, guild as u64).await?);
    let temp = crate::temp_voice::of_guild(db, guild).await?;
    image
        .channels
        .retain(|c| !temp.iter().any(|t| t.channel_id as u64 == c.id));
    Ok(true)
}

/// Puts back what the locks (oldest first) changed in the overwrites of the image's channels. The
/// oldest one goes last: only it saved an overwrite as it was with no lock on.
fn without_locks(image: &mut Image, locks: &[brim_automod::lockdown::Snapshot]) {
    for l in locks.iter().rev() {
        for &(channel, role) in &l.channel_denies {
            let Some(c) = image.channels.iter_mut().find(|c| c.id == channel) else {
                continue;
            };
            c.overwrites.retain(|o| o.target != role);
            let prior = l.prior.iter().find(|p| (p.0, p.1) == (channel, role));
            c.overwrites
                .extend(prior.map(|&(_, _, allow, deny)| OverwriteImg {
                    target: role,
                    is_role: true,
                    allow,
                    deny,
                }));
        }
    }
}

/// The channels that Auto Mod slowed for a flood: (channel, the slowmode it goes back to, the one
/// Auto Mod set).
pub async fn slowed(db: &PgPool, guild: i64) -> sqlx::Result<Vec<(i64, i32, i32)>> {
    sqlx::query_as(
        "SELECT channel_id, coalesce(staff_secs, prior_secs), set_secs FROM auto_slowmode
         WHERE guild_id = $1",
    )
    .bind(guild)
    .fetch_all(db)
    .await
}

/// Puts the channels' own slowmode into an image that is saved as a backup: Auto Mod's goes off by
/// itself, and a load would make it permanent.
pub fn own_slowmode(image: &mut Image, slowed: &[(i64, i32, i32)]) {
    for c in &mut image.channels {
        let Some((_, own, set)) = slowed.iter().find(|s| s.0 as u64 == c.id) else {
            continue;
        };
        if let Some(v) = c.more.get_mut("rate_limit_per_user") {
            if v.as_i64() == Some(i64::from(*set)) {
                *v = json!(own);
            }
        }
    }
}

/// A lock, panic mode, a nuke revert or another backup load is on: loading or deleting a backup
/// waits until it ends. A raid or an open anti-nuke case does not stop the owner's repair.
pub async fn busy(db: &PgPool, guild: i64) -> sqlx::Result<bool> {
    use crate::protect::Why;
    Ok(matches!(
        crate::protect::why(db, guild).await?,
        Some(Why::Lock | Why::Panic | Why::NukeRevert | Why::BackupLoad)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_protection_that_is_off_is_told() {
        let off = |c: Value| {
            let l = modules(&c).into_iter().filter(|m| !m.1);
            l.map(|m| m.0).collect::<Vec<_>>()
        };
        let mut c = json!({"antinuke": {"enabled": true}, "joingate": {"enabled": true},
            "joinraid": {"enabled": true}, "verification": {"enabled": true}});
        assert_eq!(off(c.clone()), ["Auto Mod", "Raider List", "Panic Mode"]);
        c["automod"] = json!({"enabled": true});
        c["raider_list"] = json!({"enabled": true});
        c["panic"] = json!({"executors": 0, "heat_algorithm": false});
        assert_eq!(off(c.clone()), ["Panic Mode"]);
        c["modules"] = json!({"protection": false});
        assert_eq!(off(c.clone()), ["Protection"]);
        c["modules"] = json!({});
        c["panic"] = json!({"executors": 2});
        assert!(off(c).is_empty());
    }
}
