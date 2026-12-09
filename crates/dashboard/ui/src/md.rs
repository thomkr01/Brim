//! Discord markdown as preview HTML.

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A letter or digit: next to one, an underscore mark is part of a word (`snake_case`), not emphasis.
fn word(c: char) -> bool {
    c.is_alphanumeric()
}

/// Where the marks of the editor go while `emph` runs: a mark becomes a number in a placeholder, so
/// a later pass cannot read it as text. `styled` turns the placeholders into `<span class="mk">`.
type Marks = Vec<String>;

fn mark(marks: &mut Option<&mut Marks>, mk: &str) -> String {
    match marks {
        Some(m) => {
            m.push(mk.to_string());
            format!("\u{2}{}\u{3}", m.len() - 1)
        }
        None => String::new(),
    }
}

/// Turns `mk`text`mk` pairs into `<tag>`; a mark that has no partner stays as text. As in Discord, an
/// opening mark is followed by a non-space and a closing one follows a non-space, and an underscore
/// mark does not start or end inside a word. With `marks` the marks stay, inside the tag.
fn pairs(s: &str, mk: &str, tag: &str, mut marks: Option<&mut Marks>) -> String {
    let under = mk.starts_with('_');
    let close_tag = tag.split(' ').next().unwrap_or(tag);
    let (mut out, mut i) = (String::new(), 0);
    while let Some(r) = s[i..].find(mk) {
        let a = i + r;
        let after = &s[a + mk.len()..];
        // A single mark that touches another one of its kind (`__`, `**`) is part of that longer mark.
        let one = mk.len() == 1;
        let same = |c: Option<char>| one && c == mk.chars().next();
        let opens = after.chars().next().is_some_and(|c| !c.is_whitespace())
            && !(under && s[..a].chars().next_back().is_some_and(word))
            && !same(after.chars().next())
            && !same(s[..a].chars().next_back());
        let mut from = 0;
        let mut found = None;
        if opens {
            while let Some(r) = after[from..].find(mk) {
                let b = from + r;
                let ends = after[b + mk.len()..].chars().next();
                if b > 0
                    && after[..b]
                        .chars()
                        .next_back()
                        .is_some_and(|c| !c.is_whitespace())
                    && !(under && ends.is_some_and(word))
                    && !same(ends)
                    && !same(after[..b].chars().next_back())
                {
                    found = Some(b);
                    break;
                }
                from = b + 1;
            }
        }
        match found {
            Some(b) => {
                let (o, c) = (mark(&mut marks, mk), mark(&mut marks, mk));
                out += &format!("{}<{tag}>{o}{}{c}</{close_tag}>", &s[i..a], &after[..b]);
                i = a + mk.len() + b + mk.len();
            }
            None => {
                out += &s[i..a + mk.len()];
                i = a + mk.len();
            }
        }
    }
    out + &s[i..]
}

fn emph(s: &str, mut marks: Option<&mut Marks>) -> String {
    let spoiler = if marks.is_some() {
        "span class=\"spl\""
    } else {
        "span class=\"spoiler\""
    };
    [
        ("**", "b"),
        ("__", "u"),
        ("~~", "s"),
        ("||", spoiler),
        ("*", "i"),
        ("_", "i"),
    ]
    .iter()
    .fold(s.to_string(), |s, (mk, tag)| {
        pairs(&s, mk, tag, marks.as_deref_mut())
    })
}

/// The pairs, code spans and links of one stretch of a line, with their marks kept. `kept` holds the
/// finished HTML of code spans and links (a placeholder stands for each while the pairs are found).
fn inline_part(s: &str, marks: &mut Marks, kept: &mut Vec<String>) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find(['`', '[']) {
        let t = &rest[i..];
        let hit = if let Some(c) = t.strip_prefix('`') {
            c.find('`').filter(|&n| n > 0).map(|n| {
                let (o, e) = (
                    mark(&mut Some(&mut *marks), "`"),
                    mark(&mut Some(&mut *marks), "`"),
                );
                (n + 2, format!("<code>{o}{}{e}</code>", &c[..n]))
            })
        } else {
            t.find("](")
                .and_then(|m| t[m + 2..].find(')').map(|e| (m, &t[m + 2..m + 2 + e])))
                .filter(|(m, u)| !t[1..*m].contains('[') && (u.starts_with("https://") || u.starts_with("http://")))
                .map(|(m, u)| {
                    // Two parts, as a slot: the text that members see, then the link.
                    let (o, mid, e) = (
                        mark(&mut Some(&mut *marks), "["),
                        mark(&mut Some(&mut *marks), "]("),
                        mark(&mut Some(&mut *marks), ")"),
                    );
                    let text = emph(&t[1..m], Some(&mut *marks));
                    (m + 3 + u.len(), format!("<span class=\"lnk\">{o}<span class=\"lt\">{text}</span>{mid}<span class=\"lu\">{u}</span>{e}</span>"))
                })
        };
        out += &rest[..i];
        match hit {
            Some((n, html)) => {
                out += &format!("\u{4}{}\u{4}", kept.len());
                kept.push(html);
                rest = &t[n..];
            }
            None => {
                out += &t[..1];
                rest = &t[1..];
            }
        }
    }
    emph(&(out + rest), Some(marks))
}

/// A text box's text as it is drawn while it is edited: the same pairs as `inline` finds, the line
/// starts (`#`, `-#`, `>`, `-`) and code blocks as `md` finds them, with the marks kept
/// (`<span class="mk">`, which the style collapses unless the caret is in the part). `s` must
/// already be escaped; U+0001 stands for a chip put in by the caller. The text of the result is the
/// text that went in, so the editor can read it back. Like the preview, a pair never spans two lines.
pub fn styled(s: &str) -> String {
    let s: String = s
        .chars()
        .filter(|c| !matches!(c, '\u{2}' | '\u{3}' | '\u{4}'))
        .collect();
    let (mut marks, mut kept) = (Marks::new(), Vec::<String>::new());
    let mut out = String::new();
    let (mut rest, mut line_start) = (s.as_str(), true);
    loop {
        // A pair of triple backticks is a code block; a lone one is text.
        let block = rest
            .find("```")
            .and_then(|a| rest[a + 3..].find("```").map(|n| (a, n)));
        let (text, after) = match block {
            Some((a, _)) => (&rest[..a], true),
            None => (rest, false),
        };
        for (n, line) in text.split('\n').enumerate() {
            if n > 0 {
                out.push('\n');
            }
            // The stretch after a code block continues the line of its closing marks.
            let start = [
                ("# ", "h1"),
                ("## ", "h2"),
                ("### ", "h3"),
                ("-# ", "sub"),
                ("&gt; ", "q"),
                ("- ", "li"),
                ("* ", "li"),
            ]
            .iter()
            .find(|(p, _)| (n > 0 || line_start) && line.starts_with(p));
            match start {
                Some((p, cls)) => {
                    let m = mark(&mut Some(&mut marks), p);
                    out += &format!(
                        "<span class=\"{cls}\">{m}{}</span>",
                        inline_part(&line[p.len()..], &mut marks, &mut kept)
                    );
                }
                None => out += &inline_part(line, &mut marks, &mut kept),
            }
        }
        let Some((a, n)) = block.filter(|_| after) else {
            break;
        };
        // The line breaks next to the marks go into the marks: they are not drawn as empty lines.
        let inner = &rest[a + 3..a + 3 + n];
        let (lead, trail) = (
            inner.starts_with('\n'),
            inner.len() > 1 && inner.ends_with('\n'),
        );
        let code = &inner[lead as usize..inner.len() - trail as usize];
        let o = mark(&mut Some(&mut marks), if lead { "```\n" } else { "```" });
        let c = mark(&mut Some(&mut marks), if trail { "\n```" } else { "```" });
        let (co, cc) = (if lead { "co" } else { "" }, if trail { "cc" } else { "" });
        out += &format!("<span class=\"cb\"><span class=\"{co}\">{o}</span>{code}<span class=\"{cc}\">{c}</span></span>");
        rest = &rest[a + 6 + n..];
        line_start = false;
    }
    for (k, h) in kept.iter().enumerate() {
        out = out.replace(&format!("\u{4}{k}\u{4}"), h);
    }
    // Marks last: a kept part holds placeholders too. Highest number first, so `1` never eats `12`.
    for (k, m) in marks.iter().enumerate().rev() {
        out = out.replace(
            &format!("\u{2}{k}\u{3}"),
            &format!("<span class=\"mk\">{m}</span>"),
        );
    }
    out
}

/// Discord's inline markdown as HTML; `s` must already be escaped.
pub fn inline(s: &str) -> String {
    // U+0001 marks a stashed part: typed by the author it would let a later swap write a link's
    // HTML into an earlier part's attribute (an emoji's `alt`), so it is dropped first.
    let s = s.replace('\u{1}', "");
    // code spans and links are stashed first so the emphasis passes leave their insides (and URLs) alone
    let (mut out, mut kept, mut rest) = (String::new(), Vec::new(), s.as_str());
    while let Some(i) = rest.find(['`', '[', '&', '@', '{']) {
        let t = &rest[i..];
        let hit = if let Some(typed) = t.strip_prefix('@') {
            // A typed @name (an example such as @alex) draws as the mention it stands for; an email's @ does not.
            let word = |c: char| c.is_alphanumeric() || c == '_';
            let before = rest[..i]
                .chars()
                .next_back()
                .or_else(|| out.chars().next_back());
            let name = typed
                .split(|c: char| !(word(c) || c == '.' || c == '-'))
                .next()
                .unwrap_or("")
                .trim_end_matches(['.', '-']);
            (!name.is_empty() && !before.is_some_and(word)).then(|| {
                (
                    name.len() + 1,
                    format!("<span class=\"mention\">@{name}</span>"),
                )
            })
        } else if t.starts_with('{') {
            // A Brim emoji tag is kept whole: its underscores (`congrats_1}{e:congrats_2`) are not emphasis.
            t.find('}')
                .filter(|&n| {
                    t.starts_with("{e:")
                        && t[3..n]
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                })
                .map(|n| (n + 1, t[..=n].to_string()))
        } else if t.starts_with('&') {
            t.strip_prefix("&lt;").and_then(|r| {
                r.find("&gt;")
                    .filter(|&e| e < 80)
                    .and_then(|e| token(&r[..e]).map(|h| (e + 8, h)))
            })
        } else if let Some(c) = t.strip_prefix('`') {
            c.find('`')
                .filter(|&n| n > 0)
                .map(|n| (n + 2, format!("<code>{}</code>", &c[..n])))
        } else {
            t.find("](")
                .and_then(|m| t[m + 2..].find(')').map(|e| (m, &t[m + 2..m + 2 + e])))
                .filter(|(_, u)| u.starts_with("https://") || u.starts_with("http://"))
                .map(|(m, u)| {
                    // Encoded, so `md`'s icon pass cannot put markup inside the attribute.
                    let href = u.replace('{', "%7B").replace('}', "%7D");
                    (
                        m + 3 + u.len(),
                        format!(
                            "<a href=\"{href}\" target=\"_blank\" rel=\"noopener\">{}</a>",
                            emph(&t[1..m], None)
                        ),
                    )
                })
        };
        out += &rest[..i];
        match hit {
            Some((n, html)) => {
                out += &format!("\u{1}{}\u{1}", kept.len());
                kept.push(html);
                rest = &t[n..];
            }
            None => {
                out += &t[..1];
                rest = &t[1..];
            }
        }
    }
    let mut out = emph(&(out + rest), None);
    for (k, h) in kept.iter().enumerate() {
        out = out.replace(&format!("\u{1}{k}\u{1}"), h);
    }
    out
}

/// The markdown Discord renders in embed descriptions and field values, as escaped preview HTML.
pub fn md(s: &str) -> String {
    // shortcut: also fills a tag inside a code span; split by part if a server needs that.
    crate::icons::fill_tags(&md_only(s))
}

fn md_only(s: &str) -> String {
    let e = esc(s);
    let parts: Vec<&str> = e.split("```").collect();
    parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            if i % 2 == 1 && i + 1 < parts.len() {
                // a first line without spaces is the language tag
                let body = part
                    .split_once('\n')
                    .filter(|(l, _)| !l.contains(' '))
                    .map_or(*part, |(_, b)| b);
                return format!("<pre>{}</pre>", body.trim_end_matches('\n'));
            }
            let part = if i % 2 == 1 {
                format!("```{part}")
            } else {
                part.strip_prefix('\n')
                    .filter(|_| i > 0)
                    .unwrap_or(part)
                    .to_string()
            };
            if part.is_empty() {
                return part;
            }
            part.split('\n')
                .map(|l| {
                    let (cls, l) = [
                        ("# ", "h1"),
                        ("## ", "h2"),
                        ("### ", "h3"),
                        ("-# ", "sub"),
                        ("&gt; ", "q"),
                        ("- ", "li"),
                        ("* ", "li"),
                    ]
                    .iter()
                    .find_map(|(p, c)| l.strip_prefix(p).map(|r| (*c, r)))
                    .unwrap_or(("", l));
                    format!(
                        "<div class=\"{cls}\">{}</div>",
                        if l.is_empty() {
                            "<br>".into()
                        } else {
                            inline(l)
                        }
                    )
                })
                .collect::<String>()
        })
        .collect()
}

#[cfg(target_arch = "wasm32")]
fn now_secs() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

#[cfg(not(target_arch = "wasm32"))]
fn now_secs() -> i64 {
    0
}

/// Discord's `<@id>`, `<#id>`, `<@&id>`, `<:emoji:id>` and `<t:unix:style>` (inside, still escaped) as HTML.
fn token(t: &str) -> Option<String> {
    let id = |s: &str| s.parse::<u64>().ok().map(|n| n.to_string());
    let pill = |text: String| Some(format!("<span class=\"mention\">{}</span>", esc(&text)));
    if let Some(r) = t.strip_prefix("@&amp;") {
        let r = id(r)?;
        return pill(format!(
            "@{}",
            crate::discord::name("roles", &r)
                .unwrap_or(r.clone())
                .trim_start_matches('@')
        ));
    }
    if let Some(r) = t.strip_prefix('@') {
        let r = id(r.trim_start_matches('!'))?;
        return pill(format!(
            "@{}",
            crate::discord::name("users", &r).unwrap_or(r.clone())
        ));
    }
    if let Some(r) = t.strip_prefix('#') {
        let r = id(r)?;
        return pill(format!(
            "#{}",
            crate::discord::name("channels", &r).unwrap_or(r.clone())
        ));
    }
    if let Some(r) = t.strip_prefix("t:") {
        let (n, style) = r.split_once(':').unwrap_or((r, "f"));
        // `<t:+3600:R>` counts from sending; the preview counts from now.
        let secs = match n.strip_prefix('+') {
            Some(after) => now_secs().checked_add(after.parse::<i64>().ok()?)?,
            None => n.parse().ok()?,
        };
        return Some(format!(
            "<span class=\"ts\">{}</span>",
            crate::discord::time(secs, style)
        ));
    }
    let (name, eid) = t
        .strip_prefix("a:")
        .unwrap_or(t)
        .strip_prefix(':')?
        .split_once(':')?;
    let eid = id(eid)?;
    Some(format!(
        "<img class=\"emo\" alt=\":{name}:\" src=\"https://cdn.discordapp.com/emojis/{eid}.webp\">"
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_typed_marker_cannot_move_a_link_into_an_attribute() {
        let h = super::inline(&super::esc(
            "<:\u{1}1\u{1}:42> [y](https://a src=x onerror=alert`1` b)",
        ));
        assert!(!h.contains('\u{1}'));
        assert!(!h.contains("alt=\":<a"), "{h}");
        // The emoji's alt attribute holds no quote, so nothing after it becomes an attribute.
        let alt = h
            .split("alt=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap_or("");
        assert!(!alt.contains('<'), "{h}");
    }

    use super::*;

    /// The CONGRATS word is eight tags in a row; their underscores are not emphasis marks.
    #[test]
    fn emoji_tags_with_underscores_are_not_emphasis() {
        let word: String = (1..=8).map(|i| format!("{{e:congrats_{i}}}")).collect();
        let h = md(&word);
        assert!(!h.contains("<em>") && !h.contains("{e:"), "{h}");
        assert_eq!(h.matches("class=\"i emo\"").count(), 8, "{h}");
    }

    /// The text of drawn HTML: tags removed.
    fn text_of(h: &str) -> String {
        let (mut out, mut tag) = (String::new(), false);
        for c in h.chars() {
            match c {
                '<' => tag = true,
                '>' => tag = false,
                _ if !tag => out.push(c),
                _ => {}
            }
        }
        out
    }

    #[test]
    fn underscores_inside_a_word_are_not_emphasis() {
        assert_eq!(
            inline("snake_case_name and _it_"),
            "snake_case_name and <i>it</i>"
        );
        assert_eq!(inline("__init__ a__b__c"), "<u>init</u> a__b__c");
        assert_eq!(inline("a*b*c"), "a<i>b</i>c");
    }

    #[test]
    fn a_mark_next_to_a_space_is_text() {
        assert_eq!(inline("** x ** and * y *"), "** x ** and * y *");
        assert_eq!(inline("**x** **"), "<b>x</b> **");
    }

    #[test]
    fn the_editor_draws_marks_and_keeps_the_text() {
        for t in [
            "a **bold** b",
            "**a *b* c**",
            "x_y_z _it_ ~~s~~ ||p||",
            "`**code**` and [a **b**](https://e.com/x_y_z)",
            "**open and `code",
            "&lt;script&gt; **&amp;**",
            "**\u{1}0\u{1}**",
            "# one\n## two\n&gt; q\n- l\n-# s\n```\nblock **x**\n```\nend ``` lone",
            "```",
            "a ``` b ``` c ``` d",
        ] {
            assert_eq!(text_of(&styled(t)), t, "{t}");
        }
        let h = styled("a **bold** b");
        assert_eq!(
            h,
            "a <b><span class=\"mk\">**</span>bold<span class=\"mk\">**</span></b> b"
        );
        // Inside a code span nothing is drawn further.
        assert!(!styled("`**x**`").contains("<b>"));
        // Line starts and code blocks are drawn; a code block is not drawn further.
        assert!(styled("## t").starts_with("<span class=\"h2\">"));
        assert!(styled("x\n&gt; q").contains("<span class=\"q\">"));
        assert!(
            styled("```\n**x**\n```").contains("<span class=\"cb\">")
                && !styled("```\n**x**\n```").contains("<b>")
        );
        assert!(!styled("a ## b").contains("class=\"h2\""));
        // A typed placeholder character cannot forge a mark.
        assert!(!styled("\u{2}0\u{3}").contains("mk"));
    }

    #[test]
    fn md_renders_discord_markdown() {
        assert_eq!(
            inline("**b** *i* __u__ ~~s~~ ||x||"),
            "<b>b</b> <i>i</i> <u>u</u> <s>s</s> <span class=\"spoiler\">x</span>"
        );
        assert_eq!(inline("`**a**` [x_y](https://e.com/a_b_c)"), "<code>**a**</code> <a href=\"https://e.com/a_b_c\" target=\"_blank\" rel=\"noopener\">x_y</a>");
        assert_eq!(
            inline("[x](javascript:alert(1))"),
            "[x](javascript:alert(1))"
        );
        assert_eq!(
            md("<b>\n> q"),
            "<div class=\"\">&lt;b&gt;</div><div class=\"q\">q</div>"
        );
        assert_eq!(md("```rs\nlet *a*;\n```"), "<pre>let *a*;</pre>");
        assert_eq!(md("## H"), "<div class=\"h2\">H</div>");
        // mentions and emojis keep their underscores away from the italic pass
        assert_eq!(inline(&esc("<@1001> <#2001> <@&9> <:right_sort:42> _a_ <x> a & b")),
            "<span class=\"mention\">@1001</span> <span class=\"mention\">#2001</span> <span class=\"mention\">@9</span> <img class=\"emo\" alt=\":right_sort:\" src=\"https://cdn.discordapp.com/emojis/42.webp\"> <i>a</i> &lt;x&gt; a &amp; b");
    }

    #[test]
    fn a_typed_at_name_is_a_mention_but_an_email_is_not() {
        let m = |n: &str| format!("<span class=\"mention\">@{n}</span>");
        assert_eq!(
            inline("Needs @Members."),
            format!("Needs {}.", m("Members"))
        );
        assert_eq!(
            inline("@alex, @sam"),
            format!("{}, {}", m("alex"), m("sam"))
        );
        assert_eq!(inline("a@b.com"), "a@b.com");
        assert_eq!(inline("@"), "@");
    }
}
