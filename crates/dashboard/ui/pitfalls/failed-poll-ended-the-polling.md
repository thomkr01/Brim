# One failed request ended the reading again

While a setup runs, the Overview reads the score again every 20 seconds. The timer was set only after a good answer, so one failed request left "Setup is running" on the page for ever.

*Avoid:* what asks again by a timer sets the timer in the failed case too.

*Check:* the `Err` arm of the score in `pages.rs` sets `stale` while `setup_runs`.
