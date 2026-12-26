# A text named another Discord bot

When: You write code, comments, docs, commits or texts that compare Brim with something.
Do: Say what the rule is, not which bot has it. Search the diff before a push.
Why: A name was the shortest way to explain it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs.

## Cases

### Another Discord bot was named in Brim text.

Rule: never name another Discord bot anywhere Brim text lands: code, comments, docs, commit messages, PR text, issues. Say what the rule is, not where it comes from. *Avoid:* before a commit or PR, check `git diff origin/main` and `git log origin/main..HEAD` for the names of other bots.
