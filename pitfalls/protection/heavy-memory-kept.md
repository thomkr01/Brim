# A big list or model stayed in memory twice

When: You load a model, a large list or a scan result into memory.
Do: Keep one compact form (`fst::Set`, embedded bytes read in place), build it off the async threads, and call `mem::release_freed_memory` after a large one-time allocation. Key file results by SHA-256.
Why: Freed heap stays with the process, and copies add up.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters.

## Cases

### The domain blocklists held one string per domain and grew with every refresh.

`SiteList` kept about 1.14 million `String`s in a `HashSet`: about 100 MB, and each 12-hour refresh left freed fragments in glibc's heap (102 -> 178 -> 181 -> 213 MB over refreshes). Even a compact block grew to 110 MB without a trim, because glibc raises its mmap threshold after the first big free and keeps big parse buffers in the heap. *Avoid:* a list of this size is one compact structure (`fst::Set`, built from sorted unique keys on `spawn_blocking`), never a collection of small allocations; a periodic reload that frees big buffers calls `malloc_trim(0)` after the swap (`mem::release_freed_memory`). Not an allocator swap (mimalloc grew more). Numbers: tommybot-data `bot-memory-2026-11-18/methods.md`.

### The image-scan model held 103 MB, most of it freed heap and a second copy of its own bytes.

Loading the model left ~37 MB of freed buffers in glibc's heap, each scan ~20 MB more, and the 24 MB `include_bytes!` copy stayed resident although tract keeps its own weights. Measured 103 -> 43 MB with both released. *Avoid:* a one-off big allocation (model load, a scan, a list refresh) is followed by `mem::release_freed_memory`; embedded data copied at startup is released with `mem::drop_file_pages` (it discards clean file pages only; a later read reloads them; tests: `mem::tests`, `nsfw::tests::bundled_model_is_the_pinned_one...`). Not an allocator swap (mimalloc 133 MB, jemalloc 98 MB), not unload-when-idle (26 MB more for ~150 ms on the next image), not a quantised or f16 model (8x slower, or does not run). Numbers: tommybot-data `optimise-2026-11-18/results.md`.

### The QR check decoded a reposted image again every time.

A 12 MP photo costs ~250 ms and ~100 MB of transient memory to decode; a spam flood of the same file paid it per post. *Avoid:* a result cache for pure per-file work is keyed by the SHA-256 of the bytes (never a fast hash: a crafted collision would let a scam image reuse a clean image's result), holds only results that depend on the bytes alone (the QR decode reads nothing from the server's settings, so it is valid for every server), and is bounded in count and age (`qr::CODES`: 2,000 entries, 1 hour, 16 KB of text per entry; tests: `qr::tests`). The NSFW scan results already follow this (`Scanner::cache`).
