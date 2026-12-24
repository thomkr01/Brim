"""The GitHub answers the Update page reads, fixed, so the page shows the same rows on every run."""

# Newest first. Versions with one and two digits, so the order is by number and not by text.
VERSIONS = ["v2.10.0", "v2.9.1", "v2.9.0", "v2.1.0", "v2.0.11", "v2.0.10", "v2.0.9", "v2.0.0",
            "v1.10.0", "v1.9.0", "v1.0.1", "v1.0.0"]
SHAS = [f"{i + 1:040x}" for i in range(len(VERSIONS))]
AT = [f"2026-01-{len(VERSIONS) - i:02d}T12:00:00Z" for i in range(len(VERSIONS))]
LONG = "\n".join(f"- **New:** A change with a text long enough to wrap on a narrow screen, number {n}. (#{n})"
                 for n in range(1, 31))


def body(i, version):
    return f"## Brim {version}\n\nIntro.\n\n### Fixes\n" + (LONG if i == 0 else "- **Fixed:** One short line.")


def releases():
    out = [{"tag_name": v, "draft": False, "prerelease": False, "body": body(i, v)} for i, v in enumerate(VERSIONS)]
    # Not a release tag (v1.2.3), so the page leaves it out.
    return [{"tag_name": "v3.0.0-rc.1", "draft": False, "prerelease": True, "body": "A test build."}, *out]


def runs():
    return {"workflow_runs": [{"display_title": f"Release {v} at {sha}", "created_at": at, "conclusion": "success"}
                              for v, sha, at in zip(VERSIONS, SHAS, AT)]}


def compare():
    """Oldest build to newest: one change for each release."""
    commits = [{"sha": sha, "commit": {"message": f"Change in {v} (#{i + 1})"}}
               for i, (v, sha) in enumerate(reversed(list(zip(VERSIONS, SHAS))))]
    return {"status": "ahead", "total_commits": len(commits), "commits": commits, "files": []}


def get(path):
    """The answer for `path` below the repository, without its query."""
    if path == "releases":
        return 200, releases()
    if path == "actions/workflows/images.yml/runs":
        return 200, runs()
    if path.startswith("compare/"):
        return 200, compare()
    return 404, {"message": "Not Found"}
