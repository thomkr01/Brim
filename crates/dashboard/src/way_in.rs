//! The way in for new members: a role that Brim may give, a channel they see with its Verify button,
//! and only then verification with its time limit. One order for a setup (`auto_setup`) and for the
//! Fixes of the Overview, so nobody is timed or shut out before there is a button to press.
use crate::{
    api::{log_by, require},
    auth::Sess,
    auto_setup::Made,
    channel_access,
    discord::Pace,
    ops::{self, Live, Role},
    overview::and_list,
    overview_on::check,
    sections::{self, own},
    store, ApiError, AppState,
};
use brim_antinuke::{
    security::{member_role_perms, mute_role, Severity},
    RoleImg, DANGEROUS_PERMS,
};
use brim_core::{setup_run, verify_pass};
use reqwest::Method;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};

/// The row and the Fix of a verification that is on and lets nobody in.
pub(crate) const WAY_IN: &str = "way_in";
/// The row in its place when one closed channel can be a private room: only a person knows, so it has
/// a Keep.
pub(crate) const ONE_ROOM: &str = "way_in_one_room";

const VIEW: u64 = 1 << 10;
const ADMINISTRATOR: u64 = 1 << 3;

/// How long the bot has to post the Verify button.
const NO_BUTTON: Duration = Duration::from_secs(30);

/// Since when nothing moves in a wait for the bot. A test counts the turns of its stand-in bot
/// and not the time, so a slow machine does not end the wait before the bot had its turn.
pub(crate) struct Still {
    since: Instant,
    #[cfg(test)]
    from: Option<u64>,
    #[cfg(test)]
    guild: i64,
}

/// The turns that a stand-in bot had, by server.
#[cfg(test)]
pub(crate) static TURNS: std::sync::Mutex<std::collections::BTreeMap<i64, u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

impl Still {
    pub(crate) fn now(#[allow(unused)] guild: i64) -> Still {
        Still {
            since: Instant::now(),
            #[cfg(test)]
            from: TURNS.lock().unwrap().get(&guild).copied(),
            #[cfg(test)]
            guild,
        }
    }

    pub(crate) fn longer_than(&self, limit: Duration) -> bool {
        #[cfg(test)]
        if let Some(from) = self.from {
            return TURNS.lock().unwrap()[&self.guild] - from > 100;
        }
        self.since.elapsed() > limit
    }
}

/// Why verification did not go on: [`button`] found none.
pub(crate) const NO_BUTTON_YET: &str = "Brim could not post the Verify button, or new members do not see the verification channel. Check that Brim is online in Discord, and that @everyone can see that channel.";

/// Whether a setup of Brim's took the permissions of @everyone: a role that Brim made was a main role
/// once, by the settings kept or by a channel that was opened for it; or any role was one and
/// @everyone has nothing at all (`every`), as the Fix for @everyone leaves it. Then a new role for the
/// members must not take over the nothing that @everyone has now.
pub(crate) async fn emptied(
    db: &sqlx::PgPool,
    guild: i64,
    made: &Made,
    every: u64,
) -> sqlx::Result<bool> {
    let mut open = made.open.values();
    if open.any(|(r, _)| made.roles.contains(&r.to_string())) {
        return Ok(true);
    }
    let made: Vec<&String> = made.roles.iter().collect();
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM guild_config,
                jsonb_path_query(config, '$.lockdown.main_roles[*]') r
            WHERE guild_id = $1 AND ($3 OR r #>> '{}' = ANY($2)))",
    )
    .bind(guild)
    .bind(made)
    .bind(every == 0)
    .fetch_one(db)
    .await
}

/// Whether Brim made this members' role. The Fix that makes one did not note it before: such a role
/// has the name and colour that Brim gives and no permission at all.
fn brims_own(made: &HashSet<String>, id: &str, name: &str, colour: u32, perms: u64) -> bool {
    made.contains(id) || (name == "Member" && colour == sections::MEMBER_COLOUR && perms == 0)
}

/// What the members' roles must hold, by [`member_role_perms`].
pub(crate) struct Members {
    made: HashSet<String>,
    /// [`emptied`].
    pub emptied: bool,
    /// What @everyone may do.
    pub every: u64,
    /// What Brim itself may do.
    may: u64,
}

impl Members {
    /// `roles`: every role as (id, permissions); `mine`: Brim's own.
    pub(crate) async fn load(
        db: &sqlx::PgPool,
        guild: i64,
        roles: &[(String, u64)],
        mine: &[String],
    ) -> sqlx::Result<Members> {
        let made = crate::auto_setup::made(db, guild).await?;
        let of = |id: &str| roles.iter().find(|r| r.0 == id).map_or(0, |r| r.1);
        let every = of(&guild.to_string());
        Ok(Members {
            emptied: emptied(db, guild, &made, every).await?,
            made: made.roles,
            every,
            may: mine.iter().fold(every, |p, r| p | of(r)),
        })
    }

    pub(crate) fn made(&self, r: &Role) -> bool {
        brims_own(&self.made, &r.id, &r.name, r.color, r.perms())
    }

    /// What a role with `had` keeps; None for a new one.
    pub(crate) fn right(&self, had: Option<u64>) -> u64 {
        member_role_perms(had, self.every, self.emptied, self.may)
    }

    /// The new permissions of a role that Brim made and that does not hold the right ones.
    fn wrong(&self, r: &RoleImg) -> Option<u64> {
        brims_own(
            &self.made,
            &r.id.to_string(),
            &r.name,
            r.color,
            r.permissions,
        )
        .then(|| self.right(Some(r.permissions)))
        .filter(|p| *p != r.permissions)
    }
}

/// How many members lose the channels when only `roles` open them: `server` is what Discord says of
/// the server with its counts. The members are read only when one can matter, and only one page.
pub(crate) async fn losers(
    st: &AppState,
    guild: i64,
    server: &Value,
    roles: &[u64],
) -> Result<u64, ApiError> {
    let total = server["approximate_member_count"].as_u64();
    if verify_pass::alone(total) {
        return Ok(0);
    }
    let page = format!("/guilds/{guild}/members?limit={PAGE}");
    let page = st.discord.call(Method::GET, &page, None).await?;
    let page = page.as_array().cloned().unwrap_or_default();
    let perms = |id: &str| -> u64 {
        let mut l = server["roles"].as_array().into_iter().flatten();
        l.find(|r| r["id"] == id)
            .and_then(|r| r["permissions"].as_str()?.parse().ok())
            .unwrap_or(0)
    };
    let every = perms(&guild.to_string());
    let needs = |m: &&Value| {
        let held: Vec<&str> = m["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let has = |r: &u64| held.contains(&r.to_string().as_str());
        let may = held.iter().fold(every, |p, r| p | perms(r));
        let owner = m["user"]["id"] == server["owner_id"];
        verify_pass::loses(owner, m["user"]["bot"] == true, may)
            && !(!roles.is_empty() && roles.iter().all(has))
    };
    let lose = page.iter().filter(needs).count();
    // The rest of a big server is not read: nobody needs the exact number.
    let more = match page.len() >= PAGE {
        true => total.unwrap_or(0).saturating_sub(page.len() as u64),
        false => 0,
    };
    Ok(lose as u64 + more)
}

const PAGE: usize = 1000;

/// Reads the server with its counts, for [`losers`].
pub(crate) async fn server(st: &AppState, guild: i64) -> Result<Value, ApiError> {
    let path = format!("/guilds/{guild}?with_counts=true");
    Ok(st.discord.call(Method::GET, &path, None).await?)
}

/// Has the bot post the Verify button in the saved verification channel, with verification off too,
/// and waits for its word that the button is there and new members see it. False when it is not
/// there in time. A protection makes the bot wait, so this waits too.
pub(crate) async fn button(
    st: &AppState,
    guild: i64,
    channel: Option<&str>,
    pace: &Pace,
) -> Result<bool, ApiError> {
    let Some(channel) = channel else {
        return Ok(false);
    };
    setup_run::check_panel(&st.db, guild).await?;
    let wait = async {
        let mut still = Still::now(guild);
        loop {
            let there = setup_run::panel_in(&st.db, guild).await?;
            if there.is_some_and(|c| c.to_string() == channel) {
                return Ok(true);
            }
            if still.longer_than(NO_BUTTON) {
                if brim_core::protect::why(&st.db, guild).await?.is_none() {
                    return Ok(false);
                }
                still = Still::now(guild);
            }
            let rest = Duration::from_millis(if cfg!(test) { 50 } else { 1000 });
            pace.wait(Instant::now() + rest).await?;
        }
    };
    let r: Result<bool, ApiError> = wait.await;
    // Not when another dashboard has the run now: the question in the row is that one's.
    let lost = pace.halt.load(SeqCst) == crate::auto_setup::LOST;
    if !matches!(r, Ok(true)) && !lost {
        setup_run::leave_panel(&st.db, guild).await?;
    }
    r
}

/// Turns verification on in the newest settings, once [`button`] said yes, and has everyone who is
/// here now counted as here before it. `ours`: the settings the button was posted for. None when
/// somebody changed them meanwhile; then nothing is written. Else the version, when there is a new one.
pub(crate) async fn turn_on(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    guild: i64,
    user: i64,
    ours: &Value,
) -> Result<Option<(Value, Option<i32>)>, ApiError> {
    let (now, before) = store::locked(tx, guild).await?;
    let same = |s: &str, k: &str| before[s][k] == ours[s][k];
    if !(same("verification", "channel")
        && same("verification", "roles")
        && same("lockdown", "main_roles")
        && before["modules"]["server_joins"] != false)
    {
        return Ok(None);
    }
    let mut on = before.clone();
    on["verification"]["enabled"] = json!(true);
    let version = match on != before {
        true => Some(store::commit(tx, guild, now, &on, user).await?),
        false => None,
    };
    verify_pass::begin(tx, guild).await?;
    Ok(Some((on, version)))
}

/// Whether nobody without a role sees the verification channel.
pub(crate) fn door_shut(l: &brim_antinuke::Image, config: &Value) -> bool {
    let id = own(&config["verification"]["channel"]).and_then(|c| c.parse().ok());
    let c = l.channels.iter().find(|c| Some(c.id) == id);
    c.is_some_and(|c| brim_antinuke::reach::perms_in(c, &l.roles, l.guild, &[], None) & VIEW == 0)
}

/// Notes the roles and channels a Fix made, so a later setup and Fix know them as Brim's.
pub(crate) async fn note_made(
    db: &sqlx::PgPool,
    guild: i64,
    user: i64,
    t: &crate::discord::Touched,
) -> sqlx::Result<()> {
    let ids = |v: &[u64]| json!(v.iter().map(u64::to_string).collect::<Vec<_>>());
    if t.made_roles.is_empty() && t.made_channels.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO auto_setup_runs AS a (guild_id, state, started_by, made)
         VALUES ($1, 'none', $2, jsonb_build_object('roles', $3, 'channels', $4))
         ON CONFLICT (guild_id) DO UPDATE SET made = a.made || jsonb_build_object(
             'roles', coalesce(a.made->'roles', '[]') || $3,
             'channels', coalesce(a.made->'channels', '[]') || $4)",
    )
    .bind(guild)
    .bind(user)
    .bind(ids(&t.made_roles))
    .bind(ids(&t.made_channels))
    .execute(db)
    .await?;
    Ok(())
}

/// Refuses to close channels while the bot still gives the members here the role that opens them.
pub(crate) async fn not_giving(st: &AppState, guild: i64, config: &Value) -> Result<(), ApiError> {
    let roles = given(config);
    let pass = verify_pass::read(&st.db, guild, &roles, 0).await?;
    let goes =
        crate::overview::on(config, "verification") && pass.state == verify_pass::State::Going;
    if !goes || losers(st, guild, &server(st, guild).await?, &roles).await? == 0 {
        return Ok(());
    }
    Err(ApiError::BadRequest("Brim is still giving the members here the role that opens the channels. Try again in a few minutes.".into()))
}

/// The roles verification gives.
pub(crate) fn given(config: &Value) -> Vec<u64> {
    let l = brim_automod::join::verify_roles_of(config).iter();
    l.filter_map(|r| r.as_str()?.parse().ok()).collect()
}

/// The roles that say who a member is: the main roles and those verification gives.
fn member_roles(config: &Value) -> Vec<u64> {
    let main = config["lockdown"]["main_roles"].as_array();
    let l = main.into_iter().flatten();
    let mut l: Vec<u64> = l.filter_map(|r| r.as_str()?.parse().ok()).collect();
    l.extend(given(config));
    l.sort_unstable();
    l.dedup();
    l
}

async fn members_of(st: &AppState, guild: i64, l: &Live) -> sqlx::Result<Members> {
    let roles = l.image.roles.iter();
    let roles: Vec<_> = roles.map(|r| (r.id.to_string(), r.permissions)).collect();
    let mine: Vec<String> = l.setup.bot_roles.iter().map(u64::to_string).collect();
    Members::load(&st.db, guild, &roles, &mine).await
}

/// The members' roles that Brim made and can put right, with what is wrong in each.
async fn broken<'a>(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &'a Live,
) -> Result<Vec<(&'a RoleImg, String)>, ApiError> {
    let m = members_of(st, guild, l).await?;
    let ids = member_roles(config);
    let mut out = vec![];
    for r in l.image.roles.iter().filter(|r| ids.contains(&r.id)) {
        if m.wrong(r).is_none() || r.position >= l.bot_pos {
            continue;
        }
        let bad = brim_antinuke::dangerous_names(r.permissions & DANGEROUS_PERMS);
        let bad: Vec<String> = bad.iter().map(|x| x.to_string()).collect();
        let why = match bad.is_empty() {
            false => format!("The role {} has {}. Brim gives no member such a role, so nobody gets in.", r.name, and_list(&bad)),
            true if mute_role(r.permissions, m.every) => format!("The role {} has no permissions, and @everyone has none. Members with it cannot see, write or talk.", r.name),
            true => continue,
        };
        out.push((r, why));
    }
    Ok(out)
}

/// Whether Brim can put right a role that verification gives, so its Fix may turn it on.
pub(crate) async fn repairs(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &Live,
) -> Result<bool, ApiError> {
    let given = given(config);
    let broken = broken(st, guild, config, l).await?;
    Ok(broken.iter().any(|(r, _)| given.contains(&r.id)))
}

/// The red row of a verification that is on and lets nobody in, with the Fix that mends it. It says
/// more than the row about a role that Brim cannot give, which goes then.
pub(crate) async fn row(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &Live,
) -> Result<Option<Value>, ApiError> {
    if !crate::overview::on(config, "verification") || l.image.roles.is_empty() {
        return Ok(None);
    }
    // A lock holds the permissions of the roles, and its unlock puts them back.
    let locked: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM lock_snapshots WHERE guild_id = $1)")
            .bind(guild)
            .fetch_one(&st.db)
            .await?;
    if locked {
        return Ok(None);
    }
    let mut says: Vec<String> = broken(st, guild, config, l)
        .await?
        .into_iter()
        .map(|x| x.1)
        .collect();
    let role = says.len();
    // A role that opens nothing: with a main role of its own, picking one is a person's choice.
    let (roles, chans) = (&l.image.roles, &l.image.channels);
    let shut = channel_access::shut_out(st, guild, config, roles, chans).await?;
    let shut = shut.filter(|_| role == 0);
    // A person must pick the role, also when Brim opened nothing that this role does not have.
    let pick = shut.is_some()
        && (channel_access::config_gate(config).is_some()
            || !channel_access::can_hand_over(st, guild, config, roles, chans).await?);
    if let Some(name) = &shut {
        says.push(format!("Members who verify get the role {name}, but it opens no channel. Your channels are open to a role from before."));
    }
    let none = own(&config["verification"]["channel"]).is_none();
    if none {
        says.push("There is no verification channel yet, so nobody can press Verify.".into());
    }
    if says.is_empty() {
        return Ok(None);
    }
    if let Some(name) = shut.as_ref().filter(|_| !none) {
        let other = channel_access::other_way_in(st, guild, config, roles, chans).await?;
        // The names are in the text, so a Keep ends when another channel is meant.
        if let Some(o) = other.filter(|o| !o.rooms.is_empty()) {
            return Ok(Some(check(
                ONE_ROOM,
                Severity::Bad,
                "New members see none of your channels",
                format!("Members who verify get the role {name}. Only another role of yours opens this: {}. If it is a private room, press Keep.", o.rooms.join(", ")),
                None,
                vec!["If your members get in with that role, pick it under Lockdown as the main role and under Verification.".into()],
                Some(("verification", "Verification")),
            )));
        }
    }
    let (title, label) = match role {
        _ if shut.is_some() => ("New members see no channels", "Let them in"),
        0 => ("Verification has no channel yet", "Make the channel"),
        _ => ("New members cannot get in", "Repair"),
    };
    let steps = pick.then(|| "Open Lockdown and pick as the main role the role that verification gives. Or pick the role that opens your channels, there and under Verification.".to_string());
    Ok(Some(check(
        WAY_IN,
        if role == 0 && shut.is_none() {
            Severity::Warn
        } else {
            Severity::Bad
        },
        title,
        says.join(" "),
        (!pick).then_some((label, WAY_IN)),
        steps.into_iter().collect(),
        Some(("verification", "Verification")),
    )))
}

/// The Fix that turns verification on (`config` has it on, `c` is what is saved), and the Fix of
/// [`row`], for one that is on already. In the order of a setup: the role, the channel that new
/// members see, the button, and only then verification. When a part fails, verification is as it was.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fix(
    st: &AppState,
    s: &Sess,
    guild: i64,
    cur: i32,
    c: &Value,
    mut config: Value,
    what: &str,
) -> Result<Value, ApiError> {
    // The bar of every config write, before the first change.
    let (min, step_up) = crate::access::config_bar(c, &config);
    require(st, s, guild, min, step_up).await?;
    let begins = !crate::overview::on(c, "verification");
    // Its switch can be on while its module is off: the module goes on in the first part.
    let was = match begins {
        true => json!(false),
        false => c["verification"]["enabled"].clone(),
    };
    let held = sections::run_locks(st, guild, Some(cur)).await?;
    let first = first_part(st, s, guild, cur, c, &mut config, &was).await;
    held.done().await;
    let (mut version, backup) = first?;
    let channel = own(&config["verification"]["channel"]);
    if !button(st, guild, channel.as_deref(), &Pace::default()).await? {
        let still = match begins {
            true => "Verification is still off.",
            false => "Brim made what was missing.",
        };
        return Err(ApiError::BadRequest(format!(
            "{still} {NO_BUTTON_YET} Then press this Fix again."
        )));
    }
    if begins {
        let mut tx = st.db.begin().await?;
        let Some((on, v)) = turn_on(&mut tx, guild, s.user_id, &config).await? else {
            return Err(ApiError::BadRequest("Verification is still off, because its settings were changed at the same time. Press this Fix again.".into()));
        };
        tx.commit().await?;
        version = v.or(version);
        log_by(
            st,
            s,
            guild,
            &on,
            v,
            &format!("{what} from the security score"),
        )
        .await;
    } else if verify_pass::begin_refused(&mut *st.db.acquire().await?, guild).await? {
        verify_pass::ask(&st.db, guild).await?;
    }
    Ok(json!({"ok": true, "version": version, "backup": backup}))
}

/// The role and the channel, saved with verification as it was (`was`).
async fn first_part(
    st: &AppState,
    s: &Sess,
    guild: i64,
    cur: i32,
    c: &Value,
    config: &mut Value,
    was: &Value,
) -> Result<(Option<i32>, Option<i64>), ApiError> {
    let l = ops::live(st, guild, config).await?;
    let mut backup = None;
    if !broken(st, guild, config, &l).await?.is_empty() {
        backup = ops::backup(st, guild, &l).await?;
        sections::member_role(st, guild, config).await?;
    }
    let made = sections::verification_channel(st, guild, config).await;
    // The role is right now, whatever comes of the channel.
    if own(&config["verification"]["channel"]).is_none() {
        made?;
    }
    let l = ops::live(st, guild, config).await?;
    if let Some((r, _)) = broken(st, guild, config, &l).await?.first() {
        return Err(ApiError::BadRequest(format!("Discord did not let Brim change the role {}. In Discord, open Server Settings, then Roles, and drag Brim's role to the top. Then press this Fix again.", r.name)));
    }
    if door_shut(&l.image, config) {
        channel_access::open_door(st, guild, config).await?;
    }
    channel_access::verify_access(st, guild, config).await?;
    let (roles, chans) = (&l.image.roles, &l.image.channels);
    let shut = channel_access::shut_out(st, guild, config, roles, chans).await?;
    if shut.is_some() {
        hand_over(st, s, guild, config, &l, &mut backup).await?;
    }
    let mut save = config.clone();
    save["verification"]["enabled"] = was.clone();
    if save == *c {
        // A backup means a role or a channel changed in Discord, so History still gets its line.
        if backup.is_some() {
            let what =
                "repaired the role and the channel access of Verification from the security score";
            log_by(st, s, guild, &save, None, what).await;
        }
        return Ok((None, backup));
    }
    let mut tx = st.db.begin().await?;
    let version = store::commit(&mut tx, guild, cur, &save, s.user_id).await?;
    tx.commit().await?;
    let what = "set up the role and the channel of Verification from the security score";
    log_by(st, s, guild, &save, Some(version), what).await;
    Ok((Some(version), backup))
}

/// The role verification gives opens nothing: it gets what Brim opened for the one before.
async fn hand_over(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
    l: &Live,
    kept: &mut Option<i64>,
) -> Result<(), ApiError> {
    if let Some(why) = channel_access::blocked(st, guild, config).await? {
        return Err(ApiError::BadRequest(why));
    }
    if kept.is_none() {
        *kept = ops::backup(st, guild, l).await?;
    }
    for (id, perms) in channel_access::carried(st, guild, config, &l.image.roles).await? {
        let body = Some(json!({"permissions": perms.to_string()}));
        let at = format!("/guilds/{guild}/roles/{id}");
        if let Err(e) = st.discord.call(Method::PATCH, &at, body).await {
            return Err(ApiError::or_wait(&e, ApiError::BadRequest("Discord did not let Brim change the role that verification gives. In Discord, open Server Settings, then Roles, and drag Brim's role to the top. Then press this Fix again.".into())));
        }
    }
    let (failed, open, wait) = channel_access::hand_over(st, guild, config).await?;
    crate::auto_setup::opened(&st.db, guild, s.user_id, &open).await?;
    match (failed, wait) {
        (0, _) => Ok(()),
        (_, Some(wait)) => Err(ApiError::Wait(wait)),
        (n, None) => Err(ApiError::BadRequest(format!("Discord refused {n} of the channels. Give Brim's role Administrator in Discord, then press this Fix again."))),
    }
}

/// Why a new Member role would shut the members out: @everyone cannot see channels, and it was not
/// Brim that took that, so the server lets its members in with a role of its own.
pub(crate) async fn needs_own_role(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<bool, ApiError> {
    let (roles, mine) = ops::roles_and_mine(st, guild).await?;
    let ids = member_roles(config);
    let there = |r: &Role| ids.iter().any(|i| r.id == i.to_string()) || r.name == "Member";
    if roles.iter().any(there) {
        return Ok(false);
    }
    let l: Vec<_> = roles.iter().map(|r| (r.id.clone(), r.perms())).collect();
    let m = Members::load(&st.db, guild, &l, &mine).await?;
    Ok(!m.emptied && m.every & (VIEW | ADMINISTRATOR) == 0)
}
