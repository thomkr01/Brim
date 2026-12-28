//! Sorts Discord REST failures: a 404 means the target is already gone and closed DMs are normal;
//! anything else (missing permission, role too low, Discord down) is a real failure worth a log line.
use std::{future::IntoFuture, time::Duration};

use anyhow::Result;
use brim_automod::discord_api::Limited;
use twilight_http::{api_error::ApiError, error::ErrorType, Client, Error};
use twilight_http_ratelimiting::pace;
use twilight_model::{
    guild::{Ban, Member},
    id::{
        marker::{GuildMarker, UserMarker},
        Id,
    },
};

/// Discord's "Cannot send messages to this user": the member closed their DMs.
const DMS_CLOSED: u64 = 50007;

fn status_code(e: &Error) -> Option<(u16, Option<u64>)> {
    match e.kind() {
        ErrorType::Response { status, error, .. } => Some((
            status.get(),
            match error {
                ApiError::General(g) => Some(g.code),
                _ => None,
            },
        )),
        _ => None,
    }
}

/// The HTTP status Discord answered with.
pub fn status(e: &Error) -> Option<u16> {
    status_code(e).map(|s| s.0)
}

/// [`status`] for an error that went through `?`.
pub fn status_any(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<Error>().and_then(status)
}

/// Discord's JSON error code of a request error.
pub fn api_code(e: &Error) -> Option<u64> {
    status_code(e).and_then(|(_, c)| c)
}

/// Discord's JSON error code (50035 invalid form, 30013 too many channels, ...).
pub fn code(e: &anyhow::Error) -> Option<u64> {
    e.downcast_ref::<Error>()
        .and_then(status_code)
        .and_then(|(_, c)| c)
}

/// 404, or 403 with code 50001 "Missing Access": certainly not in that server. Unlike
/// [`no_access`], a 403 without that code (a Cloudflare block) is not taken as an answer.
pub fn not_in_guild(e: &Error) -> bool {
    status_code(e).is_some_and(|(s, c)| s == 404 || (s == 403 && c == Some(50001)))
}

/// 404, or 403 "Missing Access": the bot is not in that server (any more).
pub fn no_access(e: &Error) -> bool {
    status_code(e).is_some_and(|(s, _)| s == 403 || s == 404)
}

/// The message, member, channel, role, ban or webhook no longer exists.
pub fn gone(e: &Error) -> bool {
    status_code(e).is_some_and(|(s, _)| s == 404)
}

/// [`gone`] for an error that went through `?`.
pub fn gone_any(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Error>().is_some_and(gone)
}

/// 50001 Missing Access or 50013 Missing Permissions: retrying will not help until staff fix it.
pub fn forbidden_any(e: &anyhow::Error) -> bool {
    matches!(code(e), Some(50001 | 50013))
}

/// A permission or place Brim lacks, or a channel, role or message that is gone (Discord's codes
/// 10001 to 10999): the same call fails until staff change something.
pub fn needs_staff(e: &anyhow::Error) -> bool {
    matches!(code(e), Some(50001 | 50013 | 10001..=10999))
}

/// Discord answered with a 4xx: it refused the request, and the same request would be refused
/// again. A 5xx or no answer at all is an outage, not a refusal, and so is a 429 ("too many
/// requests"): the same request goes through later.
pub fn refused(e: &anyhow::Error) -> bool {
    e.is::<crate::discord_health::Refusing>()
        || e.downcast_ref::<Error>()
            .and_then(status_code)
            .is_some_and(|(s, _)| (400..500).contains(&s) && s != 429)
        || e.downcast_ref::<brim_automod::discord_api::Refused>()
            .is_some_and(|r| (400..500).contains(&r.0))
}

/// Discord or the database did not answer (a 5xx, a time out, no connection): a later try can get
/// past it. A refusal (a 4xx), a request that Brim cannot build, a bad job or a database error with a
/// code is not an outage.
pub fn outage(e: &anyhow::Error) -> bool {
    if let Some(h) = e.downcast_ref::<Error>() {
        use ErrorType::{BuildingRequest, CreatingHeader, Json, Validation};
        let own = matches!(
            h.kind(),
            BuildingRequest | CreatingHeader { .. } | Json | Validation
        );
        return !own && !status_code(h).is_some_and(|(s, _)| (400..500).contains(&s));
    }
    matches!(
        e.downcast_ref::<sqlx::Error>(),
        Some(
            sqlx::Error::Io(_)
                | sqlx::Error::Tls(_)
                | sqlx::Error::PoolTimedOut
                | sqlx::Error::PoolClosed
        )
    )
}

/// How long Discord holds the call back: from a call of `brim_automod::discord_api`, or from a
/// twilight call inside [`twilight_http_ratelimiting::pace::hand_back`]. Outside of it the client
/// waits by itself.
pub fn held(e: &anyhow::Error) -> Option<Limited> {
    if let Some(l) = e.downcast_ref::<Limited>() {
        return Some(*l);
    }
    match e.downcast_ref::<Error>()?.kind() {
        ErrorType::Response {
            error: ApiError::Ratelimited(r),
            ..
        } => Some(Limited(
            Duration::try_from_secs_f64(r.retry_after).unwrap_or_default(),
        )),
        _ => None,
    }
}

/// Discord or the database cannot do it now, an outage or a wait: the same call works later.
pub fn passing(e: &anyhow::Error) -> bool {
    held(e).is_some() || outage(e)
}

/// Runs `f`; a call in it that Discord holds for over 30 seconds ends with an error that [`held`]
/// knows. Every call in `f` that only logs its error loses its work then: it needs a
/// `pace::hand_back(Duration::MAX, ..)` of its own.
pub async fn short_waits<F: IntoFuture>(f: F) -> F::Output {
    // Boxed: each layer around a large future would hold a copy of it.
    pace::hand_back(Duration::from_secs(30), Box::pin(f.into_future())).await
}

/// [`held`] in whole seconds, one more than Discord asked for.
pub fn wait_secs(e: &anyhow::Error) -> Option<i32> {
    Some(held(e)?.0.as_secs_f64().ceil() as i32 + 1)
}

/// Discord's reason for a failed action, for the reply.
pub fn why(e: &anyhow::Error) -> String {
    if let Some(l) = held(e) {
        return l.to_string();
    }
    if e.is::<crate::discord_health::Refusing>() {
        return e.to_string();
    }
    match e.downcast_ref::<Error>().map(|e| e.kind()) {
        Some(ErrorType::Response {
            error: ApiError::General(g),
            ..
        }) => match g.code {
            50013 => {
                "missing permissions (their top role is above mine, or they have Administrator)"
                    .into()
            }
            _ => g.message.clone(),
        },
        _ if outage(e) => match e.is::<sqlx::Error>() {
            true => "Brim's database did not answer".into(),
            false => "Discord did not answer".into(),
        },
        Some(_) => "Discord refused it".into(),
        None => brim_core::job_words::INSIDE.into(),
    }
}

/// The member closed their DMs to Brim.
pub fn dms_closed(e: &Error) -> bool {
    status_code(e).is_some_and(|(_, c)| c == Some(DMS_CLOSED))
}

fn expected(e: &Error) -> bool {
    gone(e) || dms_closed(e)
}

/// For calls whose failure must not stop the caller. Unexpected failures are logged so a
/// missing permission never fails silently.
pub fn best_effort<T>(r: Result<T, Error>, what: &str) -> Option<T> {
    r.inspect_err(|e| {
        if !expected(e) {
            tracing::warn!(?e, what, "discord call failed");
        }
    })
    .ok()
}

/// A guild member, `None` only when Discord says they are not in the server. Any other failure
/// is an error, so a hiccup never makes staff look like members without permits.
pub async fn member(
    http: &Client,
    gid: Id<GuildMarker>,
    uid: Id<UserMarker>,
) -> Result<Option<Member>> {
    match http.guild_member(gid, uid).await {
        Ok(r) => Ok(Some(r.model().await?)),
        Err(e) if gone(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A guild ban, `None` only when Discord says the user is not banned; like [`member`].
pub async fn ban(http: &Client, gid: Id<GuildMarker>, uid: Id<UserMarker>) -> Result<Option<Ban>> {
    match http.ban(gid, uid).await {
        Ok(r) => Ok(Some(r.model().await?)),
        Err(e) if gone(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{outage, why};

    /// What people read never points at a log they cannot open.
    #[test]
    fn an_error_without_discords_words_reads_in_plain_words() {
        let inside = why(&anyhow::anyhow!("job payload has no user"));
        assert_eq!(inside, "an error inside Brim");
        let db = why(&sqlx::Error::PoolTimedOut.into());
        assert_eq!(db, "Brim's database did not answer");
        let refusing = why(&crate::discord_health::Refusing.into());
        assert!(refusing.contains("keeps refusing"), "{refusing}");
    }

    #[test]
    fn only_a_lost_connection_is_an_outage() {
        assert!(outage(&sqlx::Error::PoolTimedOut.into()));
        assert!(outage(
            &anyhow::Error::from(sqlx::Error::PoolClosed).context("claiming")
        ));
        assert!(!outage(&anyhow::anyhow!("job payload has no actor")));
        assert!(!outage(&sqlx::Error::RowNotFound.into()));
    }
}
