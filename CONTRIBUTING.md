# Contributing to Brim

Thank you for your help. This page tells you how to make a change that is easy to accept.

## Where to start

- **Bugs, ideas and other things:** open an [issue](https://github.com/thomkr01/Brim/issues/new/choose). Pick the form that fits: Bug, Idea or Other. The form asks the questions we need.
- **Questions:** ask on the [Brim Discord server](https://discord.gg/tWnpKSZxPA).
- **Security problems:** never in public. Read [SECURITY.md](SECURITY.md).
- **Something to work on:** an open issue is fine. If it is big, say in the issue that you work on it. Then two people do not build the same thing.

## Before you write code

1. Start from today's `main`. Fixes land often.
2. Check that the work is still open. Search the open and the recent pull requests and the issues for the same change. If someone did it, stop. If someone did part of it, do only the rest.
3. Read `MAP.md`. It shows where things are. Read the part of `PITFALLS.md` for the area you change.
4. Find the cause before the fix. Say in the pull request what the cause was.

## Build and test

[docs/development.md](docs/development.md) shows how to build Brim and run the tests. Run the tests of the part you changed. Add a test for logic that can break.

Never point the tests at a real database. They refuse a database whose name does not end in `_test`.

## The change

- **One change in one pull request.** Do not refactor, rename or tidy beside it.
- **Do not reformat lines you did not change.**
- **Touch only the files of the change.** Keep notes, plans, screenshot folders and tool settings out of the commits.
- **No new dependency** without asking in the issue first.
- **A new setting is off by default**, unless the change fixes something. It has its own switch on a settings page.
- **A protection must never get weaker.** A change that turns a protection off needs a clear reason in the pull request.
- **Keep `MAP.md` true.** When a change moves, adds or removes a thing in the map, update its line in the same change.
- **Keep the README and its page in `docs/` true.** When a visitor can see the change, update them in the same change.
- **A bug you fix goes into `PITFALLS.md`** with its cause.
- **Words in the dashboard** are short and plain. Pictures of a visible change must come from the real dashboard.

## Commits

Every commit of your pull request lands in the history as it is. Nothing is squashed. So each commit title must be:

- short, under 72 characters,
- in plain English,
- about what changed for the person who uses Brim, for example "The tab menu has Open in terminal".

Squash your work-in-progress commits before you ask for a review. Titles such as "fix review comments" or "wip" are not accepted.

## The pull request

Fill in the template. Say what was wrong, what you changed, how you tried it, and what you did not try. A picture helps for anything visible. Link the issue.

If a test fails, run it on a clean `main` first. If it fails there too, say so in the pull request. Do not skip, loosen or delete a test to get a green check.

## How a change lands

`main` moves forward only by a fast-forward to a commit whose checks passed. There are no merge commits, and nothing is squashed. GitHub then shows the pull request as merged.

The owner's own work goes the same way. A push to a branch named `feat/...`, `fix/...`, `docs/...`, `chore/...` or `join/...` opens a pull request for it (`.github/workflows/open-pr.yml`), so every change has a page to find and compare. A `join/...` branch puts finished branches in one line to land them together. When their commits reach `main` with a new hash, their own pull requests close with a note that names those commits.

## Tools

Use any tool you like. Every change follows the same rules, and you answer for every line of it. The checks run on every pull request.

## Credit

Your commits land under your own name. So GitHub lists you as a contributor. Each line of a release note names its pull request and thanks the people who made it.

## License

Brim's code is under the [Apache License 2.0](LICENSE). When you send a pull request, you agree that your change is under the same licence. The Brim name, mascot and artwork are not part of it: see [NOTICE](NOTICE).
