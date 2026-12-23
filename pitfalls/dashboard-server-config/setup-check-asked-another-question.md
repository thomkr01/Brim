# The setup check said yes and the start said no, again and again

The check before a setup planned with the saved settings, the start with the choices of the page. A choice that stops the setup (a role Brim may not give, Website without captcha keys) passed the check, so the start showed the block, the block screen asked the check again after 4 seconds, and so on.

*Avoid:* `wizard/auto-setup/check` is a POST with the same body as the start, and the page builds that body in one place (`asked` in `ui/src/setup.rs`).

*Check:* the test `picked_settings_get_the_checks_of_a_save` (crates/dashboard/src/auto_setup/runs.rs), and "1-click" in `tests/e2e/setup.js` compares the two bodies.
