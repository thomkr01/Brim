//! An address of the server that the web app goes to (`href="/invite"`, or an address built in a
//! variable such as `format!("/auth/login?next=...")`) names a route the server has, or a file the
//! web app ships. The web app routes by `#/`, so nothing else notices a link to a route that was renamed.
//!
//! The check reads every text in the web app that starts with `/`. A text is an address when it
//! stands where a page goes (`href=`, `src=`, `set_href`, `open`), or when its first part is the
//! first part of a route of the server (`/auth/...`, `/verify/...`), wherever it is built.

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

fn files(dir: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join(dir), &mut found);
    found
        .iter()
        .map(|f| (f.display().to_string(), std::fs::read_to_string(f).unwrap()))
        .collect()
}

/// The texts in `src` that start with `/` and a letter, cut at the first `"`, `?`, `#` or `{`.
fn addresses(src: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (i, _) in src.match_indices("\"/") {
        let rest = &src[i + 2..];
        if !rest.starts_with(|c: char| c.is_ascii_lowercase()) {
            continue;
        }
        let path = rest.split(['"', '?', '#', '{']).next().unwrap();
        out.push((i, format!("/{path}")));
    }
    out
}

/// The routes of the server: every `.route("/...")` and every `const X: &str = "/..."` it routes by.
fn routes(server: &str) -> Vec<String> {
    let mut out = Vec::new();
    for start in [".route(\"", ": &str = \""] {
        for part in server.split(start).skip(1) {
            let r = part.split('"').next().unwrap();
            if r.starts_with('/') && !r.starts_with("/api/") {
                out.push(r.to_string());
            }
        }
    }
    out
}

/// `/verify/{guild}` matches `/verify/` and `/verify/123`: a `{part}` stands for any one part.
fn matches(route: &str, path: &str) -> bool {
    let r: Vec<&str> = route.split('/').collect();
    let p: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    p.len() <= r.len()
        && p.iter().zip(&r).all(|(a, b)| a == b || b.starts_with('{'))
        && r[p.len()..].iter().all(|b| b.starts_with('{'))
}

#[test]
fn every_address_of_the_server_has_a_route() {
    let ui = files("ui/src");
    let server: String = files("src").into_iter().map(|(_, t)| t).collect();
    let index =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/index.html"))
            .unwrap();
    // The files the web app ships (`copy-file` and `copy-dir` in index.html), by their served name.
    let shipped: Vec<String> = index
        .split("rel=\"copy-")
        .skip(1)
        .filter_map(|p| {
            p.split("href=\"")
                .nth(1)?
                .split('"')
                .next()?
                .rsplit('/')
                .next()
                .map(str::to_string)
        })
        .collect();
    let routes = routes(&server);
    let roots: Vec<&str> = routes
        .iter()
        .filter_map(|r| r.split('/').nth(1))
        .filter(|r| !r.is_empty() && !r.starts_with('{'))
        .collect();
    let (mut seen, mut bad) = (0, Vec::new());
    for (file, text) in &ui {
        for (at, path) in addresses(text) {
            let line_start = text[..at].rfind('\n').map_or(0, |n| n + 1);
            let before = text[line_start..at]
                .trim_end()
                .trim_end_matches("format!(")
                .trim_end();
            let sink = [
                "href=",
                "src=",
                "set_href(",
                ".open(",
                ".assign(",
                ".replace(",
            ]
            .iter()
            .any(|s| before.ends_with(s));
            let root = path.split('/').nth(1).unwrap_or("");
            if !sink && !roots.contains(&root) {
                continue;
            }
            seen += 1;
            let name = path.rsplit('/').next().unwrap_or("");
            // A text that ends in `/` is the start of addresses (`url.contains("/auth/")`): a route starts with it.
            let ok = routes
                .iter()
                .any(|r| matches(r, &path) || (path.ends_with('/') && r.starts_with(&path)))
                || shipped
                    .iter()
                    .any(|s| s == root || (!name.is_empty() && s.starts_with(name)));
            let line = text[..at].matches('\n').count() + 1;
            if !ok {
                bad.push(format!("{file}:{line}: the web app goes to {path}, which is no route of the server and no file it ships"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(seen > 6, "found only {seen} addresses");
}
