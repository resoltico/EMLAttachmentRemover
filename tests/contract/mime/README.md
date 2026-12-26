# MIME acceptance corpus

Each synthetic message in `inputs/` has a TOML expectation of the same stem in
`expected/`. Files in `inputs/` and `golden/` preserve line endings and all other
bytes. Add a case only when it protects a distinct property. Name that property
in `protects` and record changed outcomes or facts in `changed_from_v13`.

- `outcome = "edited"` requires a byte-exact `golden/<case>.eml`, a note anchor
  (`append`, `wrap` or `replace_root`) and `[[removed]]` entries in source order.
  Each entry gives the dotted `section`, `content_type`, optional `filename`,
  `reason`, `encoded_bytes` and optional `decoded_bytes`. Where relevant,
  `stripped_fields` lists stale fields removed from the copy.
- `outcome = "no_change"` requires no copy. `outcome = "refused"` requires no
  copy and specifies the `refusal` code. A limit case can also declare
  `[limit]` with the protocol `kind` and inclusive `max`.
- `[[kept]]` records attachment-like parts that stay. `[warning]` records
  whether the case has the attachments-kept warning.

Every edited golden owns the exact removal note bytes. Section indices refer to
source order, including for embedded messages. A root kept record uses an empty
section. If a case changes from the baseline expected result, its expectation
states why.

Cases 84–95 reproduce the audit's name handling, note overflow, MIME limits,
note-like source text and retained body or related content. The overflow and
copy-growth inputs use large part counts. Other audit inputs fit within 64 KiB.

Run the pure preparation suite and qualify the executable with Python 3.11 or
later available to the smoke script:

```sh
cargo test -p eml-message --test preparation -- --nocapture
bash scripts/smoke-cli.sh /absolute/path/to/emlattachmentremover tests/contract/mime
bash scripts/smoke-cli.sh --self-test
```

The pure suite verifies fixed-point behavior. The smoke harness also checks
protocol results, artifact identity and mutation controls. See the [MIME
policy](../../../docs/mime.md).
