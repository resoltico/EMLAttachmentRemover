//! Native copy components; no lossy conversion, collision probing or filesystem writes.
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};

/// Fixed copy-name suffix, also recognized when skipping directory-walk outputs.
pub const COPY_SUFFIX: &str = ".attachments-removed.eml";

/// A source component or destination limit cannot supply the required copy name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamingError {
    /// The input is not one structural native filename component.
    InvalidComponent,
    /// Even the fixed copy suffix exceeds the destination's component limit.
    SuffixDoesNotFit,
    /// A shortened stem needs room for its stable truncation marker.
    TruncationDoesNotFit,
}
impl std::fmt::Display for NamingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidComponent => "Copy naming requires one native filename component",
            Self::TruncationDoesNotFit => {
                "The destination cannot fit the copy-name truncation marker"
            }
            Self::SuffixDoesNotFit => {
                "The destination component limit cannot fit the fixed copy suffix"
            }
        })
    }
}
impl std::error::Error for NamingError {}

/// Construct the copy basename under an actual native-unit limit. Only the stem
/// is truncated. A shortened stem ends in a hash of the full native stem.
/// UTF-8 characters and valid UTF-16 pairs are kept intact.
/// This is structural naming, not filesystem admission. The resulting component
/// must pass the native adapter's validation, including Windows reserved names
/// that truncation can create, before any open or creation.
pub fn copy_basename(source: &OsStr, max_units: usize) -> Result<OsString, NamingError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let source = source.as_bytes();
        if source.is_empty()
            || source == b"."
            || source == b".."
            || source.contains(&0)
            || source.contains(&b'/')
        {
            return Err(NamingError::InvalidComponent);
        }
        let capacity = max_units
            .checked_sub(COPY_SUFFIX.len())
            .ok_or(NamingError::SuffixDoesNotFit)?;
        let stem = if source.len() >= 4 && source[source.len() - 4..].eq_ignore_ascii_case(b".eml")
        {
            &source[..source.len() - 4]
        } else {
            source
        };
        let stem = if stem.is_empty() { b"message" } else { stem };
        let mut name = if stem.len() > capacity {
            let maximum = shortened_stem_capacity(capacity)?;
            let length = native_byte_boundary(stem, maximum);
            let mut shortened = stem[..length].to_vec();
            shortened.extend(truncation_marker(stem).bytes());
            shortened
        } else {
            stem.to_vec()
        };
        name.extend_from_slice(COPY_SUFFIX.as_bytes());
        Ok(OsString::from_vec(name))
    }
    #[cfg(windows)]
    copy_windows_basename(source, max_units)
}

const TRUNCATION_MARKER_LEN: usize = 9;

fn shortened_stem_capacity(capacity: usize) -> Result<usize, NamingError> {
    capacity
        .checked_sub(TRUNCATION_MARKER_LEN)
        .ok_or(NamingError::TruncationDoesNotFit)
}

fn truncation_marker(stem: &[u8]) -> String {
    let digest = Sha256::digest(stem);
    let prefix = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    format!("~{prefix:08x}")
}

#[cfg(unix)]
fn native_byte_boundary(bytes: &[u8], maximum: usize) -> usize {
    let mut offset = 0;
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        if maximum < offset + valid.len() {
            return offset + valid.floor_char_boundary(maximum - offset);
        }
        offset += valid.len() + chunk.invalid().len();
        if maximum <= offset {
            return maximum;
        }
    }
    maximum
}

// A surrogate pair becomes UTF-8. An unpaired surrogate retains its three
// WTF-8 units so valid names hash identically across platforms without losing
// the identity of names Windows stores with unmatched UTF-16.
#[cfg(any(windows, test))]
fn wtf8(units: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for character in char::decode_utf16(units.iter().copied()) {
        match character {
            Ok(character) => bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(error) => {
                let unit = error.unpaired_surrogate();
                bytes.extend([
                    0xe0 | (unit >> 12) as u8,
                    0x80 | ((unit >> 6) & 0x3f) as u8,
                    0x80 | (unit & 0x3f) as u8,
                ]);
            }
        }
    }
    bytes
}

#[cfg(windows)]
fn copy_windows_basename(source: &OsStr, max_units: usize) -> Result<OsString, NamingError> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let units = source.encode_wide().collect::<Vec<_>>();
    let mut name = copy_utf16(&units, max_units)?;
    if crate::fs::reserved(&name).map_err(|_| NamingError::InvalidComponent)? {
        name = copy_utf16(&units, max_units - 1)?;
        name.insert(0, u16::from(b'_'));
    }
    let name = OsString::from_wide(&name);
    crate::fs::validate_component(&name, max_units).map_err(|_| NamingError::InvalidComponent)?;
    Ok(name)
}

#[cfg(any(windows, test))]
fn copy_utf16(source: &[u16], max_units: usize) -> Result<Vec<u16>, NamingError> {
    if source.is_empty()
        || source == [46]
        || source == [46, 46]
        || source.iter().any(|unit| matches!(*unit, 0 | 47 | 58 | 92))
    {
        return Err(NamingError::InvalidComponent);
    }
    let suffix: Vec<_> = COPY_SUFFIX.encode_utf16().collect();
    let capacity = max_units
        .checked_sub(suffix.len())
        .ok_or(NamingError::SuffixDoesNotFit)?;
    let extension = *b".eml";
    let ends_eml = source.len() >= 4
        && source[source.len() - 4..]
            .iter()
            .zip(extension)
            .all(|(unit, expected)| {
                *unit == u16::from(expected) || *unit == u16::from(expected.to_ascii_uppercase())
            });
    let stem = if ends_eml {
        &source[..source.len() - 4]
    } else {
        source
    };
    let fallback: Vec<_> = "message".encode_utf16().collect();
    let stem = if stem.is_empty() { &fallback } else { stem };
    let mut name = if stem.len() > capacity {
        let mut length = shortened_stem_capacity(capacity)?;
        if length != 0
            && (0xd800..=0xdbff).contains(&stem[length - 1])
            && (0xdc00..=0xdfff).contains(&stem[length])
        {
            length -= 1;
        }
        let mut shortened = stem[..length].to_vec();
        shortened.extend(truncation_marker(&wtf8(stem)).encode_utf16());
        shortened
    } else {
        stem.to_vec()
    };
    name.extend(suffix);
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_use_the_final_extension_fallback_and_fixed_suffix_only() {
        for (source, expected) in [
            ("letter.EML", "letter.attachments-removed.eml"),
            (
                "letter.eml.backup",
                "letter.eml.backup.attachments-removed.eml",
            ),
            (".eml", "message.attachments-removed.eml"),
            ("plain", "plain.attachments-removed.eml"),
        ] {
            assert_eq!(copy_basename(OsStr::new(source), 255).unwrap(), expected);
        }
        assert_eq!(
            copy_basename(OsStr::new("letter.eml"), 23),
            Err(NamingError::SuffixDoesNotFit)
        );
        assert_eq!(
            copy_basename(OsStr::new("letter.eml"), COPY_SUFFIX.len()),
            Err(NamingError::TruncationDoesNotFit)
        );
        for source in ["", ".", "..", "a/b", "a\0b"] {
            assert_eq!(
                copy_basename(OsStr::new(source), 255),
                Err(NamingError::InvalidComponent)
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn unix_truncation_keeps_distinct_stems_and_valid_character_boundaries() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let first = OsString::from_vec(b"a\xf0\x9f\xa6\x80\xff...first.eml".to_vec());
        let second = OsString::from_vec(b"a\xf0\x9f\xa6\x80\xff...second.eml".to_vec());
        let limit = COPY_SUFFIX.len() + TRUNCATION_MARKER_LEN + 2;
        let a = copy_basename(&first, limit).unwrap();
        let b = copy_basename(&second, limit).unwrap();
        assert_ne!(a, b);
        assert!(a.as_bytes().starts_with(b"a~"));
        assert!(b.as_bytes().starts_with(b"a~"));
        assert_eq!(a.as_bytes().len(), limit - 1);
        assert!(a.as_bytes().ends_with(COPY_SUFFIX.as_bytes()));
        let long = "z".repeat(1000);
        assert_eq!(
            copy_basename(OsStr::new(&long), 255)
                .unwrap()
                .as_bytes()
                .len(),
            255
        );
    }
    #[test]
    fn utf16_preserves_paired_boundaries_and_hashes_unpaired_surrogates() {
        let source: Vec<_> = "a🦀b-cdefghi.eml".encode_utf16().collect();
        let limit = COPY_SUFFIX.len() + TRUNCATION_MARKER_LEN + 2;
        let actual = copy_utf16(&source, limit).unwrap();
        assert_eq!(
            String::from_utf16(&actual).unwrap(),
            "a~9bd8de56.attachments-removed.eml"
        );
        let actual = copy_utf16(&[0xd800, 120, 46, 101, 109, 108], 255).unwrap();
        assert_eq!(actual[0], 0xd800);
        assert_eq!(
            wtf8(&[0xd800, 0xd801, 0xdc00, 0xdc00]),
            b"\xed\xa0\x80\xf0\x90\x90\x80\xed\xb0\x80"
        );
        for source in [&[][..], &[0], &[46], &[58], &[92], &[47], &[46, 46]] {
            assert_eq!(copy_utf16(source, 255), Err(NamingError::InvalidComponent));
        }
        for (source, expected) in [
            ("a", "a.attachments-removed.eml"),
            ("a.eMl", "a.attachments-removed.eml"),
            ("a.emx", "a.emx.attachments-removed.eml"),
        ] {
            let source: Vec<_> = source.encode_utf16().collect();
            assert_eq!(
                String::from_utf16(&copy_utf16(&source, 255).unwrap()).unwrap(),
                expected
            );
        }
    }
    #[cfg(windows)]
    #[test]
    fn native_windows_component_round_trips_unpaired_units_and_counts_pairs() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let suffix_units = COPY_SUFFIX.encode_utf16().count();
        let source = OsString::from_wide(&[0xd800, 120, 46, 69, 77, 76]);
        let actual: Vec<_> = copy_basename(&source, suffix_units + 2)
            .unwrap()
            .encode_wide()
            .collect();
        let expected: Vec<_> = [0xd800, 120]
            .into_iter()
            .chain(COPY_SUFFIX.encode_utf16())
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(
            copy_basename(&source, suffix_units + 1),
            Err(NamingError::TruncationDoesNotFit)
        );

        let long: Vec<_> = [0xd800]
            .into_iter()
            .chain("xxxxxxxxxx.eml".encode_utf16())
            .collect();
        let shortened = copy_basename(
            &OsString::from_wide(&long),
            suffix_units + TRUNCATION_MARKER_LEN + 1,
        )
        .unwrap();
        // b1a2ab09 is the first eight SHA-256 digits for the full stem's
        // WTF-8 bytes: ED A0 80 followed by ten ASCII x bytes.
        let expected: Vec<_> = [0xd800]
            .into_iter()
            .chain("~b1a2ab09.attachments-removed.eml".encode_utf16())
            .collect();
        assert_eq!(shortened.encode_wide().collect::<Vec<_>>(), expected);

        let paired = OsStr::new("a🦀b.eml");
        assert_eq!(
            copy_basename(paired, suffix_units + 4).unwrap(),
            "a🦀b.attachments-removed.eml"
        );
        assert_eq!(
            copy_basename(paired, suffix_units + 3),
            Err(NamingError::TruncationDoesNotFit)
        );
    }
}
