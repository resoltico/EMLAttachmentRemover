# MIME policy

EML Attachment Remover reads a single message and writes a separate copy when it
can remove attachments. [Preparation](../crates/eml-message/src/lib.rs) owns
admission and the [MIME policy](../crates/eml-message/src/policy.rs) owns the
removal decision. The original stays in place. Retained message bytes stay in
their original order, including MIME delimiter spelling, transport padding,
line breaks, and nonblank preambles and epilogues.

## What stays in the message

- Body text, including alternative text bodies and mailing-list footers, stays.
  A named text file with explicit attachment disposition in a mixed message can
  be removed even when it is first. A text calendar invitation stays when it is
  the only calendar version in its message. A separate body calendar version
  allows removal of a duplicate attachment.
- Related images, stylesheets, fonts, sound, video and multipart resources stay
  when the message HTML or CSS refers to them. Content-ID matches both exact
  bytes and ASCII case variants after percent decoding. Content-Location can
  match a resource URL. References stay within their own message, including
  forwarded messages. A reachable stylesheet can keep its own resources.
  If the referencing content cannot be decoded, its message retains potential
  renderable resources conservatively.
- Machine-readable parts of delivery and disposition reports stay. Forwarded
  `message/rfc822` and `message/global` entities with identity transfer encoding
  stay readable while their attachments are removed. A forward whose only
  content is a removable root file is removed as a whole. Base64 and
  quoted-printable forwards stay opaque. A child of `multipart/digest` without
  an explicit Content-Type defaults to `message/rfc822`.
- Signed entities stay byte-identical. Inspection of their cleartext content
  can report protected attachments. Encrypted entities stay opaque.

Unknown disposition types are treated as attachments. Conflicting MIME control
fields are refused. Unreferenced named files and unnamed non-text leaves outside
body position can be removed. A reference to a non-renderable file such as a PDF
can remain in the HTML after removal. Reports identify the part as referenced
but unable to be shown there. A mail client can show a file placeholder at that
location.

| Message source | Typical result |
| --- | --- |
| Gmail | A visible logo stays. An unreferenced Content-ID on a file does not prevent removal. |
| Outlook and Exchange | Referenced images and meeting alternatives stay while downloadable files go. Removing `winmail.dat` can remove RTF formatting or meeting data stored only in TNEF. |
| Apple Mail and iOS | Referenced photos stay. A named inline file can be removed, including a referenced PDF. |
| Thunderbird forwards | The forwarded text stays readable. Attachments inside an identity-encoded forward go. |
| Mailing lists and bounce messages | List footers and delivery-status data stay. An attached original can be edited recursively. |
| Scanner exports | A single-part PDF can become a copy whose readable body is the removal note. |

## Removal note and retained framing

Every edited copy includes a deterministic English removal note with the names,
types, sizes and SHA-256 digests of decoded payloads when available. Digests let
readers match removed content with files they already have. The note sets a bound
on detail and escapes controls and undecodable bytes in filenames. Encoded words in filename parameters can exceed the usual RFC 2047
length while remaining within the MIME header bounds. When entries
are omitted, the final line is `- … and <k> more not listed`. Outlook may display the note as an `ATT0000n` text part.

The note is appended to a mixed root, placed in a new mixed wrapper around
other edited roots, or used as the body when the root attachment is removed.
A nested multipart whose children are all removed can collapse if its framing
has no significant content. Otherwise its framing survives with a readable
child. Section paths use one-based dotted indices in the original message.
An embedded message continues numbering below the enclosing forward, such as
`2.1` and `2.2`.

An edited message drops stale length and signature fields from changed entities
where applicable. Reports disclose stripped signature fields and content kept
by a protection. Kept facts describe leaf parts, opaque content that cannot be
inspected, and notable preambles and epilogues. Whitespace and the conventional
sentence “This is a multi-part message in MIME format.” do not produce a kept
fact. Framing that resembles MIME headers and encoded forwards raise a warning.

Preparation admits at most 256 MiB, 10,000 inspected entities and 64 nesting
levels. Copies are reparsed and must require no further edits. Wrapping must
also fit the output bounds. See the [copy safeguards](threat-model.md) and
[acceptance fixtures](../tests/contract/mime/README.md).
