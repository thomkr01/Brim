//! How a log or notice text names a person: the mention, with the ID in round brackets after it,
//! `<@123> (123)`. Discord draws the mention as the person's name; the ID still reads when the
//! mention does not resolve. A text never puts a plain name in front of the mention. Only a person
//! who can no longer be mentioned (the account left or is gone) is written `name (ID)` by
//! [`gone`].

/// `<@id> (id)`.
pub fn person(id: impl std::fmt::Display) -> String {
    format!("<@{id}> ({id})")
}

/// `name (id)`: for a person who can no longer be mentioned, where the mention would not resolve.
pub fn gone(name: &str, id: impl std::fmt::Display) -> String {
    format!("{name} ({id})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_the_mention_and_the_id() {
        assert_eq!(person(42), "<@42> (42)");
        assert_eq!(gone("tchicx", 42), "tchicx (42)");
    }
}
