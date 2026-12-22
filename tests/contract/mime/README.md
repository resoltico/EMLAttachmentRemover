# MIME acceptance corpus

Each synthetic input has one independent expectation in
[outcomes.txt](outcomes.txt). Inputs and goldens are stored byte for byte,
including line endings.

- `edited` names the removed outer sections in source order and requires a
  byte-exact [golden](golden). An optional JSON object after ` | ` can specify
  `stripped_fields`, per-section `removed` metadata and `retention` facts.
  Without optional metadata, the expected `stripped_fields` list is empty.
- `no_change` requires no copy.
- `refused` names the expected error code and requires no copy.

The corpus covers transport envelopes, header and disposition syntax, boundary
length and character rules, message and compound entities, embedded resources,
calendar alternatives, and opaque forwarded content. It also checks stale
header removal, exact retained ordering, trailing-content refusals and
attachment filename spellings, including raw bytes, malformed encoding and
unquoted parameters. Mock media in fixtures 02 and 03 exercise MIME structure.

Run the suite against the executable you intend to verify:

```sh
bash scripts/smoke-cli.sh /absolute/path/to/emlattachmentremover tests/contract/mime
bash scripts/smoke-cli.sh --self-test
```

The smoke harness checks manifest, result facts and artifact identity. The
pure preparation suite verifies the same goldens and checks that a prepared
copy needs no further edits. See the [MIME policy](../../../docs/mime.md).
