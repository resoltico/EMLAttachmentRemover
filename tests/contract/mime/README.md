# MIME contract fixtures

Inputs 01–14 and the disposition corpus cover body retention, attachment
classification and supported/refused MIME structures; exact golden bytes define
successful copies.

Release smoke discovers every input. An input has one matching file under
`golden/` or one line in [outcomes.txt](outcomes.txt). `unchanged` expects a
copy byte-for-byte identical to its input. `refused` expects exit 1 and no copy.
The smoke compares every original with its input fixture.

| Input | Expected result |
|---|---|
| 15-mailbox-export | MAILBOX_FILE; no copy |
| 16-content-after-end | Exact golden; attachment and after_message_end removals |
| 17-leading-bom | Exact golden with the BOM preserved and one PDF removed |
| 18-incomplete-multipart | MALFORMED; damaged-email explanation; no copy |
| 19-mixed-line-ending-epilogue | Exact golden; one 2-byte after_message_end removal; enclosing framing unchanged |

Preambles remain unchanged. Single-message From envelopes remain supported.

Cases 20–22 remove later named text leaves. Cases 23–25 retain named text in
body position byte-exact. Cases 26–28 preserve prefixes in outer and forwarded
roots. Case 29 refuses a forwarded mailbox and identifies its section.

| Body-position fixture | Expected |
|---|---|
| 30-alternative-named-plain | Both alternatives retained byte-exact |
| 31-alternative-named-pair | Both named alternatives retained byte-exact |
| 32-first-inline-filename | Inline named plain body retained, PDF removed |
| 33-first-content-type-name | Named plain body retained, PDF removed |
| 34-later-log-and-pdf | Unnamed body retained, named log and PDF removed |
| 35-first-explicit-attachment | First part removed, unnamed HTML retained |
| 36-first-nested-alternatives | Both nested alternatives retained, PDF removed |
| 37-named-related-root | Named root selected by start, named sibling removed |
