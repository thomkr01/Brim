//! The web app files, compressed once at start and kept in memory, so a browser loads about a
//! quarter of the bytes (the app's .wasm: 5.9 MB, 1.6 MB as brotli). Only the built files of the
//! web app are packed: they are public and hold no secret. API answers are never compressed here,
//! because an answer that holds a secret (the CSRF token) next to text a visitor sent can leak the
//! secret through its compressed size.
use axum::{
    body::Body,
    extract::Request,
    http::{
        header::{ACCEPT_ENCODING, ACCEPT_RANGES, CONTENT_ENCODING, CONTENT_LENGTH, RANGE, VARY},
        HeaderValue, Method, StatusCode,
    },
    middleware::Next,
    response::Response,
};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Kinds that compress well. Pictures and fonts are compressed already.
const KINDS: [&str; 6] = ["wasm", "js", "css", "json", "svg", "txt"];
/// Smaller files gain too little for the work.
const MIN_BYTES: u64 = 1024;

/// One file in its two encodings; an encoding that did not make the file smaller is left out.
pub struct Packed {
    br: Option<Vec<u8>>,
    gz: Option<Vec<u8>>,
    /// The file and its size and time when it was packed: a file changed since goes out as it is.
    file: PathBuf,
    stamp: (u64, Option<std::time::SystemTime>),
}

fn stamp(m: &std::fs::Metadata) -> (u64, Option<std::time::SystemTime>) {
    (m.len(), m.modified().ok())
}

/// URL path ("/app.wasm") to its packed copies.
type Table = HashMap<String, Packed>;

/// The table of `dist`, filled once per process by one background thread. Until it is ready,
/// every file goes out as it is.
pub fn table(dist: &str) -> Arc<OnceLock<Table>> {
    static ALL: Mutex<Option<HashMap<PathBuf, Arc<OnceLock<Table>>>>> = Mutex::new(None);
    let dist = PathBuf::from(dist);
    let mut all = ALL.lock().unwrap();
    if let Some(t) = all.get_or_insert_with(HashMap::new).get(&dist) {
        return t.clone();
    }
    let t = Arc::new(OnceLock::new());
    all.as_mut().unwrap().insert(dist.clone(), t.clone());
    let fill = t.clone();
    // A thread, not a task: the work is CPU only and must not hold a runtime worker.
    std::thread::spawn(move || {
        let at = std::time::Instant::now();
        let packed = pack(&dist);
        if !packed.is_empty() {
            tracing::info!(
                files = packed.len(),
                ms = at.elapsed().as_millis() as u64,
                "web app files compressed"
            );
        }
        let _ = fill.set(packed);
    });
    t
}

fn pack(dist: &Path) -> Table {
    let mut out = Table::new();
    let mut dirs = vec![dist.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            let wanted = path
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| KINDS.contains(&x));
            if !kind.is_file() || !wanted || e.metadata().map_or(0, |m| m.len()) < MIN_BYTES {
                continue;
            }
            let (Ok(rel), Ok(meta), Ok(raw)) =
                (path.strip_prefix(dist), e.metadata(), std::fs::read(&path))
            else {
                continue;
            };
            // A "\\" in a name would look like a folder in the URL path.
            let Some(rel) = rel.to_str().filter(|r| !r.contains('\\') || cfg!(windows)) else {
                continue;
            };
            let smaller = |v: Vec<u8>| (v.len() < raw.len()).then_some(v);
            let p = Packed {
                br: smaller(brotli(&raw)),
                gz: smaller(gzip(&raw)),
                file: path.clone(),
                stamp: stamp(&meta),
            };
            if p.br.is_some() || p.gz.is_some() {
                out.insert(format!("/{}", rel.replace('\\', "/")), p);
            }
        }
    }
    out
}

fn brotli(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() / 3);
    {
        // Quality 11 (the best), window 22: done once per start, so the smallest result is worth it.
        let mut w = brotli::CompressorWriter::new(&mut out, 64 * 1024, 11, 22);
        w.write_all(raw).expect("writing to memory");
    }
    out
}

fn gzip(raw: &[u8]) -> Vec<u8> {
    let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    w.write_all(raw).expect("writing to memory");
    w.finish().expect("writing to memory")
}

/// Whether the request takes the encoding `name`. Its own entry decides ("br;q=0" refuses brotli),
/// else a "*" entry; `q=0` means "not this one".
fn accepts(req: &Request, name: &str) -> bool {
    let mut own = None;
    let mut any = None;
    for part in req
        .headers()
        .get_all(ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
    {
        let mut it = part.split(';');
        let coding = it.next().unwrap_or("").trim();
        let q = it
            .find_map(|p| p.trim().strip_prefix("q="))
            .and_then(|q| q.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        if coding.eq_ignore_ascii_case(name) {
            own = Some(q);
        } else if coding == "*" {
            any = Some(q);
        }
    }
    own.or(any).is_some_and(|q| q > 0.0)
}

/// Middleware in front of the file service: a packed file goes out compressed when the browser
/// takes it; the file service still answers it first, so its headers, its 304 and its 404 stay.
pub async fn serve(table: Arc<OnceLock<Table>>, req: Request, next: Next) -> Response {
    let get = req.method() == Method::GET && !req.headers().contains_key(RANGE);
    let path = req.uri().path().to_string();
    let Some(entry) = table.get().and_then(|t| t.get(&path)) else {
        return next.run(req).await;
    };
    let same = std::fs::metadata(&entry.file).is_ok_and(|m| stamp(&m) == entry.stamp);
    let pick = if !get || !same {
        None
    } else if accepts(&req, "br") && entry.br.is_some() {
        entry.br.as_ref().map(|b| ("br", b))
    } else if accepts(&req, "gzip") && entry.gz.is_some() {
        entry.gz.as_ref().map(|b| ("gzip", b))
    } else {
        None
    };
    let mut res = next.run(req).await;
    // The answer depends on Accept-Encoding, so a cache in between keeps one copy per encoding.
    res.headers_mut()
        .append(VARY, HeaderValue::from_static("accept-encoding"));
    let Some((name, bytes)) = pick.filter(|_| res.status() == StatusCode::OK) else {
        return res;
    };
    let (mut parts, _) = res.into_parts();
    parts
        .headers
        .insert(CONTENT_ENCODING, HeaderValue::from_static(name));
    parts
        .headers
        .insert(CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    // A range of the compressed bytes is not offered: a range request gets the file as it is.
    parts.headers.remove(ACCEPT_RANGES);
    Response::from_parts(parts, Body::from(bytes.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get_service, Router};
    use std::io::Read;
    use tower::ServiceExt;

    fn dist() -> tempdir::Dist {
        let d = tempdir::Dist::new();
        let wasm: Vec<u8> = (0..50_000u32)
            .flat_map(|i| (i % 97).to_le_bytes())
            .collect();
        std::fs::write(d.0.join("app-1a2b3c4d5e6f7a8b_bg.wasm"), &wasm).unwrap();
        std::fs::create_dir(d.0.join("fonts")).unwrap();
        std::fs::write(d.0.join("fonts/a.woff2"), vec![7u8; 4096]).unwrap();
        std::fs::write(d.0.join("tiny.css"), "a{}").unwrap();
        d
    }

    mod tempdir {
        pub struct Dist(pub std::path::PathBuf);
        impl Dist {
            pub fn new() -> Self {
                let p = std::env::temp_dir().join(format!("packed-{}", rand::random::<u64>()));
                std::fs::create_dir_all(&p).unwrap();
                Dist(p)
            }
        }
        impl Drop for Dist {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    async fn ask(app: &Router, path: &str, enc: Option<&str>) -> Response {
        let mut r = Request::get(path);
        if let Some(e) = enc {
            r = r.header(ACCEPT_ENCODING, e);
        }
        app.clone()
            .oneshot(r.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn bytes(r: Response) -> Vec<u8> {
        axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn web_app_files_go_out_compressed_and_unpack_to_the_same_bytes() {
        let d = dist();
        let raw = std::fs::read(d.0.join("app-1a2b3c4d5e6f7a8b_bg.wasm")).unwrap();
        let t = Arc::new(OnceLock::new());
        let _ = t.set(pack(&d.0));
        let t2 = t.clone();
        let app = Router::new()
            .fallback_service(get_service(tower_http::services::ServeDir::new(&d.0)))
            .layer(axum::middleware::from_fn(move |q, n| {
                serve(t2.clone(), q, n)
            }));
        let path = "/app-1a2b3c4d5e6f7a8b_bg.wasm";

        let r = ask(&app, path, Some("gzip, deflate, br")).await;
        assert_eq!(r.headers()[CONTENT_ENCODING], "br");
        assert_eq!(r.headers()[VARY], "accept-encoding");
        assert_eq!(r.headers()["content-type"], "application/wasm");
        let body = bytes(r).await;
        assert!(body.len() < raw.len() / 4);
        let mut back = vec![];
        brotli::Decompressor::new(&body[..], 4096)
            .read_to_end(&mut back)
            .unwrap();
        assert_eq!(back, raw);

        let r = ask(&app, path, Some("gzip;q=1, br;q=0")).await;
        assert_eq!(r.headers()[CONTENT_ENCODING], "gzip");
        assert!(r.headers().get(ACCEPT_RANGES).is_none());
        let mut back = vec![];
        flate2::read::GzDecoder::new(&bytes(r).await[..])
            .read_to_end(&mut back)
            .unwrap();
        assert_eq!(back, raw);

        // Its own entry wins over "*": no brotli, no gzip, so the file as it is.
        let r = ask(&app, path, Some("br;q=0, gzip;q=0, *;q=1")).await;
        assert!(r.headers().get(CONTENT_ENCODING).is_none());
        let r = ask(&app, path, Some("*")).await;
        assert_eq!(r.headers()[CONTENT_ENCODING], "br");
        // No Accept-Encoding, a range request, a file too small or of a packed kind: as it is.
        let r = ask(&app, path, None).await;
        assert!(r.headers().get(CONTENT_ENCODING).is_none());
        assert_eq!(bytes(r).await, raw);
        let r = app
            .clone()
            .oneshot(
                Request::get(path)
                    .header(ACCEPT_ENCODING, "br")
                    .header(RANGE, "bytes=0-9")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(r.headers().get(CONTENT_ENCODING).is_none());
        for p in ["/fonts/a.woff2", "/tiny.css"] {
            let r = ask(&app, p, Some("br")).await;
            assert_eq!(r.status(), StatusCode::OK, "{p}");
            assert!(r.headers().get(CONTENT_ENCODING).is_none(), "{p}");
        }
        // A file changed after the start goes out as it is now.
        std::fs::write(d.0.join("app-1a2b3c4d5e6f7a8b_bg.wasm"), b"new content").unwrap();
        let r = ask(&app, path, Some("br")).await;
        assert!(r.headers().get(CONTENT_ENCODING).is_none());
        assert_eq!(bytes(r).await, b"new content");
        // A missing file is still the file service's 404, also under a packed path's prefix.
        assert_eq!(
            ask(&app, "/nope.wasm", Some("br")).await.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            ask(
                &app,
                "/fonts/../app-1a2b3c4d5e6f7a8b_bg.wasm%00",
                Some("br")
            )
            .await
            .headers()
            .get(CONTENT_ENCODING),
            None
        );
    }

    #[test]
    fn one_table_per_folder() {
        let a = table("/nonexistent-packed");
        let b = table("/nonexistent-packed");
        assert!(Arc::ptr_eq(&a, &b));
    }
}
