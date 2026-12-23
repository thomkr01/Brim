# Two setup tests used one server

`a_run_cut_at_any_call_goes_on_and_makes_nothing_twice` takes one server for each write of a setup, number 100 and up. Another test used number 101. A new world first deletes what its server had, so now and then the run of the cut test was gone in the middle, with the state "none".

*Avoid:* a server number belongs to one test, also when a test takes a range of them. `World::new` fails when a number is used twice, so the full run says it each time and not by chance.

*Check:* the message "two tests use world" in a full run of the dashboard tests.
