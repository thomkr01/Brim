//! A link of the web app to an address of the server (`href="/invite"`) names a route the server
//! has. The web app routes by `#/`, so nothing else notices a link to a route that was renamed.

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

fn text(dir: &str) -> String {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join(dir), &mut files);
    files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect()
}

#[test]
fn every_link_to_the_server_has_a_route() {
    let (ui, server) = (text("ui/src"), text("src"));
    let mut seen = 0;
    for start in ["href=\"/", "href=format!(\"/"] {
        for part in ui.split(start).skip(1) {
            let path = part.split(['"', '?', '#', '{']).next().unwrap();
            seen += 1;
            assert!(
                server.contains(&format!("\"/{path}\"")),
                "the web app links to /{path}, which is no route of the server"
            );
        }
    }
    assert!(seen > 3, "found only {seen} links");
}
