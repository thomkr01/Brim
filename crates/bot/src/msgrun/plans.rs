//! Giveaway plans (see `brim_core::giveaway_plans`): starts the giveaway of each due plan. A plan
//! runs with the rights of who last saved it (the `giveaways` permit with dashboard access, or
//! Trusted Admin and up) and stops when they have lost them. The dashboard only saves plans.
use crate::app::App;
use brim_core::{
    giveaway_plans::{self as plans, Ran},
    msgsend::Fail,
    permits::Level,
};
use chrono::{DateTime, Utc};
use std::sync::Arc;
use twilight_model::id::Id;

/// Plans looked at in one pass, and the lanes they run in.
const BATCH: usize = 200;
const LANES: usize = 8;

/// Starts the due plans of one pass: the oldest `BATCH`, in `LANES` lanes side by side. Two runners
/// or a restart never start a plan twice (the claim in [`plans::run`]). True when more may be
/// due. The saver's rights are read first: one who lost them stops the plan, and a level that
/// cannot be read now is tried again. A plan whose run fails is moved a minute on with the
/// reason, so it never blocks the others.
pub(super) async fn run_one(app: &Arc<App>) -> Result<bool, Fail> {
    static UP: std::sync::OnceLock<DateTime<Utc>> = std::sync::OnceLock::new();
    let up = *UP.get_or_init(Utc::now);
    let due = plans::due(&app.pool, BATCH as i64).await?;
    let more = due.len() == BATCH;
    let mut lanes = vec![vec![]; LANES];
    for (i, d) in due.into_iter().enumerate() {
        lanes[i % LANES].push(d);
    }
    let mut set = tokio::task::JoinSet::new();
    for lane in lanes.into_iter().filter(|l| !l.is_empty()) {
        let app = app.clone();
        set.spawn(async move {
            for (id, guild, by) in lane {
                if let Err(e) = try_plan(&app, id, guild, by, up).await {
                    tracing::warn!(?e, id, "a giveaway plan could not run");
                    let why = "Brim could not run this plan and tries again in a minute.";
                    if let Err(e) = plans::delay(&app.pool, id, why).await {
                        tracing::warn!(?e, id, "a giveaway plan could not be moved on");
                    }
                }
            }
        });
    }
    while let Some(r) = set.join_next().await {
        if let Err(e) = r {
            tracing::error!(?e, "a giveaway plan lane stopped");
        }
    }
    Ok(more)
}

/// The dashboard's rule for the Giveaways page: Trusted Admin and up, or a permit with dashboard
/// access and the `giveaways` permit.
fn may_manage(level: &Level) -> bool {
    level.immune() || (level.has("dashboard_view") && level.has("giveaways"))
}

/// One plan of [`run_one`].
async fn try_plan(
    app: &App,
    id: i64,
    guild: i64,
    by: i64,
    up: DateTime<Utc>,
) -> anyhow::Result<()> {
    let gid = Id::new_checked(guild as u64).ok_or_else(|| anyhow::anyhow!("bad guild id"))?;
    let level = match Id::new_checked(by as u64) {
        Some(user) => {
            let owner = app.guild_info(gid).await?.owner;
            app.level(gid, owner, user).await?
        }
        None => Level::None,
    };
    if !may_manage(&level) {
        let why = format!("Stopped: the member who last saved this plan (user id {by}) can no longer manage giveaways. Someone who can saves it again and turns it on.");
        plans::pause(&app.pool, guild, id, by, &why).await?;
        return Ok(());
    }
    // Community off turns giveaways off in the loaded config.
    let c = app.cfg(guild as u64).await?;
    let cfg = c.giveaways.enabled.then_some(&c.giveaways);
    if let Some(Ran::Started(g)) = plans::run(&app.pool, id, by, cfg, up).await? {
        tracing::info!(plan = id, giveaway = g, "giveaway plan started");
        let what = format!("started the giveaway #{g} of the giveaway plan #{id}");
        crate::channel_push::history(app, guild, 0, &what).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::test_support::T;
    use brim_core::giveaway_plans::{self as plans, Save};
    use brim_core::giveaways::{Extras, Req};
    use chrono::Utc;
    use serde_json::json;

    /// The runner starts the plan of an owner and stops the plan of a member without rights.
    #[tokio::test]
    async fn the_runner_stops_a_plan_whose_saver_lost_their_rights() {
        let Some(t) = T::new(618).await else { return };
        t.server_config(1, t.owner(), json!({"giveaways": {"enabled": true}}))
            .await;
        let g = t.g(1).get() as i64;
        let hourly = Some(json!({"tz": "UTC", "lines": [{"kind": "every", "minutes": 60}]}));
        let mut ids = vec![];
        for (name, by) in [("Owner", t.owner() as i64), ("Gone", 5)] {
            let s = Save {
                name: name.into(),
                channel_id: Some(2),
                prize: "Nitro".into(),
                host_id: None,
                sponsor_id: None,
                winners: 1,
                duration_secs: 3600,
                claim_hours: None,
                req: Req::default(),
                extras: Extras::default(),
                spec: hourly.clone(),
                enabled: true,
                wait_for_end: false,
            };
            let p = plans::save(&t.app.pool, g, None, &s, by, Utc::now())
                .await
                .unwrap()
                .unwrap();
            sqlx::query(
                "update giveaway_plans set next_at = now() - interval '1 minute' where id = $1",
            )
            .bind(p.id)
            .execute(&t.app.pool)
            .await
            .unwrap();
            ids.push(p.id);
        }
        super::run_one(&t.app).await.unwrap();
        let made = |plan: i64| {
            sqlx::query_scalar::<_, i64>("select count(*) from giveaways where plan_id = $1")
                .bind(plan)
                .fetch_one(&t.app.pool)
        };
        assert_eq!(made(ids[0]).await.unwrap(), 1, "the owner's plan started");
        assert_eq!(made(ids[1]).await.unwrap(), 0);
        let (on, issue): (bool, Option<String>) =
            sqlx::query_as("select enabled, issue from giveaway_plans where id = $1")
                .bind(ids[1])
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(!on);
        assert!(issue
            .unwrap()
            .starts_with("Stopped: the member who last saved this plan (user id 5)"));
        for q in [
            "delete from giveaway_plans where guild_id = $1",
            "delete from giveaways where guild_id = $1",
        ] {
            sqlx::query(q).bind(g).execute(&t.app.pool).await.unwrap();
        }
        t.cleanup().await;
    }

    /// A permit holder needs both the dashboard and the giveaways permit, as the page asks.
    #[test]
    fn a_permit_needs_dashboard_access_and_the_giveaways_permit() {
        let custom = |perms: &[&str]| brim_core::permits::Level::Custom {
            rank: 1,
            perms: perms.iter().map(|p| p.to_string()).collect(),
            whitelist: vec![],
            limits: Default::default(),
        };
        assert!(super::may_manage(&custom(&["dashboard_edit", "giveaways"])));
        assert!(!super::may_manage(&custom(&["giveaways"])));
        assert!(!super::may_manage(&custom(&["dashboard_view"])));
        assert!(super::may_manage(&brim_core::permits::Level::TrustedAdmin));
    }
}
