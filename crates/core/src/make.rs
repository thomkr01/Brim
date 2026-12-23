//! The one way to write the body that makes a role or a channel. Discord fills in what a body
//! leaves out: a role without `permissions` gets those of @everyone, and a channel without
//! overwrites takes its category's. So both are arguments here, and cannot be left out.
use brim_antinuke::OverwriteImg;
use serde_json::{json, Map, Value};

/// The body of `POST /guilds/{id}/roles`. `more` holds the other fields (color, hoist, icon).
pub fn role(name: &str, permissions: u64, more: Value) -> Value {
    let mut b = object(more);
    b.insert("name".into(), json!(name));
    b.insert("permissions".into(), json!(permissions.to_string()));
    Value::Object(b)
}

/// Who may see and use a new channel.
pub enum Access {
    /// These overwrites, as Discord writes them. An empty list opens it to all who may see the
    /// server's channels.
    Own(Vec<Value>),
    /// Those of its category, on purpose.
    Category,
}

/// The body of `POST /guilds/{id}/channels`; `kind` is Discord's channel type. `more` holds the
/// other fields (parent_id, topic, position).
pub fn channel(name: &str, kind: u8, access: Access, more: Value) -> Value {
    let mut b = object(more);
    b.insert("name".into(), json!(name));
    b.insert("type".into(), json!(kind));
    match access {
        Access::Own(list) => b.insert("permission_overwrites".into(), json!(list)),
        Access::Category => b.remove("permission_overwrites"),
    };
    Value::Object(b)
}

/// Overwrites as Discord writes them, for [`Access::Own`].
pub fn overwrites(list: &[OverwriteImg]) -> Vec<Value> {
    list.iter()
        .map(|o| {
            json!({"id": o.target.to_string(), "type": u8::from(!o.is_role),
                   "allow": o.allow.to_string(), "deny": o.deny.to_string()})
        })
        .collect()
}

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_always_says_who_may_do_what() {
        let r = role("Member", 0, json!({"color": 5, "permissions": "8"}));
        assert_eq!(r, json!({"name": "Member", "permissions": "0", "color": 5}));
        let c = channel("logs", 0, Access::Own(vec![]), json!({"topic": "t"}));
        assert_eq!(c["permission_overwrites"], json!([]));
        let c = channel("logs", 0, Access::Category, json!({"parent_id": "4"}));
        assert!(c.get("permission_overwrites").is_none());
    }
}
