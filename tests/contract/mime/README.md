# MIME acceptance corpus

Each input has exactly one independent entry in [outcomes.txt](outcomes.txt).
An edited row lists the removed outer sections in source order and requires a byte-exact
[golden](golden). It can append ` | ` and a JSON object with expected
`stripped_fields`, per-section `removed` metadata in the same order, and
`retention` fields to compare. When omitted, `stripped_fields` must be empty.
A no_change row requires no output. A refused row names the
expected error code. Run [exact CLI smoke](../../../scripts/smoke-cli.sh) against
the unpacked executable. The pure preparation suite checks the same bytes,
including fixed points, before filesystem publication.

The original 01–37 cover source transport, admission and MIME shapes. Cases
38–44 add real-pixel related resources with a calendar event, a mixed resource
conflict, equivalent 8-bit and Base64 forwards, a standalone image, an
all-attachment refusal and trailing bytes. Goldens preserve the whole surviving
outer entities. Case 38 also checks removal of a stale root header without
changing the golden. Mock media in fixtures 02/03 only test MIME structure.
Cases 45–48 distinguish malformed unquoted disposition parameters from valid
quoted parameters and verify two removals around a surviving entity.
Run `bash scripts/smoke-cli.sh --self-test` to exercise negative controls for the
manifest, result facts, and artifact identity. `cargo xtask lint` runs the same
self-test.

Files are synthetic. MIME fixtures are stored as bytes without line-ending
normalization. A mail client can behave differently from a byte-level parser.
