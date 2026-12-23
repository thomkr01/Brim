# Website was offered where nobody can verify there

Website needs captcha keys on the machine that runs Brim. Without them the setup still offered it, turned it on, and nobody could get in. The recommended Action Kick was also refused with Website, so the verification settings were not saved at all.

*Avoid:* the schema leaves Website out while `verify::keys()` has nothing, but for a server that has it saved (`sections::no_website`), and a setup with it is blocked. One function sets its Action to Nothing for the page and the server (`wizard::website`).

*Check:* the tests `website_is_not_offered_without_captcha_keys` and `picked_settings_get_the_checks_of_a_save` (crates/dashboard/src/auto_setup/runs.rs), `website_has_no_action` (ui/src/wizard.rs), and "Website" in `tests/e2e/setup.js`.
