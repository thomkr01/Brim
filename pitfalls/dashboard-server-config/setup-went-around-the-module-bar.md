# A Trusted Admin turned on a module that only the owner may

Setup turned the modules it needs on by itself, after the picked settings had their checks. So a switch that was refused a moment before went on all the same.

*Avoid:* every change of a section in a setup goes through `Design::section`, the module switches too (`Design::turn_on`). Each switch is a change of its own, so one refusal stops no other, and the result says who can.

*Check:* the test `a_module_switch_of_the_owner_stays_as_it_is` (crates/dashboard/src/auto_setup/runs.rs).
