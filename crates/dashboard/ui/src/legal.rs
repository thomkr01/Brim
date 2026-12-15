//! The public Terms and Privacy pages (`#/terms`, `#/privacy`): the texts of the running version, read
//! from the dashboard (`/api/legal/{doc}`), so a self-hosted copy shows its own texts.
use crate::common::*;
use crate::md::{esc, inline};
use leptos::{prelude::*, task::spawn_local};

/// The markdown of TERMS.md and PRIVACY.md as HTML: headings, paragraphs, lists and tables with the
/// inline marks of [`inline`]. The first `# ` heading is the page title, shown by `Head`.
pub fn html(text: &str) -> String {
    let mut out = String::new();
    let mut table: Vec<Vec<String>> = vec![];
    let mut list = false;
    for line in text.lines().map(str::trim_end) {
        if !line.starts_with('|') && !table.is_empty() {
            out += &table_html(std::mem::take(&mut table));
        }
        if !line.starts_with("- ") && list {
            out += "</ul>";
            list = false;
        }
        if let Some(row) = line.strip_prefix('|') {
            let cells: Vec<String> = row
                .trim_end_matches('|')
                .split('|')
                .map(|c| c.trim().to_string())
                .collect();
            // The line under the header (|---|---|) only marks the header.
            if !cells
                .iter()
                .all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':'))
            {
                table.push(cells);
            }
        } else if let Some(item) = line.strip_prefix("- ") {
            if !list {
                out += "<ul>";
                list = true;
            }
            out += &format!("<li>{}</li>", text_html(item));
        } else if let Some(h) = line.strip_prefix("### ") {
            out += &format!("<h3>{}</h3>", text_html(h));
        } else if let Some(h) = line.strip_prefix("## ") {
            out += &format!("<h2>{}</h2>", text_html(h));
        } else if !line.is_empty() && !line.starts_with("# ") {
            out += &format!("<p>{}</p>", text_html(line));
        }
    }
    if !table.is_empty() {
        out += &table_html(table);
    }
    if list {
        out += "</ul>";
    }
    out
}

/// The first row is the header; on a phone each cell shows its header as its label.
fn table_html(rows: Vec<Vec<String>>) -> String {
    let mut rows = rows.into_iter();
    let head = rows.next().unwrap_or_default();
    let th: String = head
        .iter()
        .map(|h| format!("<th>{}</th>", text_html(h)))
        .collect();
    let body: String = rows
        .map(|r| {
            let tds: String = r
                .iter()
                .enumerate()
                .map(|(i, c)| match head.get(i).filter(|_| i > 0) {
                    Some(h) => format!("<td data-label=\"{}\">{}</td>", esc(h), text_html(c)),
                    None => format!("<td>{}</td>", text_html(c)),
                })
                .collect();
            format!("<tr>{tds}</tr>")
        })
        .collect();
    format!(r#"<table class="data"><thead><tr>{th}</tr></thead><tbody>{body}</tbody></table>"#)
}

/// One line of text, escaped, with its inline marks; a link to the other text opens its page here.
fn text_html(s: &str) -> String {
    let mut out = inline(&esc(s));
    for (file, page) in [("PRIVACY.md", "#/privacy"), ("TERMS.md", "#/terms")] {
        let link = format!("]({file})");
        while let Some(end) = out.find(&link) {
            let Some(start) = out[..end].rfind('[') else {
                break;
            };
            let label = out[start + 1..end].to_string();
            out.replace_range(
                start..end + link.len(),
                &format!("<a href=\"{page}\">{label}</a>"),
            );
        }
    }
    out
}

#[component]
pub fn Legal(doc: &'static str) -> impl IntoView {
    let body = RwSignal::new(None::<Result<String, String>>);
    spawn_local(async move {
        let r = api("GET", &format!("/api/legal/{doc}"), None).await;
        if !body.is_disposed() {
            body.set(Some(
                r.map(|v| html(v["text"].as_str().unwrap_or_default())),
            ));
        }
    });
    let title = if doc == "privacy" { "Privacy" } else { "Terms" };
    view! {
        <Head guild=String::new() page="Brim".into() big=title.into() />
        <Show when=move || doc == "privacy"><p class="card row">"Want Brim to delete what it stores about you? "<a href="/my-data">"Delete my data"</a></p></Show>
        {move || match body.get() {
            None => view! { <p><Working /></p> }.into_any(),
            Some(Err(_)) => view! { <p class="err">"The text could not be loaded. Reload the page to try again."</p> }.into_any(),
            Some(Ok(h)) => view! { <div class="card legal" inner_html=h></div> }.into_any(),
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_headings_lists_tables_and_escapes() {
        let h = html("# Title\n\nLast <b>\n\n## Part\n\n- one `x`\n- two\n\n| Data | Kept |\n|---|---|\n| **a** | 1 day |\n\nSee [Terms](TERMS.md) and [site](https://example.com).");
        assert!(!h.contains("Title"), "{h}");
        assert!(h.contains("<p>Last &lt;b&gt;</p>"), "{h}");
        assert!(
            h.contains("<h2>Part</h2><ul><li>one <code>x</code></li><li>two</li></ul>"),
            "{h}"
        );
        assert!(h.contains("<thead><tr><th>Data</th><th>Kept</th></tr></thead><tbody><tr><td><b>a</b></td><td data-label=\"Kept\">1 day</td></tr></tbody></table>"), "{h}");
        assert!(h.contains("<a href=\"#/terms\">Terms</a>"), "{h}");
        assert!(h.contains("<a href=\"https://example.com\""), "{h}");
    }

    #[test]
    fn the_real_texts_draw_whole() {
        for t in [
            include_str!("../../../../PRIVACY.md"),
            include_str!("../../../../TERMS.md"),
        ] {
            let h = html(t);
            // Every table row and list item is closed, and no raw markdown table line is left.
            assert_eq!(h.matches("<tr>").count(), h.matches("</tr>").count());
            assert_eq!(h.matches("<ul>").count(), h.matches("</ul>").count());
            assert!(!h.contains("<p>|"), "a table line drawn as text");
            assert!(!h.contains("](PRIVACY.md)") && !h.contains("](TERMS.md)"));
        }
    }
}
