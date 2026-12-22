# MIME policy

Remove Attachments edits only the outer envelope of a message whose root is
`multipart/mixed`. Check and Create inspect the same scope. An admitted root of
any other type has no removable attachments under this operation.

Within an outer mixed envelope, one valid `Content-Disposition: attachment`
on a direct child authorizes removal of that complete entity. A `Content-ID` or
`Content-Location` header, even with an empty value, keeps that entity as a
possible embedded resource. Inline parts, filename-only parts and parts with
unrecognized dispositions also stay. If an edit would leave no direct child
with an absent or inline disposition, it is refused as `NO_SAFE_COPY`.
The disposition word determines whether a part is an attachment. Filename
parameters supply display metadata. Unusual spelling or invalid filename
encoding can leave a name escaped or unavailable while the attachment is
still eligible for removal.

Surviving MIME entities stay byte for byte, including nested mixed and related
compounds, calendar alternatives, signed or encrypted wrappers, and forwarded
messages. Their interiors are opaque. An attached wrapper that independently
qualifies for removal is removed whole. HTML, its references and resource bytes
are preserved as supplied. Mail clients may display the message differently and
may fetch remote content according to their settings.

The outer mixed type, boundaries, order, preamble, closing delimiter and
whitespace-only epilogue stay. Non-whitespace beyond the outer closing
delimiter refuses an otherwise eligible edit as `TRAILING_CONTENT`. An opaque
survivor's internal tail stays with it.

For an edited root, the tool removes Content-Length, Lines, Content-MD5,
DKIM-Signature, DomainKey-Signature, ARC-Seal, ARC-Message-Signature,
ARC-Authentication-Results and X-MS-Has-Attach when present. The copy has no
authenticity claim. A splice that would merge a bare CR and LF is refused.
A no-change result performs no header cleanup or publication.

Admission checks outer headers, BOM and single-message From envelopes,
including known multi-message mailbox input. For outer mixed, it also checks
the framing and headers needed to establish direct-entity spans.
The interpreted boundary uses the 1–70 ASCII characters allowed by
[RFC 2046 section 5.1.1](https://www.rfc-editor.org/rfc/rfc2046.html#section-5.1.1),
including internal spaces and no trailing space. Transport padding on delimiter
lines remains supported. CRLF, LF and bare CR are accepted when delimiters and
retained spans are unambiguous. Structural controls with competing values or
malformed continuation sequences are refused. Display-only parameter decoding
does not authorize removal and may leave a filename unavailable. For a
filename assembled from RFC 2231 continuations, the display uses at most
the first 128 segments. The reported name can therefore be a prefix.
Limits include
256 MiB per raw message, 10,000 inspected entities including the root, and
separate field, header byte and parameter budgets. Opaque descendants do not
count toward the inspected-entity limit.

The preparer compacts the owned source snapshot. It compares each copied block
against bytes from independently authorized retained spans before proceeding.
It then parses the actual compacted candidate's editable envelope. The result must classify as no-change on a
second pass. Source observation and publication safeguards are described in the
[filesystem threat model](threat-model.md).
