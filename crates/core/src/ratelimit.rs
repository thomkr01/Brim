//! Token buckets keyed by caller (a session id or a client address), kept in process memory.
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::Mutex;
use std::time::Instant;

pub struct Bucket {
    tokens: f64,
    at: Instant,
    /// When it is full again: keys with other sizes share one map, so each bucket keeps its own.
    full: Instant,
}

/// The map holds at most about this many keys before it drops the full buckets.
const CAP: usize = 10_000;

/// Takes one request from `key`'s bucket, which holds `burst` and refills `rate` per second.
/// Callers that share one map give each kind of key its own prefix (`ip:`, `sid:`).
pub fn take(map: &Mutex<HashMap<String, Bucket>>, key: &str, burst: f64, rate: f64) -> bool {
    take_at(map, key, burst, rate, Instant::now())
}

/// The rate limit key of a client address: an IPv6 address by its /64, which one person or home
/// gets whole (a key per address would give them millions of buckets). IPv4 and text that is no
/// address stay as they are.
pub fn ip_key(ip: &str) -> String {
    match ip.trim().parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(v6)) if v6.to_ipv4_mapped().is_none() => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        Ok(std::net::IpAddr::V6(v6)) => v6.to_ipv4_mapped().unwrap().to_string(),
        _ => ip.to_string(),
    }
}

fn take_at(
    map: &Mutex<HashMap<String, Bucket>>,
    key: &str,
    burst: f64,
    rate: f64,
    now: Instant,
) -> bool {
    let mut m = map.lock().unwrap();
    // Only full buckets go: they hold nothing a new bucket would not. A flood of new keys can never
    // empty the map and so refill a bucket someone used up. Each key is full again after at most
    // burst/rate seconds, so the map holds no more keys than come in that time. The scan runs for
    // about one new key in 1,024, picked by the map's own random hash, so no caller can pick keys
    // that make it run more often.
    if m.len() >= CAP && !m.contains_key(key) && m.hasher().hash_one(key).is_multiple_of(1024) {
        m.retain(|_, b| b.full > now);
    }
    let b = m.entry(key.to_string()).or_insert(Bucket {
        tokens: burst,
        at: now,
        full: now,
    });
    b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f64() * rate).min(burst);
    b.at = now;
    let ok = b.tokens >= 1.0;
    if ok {
        b.tokens -= 1.0;
    }
    b.full = now + std::time::Duration::from_secs_f64((burst - b.tokens) / rate);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn bucket_allows_burst_then_refills_per_key() {
        let m = Mutex::new(HashMap::new());
        let now = Instant::now();
        assert!((0..40).all(|_| take_at(&m, "a", 40.0, 20.0, now)));
        assert!(!take_at(&m, "a", 40.0, 20.0, now));
        assert!(
            take_at(&m, "b", 40.0, 20.0, now),
            "another key has its own bucket"
        );
        assert!(take_at(
            &m,
            "a",
            40.0,
            20.0,
            now + Duration::from_millis(100)
        ));
    }

    /// A flood of new keys never empties the map: a used-up bucket stays used up.
    #[test]
    fn a_flood_of_keys_does_not_refill_a_used_up_bucket() {
        let m = Mutex::new(HashMap::new());
        let now = Instant::now();
        assert!((0..40).all(|_| take_at(&m, "a", 40.0, 20.0, now)));
        for i in 0..3 * CAP {
            take_at(&m, &format!("k{i}"), 40.0, 20.0, now);
        }
        assert!(!take_at(&m, "a", 40.0, 20.0, now));
        // Buckets that refilled are dropped once the map is big.
        let later = now + Duration::from_secs(5);
        for i in 0..20_000 {
            take_at(&m, &format!("n{i}"), 40.0, 20.0, later);
        }
        assert!(
            m.lock().unwrap().len() < 3 * CAP,
            "the old keys were dropped"
        );
        // A bucket that refills slowly is kept while it is not full, also when the scan is run
        // by a key with a fast refill.
        let m = Mutex::new(HashMap::new());
        assert!((0..60).all(|_| take_at(&m, "slow", 60.0, 2.0, now)));
        let soon = now + Duration::from_secs(5);
        for i in 0..3 * CAP {
            take_at(&m, &format!("f{i}"), 40.0, 20.0, soon);
        }
        assert!(m.lock().unwrap().contains_key("slow"));
    }

    #[test]
    fn ipv6_is_keyed_by_its_64() {
        assert_eq!(
            ip_key("2001:db8:1:2:aaaa::1"),
            ip_key("2001:db8:1:2:ffff::9")
        );
        assert_ne!(ip_key("2001:db8:1:2::1"), ip_key("2001:db8:1:3::1"));
        assert_eq!(ip_key("1.2.3.4"), "1.2.3.4");
        assert_eq!(ip_key("::ffff:1.2.3.4"), "1.2.3.4");
        assert_eq!(ip_key(""), "");
    }
}
