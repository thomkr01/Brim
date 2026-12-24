//! Starts the strict mock Discord (`tests/e2e/strict/`) for a test: it keeps roles, channels and
//! members, and refuses what the real Discord refuses. It needs python3 and fails without it.
//! `Strict::start` takes a ready world (`new`, `used`, `no_admin`, `community`, `full`; see
//! `worlds.py`), and the control calls set limits and faults (see `server.py` and `limits.py`).
#![allow(dead_code)]
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};

pub(crate) struct Strict {
    /// What `DISCORD_API_BASE` is for the dashboard.
    pub(crate) api: String,
    pub(crate) guild: i64,
    /// Brim's own managed role.
    pub(crate) bot_role: String,
    mock: Child,
    http: reqwest::Client,
}

/// One call the mock got. `status` is None when it gave no answer.
#[derive(serde::Deserialize, Debug, Clone)]
pub(crate) struct Call {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) query: String,
    pub(crate) body: Value,
    pub(crate) status: Option<u16>,
    /// Discord's error code of a refusal.
    pub(crate) code: Option<u64>,
    /// Seconds since the mock started.
    pub(crate) at: f64,
}

impl Strict {
    pub(crate) async fn start(world: &str, guild: i64, owner: i64) -> Strict {
        Self::start_with(json!({"world": world, "guild": guild, "owner": owner})).await
    }

    /// [`Self::start`] with all of a world's options: also `permissions` (the bot's, as in its
    /// invite), `members`, `twofa`, and for `full` how many `roles` and `channels`.
    pub(crate) async fn start_with(world: Value) -> Strict {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/e2e/mock_discord.py"
        );
        // Port 0: a free one, which it prints. It ends when this process does (its stdin closes).
        let mut mock = Command::new("python3")
            .args(["-B", script, "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3 must be installed: the tests start the mock Discord with it");
        let mut line = String::new();
        BufReader::new(mock.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port: u16 = line
            .trim()
            .parse()
            .expect("the mock Discord did not start (python 3.10 or newer is needed)");
        let mut s = Strict {
            api: format!("http://127.0.0.1:{port}"),
            guild: world["guild"].as_i64().expect("a guild id"),
            bot_role: String::new(),
            mock,
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        };
        let made = s.control("POST", "world", world).await;
        s.bot_role = made["bot_role"].as_str().unwrap().into();
        s
    }

    /// One call to a control endpoint; panics on a refusal.
    pub(crate) async fn control(&self, method: &str, what: &str, body: Value) -> Value {
        let r = self
            .http
            .request(
                method.parse().unwrap(),
                format!("{}/_strict/{what}", self.api),
            )
            .json(&body)
            .send()
            .await
            .unwrap();
        let (status, text) = (r.status(), r.text().await.unwrap());
        assert!(status.is_success(), "control {what}: {status} {text}");
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// The server as it is now: `roles`, `channels` (hidden ones too), `members`, `info`.
    pub(crate) async fn state(&self) -> Value {
        self.control("GET", "state", Value::Null).await[self.guild.to_string()].clone()
    }

    /// All calls to Discord so far, refused ones too, in order.
    pub(crate) async fn calls(&self) -> Vec<Call> {
        serde_json::from_value(self.control("GET", "calls", Value::Null).await).unwrap()
    }

    /// The calls of one method (`*` for all) whose path ends with `end`.
    pub(crate) async fn calls_to(&self, method: &str, end: &str) -> Vec<Call> {
        let mut all = self.calls().await;
        all.retain(|c| (method == "*" || c.method == method) && c.path.ends_with(end));
        all
    }

    pub(crate) async fn clear_calls(&self) {
        self.control("DELETE", "calls", Value::Null).await;
    }

    /// The buckets of `limits.py`: `[{"routes": ["GET /guilds/*/channels"], "limit": 2, "per": 1.0}]`.
    pub(crate) async fn limit(&self, buckets: Value) {
        self.control("POST", "limits", json!({ "buckets": buckets }))
            .await;
    }

    /// The faults of `limits.py`: `[{"routes": "POST /guilds/*/roles", "nth": 2, "status": 500}]`.
    pub(crate) async fn fault(&self, faults: Value) {
        self.control("POST", "faults", faults).await;
    }

    /// A change the server's owner makes in Discord itself.
    pub(crate) async fn as_owner(&self, method: &str, path: &str, body: Value) -> Value {
        let b = json!({"method": method, "path": path, "body": body});
        self.control("POST", "as_owner", b).await
    }

    /// Server-wide 2FA on, while the bot's owner has none.
    pub(crate) async fn twofa(&self, on: bool) {
        self.control("POST", "switch", json!({ "twofa": on })).await;
    }
}

impl Drop for Strict {
    fn drop(&mut self) {
        let _ = self.mock.kill();
        let _ = self.mock.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Method;

    /// The dashboard's own client meets the strict answers: the state it made, a refusal and a wait.
    #[tokio::test]
    async fn the_dashboard_client_meets_a_strict_discord() {
        let s = Strict::start("new", 4_100_000_001, 7).await;
        let d = crate::speed_tests::discord(s.api.clone());
        let roles = format!("/guilds/{}/roles", s.guild);
        let made = d
            .call(Method::POST, &roles, Some(json!({"name": "Member"})))
            .await
            .unwrap();
        // Left out, so copied from @everyone; and at the bot's own raw position on a new server.
        let all = d.call(Method::GET, &roles, None).await.unwrap();
        assert_eq!(made["permissions"], all[0]["permissions"]);
        assert_eq!(made["position"], 1);
        let list = json!([{"id": made["id"], "position": 1}]);
        let r = d.send(Method::PATCH, &roles, Some(list)).await.unwrap();
        assert_eq!(r.status(), 403);
        assert_eq!(s.calls_to("PATCH", "/roles").await[0].code, Some(50013));

        s.clear_calls().await;
        s.limit(json!([{"routes": ["POST /guilds/*/roles"], "limit": 1, "per": 0.3}]))
            .await;
        for n in 0..2 {
            let b = json!({"name": n.to_string(), "permissions": "0"});
            d.call(Method::POST, &roles, Some(b)).await.unwrap();
        }
        // The client read `X-RateLimit-Remaining: 0` and waited, so no call was refused.
        let calls = s.calls_to("POST", "/roles").await;
        assert_eq!(calls.len(), 2);
        assert!(calls[1].at - calls[0].at >= 0.25, "{calls:?}");
    }

    /// Channel Setup opens while Discord holds the channel list back: it shows the last read. With
    /// none yet, the answer names the wait.
    #[tokio::test]
    async fn channel_setup_opens_with_the_last_read_while_discord_holds_it_back() {
        let s = Strict::start("used", 4_100_000_002, 7).await;
        let Some((st, _)) = crate::speed_tests::state(s.api.clone()).await else {
            return;
        };
        let list = json!([{"routes": ["GET /guilds/*/channels"], "limit": 0, "per": 60}]);
        let open = || crate::ops::live_keep(&st, s.guild, &Value::Null);
        let first = open().await.unwrap().image.channels.len();
        assert!(first > 0);
        s.limit(list).await;
        st.discord.memo.lock().unwrap().clear();
        assert_eq!(open().await.unwrap().image.channels.len(), first);
        crate::ops::forget_reads(&st, s.guild);
        let e = open().await.err().unwrap();
        assert!(matches!(e, crate::ApiError::Wait(_)), "{e:?}");
    }
}
