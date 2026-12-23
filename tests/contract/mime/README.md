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
  copy and specifies the `refusal` code.
- `[[kept]]` records attachment-like parts that stay. `[warning]` records
  whether the case has the attachments-kept warning.

Cases marked `pending = "WP1"` specify recursive policy outcomes and are listed
separately by both runners. Their byte counts and goldens are added when the
recursive policy produces copies. The baseline `retention` assertions apply
until the protocol represents individual kept parts.

Run the pure preparation suite and qualify the executable with Python 3.11 or
later available to the smoke script:

```sh
cargo test -p eml-message --test preparation --test equivalence -- --nocapture
bash scripts/smoke-cli.sh /absolute/path/to/emlattachmentremover tests/contract/mime
bash scripts/smoke-cli.sh --self-test
```

The pure suite verifies fixed-point behavior. The smoke harness also checks
protocol results, artifact identity and mutation controls. See the [MIME
policy](../../../docs/mime.md).
