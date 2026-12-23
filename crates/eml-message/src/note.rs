//! Deterministic, bounded removal-note wire format and readback.
use crate::{Filename, NoteFacts, PreparationError, RemovedPart, RunControl, transfer};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use unicode_segmentation::UnicodeSegmentation;

const CONTENT_TYPE: &str = "Content-Type: text/plain; charset=utf-8";
const DISPOSITION: &str = "Content-Disposition: inline";
const MARKER: &str = "X-EML-Attachment-Remover: removal-note; version=1";
const TITLE: &str = "Attachments removed by EML Attachment Remover:";
const TRANSFER: &str = "Content-Transfer-Encoding: ";
const MAX_ENTRIES: usize = 1_000;
const MAX_LINE_BYTES: usize = 998;
const ELLIPSIS: &str = "…";

pub(crate) struct Rendered {
    pub(crate) bytes: Vec<u8>,
    pub(crate) facts: NoteFacts,
}

/// Hash the decoded payload without collecting the entire decoded body.
pub(crate) fn decoded(
    payload: &[u8],
    encoding: &str,
    control: &RunControl,
) -> Result<Option<(u64, [u8; 32])>, PreparationError> {
    let mut sha = Sha256::new();
    let mut count = 0;
    if transfer::decode(payload, encoding, control, |chunk| {
        sha.update(chunk);
        count += chunk.len() as u64;
    })? {
        Ok(Some((count, sha.finalize().into())))
    } else {
        Ok(None)
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(output, "{byte:02x}").expect("writing to a String cannot fail");
    }
    output
}

fn size(part: &RemovedPart) -> String {
    part.decoded_bytes.map_or_else(
        || format!("encoded:{}", part.bytes),
        |bytes| bytes.to_string(),
    )
}

fn prefix(part: &RemovedPart) -> String {
    let hash = part.sha256_decoded.as_ref().map(|bytes| hex(bytes));
    format!(
        "- sha256:{}  {}  {}  ",
        hash.as_deref().unwrap_or("unavailable"),
        size(part),
        part.content_type
    )
}

fn escape(character: char, trailing_spaces: bool, out: &mut String) {
    match character {
        '<' => out.push_str("<<"),
        ' ' if trailing_spaces => out.push_str("<U+0020>"),
        '\x00'..='\x1f'
        | '\x7f'..='\u{9f}'
        | '\u{61c}'
        | '\u{200e}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => {
            write!(out, "<U+{:04X}>", u32::from(character))
                .expect("writing to a String cannot fail");
        }
        _ => out.push(character),
    }
}

struct EscapedName {
    text: String,
    budget: usize,
    ellipsis_at: usize,
}

impl EscapedName {
    fn complete_atom(&mut self) -> bool {
        if self.text.len() > self.budget {
            self.text.truncate(self.ellipsis_at);
            self.text.push_str(ELLIPSIS);
            false
        } else {
            if self.text.len() + ELLIPSIS.len() <= self.budget {
                self.ellipsis_at = self.text.len();
            }
            true
        }
    }

    fn valid(&mut self, text: &str, position: usize, trailing: usize) -> bool {
        for (start, grapheme) in text.grapheme_indices(true) {
            for character in grapheme.chars() {
                escape(character, position + start >= trailing, &mut self.text);
                if self.text.len() > self.budget {
                    return self.complete_atom();
                }
            }
            self.complete_atom();
        }
        true
    }

    fn invalid(&mut self, bytes: &[u8]) -> bool {
        for byte in bytes {
            write!(self.text, "<0x{byte:02X}>").expect("writing to a String cannot fail");
            if !self.complete_atom() {
                return false;
            }
        }
        true
    }
}

fn file_name(value: Option<&Filename>, budget: usize) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let bytes = value.as_bytes();
    let trailing = bytes.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
    let mut name = EscapedName {
        text: String::new(),
        budget,
        ellipsis_at: 0,
    };
    let mut position = 0;
    for rejected in value.malformed_ranges() {
        if !utf8(
            &mut name,
            &bytes[position..rejected.start],
            position,
            trailing,
        ) || !name.invalid(&bytes[rejected.clone()])
        {
            return name.text;
        }
        position = rejected.end;
    }
    utf8(&mut name, &bytes[position..], position, trailing);
    name.text
}

fn utf8(name: &mut EscapedName, bytes: &[u8], mut position: usize, trailing: usize) -> bool {
    for chunk in bytes.utf8_chunks() {
        if !name.valid(chunk.valid(), position, trailing) || !name.invalid(chunk.invalid()) {
            return false;
        }
        position += chunk.valid().len() + chunk.invalid().len();
    }
    true
}

fn budget(prefix_bytes: usize, line_break: &str) -> usize {
    // The MIME parser bounds type and subtype at 127 octets apiece.
    MAX_LINE_BYTES - prefix_bytes - line_break.len()
}

fn omitted_line(total: usize, entries: usize) -> String {
    format!("- … and {} more removed parts", total - entries)
}

pub(crate) fn render(parts: &[RemovedPart], line_break: &str) -> Rendered {
    let entries = parts.len().min(MAX_ENTRIES);
    let mut body = String::new();
    body.push_str(TITLE);
    body.push_str(line_break);
    body.push_str(line_break);
    for part in &parts[..entries] {
        let prefix = prefix(part);
        body.push_str(&prefix);
        body.push_str(&file_name(
            part.filename.as_ref(),
            budget(prefix.len(), line_break),
        ));
        body.push_str(line_break);
    }
    if parts.len() > entries {
        body.push_str(&omitted_line(parts.len(), entries));
        body.push_str(line_break);
    }
    let transfer = if body.is_ascii() { "7bit" } else { "8bit" };
    let note = format!(
        "{CONTENT_TYPE}{line_break}{TRANSFER}{transfer}{line_break}{DISPOSITION}{line_break}{MARKER}{line_break}{line_break}{body}"
    );
    Rendered {
        facts: NoteFacts {
            entries,
            bytes: note.len(),
        },
        bytes: note.into_bytes(),
    }
}

/// Read the generated note as wire records and check its bounded projection of the facts.
pub(crate) fn verify(
    wire: &[u8],
    parts: &[RemovedPart],
    facts: NoteFacts,
    line_break: &str,
) -> bool {
    let Ok(text) = std::str::from_utf8(wire) else {
        return false;
    };
    let mut lines = text.split(line_break);
    if lines.next() != Some(CONTENT_TYPE) {
        return false;
    }
    let encoding = if text.is_ascii() { "7bit" } else { "8bit" };
    if lines.next().and_then(|line| line.strip_prefix(TRANSFER)) != Some(encoding)
        || lines.next() != Some(DISPOSITION)
        || lines.next() != Some(MARKER)
        || lines.next() != Some("")
        || lines.next() != Some(TITLE)
        || lines.next() != Some("")
    {
        return false;
    }
    let entries = parts.len().min(MAX_ENTRIES);
    if facts.entries != entries || facts.bytes != wire.len() {
        return false;
    }
    for part in &parts[..entries] {
        let Some(line) = lines
            .next()
            .filter(|line| line.len() + line_break.len() <= MAX_LINE_BYTES)
        else {
            return false;
        };
        let mut fields = line.splitn(4, "  ");
        let hash = fields
            .next()
            .and_then(|field| field.strip_prefix("- sha256:"));
        let expected_hash = part.sha256_decoded.as_ref().map(|bytes| hex(bytes));
        let Some(amount) = fields.next() else {
            return false;
        };
        if hash != Some(expected_hash.as_deref().unwrap_or("unavailable"))
            || amount != size(part)
            || fields.next() != Some(&part.content_type)
        {
            return false;
        }
        let Some(name) = fields.next() else {
            return false;
        };
        if name
            != file_name(
                part.filename.as_ref(),
                budget(line.len() - name.len(), line_break),
            )
        {
            return false;
        }
    }
    if parts.len() > entries && lines.next() != Some(&omitted_line(parts.len(), entries)) {
        return false;
    }
    lines.next() == Some("") && lines.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RemovalReason;

    fn part(filename: Filename) -> RemovedPart {
        RemovedPart {
            section: "2".into(),
            content_type: "application/pdf".into(),
            filename: Some(filename),
            bytes: 42,
            decoded_bytes: Some(0),
            sha256_decoded: Some(Sha256::digest([]).into()),
            reason: RemovalReason::Attachment,
        }
    }

    #[test]
    fn renders_note_escape_records_and_rejects_modified_metadata() {
        let mut filename = b"A < ".to_vec();
        filename.extend("\u{202e}".as_bytes());
        filename.extend([0xff, b' ']);
        let parts = [part(filename.into())];
        let rendered = render(&parts, "\r\n");
        let text = std::str::from_utf8(&rendered.bytes).unwrap();
        assert!(text.contains("- sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  0  application/pdf  A << <U+202E><0xFF><U+0020>\r\n"));
        assert!(verify(&rendered.bytes, &parts, rendered.facts, "\r\n"));
        let altered = text.replace("application/pdf", "application/zip");
        assert!(!verify(altered.as_bytes(), &parts, rendered.facts, "\r\n"));
    }

    #[test]
    fn truncation_reserves_ellipsis_without_splitting_graphemes_or_escapes() {
        let name: Filename = "e\u{301}<\u{202e}ABC".into();
        assert_eq!(file_name(Some(&name), 6), "e\u{301}…");
        assert_eq!(file_name(Some(&name), 8), "e\u{301}<<…");
        assert_eq!(file_name(Some(&name), 32), "e\u{301}<<<U+202E>ABC");
    }

    #[test]
    fn bounds_the_number_and_length_of_entries() {
        let parts =
            vec![part(Filename::from("👩‍🔬".repeat(1_000).into_bytes())); MAX_ENTRIES + 1];
        let rendered = render(&parts, "\r");
        assert_eq!(rendered.facts.entries, MAX_ENTRIES);
        let text = std::str::from_utf8(&rendered.bytes).unwrap();
        assert_eq!(text.matches("- sha256:").count(), MAX_ENTRIES);
        assert!(text.ends_with("- … and 1 more removed parts\r"));
        assert!(text.split('\r').all(|line| line.len() < MAX_LINE_BYTES));
        assert!(verify(&rendered.bytes, &parts, rendered.facts, "\r"));
    }
}
