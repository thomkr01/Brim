# The page of a login that was never finished stayed for the next login

`login` set the cookie `login_next` when the address named a page, and never removed it when it did not. A person who left a login for web verification half way, and then logged in from the front page, came to the verification page with the one hour session that opens nothing else.
*Avoid:* every trip to Discord starts with `auth::start`, which sets or removes both cookies.
*Check:* `an_invite_comes_back_to_the_setup_of_the_added_server` in `crates/dashboard/src/auth.rs` starts with an old `login_next`.
