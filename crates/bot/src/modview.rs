//! Read-only helpers of the `modcmds` commands: case and note listings and nickname cleanup.
use anyhow::Result;

use brim_core::cases::KINDS;
use brim_core::notes::{ai_label, NoteAction, NoteLog};
use brim_logging::{
    embed::{self, Log, BLUE, GREEN, ORANGE, RED},
    LogKind,
};
use twilight_model::channel::message::Embed;

use crate::app::App;

const PER_PAGE: usize = 10;
/// The most characters of a reason in a case list.
const LISTED_REASON: usize = 90;

/// The private mod-log entry for a note change (command or dashboard).
pub(crate) fn note_log(n: &NoteLog) -> Log {
    let (title, color) = match n.action {
        NoteAction::Add => ("Note Added", GREEN),
        NoteAction::Modify => ("Note Modified", ORANGE),
        NoteAction::Remove => ("Note Removed", RED),
        NoteAction::Sweep => ("Notes Swept", RED),
    };
    let mut log = Log::new(title, color);
    // The values an edited version of the entry uses; empty ones drop their line.
    let (mut id, mut member, mut author, mut written_by) =
        (String::new(), String::new(), String::new(), String::new());
    let (mut scope, mut count, mut changes, mut content) =
        (String::new(), String::new(), String::new(), String::new());
    if let Some(i) = &n.id {
        id = format!("`{i}`");
        log = log.line("Note", &id);
    }
    if let Some(u) = n.user {
        member = embed::user(u);
        log = log.line("Member", &member);
    }
    if let Some(a) = n.author {
        author = embed::user(a);
        log = log.line("Written By", &author);
    }
    let moderator = embed::user(n.by);
    log = log.line("Moderator", &moderator);
    if let Some(ai) = &n.ai {
        written_by = ai_label(ai);
        log = log.line("Written By", &written_by);
    }
    if n.action == NoteAction::Sweep && n.user.is_none() && n.author.is_none() {
        scope = "Whole server".into();
        log = log.line("Scope", &scope);
    }
    if let Some(c) = n.count {
        count = c.to_string();
        log = log.line("Notes Removed", &count);
    }
    match (&n.old, &n.text) {
        (Some(old), new) => {
            changes = Log::new("", 0)
                .section("Changes")
                .diff(Some(old), new.as_deref())
                .lines_text();
            log = log.text(&changes);
        }
        (None, Some(t)) => {
            content = embed::clip(t, 1000);
            log = log.line("Content", &content);
        }
        _ => {}
    }
    log.var("id", &id)
        .var("member", &member)
        .var("author", &author)
        .var("moderator", &moderator)
        .var("written_by", &written_by)
        .var("scope", &scope)
        .var("count", &count)
        .var("changes", &changes)
        .var("content", &content)
}

/// Sends [`note_log`] to the mod log.
pub(crate) async fn send_note_log(app: &App, gid: u64, n: &NoteLog) -> Result<()> {
    crate::events::send_job_log(app, gid, LogKind::ModCommand, note_log(n)).await
}

/// A case type: its name from [`KINDS`], singular or plural, or a short code (b, ub, k, to, wa,
/// q, uq).
pub(crate) fn case_kind(t: Option<&str>) -> Result<Option<String>, String> {
    let Some(t) = t else { return Ok(None) };
    let kind = match t.to_lowercase().trim_end_matches('s') {
        "b" => "ban",
        "ub" => "unban",
        "k" => "kick",
        "t" | "to" | "mute" => "timeout",
        "wa" => "warn",
        "q" => "quarantine",
        "uq" => "unquarantine",
        k => KINDS
            .into_iter()
            .find(|n| *n == k)
            .ok_or_else(|| format!("Unknown case type `{t}`: use {}", KINDS.join(", ")))?,
    };
    Ok(Some(kind.into()))
}

/// Fancy Unicode folded to plain letters (𝓽𝓲𝓶𝓶𝔂 -> timmy), then leading symbols trimmed.
pub(crate) fn sanitized(name: &str) -> String {
    let cured = if name.is_ascii() {
        name.to_string()
    } else {
        // Symbols would cure to lookalike letters (⚡ -> s), so only letters and digits go in.
        let letters: String = name
            .chars()
            .filter(|c| c.is_ascii() || c.is_alphanumeric())
            .collect();
        brim_automod::filters::cure(&letters)
    };
    let ascii: String = cured
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .collect();
    // Curing can turn one character into several (㎏ -> kg); Discord takes 32 at most.
    let s: String = ascii
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .take(32)
        .collect();
    let s = s.trim_end();
    if s.is_empty() {
        "Moderated Nickname".into()
    } else {
        s.into()
    }
}

/// Auto-dehoist: only the leading symbols go, so non-Latin names stay; None when the name already
/// starts with a letter or digit. The result always does, which keeps a rename from looping.
pub(crate) fn dehoisted(name: &str) -> Option<String> {
    if name.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    let rest = name.trim_start_matches(|c: char| !c.is_alphanumeric());
    let s: String = rest.chars().take(32).collect();
    let s = s.trim_end();
    Some(
        if s.is_empty() {
            "Moderated Nickname"
        } else {
            s
        }
        .into(),
    )
}

type CaseRow = (i32, String, i64, i64, Option<String>, bool, i64);

fn fmt_case((no, kind, user, moderator, reason, active, at): &CaseRow, max: usize) -> String {
    let user = match brim_core::cases::target(kind, *user, *moderator) {
        Some(u) => format!("<@{u}>"),
        None => "`None`".into(),
    };
    format!(
        "`#{no}` {kind}{} {user} by <@{moderator}> <t:{at}:R>: {}",
        if *active { "" } else { " (inactive)" },
        brim_logging::embed::clip(reason.as_deref().unwrap_or("no reason"), max)
    )
}

/// One case by number, or the 10 latest (optionally of one user, by one moderator, of one kind);
/// `page` skips that many pages of 10.
pub(crate) async fn view_cases(
    app: &App,
    g: i64,
    case: Option<i32>,
    user: Option<u64>,
    by: Option<u64>,
    kind: Option<String>,
    page: usize,
) -> Result<String> {
    let rows: Vec<CaseRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT case_no, kind, user_id, mod_id, reason, active, EXTRACT(EPOCH FROM created_at)::bigint
         FROM cases WHERE guild_id=$1 AND ($2::int IS NULL OR case_no=$2) AND ($3::bigint IS NULL OR (user_id=$3 AND {}))
         AND ($4::bigint IS NULL OR mod_id=$4) AND ($5::text IS NULL OR kind=$5)
         ORDER BY case_no DESC LIMIT 10 OFFSET $6",
        brim_core::cases::HAS_TARGET
    )))
    .bind(g)
    .bind(case)
    .bind(user.map(|u| u as i64))
    .bind(by.map(|u| u as i64))
    .bind(kind)
    .bind((page * PER_PAGE) as i64)
    .fetch_all(&app.pool)
    .await?;
    Ok(if rows.is_empty() {
        let gid = twilight_model::id::Id::new(g as u64);
        crate::reply::say_line(app, gid, "reply.case.none_found", &[]).await
    } else {
        // Ten lines must fit one message. `cases N` shows the whole reason.
        let max = case.map_or(LISTED_REASON, |_| usize::MAX);
        let lines: Vec<String> = rows.iter().map(|r| fmt_case(r, max)).collect();
        lines.join("\n")
    })
}

/// One member's cases, a page at a time, with the page count (`t!cases NAME`).
pub(crate) async fn cases_page(
    app: &App,
    g: i64,
    user: u64,
    page: usize,
) -> Result<(Embed, usize)> {
    let (n,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM cases WHERE guild_id=$1 AND user_id=$2 AND {}",
        brim_core::cases::HAS_TARGET
    )))
    .bind(g)
    .bind(user as i64)
    .fetch_one(&app.pool)
    .await?;
    let pages = (n as usize).div_ceil(PER_PAGE).max(1);
    let page = page.min(pages - 1);
    let text = view_cases(app, g, None, Some(user), None, None, page).await?;
    let e = Log::new("Cases:", BLUE)
        .text(&text)
        .footer(&format!("Page: {}/{pages}", page + 1))
        .build();
    Ok((e, pages))
}

/// A single note as text; `note_embed` turns the same text into a card.
pub(crate) fn note_text(id: &str, user: u64, by: u64, ai: Option<&str>, text: &str) -> String {
    let by = match ai {
        Some(ai) => format!("<@{by}> ({})", ai_label(ai)),
        None => format!("<@{by}>"),
    };
    format!(
        "Note: {id} {}\nMember: <@{user}>\nModerator: {by}\nContent: {text}",
        brim_logging::emoji::YES
    )
}

pub(crate) fn note_embed(text: &str) -> Embed {
    let mut lines = text.lines();
    let mut e = Log::new(lines.next().unwrap_or("Note"), BLUE);
    let rest = lines.collect::<Vec<_>>().join("\n");
    // Content comes last and may span lines, so split on the labels only up to there.
    let (head, content) = rest.split_once("\nContent: ").unwrap_or((&rest, ""));
    for l in head.lines() {
        if let Some((k, v)) = l.split_once(": ") {
            e = e.field(k, v);
        }
    }
    e.field("Content", content).build()
}

/// One note as `note_text`, or the notes as the "Mod Notes (N):" list, newest first.
pub(crate) async fn view_notes(
    app: &App,
    g: i64,
    user: Option<u64>,
    id: Option<String>,
    by: Option<u64>,
) -> Result<String> {
    let rows: Vec<(String, i64, i64, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT short_id, user_id, author_id, text, EXTRACT(EPOCH FROM created_at)::bigint, ai_client FROM notes
         WHERE guild_id=$1 AND ($2::bigint IS NULL OR user_id=$2) AND ($3::text IS NULL OR short_id=$3)
         AND ($4::bigint IS NULL OR author_id=$4) ORDER BY id DESC LIMIT 10",
    )
    .bind(g)
    .bind(user.map(|u| u as i64))
    .bind(id.as_deref())
    .bind(by.map(|u| u as i64))
    .fetch_all(&app.pool)
    .await?;
    Ok(match (rows.as_slice(), id) {
        ([], _) => {
            let gid = twilight_model::id::Id::new(g as u64);
            crate::reply::say_line(app, gid, "reply.note.none_found", &[]).await
        }
        ([(id, about, by, text, _, ai)], Some(_)) => {
            note_text(id, *about as u64, *by as u64, ai.as_deref(), text)
        }
        _ => format!(
            "{}Mod Notes ({}):\n{}",
            by.map_or(String::new(), |m| format!("<@{m}> ")),
            rows.len(),
            rows.iter()
                .map(|(id, about, _, _, at, _)| format!("`{id}` <@{about}> <t:{at}:R>"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_kind_takes_every_case_type_and_the_short_codes() {
        for k in KINDS {
            assert_eq!(case_kind(Some(k)), Ok(Some(k.to_string())));
            assert_eq!(case_kind(Some(&format!("{k}s"))), Ok(Some(k.to_string())));
        }
        assert_eq!(case_kind(Some("UB")), Ok(Some("unban".into())));
        assert_eq!(case_kind(Some("mutes")), Ok(Some("timeout".into())));
        let e = case_kind(Some("x")).unwrap_err();
        assert!(KINDS.iter().all(|k| e.contains(k)), "{e}");
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitized("!!!Bob"), "Bob");
        assert_eq!(sanitized("  .1ｂｏｂ the Builder"), "1bob the builder");
        assert_eq!(sanitized("𝓽𝓲𝓶𝓶𝔂"), "timmy");
        assert_eq!(sanitized("Ann-Marie 2"), "Ann-Marie 2");
        assert_eq!(sanitized("⚡⚡"), "Moderated Nickname");
        assert_eq!(sanitized(&"ⅷ".repeat(32)).len(), 32);
    }

    #[test]
    fn dehoists_leading_symbols_only() {
        let d = |n: &str| dehoisted(n);
        assert_eq!(d("!!Bob").as_deref(), Some("Bob"));
        assert_eq!(d("★ Bob").as_deref(), Some("Bob"));
        assert_eq!(d("🔥🔥 fire").as_deref(), Some("fire"));
        assert_eq!(d("\u{200B}\u{2060}Bob").as_deref(), Some("Bob"));
        assert_eq!(d("\u{200F}\u{202E}محمد").as_deref(), Some("محمد"));
        assert_eq!(d("!!!").as_deref(), Some("Moderated Nickname"));
        assert_eq!(d("\u{200B}").as_deref(), Some("Moderated Nickname"));
        assert_eq!(d("").as_deref(), Some("Moderated Nickname"));
        assert_eq!(d("日本"), None);
        assert_eq!(d("Bob!"), None);
        assert_eq!(d("2fast"), None);
        // 33 three-byte chars after the symbol: cut at 32 chars, not bytes.
        let long = format!("!{}", "日".repeat(33));
        assert_eq!(d(&long), Some("日".repeat(32)));
        // A space at the cut is trimmed.
        let spaced = format!("!{} x", "a".repeat(31));
        assert_eq!(d(&spaced), Some("a".repeat(31)));
    }

    #[test]
    fn dehoisting_twice_changes_nothing() {
        for n in [
            "!!Bob",
            "★ Bob",
            "🔥",
            "\u{200B}Bob",
            "\u{200F}x",
            "!!!",
            "",
            " . a ",
            "!日本語",
            "(((Bob)))",
            "-_-",
            "!aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa b",
        ] {
            let once = dehoisted(n).unwrap_or_else(|| n.into());
            assert_eq!(dehoisted(&once), None, "{n:?} -> {once:?}");
        }
    }

    #[test]
    fn note_card_round_trips() {
        let e = note_embed(&note_text("q413p9", 7, 8, None, "rude\nin vc"));
        assert_eq!(e.title.as_deref(), Some("Note: q413p9 ✅"));
        let f: Vec<_> = e
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(
            f,
            [
                ("Member", "<@7>"),
                ("Moderator", "<@8>"),
                ("Content", "rude\nin vc")
            ]
        );
    }

    #[test]
    fn case_line() {
        let row = (3, "warn".to_string(), 9, 8, None, false, 100);
        assert_eq!(
            fmt_case(&row, LISTED_REASON),
            "`#3` warn (inactive) <@9> by <@8> <t:100:R>: no reason"
        );
    }
}
