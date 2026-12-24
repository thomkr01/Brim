//! Releases and the builds of their images, read from GitHub's answers. One copy for the dashboard's
//! Update page and the MCP server's `status`.
use serde::Serialize;
use serde_json::Value;

const GITHUB_API: &str = "https://api.github.com/repos/thomkr01/Brim/";

/// The GitHub API of the repository whose builds a server installs. The browser sweep puts its mock
/// in its place with `BRIM_GITHUB_API`.
pub fn api(path: &str) -> String {
    let base = base(std::env::var("BRIM_GITHUB_API").ok());
    format!("{base}{path}")
}

/// `over` when it is a mock on this machine, else GitHub.
fn base(over: Option<String>) -> String {
    // Only a port may stand before the path: "127.0.0.1:80@host" names another machine.
    let local = |v: &String| {
        v.strip_prefix("http://127.0.0.1:")
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(port, _)| port.parse::<u16>().is_ok())
    };
    over.filter(|v| local(v) && v.ends_with('/'))
        .unwrap_or_else(|| GITHUB_API.into())
}

/// The Images runs, newest first. Only `workflow_run` runs: those run images.yml as it is on main,
/// whatever branch or tag started them, and Images runs only for release tags. Not
/// `status=success`: GitHub's filtered list left out a finished run for over 15 minutes, so the page
/// showed an older build as the newest (PITFALLS).
pub const IMAGES_RUNS: &str = "actions/workflows/images.yml/runs?event=workflow_run&per_page=100";
/// The newest releases with their texts.
pub const RELEASES: &str = "releases?per_page=30";

/// A release tag: v, then three numbers (v1.2.3).
pub fn is_version(v: &str) -> bool {
    v.strip_prefix('v').is_some_and(|n| {
        let parts: Vec<&str> = n.split('.').collect();
        parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// A full commit id.
pub fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The numbers of a version, to sort by (v1.10.0 is after v1.9.0).
pub fn version_key(version: &str) -> Vec<u64> {
    version
        .trim_start_matches('v')
        .split('.')
        .map(|n| n.parse().unwrap_or(u64::MAX))
        .collect()
}

/// The release and commit an Images run published, from its title ("Release v1.2.3 at <sha>").
/// Not the run's head_sha: for a run started by CI finishing, that is main's tip when it was
/// queued, so an older commit whose CI finished last showed as the newest (PITFALLS: update loop).
pub fn published(title: &str) -> Option<(&str, &str)> {
    let (version, sha) = title.strip_prefix("Release ")?.split_once(" at ")?;
    (is_version(version) && is_sha(sha)).then_some((version, sha))
}

/// One Images run of a release.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageRun {
    pub version: String,
    pub sha: String,
    pub at: Value,
    /// None while the run goes on.
    pub ok: Option<bool>,
}

/// The Images runs of releases in GitHub's answer, in its order (newest first). Builds of main from
/// before releases ("Images for <sha>") are left out.
pub fn image_runs(r: &Value) -> Vec<ImageRun> {
    r["workflow_runs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|run| {
            let (version, sha) = published(run["display_title"].as_str()?)?;
            Some(ImageRun {
                version: version.into(),
                sha: sha.into(),
                at: run["created_at"].clone(),
                ok: run["conclusion"].as_str().map(|c| c == "success"),
            })
        })
        .collect()
}

/// The tags of the published releases in GitHub's answer (drafts have no tag yet).
pub fn release_tags(r: &Value) -> Vec<String> {
    r.as_array()
        .into_iter()
        .flatten()
        .filter(|rel| rel["draft"] != true)
        .filter_map(|rel| rel["tag_name"].as_str().filter(|t| is_version(t)))
        .map(String::from)
        .collect()
}

/// Where the images of the newest release are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Images {
    /// All four images are published: the Update page offers the release.
    Ready,
    /// CI checks the release; the images are built after it.
    Checks,
    /// The images are being built.
    Building,
    /// The last build of the images stopped without publishing them.
    Failed,
}

/// The newest release, from the releases and the Images runs, and where its images are. A release
/// shows in the runs once its images build starts, and in the releases list before that (as fresh as
/// the caller's copy of that list).
/// None when neither names a release.
pub fn newest(tags: &[String], runs: &[ImageRun]) -> Option<(String, Images)> {
    let version = tags
        .iter()
        .map(String::as_str)
        .chain(runs.iter().map(|r| r.version.as_str()))
        .max_by_key(|v| version_key(v))?
        .to_string();
    // The newest run counts: a run started again after a fail is building. A passed run of the same
    // commit makes it ready (a re-run of a published release); one of another commit does not.
    let images = match runs.iter().find(|r| r.version == version) {
        None => Images::Checks,
        Some(last)
            if runs
                .iter()
                .any(|r| r.version == version && r.sha == last.sha && r.ok == Some(true)) =>
        {
            Images::Ready
        }
        Some(last) if last.ok.is_none() => Images::Building,
        Some(_) => Images::Failed,
    };
    Some((version, images))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_local_mock_replaces_github() {
        let local = "http://127.0.0.1:9100/github/";
        assert_eq!(base(Some(local.into())), local);
        for other in [
            "https://example.com/",
            "http://127.0.0.1.example.com/",
            "http://127.0.0.1:80@example.com/",
            "",
        ] {
            assert_eq!(base(Some(other.into())), GITHUB_API);
        }
        assert_eq!(base(None), GITHUB_API);
    }
    use serde_json::json;

    fn run(v: &str, conclusion: Value) -> Value {
        json!({"display_title": format!("Release {v} at {}", "a".repeat(40)), "created_at": "1", "conclusion": conclusion})
    }

    #[test]
    fn the_published_release_comes_from_the_run_title() {
        let sha = "0d89861a4e8d47d58ee773cc5ea1e4fff8fc3810";
        assert_eq!(
            published(&format!("Release v1.20.3 at {sha}")),
            Some(("v1.20.3", sha))
        );
        // Builds of main from before releases, other tags and anything else give no release.
        assert_eq!(published(&format!("Images for {sha}")), None);
        assert_eq!(published("Images"), None);
        assert_eq!(published("Release v1.0.0 at 0d89861"), None);
        assert_eq!(published(&format!("Release v1.0.0 at {sha}x")), None);
        for v in [
            "v1.0",
            "1.0.0",
            "v1.0.0-rc1",
            "v1..0",
            "va.b.c",
            "v1.0.0.0",
            "feature-x",
        ] {
            assert_eq!(published(&format!("Release {v} at {sha}")), None, "{v}");
        }
    }

    #[test]
    fn the_newest_release_says_where_its_images_are() {
        let tags = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let runs = |r: Vec<Value>| image_runs(&json!({"workflow_runs": r}));
        let ok = json!("success");
        let done = runs(vec![run("v1.9.0", ok.clone())]);
        // A release whose images are out, also when the releases list is older than the runs.
        assert_eq!(
            newest(&tags(&["v1.9.0"]), &done),
            Some(("v1.9.0".into(), Images::Ready))
        );
        assert_eq!(newest(&[], &done), Some(("v1.9.0".into(), Images::Ready)));
        // A new release with no images run yet: CI checks it first. v1.10.0 is after v1.9.0.
        assert_eq!(
            newest(&tags(&["v1.10.0", "v1.9.0"]), &done),
            Some(("v1.10.0".into(), Images::Checks))
        );
        // Its run goes on, stopped, or was started again after a stop (newest run first).
        let going = runs(vec![run("v1.10.0", Value::Null), run("v1.9.0", ok.clone())]);
        assert_eq!(newest(&[], &going).unwrap().1, Images::Building);
        let stopped = runs(vec![
            run("v1.10.0", json!("cancelled")),
            run("v1.9.0", ok.clone()),
        ]);
        assert_eq!(newest(&[], &stopped).unwrap().1, Images::Failed);
        let again = runs(vec![
            run("v1.10.0", Value::Null),
            run("v1.10.0", json!("failure")),
        ]);
        assert_eq!(newest(&[], &again).unwrap().1, Images::Building);
        // A tag moved to another commit: the passed run of the old commit does not count.
        let mut moved = runs(vec![
            run("v1.10.0", Value::Null),
            run("v1.10.0", json!("success")),
        ]);
        moved[0].sha = "b".repeat(40);
        assert_eq!(newest(&[], &moved).unwrap().1, Images::Building);
        // A re-run of an older release does not hide a published newer one.
        let rerun = runs(vec![run("v1.9.0", Value::Null), run("v1.10.0", ok)]);
        assert_eq!(newest(&[], &rerun), Some(("v1.10.0".into(), Images::Ready)));
        // Drafts and other tags are no releases; no release at all is None.
        let rel = json!([{"tag_name": "v2.0.0", "draft": true}, {"tag_name": "nightly"}, {"tag_name": "v1.0.0"}]);
        assert_eq!(release_tags(&rel), ["v1.0.0"]);
        assert_eq!(newest(&[], &[]), None);
    }
}
