# Pitfalls

Technical mistakes that already happened in Brim and were fixed. One file holds one kind of mistake, with every case of it: `pitfalls/<area>/<kind>.md`, and `crates/dashboard/ui/pitfalls/<kind>.md` for the web app.

## How to use

Before you change code, run this command and read each line. Open the files that match what you are about to do, in any area, because one kind of mistake comes back in other areas. Many mistakes of the web app compile with no warning and still break the page.

```
grep -r '^When:' pitfalls crates/dashboard/ui/pitfalls
```

A file begins with `# <title>` and these lines:

- `When:` what somebody is about to do when the mistake can happen, in at most 20 words.
- `Do:` what to do instead.
- `Why:` the cause that the cases share.
- `Check:` the check that stops the mistake and where it runs, or `none, because` and the reason.
- `Seen:` the parts of Brim where it happened.

Below `## Cases` stands each case under `### <title>`: what went wrong and its cause, how to avoid it, and its test. The first lines are enough for most changes. Read the cases when your change is close to one.

## After you fix a bug

1. Search for a kind that fits. If there is one, add your case to that file in alphabetical order, and make `When:` and `Do:` cover it too. If there is none, make a new file.
2. A kind that comes back needs a check. The best fix makes the mistake impossible, for example with one shared function. The next best is a test or a script that fails on it in CI. See it fail on the old code first.
3. When a check covers the whole kind, remove the file and write the reason at the check.

`tools/pitfalls-check.mjs` (CI job `check`) checks the form.

## Always read

- **When you fix a bug, search the whole codebase for the same mistake and for similar ones, and fix every place, not only the one that was reported.** Name in the entry where else it was found.
- A bot path is never weaker than its dashboard twin. An action never needs less than the permit perm of the effect it has.
- `brim_antinuke::DANGEROUS_PERMS` is the one list of dangerous Discord permissions. A feature that judges a permission dangerous reads it, never a list of its own.
- Never edit an old migration, not even a comment. Write a new one.
- Do not rely on the order of two gateway events.
- A message Brim posts never has a typed Unicode emoji. Use a constant from `crates/logging/src/emoji.rs`.
- A write that is not protection asks the one rule "Brim is protecting now" first: `brim_core::protect::why` (dashboard `sections::not_protecting`, bot `protecting::now`). Never write a check of its own.
