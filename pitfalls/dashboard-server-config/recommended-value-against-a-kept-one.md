# "Use Setup wizard values" was refused each time with Website

Website needs the Action Nothing. The recommended Action is Kick. With Website kept, the Fix still wrote Kick, and the save was refused. "Turn on" of Verification had the same fault.

*Avoid:* a recommended value that depends on another setting is judged with the value that setting ends up with. Every code that fills verification calls `security_setup::website` after it.

*Check:* the tests `a_kept_website_keeps_its_action` (security_setup.rs) and `the_fix_turns_on_a_verification_with_website` (auto_setup/runs.rs).
