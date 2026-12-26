# A web address had a wrong end

When: You build an API address from parts.
Do: Use the one helper; an empty path adds no slash.
Why: The server knows only the address without it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A call to the list URL ended with a slash

`act(String::new(), ..)` built `{base}/`; the server routes list and start on `{base}` and answered 405, so Start from a form did nothing. *Avoid:* build an API URL from parts with one helper that never leaves a trailing slash (empty path: no slash); let the browser test press the button that starts the thing.
