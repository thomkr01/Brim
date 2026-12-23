# A post named the job kind and pointed at a log nobody can open
"Action: `verify_grant_all`. Error: see logs. Gave up after 5 tries, do it by hand." told a server's staff nothing. Root cause: the post took the kind and the error as the code has them, and the Overview had its own list of words, which missed most kinds.
*Avoid:* a new job kind gets its line in `brim_core::job_words::WORDS`: what did not happen and what to do. The post and the Overview both read it. A text for people never says "see logs"; `http_err::why` and `scheduler::cause` answer in plain words.
*Check:* `every_job_kind_has_everyday_words` (lifecycle_tests.rs) reads every arm of the scheduler and fails on a kind without words, and on words without a kind.
