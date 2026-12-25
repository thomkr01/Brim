# A test measured how fast the machine was

`many_servers_heavy_jobs_run_together_and_before_waiting_form_answers` compared real time with a limit, to prove that the scans of several servers run together. On a busy machine the scans did run together, but took longer than the limit, and the test failed.

*Avoid:* a test proves what runs together, or what goes first, by the state and not by a clock. Let the stand-in for Discord keep the requests waiting (`Mock::hang`), then count who waits there (`Mock::hung`). A time limit in a test is only there to end a test that hangs.

*Check:* the same test, with no limit of its own.
