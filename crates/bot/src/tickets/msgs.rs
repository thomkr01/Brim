//! The messages a ticket sends, built in one place so the dashboard previews show the same ones.
use super::*;

/// The DM asking the member to confirm the server before their first message goes out.
pub(crate) fn confirm(s: &Server, to: &User, msg: Id<MessageMarker>) -> (Mail, Component) {
    let id = s.id.to_string();
    let mail = s.tpl(
        "ticket.confirm",
        to,
        &[("guild.name", &s.name), ("guild.id", &id)],
    );
    let row = action_row(vec![
        button(
            "Send",
            format!("tk:ok:{}:{msg}", s.id),
            ButtonStyle::Success,
        ),
        button(
            "Other server",
            format!("tk:other:{msg}"),
            ButtonStyle::Secondary,
        ),
        button("Cancel", "tk:no".into(), ButtonStyle::Danger),
    ]);
    (mail, row)
}

/// The member's message: (copy in their DMs, what staff get in the ticket).
pub(crate) fn from_member(s: &Server, u: &User, text: &str) -> (Mail, EmbedBuilder) {
    let sent = s.tpl("ticket.sent", u, &[("text", text)]).with(stamp);
    let title = format!("{TICKET_REPLY} Message Received");
    (sent, user_footer(stamp(emb(&title, text, GREEN)), u))
}

/// A staff reply: (what the member gets in DMs, the copy in the ticket).
pub(crate) fn from_staff(
    s: &Server,
    staff: &User,
    member: &User,
    text: &str,
    anon: bool,
) -> (Mail, EmbedBuilder) {
    let mut to_member = s.tpl("ticket.reply", member, &[("text", text)]).with(stamp);
    if !anon {
        to_member = to_member.with(|e| author(e, &staff.name, avatar(staff)));
    }
    let shown = if anon {
        format!("{} (Anonymous)", staff.name)
    } else {
        staff.name.clone()
    };
    let copy = author(
        stamp(emb(&format!("{TICKET_REPLY} Message Sent"), text, ORANGE)),
        &shown,
        avatar(staff),
    );
    (to_member, user_footer(copy, member))
}

/// The first message in a new ticket, telling staff how to reply.
/// `quarantined`: the member is quarantined there; their ticket is still opened, so they can
/// reach staff.
pub(crate) fn intro(
    pfx: &str,
    command_only: bool,
    u: &User,
    roles: &[Id<RoleMarker>],
    quarantined: bool,
) -> Embed {
    let how = if command_only {
        format!("Type `{pfx}reply <message>` in this channel to reply. All other messages are ignored, and can be used for staff discussion. Use the command `{pfx}close [reason]` to close this ticket. (Command only mode enabled)")
    } else {
        format!("Type a message in this channel to reply. Messages starting with the server prefix `{pfx}` are ignored, and can be used for staff discussion. Use the command `{pfx}close [reason]` to close this ticket.")
    };
    let role_list: String = roles.iter().map(|r| format!("<@&{r}> ")).collect();
    let role_list = match role_list.trim_end() {
        "" => "*None*".to_string(),
        l if l.len() <= 1024 => l.to_string(),
        _ => format!("*{} roles*", roles.len()),
    };
    let e = stamp(emb(&format!("{TICKET_NEW} New Ticket"), &how, BLUE))
        .field(EmbedFieldBuilder::new("User", format!("<@{}> ({})", u.id, u.id)).inline())
        .field(EmbedFieldBuilder::new("Roles", role_list).inline());
    let e = if quarantined {
        e.field(EmbedFieldBuilder::new("Status", "Quarantined").inline())
    } else {
        e
    };
    user_footer(e, u).build()
}

/// The greeting or closing message, sent to the member: the text from the Tickets settings in the
/// `ticket.greeting` or `ticket.closing` entry, or that entry alone when the server wrote a whole
/// message of its own there. `None` when there is neither.
pub(crate) fn notice(
    s: &Server,
    closing: bool,
    text: &str,
    u: &User,
    kind: &str,
) -> Option<(String, Vec<Embed>)> {
    let key = if closing {
        "ticket.closing"
    } else {
        "ticket.greeting"
    };
    let (text, mut embeds) = notice_from(key, s.own(key, u).as_ref(), text, u, kind)?;
    if let Some(e) = embeds.first_mut() {
        *e = stamp(s.dress(e.clone())).build();
    }
    Some((text, embeds))
}

fn notice_from(
    key: &str,
    own: Option<&Value>,
    text: &str,
    u: &User,
    kind: &str,
) -> Option<(String, Vec<Embed>)> {
    let alone = own.is_some_and(|m| brim_logging::botmsg::stands_alone(key, m));
    let text = tags(text, u, kind);
    (alone || !text.is_empty()).then(|| {
        let vars = [("text", text.as_str()), ("type", kind)];
        crate::reply::parts(&brim_logging::botmsg::render(key, own, &vars))
    })
}

/// The greeting in a new panel ticket. A panel's own greeting is always sent: an edited version
/// with no place for it gives way to the default one.
pub(super) fn panel_greeting(
    own: Option<&Value>,
    panel: &str,
    server: &str,
    u: &User,
    kind: &str,
) -> Option<(String, Vec<Embed>)> {
    let key = "ticket.greeting";
    if panel.is_empty() {
        return notice_from(key, own, server, u, kind);
    }
    let own = own.filter(|m| !brim_logging::botmsg::stands_alone(key, m));
    notice_from(key, own, panel, u, kind)
}

/// The DM telling the member their ticket was closed.
pub(crate) fn closed(s: &Server, member: &User, reason: &str, staff: Option<&User>) -> Mail {
    let vars = [("guild.name", s.name.as_str()), ("reason", reason)];
    let mail = s.tpl("ticket.closed", member, &vars).with(stamp);
    match staff {
        Some(staff) => mail.with(|e| author(e, &staff.name, avatar(staff))),
        None => mail,
    }
}

/// Discord's limit of all text in the embeds of one message.
const EMBED_MAX: usize = 6000;

/// The first message in a panel ticket: who opened it, the panel, the form answers, and how
/// staff handle it. The member reads it too, so it says nothing staff-only.
pub(crate) fn panel_intro(
    pfx: &str,
    p: &brim_core::sections::TicketPanel,
    u: &User,
    roles: &[Id<RoleMarker>],
    quarantined: bool,
    answers: &[String],
) -> Embed {
    let how = format!(
        "<@{}> opened a **{}** ticket. Staff will answer here.\nStaff: write in this channel to answer, `{pfx}claim` or **Claim** to take the ticket, and `{pfx}close [reason]` or **Close** to close it.",
        u.id,
        clip(&p.name, 80)
    );
    let title = format!("{TICKET_NEW} New Ticket");
    let mut e = stamp(emb(&title, &how, BLUE));
    let fields: Vec<(String, &str)> = p
        .fields
        .iter()
        .zip(answers)
        .map(|(f, a)| {
            let a = if a.is_empty() { "*No answer*" } else { a };
            (clip(&f.label, 256), a)
        })
        .collect();
    let role_list: String = roles.iter().map(|r| format!("<@&{r}> ")).collect();
    let role_list = match role_list.trim_end() {
        "" => "*None*".to_string(),
        l if l.len() <= 1024 => l.to_string(),
        _ => format!("*{} roles*", roles.len()),
    };
    // Discord refuses a message whose embeds pass 6000 characters, and then the ticket has no
    // Claim or Close buttons: the role list gets short first, then the answers share the rest.
    let len = |s: &str| s.chars().count();
    let fixed = len(&title)
        + len(&how)
        + 2 * len(&u.name)
        + 40
        + fields.iter().map(|(l, _)| len(l)).sum::<usize>()
        + "RolesStatusQuarantined".len();
    let answers_len: usize = fields.iter().map(|(_, a)| len(a).min(1024)).sum();
    let role_list = if fixed + answers_len + len(&role_list) > EMBED_MAX {
        format!("*{} roles*", roles.len())
    } else {
        role_list
    };
    let room = EMBED_MAX.saturating_sub(fixed + len(&role_list));
    let each = if answers_len > room && !fields.is_empty() {
        (room / fields.len()).clamp(1, 1024)
    } else {
        1024
    };
    for (label, a) in fields {
        e = e.field(EmbedFieldBuilder::new(label, clip(a, each)));
    }
    e = e.field(EmbedFieldBuilder::new("Roles", role_list).inline());
    if quarantined {
        e = e.field(EmbedFieldBuilder::new("Status", "Quarantined").inline());
    }
    user_footer(e, u).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five long answers and many roles still fit in one message Discord takes (X6).
    #[test]
    fn a_panel_intro_stays_under_discords_limit() {
        let p: brim_core::sections::TicketPanel = serde_json::from_value(serde_json::json!({
            "id": "a", "name": "Help",
            "fields": (0..5).map(|i| serde_json::json!({"label": format!("Question {i}")})).collect::<Vec<_>>(),
        }))
        .unwrap();
        let u: User = serde_json::from_value(serde_json::json!({
            "id": "5", "username": "member", "discriminator": "0", "avatar": null
        }))
        .unwrap();
        let roles: Vec<Id<RoleMarker>> = (1..=40)
            .map(|r| Id::new(100_000_000_000_000_000 + r))
            .collect();
        let answers = vec!["x".repeat(4000); 5];
        let e = panel_intro("t!", &p, &u, &roles, true, &answers);
        let total = e
            .title
            .iter()
            .chain(e.description.iter())
            .map(|s| s.chars().count())
            .sum::<usize>()
            + e.fields
                .iter()
                .map(|f| f.name.chars().count() + f.value.chars().count())
                .sum::<usize>()
            + e.footer.map_or(0, |f| f.text.chars().count());
        assert!(total <= EMBED_MAX, "{total}");
        assert!(e
            .fields
            .iter()
            .any(|f| f.value.starts_with('*') && f.value.ends_with("roles*")));
    }

    /// A saved copy is used, the server footer is added, and an empty member text sends no
    /// empty description.
    #[test]
    fn ticket_messages_use_the_saved_copy() {
        let u: User = serde_json::from_value(
            json!({"id": "1", "username": "m", "discriminator": "0", "avatar": null}),
        )
        .unwrap();
        let mut s = Server {
            id: Id::new(7),
            name: "S".into(),
            icon: None,
            own: vec![],
        };
        let one = |m: Mail| m.build().1.remove(0);
        let c = one(confirm(&s, &u, Id::new(1)).0);
        assert!(c
            .footer
            .unwrap()
            .text
            .contains(&format!("{DM_PREFIX}confirmation")));
        let e = one(closed(&s, &u, "done", None));
        assert!(e.description.as_deref().unwrap().contains("`S`"));
        assert_eq!(e.footer.unwrap().text, "S | 7");
        let (sent, _) = from_member(&s, &u, "");
        assert!(one(sent).description.is_none());
        s.own = vec![(
            "ticket.closed".into(),
            json!({"embeds": [{"title": "Bye", "description": "{reason}", "footer": {"text": "mine"}}]}),
        )];
        let e = one(closed(&s, &u, "done", None));
        assert_eq!(
            (e.title.as_deref(), e.description.as_deref()),
            (Some("Bye"), Some("done"))
        );
        assert_eq!(e.footer.unwrap().text, "mine");
        s.own[0].1["embeds"][0]["footer"]["text"] = "".into();
        assert_eq!(
            one(closed(&s, &u, "done", None)).footer.unwrap().text,
            "S | 7"
        );
        // The whole message is sent: the text above, and every embed.
        s.own[0].1 = json!({"content": "Hi {member}", "embeds": [{"description": "{reason}"}, {"title": "Rate us"}]});
        let (text, e) = closed(&s, &u, "done", None).build();
        assert_eq!((text.as_str(), e.len()), ("Hi <@1>", 2));
        assert_eq!(e[1].title.as_deref(), Some("Rate us"));
        // Long embeds and what Brim adds: the last embed goes, never the first.
        let long = "x".repeat(2998);
        s.own[0].1 = json!({"embeds": [{"description": long}, {"description": long}]});
        assert_eq!(closed(&s, &u, "done", Some(&u)).build().1.len(), 1);
        s.own[0].1 = json!({"content": "Closed: {reason}", "embeds": []});
        let (text, e) = closed(&s, &u, "done", None).build();
        assert_eq!((text.as_str(), e.len()), ("Closed: done", 0));
    }

    /// A greeting can be all the server's own words: it is sent as written, with who it is for, and
    /// also when the text in the Tickets settings is empty. A panel's own greeting is never lost.
    #[test]
    fn a_greeting_in_the_servers_own_words() {
        let u: User = serde_json::from_value(
            json!({"id": "1", "username": "m", "discriminator": "0", "avatar": null}),
        )
        .unwrap();
        let mut s = Server {
            id: Id::new(7),
            name: "S".into(),
            icon: None,
            own: vec![],
        };
        let said = |s: &Server, text: &str| {
            let n = notice(s, false, text, &u, "Billing");
            n.map(|(t, e)| (t, e[0].description.clone().unwrap_or_default()))
        };
        assert_eq!(said(&s, ""), None);
        assert_eq!(said(&s, "Hi {member}").unwrap().1, "Hi <@1>");
        s.own = vec![(
            "ticket.greeting".into(),
            json!({"content": "{member.username}", "embeds": [{"description": "Hei {member} i {guild.name}, {tk_type}"}]}),
        )];
        let own = ("m".to_string(), "Hei <@1> i S, Billing".to_string());
        assert_eq!(said(&s, ""), Some(own.clone()));
        assert_eq!(said(&s, "Hi {member}"), Some(own));
        let stored = s.own("ticket.greeting", &u);
        let panel = |text: &str| {
            let n = panel_greeting(stored.as_ref(), text, "server", &u, "Billing");
            n.unwrap().1[0].description.clone().unwrap()
        };
        assert_eq!(panel(""), "Hei <@1> i S, Billing");
        assert_eq!(panel("From the panel"), "From the panel");
        // A frame around the text still sends nothing when there is no text.
        s.own[0].1 = json!({"embeds": [{"description": "Hei! {tk_greeting}"}]});
        assert_eq!(said(&s, ""), None);
        assert_eq!(said(&s, "Yo").unwrap().1, "Hei! Yo");
    }
}
