# MIME field regressions

Inputs 01–14 and the disposition corpus cover body retention, attachment
classification and supported/refused MIME structures; exact golden bytes define
successful copies.

| Input | Expected result |
|---|---|
| 15-mailbox-export | MAILBOX_FILE; no copy |
| 16-content-after-end | Exact golden; attachment and after_message_end removals |
| 17-leading-bom | Exact golden with the BOM preserved and one PDF removed |
| 18-incomplete-multipart | MALFORMED; damaged-email explanation; no copy |
| 19-mixed-line-ending-epilogue | Exact golden; one 2-byte after_message_end removal; enclosing framing unchanged |

Preambles remain unchanged. Single-message From envelopes remain supported.

Cases 20–23 remove named text leaves and preserve the unnamed body against the
golden copies. Case 24 refuses the only named text part with `NO_BODY`. Case 25
keeps the named root body. Cases 26–28 preserve prefixes in outer and forwarded
roots. Case 29 refuses a forwarded mailbox and identifies its section.
