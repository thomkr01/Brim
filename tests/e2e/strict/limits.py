"""Rate limits and made faults. Both are off until a test turns them on: the real numbers change and
are not in the docs (topics/rate-limits: "rate limits should not be hard coded")."""
import math
import time


def template(path):
    """`/guilds/1/roles/2` as `/guilds/*/roles/*`; a webhook's token counts as an id."""
    parts = path.split("?")[0].split("/")
    hook = len(parts) > 3 and parts[1] == "webhooks"
    return "/".join("*" if p.isdigit() or (hook and i == 3) else p for i, p in enumerate(parts))


def matches(routes, method, path):
    """A route is `METHOD /path` with `*` for each id, or `*` for all, or `METHOD *`."""
    return any(r in ("*", f"{method} *", f"{method} {template(path)}") for r in ([routes] if isinstance(routes, str) else routes))


class Limits:
    def __init__(self):
        self.set({})

    def set(self, spec):
        """`{"buckets": [{"routes": [..], "limit": 2, "per": 1.0, "scope": "user"}], "global": {"limit": 50, "per": 1}}`.
        Named routes share one bucket; under `*` each route has its own. Limit 0 refuses at once for `per` seconds."""
        self.buckets = spec.get("buckets") or []
        self.all = spec.get("global")
        self.windows = {}

    def _take(self, key, limit, per):
        """(whether the call may pass, calls left, seconds to the reset)."""
        now = time.monotonic()
        start, used = self.windows.get(key, (now, 0))
        over = now >= start + per
        if limit == 0:
            # Held once for `per` seconds; after that the way is open.
            self.windows[key] = (start, 0)
            return over, 1, max(0.0, start + per - now)
        if over:
            start, used = now, 0
        ok = used < limit
        self.windows[key] = (start, used + ok)
        return ok, max(0, limit - used - 1), max(0.0, start + per - now)

    def check(self, method, path):
        """(headers, body of the 429 or None) for this call: topics/rate-limits, "Header Format" and
        "Exceeding A Rate Limit"."""
        if self.all:
            ok, _, reset = self._take("global", self.all["limit"], self.all["per"])
            if not ok:
                return {"X-RateLimit-Global": "true", "X-RateLimit-Scope": "global", "Retry-After": self._ceil(reset)}, self._body(reset, True)
        for n, b in enumerate(self.buckets):
            if not matches(b["routes"], method, path):
                continue
            # Limits count per top-level resource: the guild, the channel or the webhook with its token.
            parts = path.split("?")[0].split("/")
            major = "/".join(parts[1:4] if parts[1] == "webhooks" else parts[1:3])
            wide = any(r.endswith("*") and "/" not in r for r in ([b["routes"]] if isinstance(b["routes"], str) else b["routes"]))
            name = f"{method} {template(path)}" if wide else str(n)
            ok, left, reset = self._take((n, name, major), b["limit"], b["per"])
            h = {"X-RateLimit-Limit": str(b["limit"]), "X-RateLimit-Remaining": str(left),
                 "X-RateLimit-Reset": f"{time.time() + reset:.3f}", "X-RateLimit-Reset-After": f"{reset:.3f}",
                 "X-RateLimit-Bucket": f"{abs(hash((n, name))):016x}"}
            if ok:
                return h, None
            scope = b.get("scope", "user")
            return {**h, "X-RateLimit-Scope": scope, "Retry-After": self._ceil(reset)}, self._body(reset, False, scope)
        return {}, None

    @staticmethod
    def _ceil(s):
        # The docs' example answers whole seconds here (65 for 64.57).
        return str(math.ceil(s))

    @staticmethod
    def _body(reset, everywhere, scope="user"):
        what = "The resource is" if scope == "shared" else "You are"
        return {"message": f"{what} being rate limited.", "retry_after": round(reset, 3), "global": everywhere}


class Faults:
    """`{"routes": "POST /guilds/*/roles", "nth": 2, "times": 1, "status": 500, "code": 0, "delay": 1.5, "drop": true, "after": true}`:
    from the nth such call, so often (null: for good). `delay` alone answers late; `drop` closes the
    connection with no answer; `after` carries the call out first, so only its answer is lost."""

    def __init__(self):
        self.list = []

    def set(self, specs):
        self.list = [{**s, "seen": 0} for s in specs]

    def hit(self, method, path):
        out = None
        for f in self.list:
            if matches(f["routes"], method, path):
                f["seen"] += 1
                first, times = f.get("nth", 1), f.get("times", 1)
                if out is None and f["seen"] >= first and (times is None or f["seen"] < first + times):
                    out = f
        return out
