//! Message detectors feeding `MsgFacts`. Pure and config-free: callers pass the lists.

/// Combining marks per visible char above this ratio count as zalgo.
const ZALGO_RATIO: f64 = 0.3;

pub fn is_zalgo(s: &str) -> bool {
    let marks = s.chars().filter(|c| matches!(*c as u32, 0x300..=0x36F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)).count();
    let base = s.chars().count() - marks;
    marks >= 3 && marks as f64 > base.max(1) as f64 * ZALGO_RATIO
}

/// (uppercase, lowercase) letter counts, for the separate case weights.
pub fn case_counts(s: &str) -> (usize, usize) {
    s.chars().fold((0, 0), |(u, l), c| {
        (u + c.is_uppercase() as usize, l + c.is_lowercase() as usize)
    })
}

/// Every http(s) URL in the text, wherever it starts: masked links `[x](https://..)`, spoilers and
/// bold text all hide a URL inside a word.
pub fn urls(s: &str) -> Vec<&str> {
    let lower = s.to_ascii_lowercase();
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = lower[at..].find("http").map(|i| at + i) {
        let rest = &lower[i..];
        if !(rest.starts_with("https://") || rest.starts_with("http://")) {
            at = i + 4;
            continue;
        }
        let len = s[i..]
            .find(|c: char| c.is_whitespace() || "<>()[]|*~`\"'".contains(c))
            .unwrap_or(s.len() - i);
        out.push(&s[i..i + len]);
        at = i + len;
    }
    out
}

/// Zero-width and other format characters (Unicode Cf) that split a word without showing.
fn invisible(c: char) -> bool {
    matches!(c as u32, 0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0
        | 0xE0000..=0xE007F)
}

pub fn strip_invisible(s: &str) -> String {
    s.chars().filter(|c| !invisible(*c)).collect()
}

/// Lookalikes folded (`ⓕ`, `ｆ`, Cyrillic `а`, math letters) and invisible characters dropped.
pub fn cure(s: &str) -> String {
    let s = strip_invisible(s);
    decancer::cure!(&s).map_or(s.to_lowercase(), |c| c.to_string())
}

/// Spaced-out letters joined: `f u c k` and `f.u.c.k` become `fuck`; other words stay.
fn join_spaced(s: &str) -> String {
    let mut out: Vec<String> = vec![];
    let mut run = String::new();
    for t in s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        if t.chars().count() == 1 {
            run.push_str(t);
            continue;
        }
        out.push(std::mem::take(&mut run));
        out.push(t.to_string());
    }
    out.push(run);
    out.retain(|w| !w.is_empty());
    out.join(" ")
}

/// Runs of 3+ equal letters cut to `keep`: `fuuuck` -> `fuck` (1) or `fuuck` (2).
fn squeeze(s: &str, keep: usize) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let mut n = 1;
        while chars.next_if_eq(&c).is_some() {
            n += 1;
        }
        out.extend(std::iter::repeat_n(c, if n >= 3 { keep } else { n }));
    }
    out
}

/// What the word filter reads: the text as written plus the cured, joined and squeezed forms, one
/// per line. Words are counted once however many forms they hit.
pub fn word_forms(s: &str) -> String {
    let cured = cure(s);
    let joined = join_spaced(&cured);
    [
        s.to_string(),
        squeeze(&joined, 1),
        squeeze(&joined, 2),
        joined,
        cured,
    ]
    .join("\n")
}

/// The one host normaliser of every link check: lowercased, without `www.` and trailing dots
/// (a browser opens `evil.com.` as `evil.com`).
pub fn norm_host(host: &str) -> String {
    host.to_lowercase()
        .trim_start_matches("www.")
        .trim_end_matches('.')
        .to_string()
}

/// The host of one URL as a browser opens it: percent codes, full-width letters and `\` are read
/// the way the URL standard reads them, and punctuation that ends a sentence (`evil.com,`) is not
/// part of the link. None without a dot (no web host).
pub fn host_of(url: &str) -> Option<String> {
    let url = url.trim_end_matches(|c: char| ".,;:!?".contains(c));
    // Most links are plain: letters, digits, dots and dashes up to the path. Read those directly;
    // only an odd host goes through the full URL parser.
    if let Some((_, rest)) = url.split_once("://") {
        let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
        if !auth.is_empty()
            && auth
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            let host = norm_host(auth);
            return host.contains('.').then_some(host);
        }
    }
    let host = match reqwest::Url::parse(url) {
        Ok(u) => u.host_str()?.to_string(),
        // Not a valid URL for a browser either; read it by hand so a broken link still counts.
        Err(_) => url
            .split_once("://")?
            .1
            .split(['/', '\\', '?', '#'])
            .next()?
            .rsplit('@')
            .next()?
            .split(':')
            .next()?
            .to_string(),
    };
    let host = norm_host(&host);
    host.contains('.').then_some(host)
}

/// Hosts of every http(s) URL in the text, through [`host_of`].
pub fn hosts(s: &str) -> Vec<String> {
    urls(s).into_iter().filter_map(host_of).collect()
}

/// True when `host` is `domain` or a subdomain of it.
fn on_domain(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|p| p.ends_with('.'))
}

pub fn any_on_domains(hosts: &[String], domains: &[String]) -> bool {
    hosts
        .iter()
        .any(|h| domains.iter().any(|d| on_domain(h, &d.to_lowercase())))
}

pub const SHORTENERS: &[&str] = &[
    "bit.ly",
    "tinyurl.com",
    "t.co",
    "goo.gl",
    "is.gd",
    "cutt.ly",
    "rb.gy",
    "shorturl.at",
    "ow.ly",
    "t.ly",
    "s.id",
    "rebrand.ly",
    "tiny.cc",
    "buff.ly",
    "lnkd.in",
    "v.gd",
    "cutt.us",
    "bit.do",
];

pub fn has_shortener(hosts: &[String]) -> bool {
    hosts
        .iter()
        .any(|h| SHORTENERS.iter().any(|d| on_domain(h, d)))
}

/// The URLs in the text that point at a known shortener.
pub fn shortener_urls(s: &str) -> Vec<&str> {
    urls(s)
        .into_iter()
        // A link at the end of a sentence (`bit.ly/abc.`) is asked for without the full stop.
        .map(|u| u.trim_end_matches(|c: char| ".,;:!?".contains(c)))
        .filter(|u| has_shortener(&hosts(u)))
        .collect()
}

const OFFICIAL: &[&str] = &[
    "discord.com",
    "discord.gg",
    "discordapp.com",
    "discordapp.net",
    "discord.media",
    "discord.gift",
    "discord.new",
    "discordstatus.com",
    "steampowered.com",
    "steamcommunity.com",
];

/// The label a site is registered under: `discorcl-gift` in `a.discorcl-gift.com`, `evil` in
/// `evil.co.uk` (a country ending such as `co.uk` or `com.br` is read as one).
fn site_label(host: &str) -> &str {
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let country = n >= 3
        && labels[n - 1].len() == 2
        && ["co", "com", "net", "org", "gov", "edu", "ac"].contains(&labels[n - 2]);
    match n {
        0 | 1 => host,
        _ if country => labels[n - 3],
        _ => labels[n - 2],
    }
}

/// Nitro/Steam scam links: a link that is not an official host, with a lure ("nitro" or "steam")
/// and a bait word ("free", "gift", ...) in the text, or a site named after the brand such as
/// `steamcommunlty.com`. A subdomain like `discord.js.org` is no brand site.
pub fn is_nitro_steam_scam(s: &str) -> bool {
    let hosts = hosts(s);
    let unofficial = |h: &&String| !OFFICIAL.iter().any(|d| on_domain(h, d));
    if !hosts.iter().any(|h| unofficial(&h)) {
        return false;
    }
    let brand_site = hosts.iter().filter(unofficial).any(|h| {
        let label = site_label(h);
        ["discord", "steam", "nitro"]
            .iter()
            .any(|b| label.contains(b))
    });
    let lower = s.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let said = |list: &[&str]| words.iter().any(|w| list.contains(w));
    brand_site
        || said(&["nitro", "steam"])
            && said(&["free", "gift", "gifts", "giveaway", "claim", "airdrop"])
}

const INVITE_PATHS: [&str; 7] = [
    "discord.gg/",
    "discord.com/invite/",
    "discordapp.com/invite/",
    "discord.me/",
    "dsc.gg/",
    "discord.io/",
    "invite.gg/",
];

/// Full-width letters (`ｄｉｓｃｏｒｄ．ｇｇ`) as plain ones and hidden characters dropped, so an
/// invite reads as Discord opens it. Letter case stays: an invite code is case-sensitive.
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| !invisible(*c))
        .map(|c| match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            0x3002 | 0xFF61 => '.',
            _ => c,
        })
        .collect()
}

/// The one invite matcher: every invite link in the text, with its Discord invite code, or None
/// for a link whose code Discord cannot name (a third-party invite site, a bare path).
pub fn invites(text: &str) -> Vec<Option<String>> {
    let folded = fold(text);
    let lower = folded.to_ascii_lowercase();
    let mut out = vec![];
    for p in INVITE_PATHS {
        let mut at = 0;
        while let Some(i) = lower[at..].find(p).map(|i| at + i + p.len()) {
            let code: String = folded[i..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            // Only Discord's own hosts carry a code Discord can look up.
            let own = p.starts_with("discord.gg") || p.contains("/invite/");
            out.push((own && !code.is_empty()).then_some(code));
            at = i;
        }
    }
    out
}

pub fn is_invite(text: &str) -> bool {
    !invites(text).is_empty()
}

/// A Discord login QR code (`discord.com/ra/...`): whoever scans it hands their account over.
pub fn is_discord_login(s: &str) -> bool {
    let s = s.to_lowercase();
    ["discord.com/ra/", "discordapp.com/ra/"]
        .iter()
        .any(|p| s.contains(p))
}

/// Punctuation that a sentence puts around a word.
const SENTENCE: &str = ".,!?;:\"'()[]…“”‘’";

/// Number of blacklist hits. A `*` term is a wildcard matched per space-separated chunk; a plain term
/// matches whole words only, so "ass" does not hit "class". A term with a space is a phrase: it
/// matches those words in a row ("free nitro"), as Discord's own keyword rule does.
pub fn word_hits(s: &str, words: &[String]) -> usize {
    let lower = s.to_lowercase();
    let split = |t: &str| -> Vec<String> {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect()
    };
    let tokens = split(&lower);
    // Each line on its own (one per form), its words between single spaces.
    let lines: Vec<String> = lower
        .lines()
        .map(|l| format!(" {} ", split(l).join(" ")))
        .collect();
    words
        .iter()
        .filter(|w| {
            let w = w.to_lowercase();
            let phrase = w.trim_matches('*').contains(char::is_whitespace);
            match (w.contains('*'), phrase) {
                (true, false) => lower
                    .split_whitespace()
                    .any(|t| crate::join::term_matches(&w, t)),
                (true, true) => {
                    let w = w.split_whitespace().collect::<Vec<_>>().join(" ");
                    lines
                        .iter()
                        .any(|l| crate::join::term_matches(&w, l.trim()))
                }
                // Punctuation inside the word splits it in `tokens`: compare what was typed, also
                // without the sentence punctuation around it.
                (false, false) if w.contains(|c: char| !c.is_alphanumeric()) => lower
                    .split_whitespace()
                    .any(|t| t == w || t.trim_matches(|c: char| SENTENCE.contains(c)) == w),
                (false, false) => tokens.contains(&w),
                (false, true) => {
                    let p = format!(" {} ", split(&w).join(" "));
                    lines.iter().any(|l| l.contains(&p))
                }
            }
        })
        .count()
}

/// Bundled word lists the dashboard toggles, one word per line, `#` lines are comments.
pub fn premade_words(profane: bool, vulgar: bool, racist: bool) -> Vec<String> {
    [
        (profane, include_str!("../wordlists/profane.txt")),
        (vulgar, include_str!("../wordlists/vulgar.txt")),
        (racist, include_str!("../wordlists/racist.txt")),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .flat_map(|(_, list)| list.lines())
    .map(str::trim)
    .filter(|l| !l.is_empty() && !l.starts_with('#'))
    .map(String::from)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn urls_inside_markdown() {
        for t in [
            "[free nitro](https://scam.example/x)",
            "||https://scam.example/x||",
            "**https://scam.example/x**",
            "see:https://scam.example/x",
            "<https://scam.example/x>",
        ] {
            assert_eq!(hosts(t), v(&["scam.example"]), "{t}");
        }
        assert_eq!(hosts("https://scam.example./x"), v(&["scam.example"]));
        assert!(any_on_domains(
            &hosts("https://a.scam.example../"),
            &v(&["scam.example"])
        ));
        assert!(urls("http and https words, httpx").is_empty());
        assert_eq!(
            urls("a https://a.com b http://b.com"),
            ["https://a.com", "http://b.com"]
        );
    }

    #[test]
    fn word_forms_beat_tricks() {
        let words = v(&["fuck", "*nigg*"]);
        for t in [
            "fuck",
            "f\u{200b}uck",
            "ｆｕｃｋ",
            "ⓕⓤⓒⓚ",
            "f u c k",
            "f.u.c.k off",
            "fuuuuck",
            "fu\u{441}k",
            "n\u{200b}igga",
        ] {
            assert!(word_hits(&word_forms(t), &words) > 0, "{t}");
        }
        // Each word counts once, however many forms hit it.
        assert_eq!(word_hits(&word_forms("fuck fuck"), &words), 1);
        for t in ["class act", "a b c", "I am fine", "funk", "hello there"] {
            assert_eq!(word_hits(&word_forms(t), &words), 0, "{t}");
        }
    }

    #[test]
    fn zalgo() {
        assert!(is_zalgo(
            "h\u{300}\u{301}\u{302}e\u{303}\u{304}l\u{305}\u{306}lo"
        ));
        assert!(!is_zalgo("héllo wörld"));
        assert!(!is_zalgo("e\u{301}"));
    }

    #[test]
    fn case() {
        assert_eq!(case_counts("Hello WORLD 1"), (6, 4));
    }

    #[test]
    fn url_hosts_and_domains() {
        let h = hosts("see <https://www.Evil.com:8080/x?y> and http://a.b.co/p, not example");
        assert_eq!(h, v(&["evil.com", "a.b.co"]));
        assert!(any_on_domains(&h, &v(&["evil.com"])));
        assert!(any_on_domains(
            &hosts("https://sub.evil.com"),
            &v(&["evil.com"])
        ));
        assert!(!any_on_domains(
            &hosts("https://notevil.com"),
            &v(&["evil.com"])
        ));
        assert!(has_shortener(&hosts("https://bit.ly/abc")));
        assert!(!has_shortener(&hosts("https://example.com")));
        assert_eq!(
            shortener_urls("see <https://bit.ly/x> and https://example.com/y"),
            ["https://bit.ly/x"]
        );
    }

    #[test]
    fn discord_login_qr() {
        assert!(is_discord_login("https://discord.com/ra/abc123"));
        assert!(is_discord_login("https://PTB.discordapp.com/ra/x"));
        assert!(!is_discord_login("https://discord.com/invite/abc"));
    }

    #[test]
    fn scam_links() {
        assert!(is_nitro_steam_scam(
            "free nitro https://discorcl-gift.com/x"
        ));
        assert!(is_nitro_steam_scam("steam gift https://random.site/x"));
        assert!(is_nitro_steam_scam("https://steamcommunlty.com/login"));
        assert!(!is_nitro_steam_scam("free nitro for all"));
        assert!(!is_nitro_steam_scam("get nitro https://discord.com/nitro"));
        assert!(!is_nitro_steam_scam("check https://example.com"));
        // Discord's own image links are not scams.
        assert!(!is_nitro_steam_scam(
            "https://media.discordapp.net/attachments/1/2/cat.png"
        ));
        assert!(!is_nitro_steam_scam("free nitro https://discord.gift/abc"));
        // Narrowed: a lure word alone, or a brand word in a subdomain, is no scam.
        assert!(!is_nitro_steam_scam(
            "I play on steam: https://youtube.com/x"
        ));
        assert!(!is_nitro_steam_scam("docs at https://discord.js.org/guide"));
        assert!(is_nitro_steam_scam(
            "claim your nitro https://gift.example/x"
        ));
        assert!(is_nitro_steam_scam("https://a.discord-nitro.co.uk/x"));
    }

    #[test]
    fn hosts_read_as_a_browser_reads_them() {
        assert_eq!(hosts("https://evil.com, click"), v(&["evil.com"]));
        assert_eq!(hosts("https://evil.com!"), v(&["evil.com"]));
        assert_eq!(hosts("https://ev%69l.com/x"), v(&["evil.com"]));
        assert_eq!(hosts("https://\u{ff45}vil.com/x"), v(&["evil.com"]));
        // A browser takes `\` as the path start: the host is the part before it.
        assert_eq!(hosts("https://evil.com\\@good.com/x"), v(&["evil.com"]));
        assert_eq!(hosts("https://WWW.Evil.COM./x"), v(&["evil.com"]));
        assert_eq!(
            shortener_urls("see https://bit.ly/abc."),
            ["https://bit.ly/abc"]
        );
    }

    #[test]
    fn one_invite_matcher() {
        let codes = |t: &str| invites(t);
        assert_eq!(codes("join discord.gg/AbC-1"), [Some("AbC-1".to_string())]);
        assert_eq!(
            codes("https://discord.com/invite/xyz"),
            [Some("xyz".to_string())]
        );
        assert_eq!(codes("d\u{200b}iscord.gg/abc"), [Some("abc".to_string())]);
        assert_eq!(
            codes(
                "\u{ff44}\u{ff49}\u{ff53}\u{ff43}\u{ff4f}\u{ff52}\u{ff44}\u{ff0e}\u{ff47}\u{ff47}/abc"
            ),
            [Some("abc".to_string())]
        );
        assert_eq!(codes("https://dsc.gg/abc"), [None]);
        assert_eq!(codes("discord.me/x and discord.gg/"), [None, None]);
        assert!(!is_invite("discord.com/channels/1/2"));
    }

    #[test]
    fn blacklist_words() {
        let w = v(&["ass", "bad*word", "x"]);
        assert_eq!(word_hits("what a class act", &w), 0);
        assert_eq!(word_hits("you ASS", &w), 1);
        assert_eq!(word_hits("so badddword here, x", &w), 2);
    }

    #[test]
    fn a_strict_word_with_punctuation_matches_as_typed() {
        let w = v(&["a$$", "self-harm", "f-word"]);
        for t in ["a$$", "you A$$!", "(self-harm).", "an f-word, again"] {
            assert_eq!(word_hits(&word_forms(t), &w), 1, "{t}");
        }
        for t in ["a", "self harm", "f-words", "xa$$"] {
            assert_eq!(word_hits(&word_forms(t), &w), 0, "{t}");
        }
    }

    #[test]
    fn phrases_match_words_in_a_row() {
        let w = v(&["free nitro", "*steam gift*"]);
        assert_eq!(word_hits("get FREE   nitro now", &w), 1);
        assert_eq!(word_hits(&word_forms("f r e e nitro"), &w), 1);
        assert_eq!(word_hits("a steam giftcard", &w), 1);
        assert_eq!(word_hits("nitro is free", &w), 0);
        assert_eq!(word_hits("freenitro", &w[..1]), 0);
    }

    #[test]
    fn premade_lists_toggle_and_skip_comments() {
        assert!(premade_words(false, false, false).is_empty());
        let p = premade_words(true, false, true);
        assert!(p.contains(&"shit".to_string()) && !p.contains(&"porn".to_string()));
        assert!(p.iter().all(|w| !w.starts_with('#')));
    }
}
