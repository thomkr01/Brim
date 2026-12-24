//! Keeps the application emojis the same as the PNGs in the binary (`assets/emoji-png`, put in by
//! `build.rs`). At start the bot uploads an emoji that is missing and replaces one whose picture
//! changed, then loads the new ids and tells the dashboard (`NOTIFY app_emojis`), so a release
//! with new or changed emojis needs no hand step and no restart.
//!
//! A change is found by the bytes: Discord's CDN gives back the PNG that was uploaded. Only the
//! first pass compares pictures, since emojis uploaded before were drawn by another Chromium and
//! differ at a few edge pixels. The full pass runs
//! only when the shipped set differs from the set of the last pass with no fail (`bot_noted` row
//! [`SET`]). A pass with a fail notes the emojis in `bot_noted` row [`bot_noted::EMOJIS`] (an
//! Overview row) and runs again an hour later; the old emoji or the Unicode fallback stays.
use anyhow::{Context, Result};
use brim_core::bot_noted;
use sha2::{Digest, Sha256};
use std::time::Duration;
use twilight_model::id::{marker::ApplicationMarker, Id};

/// The emoji PNGs, as (name, bytes), sorted by name.
const SHIPPED: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/emoji_png.rs"));

/// The `bot_noted` row that holds the hash of the set the last pass found up to date. It is a
/// mark, not a problem: the Overview shows only the rows it knows.
const SET: &str = "emoji_set";

/// Pixels of a 128 px emoji that may differ before it counts as changed (1 %).
const CHANGED_PIXELS: usize = 164;

/// One hash of every shipped name and picture.
fn set_hash() -> String {
    let mut h = Sha256::new();
    for (n, png) in SHIPPED {
        h.update(n.as_bytes());
        h.update([0]);
        h.update(png);
    }
    hex(&h.finalize())
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Whether two PNGs show another picture: more than [`CHANGED_PIXELS`] pixels differ by more than
/// 32 in a colour (by opacity) or in opacity. A PNG that cannot be read counts as changed.
fn changed(a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return false;
    }
    let read = |p: &[u8]| image::load_from_memory_with_format(p, image::ImageFormat::Png).ok();
    let (Some(a), Some(b)) = (read(a), read(b)) else {
        return true;
    };
    let (a, b) = (a.to_rgba8(), b.to_rgba8());
    if a.dimensions() != b.dimensions() {
        return true;
    }
    let by_opacity = |p: &image::Rgba<u8>| {
        let o = p[3] as u32;
        [
            p[0] as u32 * o / 255,
            p[1] as u32 * o / 255,
            p[2] as u32 * o / 255,
            o,
        ]
    };
    let differ = a
        .pixels()
        .zip(b.pixels())
        .filter(|(x, y)| {
            let (x, y) = (by_opacity(x), by_opacity(y));
            x.iter().zip(y).any(|(i, j)| i.abs_diff(j) > 32)
        })
        .count();
    differ > CHANGED_PIXELS
}

/// Brings the application emojis up to date when the shipped set changed, and tries again every
/// hour until a pass has no fail. Never fails the start: a problem is a log line and the
/// Overview row.
pub async fn sync(http: &twilight_http::Client, pool: &sqlx::PgPool) {
    loop {
        match run(http, pool).await {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(
                    ?e,
                    "the emojis were not brought up to date; tried again in an hour"
                );
                note(pool, Some("all")).await;
            }
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

async fn note(pool: &sqlx::PgPool, failed: Option<&str>) {
    if let Err(e) = bot_noted::set(pool, bot_noted::EMOJIS, failed).await {
        tracing::warn!(?e, "noting the emoji state failed");
    }
}

/// (name, id) of every application emoji.
async fn list(
    http: &twilight_http::Client,
    app: Id<ApplicationMarker>,
) -> Result<Vec<(String, u64)>> {
    let list = http.get_application_emojis(app).await?.model().await?;
    Ok(list
        .items
        .into_iter()
        .map(|e| (e.name, e.id.get()))
        .collect())
}

/// One pass; true when every emoji is up to date.
async fn run(http: &twilight_http::Client, pool: &sqlx::PgPool) -> Result<bool> {
    let app = http.current_user_application().await?.model().await?.id;
    let have = list(http, app).await?;
    let set = set_hash();
    let done: Option<String> = sqlx::query_scalar("SELECT detail FROM bot_noted WHERE what = $1")
        .bind(SET)
        .fetch_optional(pool)
        .await?;
    if done.as_deref() == Some(set.as_str()) {
        brim_logging::emoji::load(have);
        note(pool, None).await;
        return Ok(true);
    }
    // The first pass takes an emoji drawn by another Chromium as the same; after it, every
    // uploaded emoji holds the shipped bytes, so any other byte is a change.
    let first = done.is_none();
    let cdn = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;
    let have: std::collections::HashMap<String, u64> = have.into_iter().collect();
    // Which shipped emojis are missing or changed; a failed download is a fail, never a replace.
    let mut checked = vec![];
    for part in SHIPPED.chunks(8) {
        let mut tasks = tokio::task::JoinSet::new();
        for &(name, png) in part {
            let (cdn, id) = (cdn.clone(), have.get(name).copied());
            tasks.spawn(async move {
                let todo = match id {
                    None => Ok(true),
                    Some(id) => fetch_changed(&cdn, id, png, first).await,
                };
                (name, png, id, todo)
            });
        }
        while let Some(done) = tasks.join_next().await {
            match done {
                Ok(c) => checked.push(c),
                Err(e) => anyhow::bail!("an emoji check stopped: {e}"),
            }
        }
    }
    checked.sort_by_key(|c| c.0);
    let (mut failed, mut made, mut tried) = (vec![], 0, false);
    for (name, png, old, todo) in checked {
        let todo = match todo {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(?e, name, "reading the uploaded emoji failed");
                failed.push(name);
                continue;
            }
        };
        if !todo {
            continue;
        }
        tried = true;
        if let Err(e) = put(http, app, name, png, old).await {
            tracing::warn!(?e, name, "uploading the emoji failed");
            failed.push(name);
        } else {
            made += 1;
            tracing::info!(name, replaced = old.is_some(), "emoji uploaded");
        }
    }
    // Also after a failed create: its old emoji may be deleted, and its old id must go.
    if tried {
        brim_logging::emoji::load(list(http, app).await?);
        sqlx::query("SELECT pg_notify($1, '')")
            .bind(bot_noted::EMOJIS_CHANGED)
            .execute(pool)
            .await?;
    }
    if failed.is_empty() {
        bot_noted::set(pool, SET, Some(&set)).await?;
        note(pool, None).await;
        tracing::info!(made, "the emojis are up to date");
    } else {
        failed.sort_unstable();
        tracing::warn!(
            made,
            failed = failed.len(),
            "some emojis are not up to date; tried again in an hour"
        );
        note(pool, Some(&failed.join(", "))).await;
    }
    Ok(failed.is_empty())
}

/// Whether the uploaded emoji `id` shows another picture than `png`.
async fn fetch_changed(cdn: &reqwest::Client, id: u64, png: &[u8], first: bool) -> Result<bool> {
    let url = format!("https://cdn.discordapp.com/emojis/{id}.png");
    let now = cdn
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    Ok(if first {
        changed(&now, png)
    } else {
        now != png
    })
}

/// Uploads `png` as the emoji `name`; an old emoji of that name is deleted first, since a name is
/// taken once. Discord's rate limits are waited out by the client.
async fn put(
    http: &twilight_http::Client,
    app: Id<ApplicationMarker>,
    name: &str,
    png: &[u8],
    old: Option<u64>,
) -> Result<()> {
    use base64::Engine;
    let image = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    );
    if let Some(id) = old {
        http.delete_application_emoji(app, Id::new(id))
            .await
            .context("delete")?;
    }
    http.add_application_emoji(app, name, &image)
        .await
        .context("create")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every icon has its PNG, drawn from the SVG as it is now: `node tools/emojis.mjs png`
    /// after an icon change, or the bot uploads an old picture.
    #[test]
    fn every_icon_has_its_current_png() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets");
        let hashes = std::fs::read_to_string(format!("{root}/emoji-png/hashes.txt")).unwrap();
        let hashes: std::collections::HashMap<&str, &str> =
            hashes.lines().filter_map(|l| l.split_once(' ')).collect();
        let mut svgs: Vec<String> = std::fs::read_dir(format!("{root}/icons"))
            .unwrap()
            .filter_map(|e| {
                e.ok()?
                    .file_name()
                    .into_string()
                    .ok()?
                    .strip_suffix(".svg")
                    .map(str::to_owned)
            })
            .collect();
        svgs.sort();
        let shipped: Vec<&str> = SHIPPED.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            shipped, svgs,
            "one PNG per icon: run node tools/emojis.mjs png"
        );
        for n in &svgs {
            let svg = std::fs::read(format!("{root}/icons/{n}.svg")).unwrap();
            let now = hex(&Sha256::digest(&svg));
            assert_eq!(
                hashes.get(n.as_str()),
                Some(&now.as_str()),
                "{n}.png is old: run node tools/emojis.mjs png {n}"
            );
        }
        for (n, png) in SHIPPED {
            assert!(png.len() < 256 * 1024, "{n}.png is over Discord's 256 KB");
        }
    }

    #[test]
    fn a_new_drawing_counts_as_changed_and_the_same_one_does_not() {
        let get = |n: &str| SHIPPED.iter().find(|(m, _)| *m == n).unwrap().1;
        let (a, b) = (get("join_gate"), get("lock"));
        assert!(!changed(a, a));
        assert!(changed(a, b));
        assert!(changed(a, b"not a png"));
        // The same picture written again (another encoder) is not a change.
        let img = image::load_from_memory(a).unwrap();
        let mut again = std::io::Cursor::new(vec![]);
        img.write_to(&mut again, image::ImageFormat::Png).unwrap();
        assert_ne!(again.get_ref().as_slice(), a);
        assert!(!changed(a, again.get_ref()));
    }
}
