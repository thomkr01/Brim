//! A secret as stored in the database: `s1:<nonce>:<data>:<tag>`, in hex. The data is the secret
//! XOR a key stream from a key that is not in the database, the nonce and the purpose (what the row
//! is); the tag proves the key and the purpose. So a copy of the database alone does not give the
//! secret, and a sealed value copied to another row does not open.
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// `plain` sealed under `key` for `purpose`. `nonce`: 16 random bytes, new for each seal.
pub fn seal(key: &[u8], purpose: &str, nonce: [u8; 16], plain: &str) -> String {
    let nonce = hex(&nonce);
    let data = hex(&key_stream(
        key,
        &format!("seal:{purpose}:{nonce}"),
        plain.as_bytes(),
    ));
    let tag = tag(key, purpose, &nonce, &data);
    format!("s1:{nonce}:{data}:{tag}")
}

/// The secret from [`seal`]; a value stored before sealing as it is. None when the tag does not
/// match: the key changed, or the row was copied from another purpose.
pub fn open(key: &[u8], purpose: &str, stored: &str) -> Option<String> {
    let Some(rest) = stored.strip_prefix("s1:") else {
        return Some(stored.to_string());
    };
    let mut parts = rest.split(':');
    let (nonce, data, given) = (parts.next()?, parts.next()?, parts.next()?);
    let good = tag(key, purpose, nonce, data);
    // In constant time: the time taken says nothing about how much of a forged tag was right.
    if parts.next().is_some() || !same(good.as_bytes(), given.as_bytes()) {
        return None;
    }
    let bytes: Vec<u8> = (0..data.len() / 2)
        .map(|i| u8::from_str_radix(data.get(2 * i..2 * i + 2)?, 16).ok())
        .collect::<Option<_>>()?;
    String::from_utf8(key_stream(key, &format!("seal:{purpose}:{nonce}"), &bytes)).ok()
}

/// A keyed hash of `value` for `purpose`, in hex: a short code (a 6-digit DM code) cannot be found by
/// trying every value against a copy of the database, since that needs the key too.
pub fn keyed_hash(key: &[u8], purpose: &str, value: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(format!("hash:{purpose}:{value}").as_bytes());
    hex(&m.finalize().into_bytes())
}

/// True when `stored` is sealed (not a value from before sealing).
pub fn is_sealed(stored: &str) -> bool {
    stored.starts_with("s1:")
}

/// `data` XOR a key stream from `key` and `context`, which must never repeat.
pub fn key_stream(key: &[u8], context: &str, data: &[u8]) -> Vec<u8> {
    let block = |n: usize| {
        let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
        m.update(format!("{context}:{n}").as_bytes());
        m.finalize().into_bytes()
    };
    data.chunks(32)
        .enumerate()
        .flat_map(|(n, c)| {
            let k = block(n);
            c.iter().zip(k).map(|(a, b)| a ^ b).collect::<Vec<_>>()
        })
        .collect()
}

fn tag(key: &[u8], purpose: &str, nonce: &str, data: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(format!("seal-tag:{purpose}:{nonce}:{data}").as_bytes());
    hex(&m.finalize().into_bytes()[..16])
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every column whose name says it may hold a secret (token, secret, password, key, cookie,
/// credential), and how it is kept, so that a copy of the database alone gives no working secret.
/// A new such column fails `every_secret_column_is_listed` until it is here.
pub const SECRET_COLUMNS: &[(&str, &str, &str)] = &[
    (
        "dash_session",
        "access_token",
        "sealed with the client secret and the session id",
    ),
    (
        "dash_totp",
        "secret",
        "sealed with the client secret (seal)",
    ),
    (
        "dash_totp_reset",
        "secret",
        "sealed with the client secret (seal), 10 minutes at most",
    ),
    ("feeds", "secret", "sealed with the client secret (seal)"),
    (
        "message_webhooks",
        "token",
        "sealed with the bot token (seal)",
    ),
    (
        "rescue_key",
        "totp_secret",
        "sealed with the rescue key, which only its holder has",
    ),
    ("mcp_tokens", "token_hash", "a hash"),
    (
        "form_responses",
        "user_key",
        "a keyed hash that stands for a member on an anonymous form",
    ),
    ("stat_servers_ever", "key", "a hash of a server id"),
    (
        "media",
        "token",
        "not a secret: the random name of a public picture address",
    ),
    (
        "bot_messages",
        "key",
        "not a secret: the name of a bot message",
    ),
    (
        "bot_messages_undo",
        "key",
        "not a secret: the name of a bot message",
    ),
    (
        "erasure_log",
        "key",
        "not a secret: the row a deletion removed",
    ),
    ("dash_session", "old_cookie", "not a secret: a yes or no"),
    (
        "mcp_writes",
        "token_id",
        "not a secret: the row id of a token",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_secret_column_is_listed() {
        let Ok(url) = crate::db::test_url() else {
            return;
        };
        let pool = crate::db::connect(&url).await.unwrap();
        let cols: Vec<(String, String)> = sqlx::query_as(
            "SELECT c.table_name::text, c.column_name::text FROM information_schema.columns c
             JOIN information_schema.tables t USING (table_schema, table_name)
             WHERE c.table_schema = 'public' AND t.table_type = 'BASE TABLE'
               AND c.column_name ~* 'token|secret|passw|key$|_key|cookie|credential'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(cols.len() >= 10, "{cols:?}");
        let missing: Vec<_> = cols
            .iter()
            .filter(|(t, c)| !SECRET_COLUMNS.iter().any(|s| s.0 == t && s.1 == c))
            .collect();
        assert!(
            missing.is_empty(),
            "seal these (brim_core::seal) or hash them, and add them to SECRET_COLUMNS: {missing:?}"
        );
    }

    #[test]
    fn a_seal_opens_only_with_its_key_and_purpose() {
        let s = seal(b"k", "hook:1", [7; 16], "secret");
        assert!(is_sealed(&s) && !s.contains("secret"));
        assert_eq!(open(b"k", "hook:1", &s).as_deref(), Some("secret"));
        assert_eq!(open(b"other", "hook:1", &s), None);
        assert_eq!(open(b"k", "hook:2", &s), None);
        assert_eq!(open(b"k", "hook:1", "plain").as_deref(), Some("plain"));
        assert_ne!(s, seal(b"k", "hook:1", [8; 16], "secret"));
        let h = keyed_hash(b"k", "totp-dm:1", "123456");
        assert_eq!(h.len(), 64);
        assert_eq!(h, keyed_hash(b"k", "totp-dm:1", "123456"));
        assert_ne!(h, keyed_hash(b"other", "totp-dm:1", "123456"));
        assert_ne!(h, keyed_hash(b"k", "totp-dm:2", "123456"));
    }
}
