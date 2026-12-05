//! The icon check of the Server tab. The role and server rules of Channel Setup are in
//! `brim_core::push::roles`.
pub use brim_core::push::roles::*;

/// The smallest icon taken, in pixels.
const ICON_MIN: (u32, u32) = (64, 64);

/// Decodes a new icon and encodes it again, so only plain image data reaches Discord (as the bot
/// profile does). `unchanged` is the icon the stored draft already holds, cleaned before.
pub async fn clean_icon(s: &mut ServerItem, unchanged: Option<&str>) -> Result<(), String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let Some(Some(uri)) = &s.icon else {
        return Ok(());
    };
    if unchanged == Some(uri.as_str()) {
        return Ok(());
    }
    let bad = || "the icon must be a PNG or JPEG of at most 500 KB".to_string();
    let b64 = uri.split_once(";base64,").map(|x| x.1).ok_or_else(bad)?;
    if uri.len() > MAX_ICON {
        return Err(bad());
    }
    let bytes = STANDARD.decode(b64).map_err(|_| bad())?;
    let slot = crate::profile::DECODE
        .acquire()
        .await
        .map_err(|_| "try again in a moment".to_string())?;
    let (mime, out) = tokio::task::spawn_blocking(move || {
        (crate::profile::reencode(&bytes, ICON_MIN), drop(slot)).0
    })
    .await
    .map_err(|_| bad())??;
    let clean = format!("data:{mime};base64,{}", STANDARD.encode(out));
    if clean.len() > MAX_ICON {
        return Err(bad());
    }
    s.icon = Some(Some(clean));
    Ok(())
}
