//! Server layout export: the file of `brim_core::layout_file`, made from a fresh read of the
//! server. Owner and Extra Owner only. The import is a bot job, as a backup load is.
use crate::{
    access::Level,
    api::{log_by, require, Res},
    auth::Sess,
    ops, store, ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use brim_core::{
    layout_file::{self, LayoutFile},
    push::{access::ADMINISTRATOR, channels::normalized, layout::settings_of},
};
use serde::Deserialize;
use serde_json::Value;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/guilds/{guild}/layout-file", get(export))
}

#[derive(Deserialize)]
struct Parts {
    /// Brim's settings and saved messages (on by default on the page).
    #[serde(default)]
    settings: bool,
}

async fn export(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(p): Query<Parts>,
) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(&st, guild, &config).await?;
    let mut image = brim_antinuke::Image {
        name: l.guild["name"].as_str().unwrap_or_default().into(),
        settings: Some(settings_of(&l.guild)),
        channels: normalized(l.image.channels.clone()),
        ..l.image.clone()
    };
    // The server icon goes in as a picture, not as a hash of this server.
    if let Some(s) = image.settings.as_mut() {
        s.icon = None;
    }
    let short = brim_core::push::layout::short_lived(&st.db, guild).await?;
    let mut file = layout_file::shape(image, &short, !brim_is_admin(&l.roles, guild, l.setup.bot));
    file.pictures = pictures(&st, guild, &l.guild, &l.roles, &file).await;
    if p.settings {
        file.settings = Some(layout_file::settings_part(
            config.clone(),
            &layout_file::ids(&file.image),
        ));
        file.messages = Some(crate::embeds::export_list(&st.db, guild).await?);
    }
    log_by(&st, &s, guild, &config, None, "exported the server layout").await;
    Ok(Json(
        serde_json::to_value(&file).map_err(|e| ApiError::Internal(e.into()))?,
    ))
}

/// Brim holds Administrator: through its own role or @everyone. Without it Discord hides the
/// channels Brim cannot view, so the file may miss them.
fn brim_is_admin(roles: &Value, guild: i64, bot: u64) -> bool {
    roles.as_array().into_iter().flatten().any(|r| {
        let own = r["tags"]["bot_id"].as_str() == Some(&bot.to_string())
            || r["id"].as_str() == Some(&guild.to_string());
        let perms: u64 = r["permissions"]
            .as_str()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        own && perms & ADMINISTRATOR != 0
    })
}

/// The pictures of the kept roles and the server, from Discord's CDN. A picture that does not
/// download is left out and logged; the rest of the file still goes.
async fn pictures(
    st: &AppState,
    guild: i64,
    g: &Value,
    roles: &Value,
    file: &LayoutFile,
) -> layout_file::Pictures {
    use brim_automod::discord_api::picture_data_uri;
    let http = &st.discord.http;
    let get = |kind: &'static str, id: u64, hash: Option<String>| async move {
        let hash = hash?;
        match picture_data_uri(http, kind, id, &hash).await {
            Ok(uri) => Some(uri),
            Err(e) => {
                tracing::warn!("layout file: {kind} picture not read: {e:#}");
                None
            }
        }
    };
    let hash = |v: &Value, k: &str| v[k].as_str().map(String::from);
    let mut out = layout_file::Pictures {
        icon: get("icons", guild as u64, hash(g, "icon")).await,
        banner: get("banners", guild as u64, hash(g, "banner")).await,
        splash: get("splashes", guild as u64, hash(g, "splash")).await,
        ..Default::default()
    };
    let kept: std::collections::HashSet<u64> = file.image.roles.iter().map(|r| r.id).collect();
    for r in roles.as_array().into_iter().flatten() {
        let id: u64 = r["id"].as_str().and_then(|i| i.parse().ok()).unwrap_or(0);
        if kept.contains(&id) {
            if let Some(uri) = get("role-icons", id, hash(r, "icon")).await {
                out.roles.insert(id.to_string(), uri);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn brim_counts_as_admin_only_through_its_own_role_or_everyone() {
        let roles = |own: u64, everyone: u64, other: u64| {
            json!([
                {"id": "1", "permissions": everyone.to_string()},
                {"id": "5", "permissions": own.to_string(), "tags": {"bot_id": "9"}},
                {"id": "6", "permissions": other.to_string(), "tags": {"bot_id": "7"}},
            ])
        };
        assert!(brim_is_admin(&roles(8, 0, 0), 1, 9));
        assert!(brim_is_admin(&roles(0, 8, 0), 1, 9));
        // Another bot's Administrator does not count.
        assert!(!brim_is_admin(&roles(1024, 0, 8), 1, 9));
    }
}
