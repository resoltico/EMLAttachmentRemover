//! Human path and text presentation, independent of wire serialization.
use std::{
    fmt::{self, Write},
    path::Path,
};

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
        }
    }
    /// Borrow a filename together with the spans rejected by its decoder.
    pub fn filename(filename: &'a crate::Filename) -> Self {
        Self {
            bytes: filename.as_bytes(),
            malformed: filename.malformed_ranges(),
        }
    }
}
impl fmt::Display for DisplayText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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

fn write_bytes(bytes: &[u8], formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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

fn display_character(character: char, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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
