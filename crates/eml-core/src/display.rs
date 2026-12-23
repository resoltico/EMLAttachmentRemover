//! Human path and text presentation, independent of wire serialization.
use std::{
    fmt::{self, Write},
    path::Path,
};
use unicode_segmentation::UnicodeSegmentation;

/// Human display of a native path, preserving printable Unicode and exposing
/// invalid native units: Unix bytes as `<0xFF>`, unpaired UTF-16 as `<U+D800>`.
/// Literal `<` is doubled, distinguishing native-unit markers from filename text.
/// Controls use the same escapes as [`DisplayText`]. Native-unit distinctions are
/// preserved. Windows displays path separators as backslashes. Wire serialization is separate.
pub struct DisplayPath<'a>(&'a Path);
impl<'a> DisplayPath<'a> {
    /// Borrow the native path without resolving or changing its spelling.
    pub fn new(path: &'a Path) -> Self {
        Self(path)
    }
}
impl fmt::Display for DisplayPath<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            write_bytes(self.0.as_os_str().as_bytes(), formatter)?;
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            for character in char::decode_utf16(self.0.as_os_str().encode_wide()) {
                match character {
                    Ok('/') => formatter.write_char('\\')?,
                    Ok(character) => display_character(character, formatter)?,
                    Err(error) => write!(formatter, "<U+{:04X}>", error.unpaired_surrogate())?,
                }
            }
        }
        Ok(())
    }
}
/// Human text with control, line-separator and bidi-formatting characters made
/// explicit. Printable international text is preserved. Never an operational value.
pub struct DisplayText<'a> {
    bytes: &'a [u8],
    malformed: &'a [std::ops::Range<usize>],
    limit: Option<usize>,
}
impl<'a> DisplayText<'a> {
    /// Borrow untrusted Unicode text for human presentation.
    pub fn new(text: &'a str) -> Self {
        Self::from_bytes(text.as_bytes())
    }

    /// Borrow UTF-8 that may contain undecodable byte sequences.
    pub fn from_bytes(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            malformed: &[],
            limit: None,
        }
    }
    /// Borrow a filename together with the spans rejected by its decoder.
    pub fn filename(filename: &'a crate::Filename) -> Self {
        Self {
            bytes: filename.as_bytes(),
            malformed: filename.malformed_ranges(),
            limit: None,
        }
    }

    /// Bound the rendered text, including any ellipsis, in Unicode characters.
    /// A shortened value ends at a grapheme boundary.
    pub fn with_character_limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    fn write_text(&self, formatter: &mut impl Write) -> fmt::Result {
        let mut start = 0;
        for range in self.malformed {
            write_bytes(&self.bytes[start..range.start], formatter)?;
            for byte in &self.bytes[range.clone()] {
                write!(formatter, "<0x{byte:02X}>")?;
            }
            start = range.end;
        }
        write_bytes(&self.bytes[start..], formatter)
    }
}

impl fmt::Display for DisplayText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(limit) = self.limit else {
            return self.write_text(formatter);
        };
        let mut rendered = String::new();
        self.write_text(&mut rendered)?;
        if rendered.chars().nth(limit).is_none() {
            return formatter.write_str(&rendered);
        }
        if limit == 0 {
            return Ok(());
        }
        let mut remaining = limit - 1;
        let mut end = 0;
        let mut graphemes = rendered.grapheme_indices(true).peekable();
        while let Some((start, grapheme)) = graphemes.next() {
            let mut unit_end = start + grapheme.len();
            // Escape markers and doubled less-than signs stay intact.
            let tail = &rendered[start..];
            let escape_end = if tail.starts_with("<<") {
                start + 2
            } else if tail.starts_with('<') {
                start + tail.find('>').map_or(grapheme.len(), |index| index + 1)
            } else {
                unit_end
            };
            while let Some(&(offset, next)) = graphemes.peek() {
                if offset >= escape_end {
                    break;
                }
                graphemes.next();
                unit_end = offset + next.len();
            }
            let Some(left) = remaining.checked_sub(rendered[start..unit_end].chars().count())
            else {
                break;
            };
            remaining = left;
            end = unit_end;
        }
        formatter.write_str(&rendered[..end])?;
        formatter.write_char('…')
    }
}

fn write_bytes(bytes: &[u8], formatter: &mut impl Write) -> fmt::Result {
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            display_character(character, formatter)?;
        }
        for byte in chunk.invalid() {
            write!(formatter, "<0x{byte:02X}>")?;
        }
    }
    Ok(())
}

fn display_character(character: char, formatter: &mut impl Write) -> fmt::Result {
    use unicode_general_category::{GeneralCategory, get_general_category};
    if character == '<' {
        formatter.write_str("<<")
    } else if matches!(
        get_general_category(character),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    ) {
        write!(formatter, "<U+{:04X}>", u32::from(character))
    } else {
        formatter.write_char(character)
    }
}

#[cfg(test)]
mod tests {
    use super::DisplayText;

    #[test]
    fn name_limit_respects_graphemes_and_preserves_escapes() {
        for (text, limit, expected) in [
            ("abcde\u{301}rest", 6, "abcd…"),
            ("abcde\u{301}rest", 7, "abcde\u{301}…"),
            ("ab\r\nrest", 7, "ab…"),
            ("a<\u{301}rest", 4, "a…"),
            ("a<\u{301}rest", 5, "a<<\u{301}…"),
            ("abc", 3, "abc"),
        ] {
            assert_eq!(
                DisplayText::new(text)
                    .with_character_limit(limit)
                    .to_string(),
                expected
            );
        }
    }
}
