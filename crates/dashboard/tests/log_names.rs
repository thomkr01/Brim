//! A log or notice text names a person by the mention and the ID, `<@id> (id)`, built by
//! `brim_core::people::person`. A name in front of a mention shows the person twice, and a
//! hand-written mention leaves the ID out. This test fails on both.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Goes past the item under a `#[cfg(test)]` that stands `depth` spaces in. rustfmt puts the end of
/// an item at the depth of its start: the first line there that ends with `}`, `;` or `,`.
fn skip_item<'a>(lines: &mut impl Iterator<Item = (usize, &'a str)>, depth: usize) {
    for (_, l) in lines {
        let code = l.trim_start();
        let more = code.is_empty() || code.starts_with("//") || code.starts_with("#[");
        if !more && l.len() - code.len() == depth && code.ends_with(['}', ';', ',']) {
            return;
        }
    }
}

/// Source files with their non-test lines: each item under a `#[cfg(test)]` is left out, code after
/// it is read, and a file of tests is skipped.
fn lines() -> Vec<(String, usize, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in std::fs::read_dir(&crates).unwrap().flatten() {
        let src = c.path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    assert!(!files.is_empty());
    let mut out = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        if name == "tests.rs" || name.ends_with("_tests.rs") || name == "test_support.rs" {
            continue;
        }
        let rel = f
            .strip_prefix(&crates)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&f).unwrap();
        let mut all = text.lines().enumerate();
        while let Some((n, line)) = all.next() {
            let code = line.trim_start();
            if code.starts_with("#[cfg(test)]") {
                skip_item(&mut all, line.len() - code.len());
            } else if !code.starts_with("//") {
                out.push((rel.clone(), n + 1, line.to_string()));
            }
        }
    }
    out
}

#[test]
fn no_text_puts_a_name_in_front_of_a_mention() {
    let found: Vec<String> = lines()
        .into_iter()
        // A label such as "**UPDATE 3** (<@id>):" is not a name.
        .filter(|(_, _, l)| l.contains("(<@{") && !l.contains("**UPDATE"))
        .map(|(f, n, _)| format!("{f}:{n}"))
        .collect();
    assert!(found.is_empty(), "name in front of a mention: {found:?}");
}

/// Hand-written person mentions (`<@{..}>`) per file. Each is a reply or a button answer shown to
/// the person who pressed, a text a member's own message template fills in, a list of members, or
/// a field that already writes the ID next to the mention. A log, owner DM, alert or notice names a
/// person through `people::person`; a new hand-written mention fails here until the author
/// either uses `people::person` or adds the place to this list on purpose.
const HAND_WRITTEN: &[(&str, usize)] = &[
    ("antinuke/src/security.rs", 1),
    ("automod/src/lockdown.rs", 1),
    ("bot/src/antinuke/report.rs", 2),
    ("bot/src/antinuke/revert.rs", 1),
    ("bot/src/automod.rs", 1),
    ("bot/src/channel_push.rs", 1),
    ("bot/src/commands.rs", 10),
    ("bot/src/confirm.rs", 3),
    ("bot/src/exempt_roles.rs", 1),
    ("bot/src/forms.rs", 3),
    ("bot/src/general.rs", 2),
    ("bot/src/giveaways.rs", 10),
    ("bot/src/greetings.rs", 2),
    ("bot/src/invite_cmds.rs", 2),
    ("bot/src/lockdown.rs", 3),
    ("bot/src/modcmds.rs", 23),
    ("bot/src/modview.rs", 7),
    ("bot/src/msgmenu.rs", 2),
    ("bot/src/owner.rs", 1),
    ("bot/src/permit_sync.rs", 2),
    ("bot/src/previews.rs", 1),
    ("bot/src/protected.rs", 1),
    ("bot/src/purge.rs", 1),
    ("bot/src/raiders/review.rs", 6),
    ("bot/src/reply.rs", 10),
    ("bot/src/reports.rs", 4),
    ("bot/src/revert_rows.rs", 1),
    ("bot/src/settings/mod.rs", 1),
    ("bot/src/temp_voice_panel.rs", 2),
    ("bot/src/tickets/commands.rs", 3),
    ("bot/src/tickets/dm.rs", 1),
    ("bot/src/tickets/mod.rs", 1),
    ("bot/src/tickets/msgs.rs", 2),
    ("bot/src/tickets/panel.rs", 1),
    ("bot/src/tickets/workflow.rs", 6),
    ("bot/src/undo.rs", 2),
    ("bot/src/users_only.rs", 4),
    ("bot/src/verify.rs", 2),
    ("core/src/msgsend.rs", 2),
    ("dashboard/src/api.rs", 3),
    ("dashboard/src/discord_edit.rs", 2),
    ("dashboard/src/mcp.rs", 2),
    ("dashboard/src/msghooks.rs", 1),
    ("dashboard/src/ops.rs", 6),
    ("dashboard/src/overview.rs", 1),
    ("dashboard/src/raiders/appeal.rs", 2),
    ("dashboard/src/raiders/mod.rs", 3),
    ("dashboard/src/secure.rs", 1),
    ("dashboard/src/store.rs", 1),
    ("logging/src/botmsg.rs", 5),
    ("logging/src/embed.rs", 1),
];

#[test]
fn person_mentions_come_from_the_shared_part() {
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for (f, _, l) in lines() {
        // The shared part itself builds the form.
        if f == "core/src/people.rs" {
            continue;
        }
        let mut rest = l.as_str();
        while let Some(i) = rest.find("<@{") {
            counts.entry(f.clone()).and_modify(|c| *c += 1).or_insert(1);
            rest = &rest[i + 3..];
        }
    }
    let want: std::collections::BTreeMap<String, usize> = HAND_WRITTEN
        .iter()
        .map(|(f, n)| (f.to_string(), *n))
        .collect();
    assert_eq!(counts, want, "hand-written person mentions per file");
}
