//! MIME control grammar; shared immutable syntax, never policy eligibility.
use crate::{PreparationError, Refusal, error};
use base64::Engine;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub(crate) struct Parameter {
    pub name: Vec<u8>,
    pub value: Option<Vec<u8>>,
    quoted: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct Structured {
    pub primary: String,
    pub parameters: Vec<Parameter>,
}
fn malformed() -> PreparationError {
    error(
        Refusal::Malformed,
        "Invalid interpreted MIME control grammar",
    )
}
fn limit() -> PreparationError {
    error(
        Refusal::LimitExceeded,
        "MIME control resource limit exceeded",
    )
}
fn token(byte: u8) -> bool {
    (33..=126).contains(&byte) && !b"()<>@,;:\\\"/[]?=".contains(&byte)
}
fn cfws(value: &[u8], cursor: &mut usize) -> Result<(), PreparationError> {
    let mut remaining = &value[*cursor..];
    loop {
        match remaining {
            [b' ' | b'\t', tail @ ..] => remaining = tail,
            [b'(', ..] => remaining = comment(remaining)?,
            _ => {
                *cursor = value.len() - remaining.len();
                return Ok(());
            }
        }
    }
}
fn comment(value: &[u8]) -> Result<&[u8], PreparationError> {
    let mut depth = 1;
    let mut bytes = value[1..].iter();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => {
                bytes.next().ok_or_else(malformed)?;
            }
            b'(' => {
                depth += 1;
                if depth > 32 {
                    return Err(limit());
                }
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(bytes.as_slice());
                }
            }
            _ => (),
        }
    }
    Err(malformed())
}
fn unquoted(value: &[u8]) -> Result<Vec<u8>, PreparationError> {
    let mut remaining = value;
    let mut output = Vec::new();
    let mut whitespace = Vec::new();
    let mut has_comment = false;
    while let Some((&byte, tail)) = remaining.split_first() {
        match byte {
            b' ' | b'\t' => whitespace.push(byte),
            b'(' => {
                remaining = comment(remaining)?;
                has_comment = true;
                continue;
            }
            b')' => return Err(malformed()),
            _ => {
                if !output.is_empty() {
                    if !whitespace.is_empty() {
                        output.extend_from_slice(&whitespace);
                    } else if has_comment {
                        output.push(b' ');
                    }
                }
                whitespace.clear();
                has_comment = false;
                output.push(byte);
            }
        }
        remaining = tail;
    }
    // Only outside CFWS is discarded; internal literal whitespace is preserved.
    Ok(output)
}
fn read_token<'a>(value: &'a [u8], cursor: &mut usize) -> Result<&'a [u8], PreparationError> {
    cfws(value, cursor)?;
    let start = *cursor;
    let length = value[start..].iter().take_while(|&&b| token(b)).count();
    if length == 0 {
        return Err(malformed());
    }
    *cursor = start + length;
    Ok(&value[start..*cursor])
}

pub(crate) fn structured(
    value: &[u8],
    media: bool,
    parameter_total: &mut usize,
) -> Result<Structured, PreparationError> {
    let mut cursor = 0;
    let first = read_token(value, &mut cursor)?;
    if media && first.len() > 127 {
        return Err(limit());
    }
    let primary = if media {
        cfws(value, &mut cursor)?;
        if value.get(cursor) != Some(&b'/') {
            return Err(malformed());
        }
        cursor += 1;
        let second = read_token(value, &mut cursor)?;
        if second.len() > 127 {
            return Err(limit());
        }
        format!(
            "{}/{}",
            String::from_utf8(first.to_ascii_lowercase()).map_err(|_| malformed())?,
            String::from_utf8(second.to_ascii_lowercase()).map_err(|_| malformed())?
        )
    } else {
        String::from_utf8(first.to_ascii_lowercase()).map_err(|_| malformed())?
    };
    cfws(value, &mut cursor)?;
    if cursor != value.len() && value[cursor] != b';' {
        return Err(malformed());
    }
    let mut parameters = Vec::new();
    let mut trailing = &value[cursor..];
    while let Some((_, rest)) = trailing.split_first() {
        let (piece, next) = rest.split_at(parameter_end(rest)?);
        *parameter_total = parameter_total.checked_add(1).ok_or_else(limit)?;
        if parameters.len() >= 256 || *parameter_total > 32_768 {
            return Err(limit());
        }
        parameters.push(parameter(piece));
        trailing = next;
    }
    Ok(Structured {
        primary,
        parameters,
    })
}
fn parameter_end(value: &[u8]) -> Result<usize, PreparationError> {
    let mut quote = false;
    let mut comments = 0usize;
    let mut escaped = false;
    for (position, &byte) in value.iter().enumerate() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match byte {
            b'\\' if quote || comments > 0 => escaped = true,
            b'"' if comments == 0 => quote = !quote,
            b'(' if !quote => {
                comments += 1;
                if comments > 32 {
                    return Err(limit());
                }
            }
            b')' if !quote && comments > 0 => comments -= 1,
            b';' if !quote && comments == 0 => return Ok(position),
            _ => (),
        }
    }
    Ok(value.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfws_consumes_whitespace_and_adjacent_comments_from_the_cursor() {
        let value = b"prefix \t(outer(inner\\)escaped))(next)\t token";
        let mut cursor = b"prefix".len();
        cfws(value, &mut cursor).unwrap();
        assert_eq!(&value[cursor..], b"token");
        cfws(value, &mut cursor).unwrap();
        assert_eq!(&value[cursor..], b"token");

        let mut cursor = 0;
        cfws(b"\t (only)\t", &mut cursor).unwrap();
        assert_eq!(cursor, b"\t (only)\t".len());
        for invalid in [b" (ends in \\".as_slice(), b" (escaped \\)"] {
            assert!(matches!(
                cfws(invalid, &mut 0),
                Err(PreparationError::Refused {
                    kind: Refusal::Malformed,
                    ..
                })
            ));
        }
    }

    #[test]
    fn structured_parameter_limits_apply_independently() {
        let at_entity_bound = [b"text/plain".as_slice(), &b";p=x".repeat(256)].concat();
        assert_eq!(
            structured(&at_entity_bound, true, &mut 0)
                .unwrap()
                .parameters
                .len(),
            256
        );
        assert!(structured(&[&at_entity_bound[..], b";p=y"].concat(), true, &mut 0).is_err());
        let mut total = 32_767;
        assert!(structured(b"text/plain;p=x", true, &mut total).is_ok());
        assert_eq!(total, 32_768);
        assert!(structured(b"text/plain;p=x", true, &mut total).is_err());
        assert!(structured(b"text/plain extra", true, &mut 0).is_err());
    }

    #[test]
    fn parameter_delimiters_respect_quote_comment_and_escape_context() {
        for first in [
            br"a=plain\".as_slice(),
            br#"a="semi; (\" quoted""#,
            br#"a=(outer " (inner; \);))plain"#,
            b"a=bare)",
        ] {
            let value = [first, b"; b=next"].concat();
            assert_eq!(parameter_end(&value).unwrap(), first.len());
        }
    }
}

fn parameter(piece: &[u8]) -> Parameter {
    let mut cursor = 0;
    let Ok(name) = read_token(piece, &mut cursor) else {
        return Parameter {
            name: Vec::new(),
            value: None,
            quoted: false,
        };
    };
    let mut quoted = false;
    let value = (|| -> Result<Vec<u8>, PreparationError> {
        cfws(piece, &mut cursor)?;
        if piece.get(cursor) != Some(&b'=') {
            return Err(malformed());
        }
        cursor += 1;
        cfws(piece, &mut cursor)?;
        if piece.get(cursor) == Some(&b'"') {
            quoted = true;
            let mut bytes = piece[cursor + 1..].iter();
            let mut value = Vec::new();
            loop {
                match *bytes.next().ok_or_else(malformed)? {
                    b'"' => break,
                    b'\\' => value.push(*bytes.next().ok_or_else(malformed)?),
                    byte => value.push(byte),
                }
            }
            cursor = piece.len() - bytes.len();
            cfws(piece, &mut cursor)?;
            if cursor != piece.len() {
                return Err(malformed());
            }
            Ok(value)
        } else {
            unquoted(&piece[cursor..])
        }
    })()
    .ok();
    Parameter {
        name: name.to_ascii_lowercase(),
        value,
        quoted,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Plain,
    Extended,
    Continuation,
}
fn hex_pair(hi: u8, lo: u8) -> Option<u8> {
    Some(((hi as char).to_digit(16)? * 16 + (lo as char).to_digit(16)?) as u8)
}
fn percent(mut value: &[u8]) -> Result<Vec<u8>, PreparationError> {
    let mut out = Vec::new();
    loop {
        match value {
            [b'%', hi, lo, rest @ ..] => {
                out.push(hex_pair(*hi, *lo).ok_or_else(malformed)?);
                value = rest;
            }
            [b'%', ..] => return Err(malformed()),
            [byte, rest @ ..] => {
                out.push(*byte);
                value = rest;
            }
            [] => return Ok(out),
        }
    }
}
pub(crate) struct DecodedParameter {
    pub bytes: Vec<u8>,
    pub charset: Option<Vec<u8>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ParameterUse {
    Display,
    Boundary,
    Attachment,
}

/// Validate a direct attachment disposition before its token can authorize deletion.
pub(crate) fn validate_attachment(field: &Structured) -> Result<(), PreparationError> {
    let mut groups = BTreeMap::<&[u8], Vec<&Parameter>>::new();
    for parameter in &field.parameters {
        let value = parameter.value.as_deref().ok_or_else(malformed)?;
        let valid = if parameter.quoted {
            std::str::from_utf8(value).is_ok()
                && value.iter().all(|&b| b == b'\t' || (b >= 32 && b != 127))
        } else {
            !value.is_empty() && value.iter().copied().all(token)
        };
        if !valid {
            return Err(malformed());
        }
        let attribute = parameter.name.split(|&b| b == b'*').next().unwrap();
        if attribute.is_empty() {
            return Err(malformed());
        }
        groups.entry(attribute).or_default().push(parameter);
    }
    for (attribute, parameters) in groups {
        assemble_parameter(parameters, attribute, ParameterUse::Attachment)?;
    }
    Ok(())
}

/// Returns chosen octets and optional display charset; structural octets are never transcoded.
pub(crate) fn parameter_value(
    parameters: &[Parameter],
    attribute: &[u8],
    structural: bool,
) -> Result<Option<DecodedParameter>, PreparationError> {
    assemble_parameter(
        parameters,
        attribute,
        if structural {
            ParameterUse::Boundary
        } else {
            ParameterUse::Display
        },
    )
}

fn assemble_parameter<'a>(
    parameters: impl IntoIterator<Item = &'a Parameter>,
    attribute: &[u8],
    usage: ParameterUse,
) -> Result<Option<DecodedParameter>, PreparationError> {
    let mut chosen = None;
    let mut segments = BTreeMap::new();
    for parameter in parameters {
        let Some(suffix) = parameter.name.strip_prefix(attribute) else {
            continue;
        };
        let form = match parameter_form(suffix) {
            Ok(form) => form,
            Err(_) if usage == ParameterUse::Display => continue,
            Err(error) => return Err(error),
        };
        let Some((form, index, starred)) = form else {
            if usage == ParameterUse::Attachment {
                return Err(malformed());
            }
            continue;
        };
        if usage != ParameterUse::Display
            && (starred && parameter.quoted
                || suffix.starts_with(b"*0") && suffix.get(2).is_some_and(u8::is_ascii_digit))
        {
            return Err(malformed());
        }
        if chosen.get_or_insert(form) != &form {
            if usage != ParameterUse::Display {
                return Err(malformed());
            }
            continue;
        }
        match segments.entry(index) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert((starred, parameter));
            }
            std::collections::btree_map::Entry::Occupied(_) if usage != ParameterUse::Display => {
                return Err(malformed());
            }
            std::collections::btree_map::Entry::Occupied(_) => {}
        }
    }
    if segments.is_empty() {
        return Ok(None);
    }
    match decode_segments(segments, usage) {
        Ok(value) => Ok(Some(value)),
        Err(failure) if usage != ParameterUse::Display => Err(failure),
        Err(_) => Ok(None),
    }
}

fn decode_segments(
    segments: BTreeMap<usize, (bool, &Parameter)>,
    usage: ParameterUse,
) -> Result<DecodedParameter, PreparationError> {
    let mut output = Vec::new();
    let mut charset = None;
    for (expected, (index, (starred, parameter))) in segments.into_iter().enumerate() {
        if index != expected {
            return Err(malformed());
        }
        let mut bytes = parameter.value.as_deref().ok_or_else(malformed)?;
        if index == 0 && starred {
            let mut fields = bytes.splitn(3, |&b| b == b'\'');
            let charset_label = fields.next().unwrap();
            let language = fields.next().ok_or_else(malformed)?;
            bytes = fields.next().ok_or_else(malformed)?;
            if usage == ParameterUse::Attachment
                && (!charset_label.iter().copied().all(attribute_char)
                    || !language
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || *b == b'-'))
            {
                return Err(malformed());
            }
            charset = Some(charset_label.to_vec());
        }
        if starred {
            if usage == ParameterUse::Attachment
                && !bytes.iter().all(|&b| b == b'%' || attribute_char(b))
            {
                return Err(malformed());
            }
            output.extend(percent(bytes)?);
        } else {
            output.extend_from_slice(bytes);
        }
    }
    if usage == ParameterUse::Boundary && output.iter().any(|b| !(32..=126).contains(b)) {
        return Err(malformed());
    }
    Ok(DecodedParameter {
        bytes: output,
        charset,
    })
}
fn attribute_char(byte: u8) -> bool {
    token(byte) && !matches!(byte, b'*' | b'\'' | b'%')
}
fn parameter_form(suffix: &[u8]) -> Result<Option<(Form, usize, bool)>, PreparationError> {
    let value = if suffix.is_empty() {
        (Form::Plain, 0, false)
    } else if suffix == b"*" {
        (Form::Extended, 0, true)
    } else if let Some(rest) = suffix.strip_prefix(b"*") {
        let starred = rest.ends_with(b"*");
        let digits = if starred {
            &rest[..rest.len() - 1]
        } else {
            rest
        };
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return Ok(None);
        }
        let mut index = 0usize;
        for digit in digits {
            index = index
                .checked_mul(10)
                .and_then(|n| n.checked_add((digit - b'0') as usize))
                .ok_or_else(limit)?;
            if index >= 128 {
                return Err(limit());
            }
        }
        (Form::Continuation, index, starred)
    } else {
        return Ok(None);
    };
    Ok(Some(value))
}

pub(crate) fn transfer(value: &[u8]) -> Result<String, PreparationError> {
    let parsed = structured(value, false, &mut 0)?;
    if !parsed.parameters.is_empty() {
        return Err(malformed());
    }
    Ok(parsed.primary)
}
fn encoded_word(tail: &[u8]) -> Option<(usize, String)> {
    // RFC 2047 words have a 75-byte maximum. Bounded lookahead prevents
    // repeated malformed prefixes from rescanning an entire long filename.
    let tail = &tail[..tail.len().min(75)];
    if !tail.starts_with(b"=?") {
        return None;
    }
    let charset_end = tail[2..].iter().position(|byte| *byte == b'?')? + 2;
    if charset_end == 2 || !tail[2..charset_end].iter().all(|byte| token(*byte)) {
        return None;
    }
    let encoding = *tail.get(charset_end + 1)?;
    if tail.get(charset_end + 2) != Some(&b'?') {
        return None;
    }
    let content = charset_end + 3;
    let end = tail[content..].windows(2).position(|pair| pair == b"?=")? + content;
    let payload = &tail[content..end];
    if payload.is_empty()
        || payload
            .iter()
            .any(|byte| !(33..=126).contains(byte) || *byte == b'?')
    {
        return None;
    }
    let bytes = match encoding {
        b'B' | b'b' => base64::engine::general_purpose::STANDARD
            .decode(payload)
            .ok()?,
        b'Q' | b'q' => {
            let mut result = Vec::new();
            let mut remaining = payload;
            loop {
                match remaining {
                    [b'=', hi, lo, rest @ ..] => {
                        result.push(hex_pair(*hi, *lo)?);
                        remaining = rest;
                    }
                    [b'=', ..] => return None,
                    [byte, rest @ ..] => {
                        result.push(if *byte == b'_' { b' ' } else { *byte });
                        remaining = rest;
                    }
                    [] => break result,
                }
            }
        }
        _ => return None,
    };
    let charset = encoding_rs::Encoding::for_label(&tail[2..charset_end])?;
    let (text, errors) = charset.decode_without_bom_handling(&bytes);
    if errors {
        None
    } else {
        Some((end + 2, text.into_owned()))
    }
}
fn decode_words(mut remaining: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut previous_word = false;
    while let Some((_, tail)) = remaining.split_first() {
        if previous_word {
            let whitespace = remaining
                .iter()
                .take_while(|byte| matches!(byte, b' ' | b'\t'))
                .count();
            let after_space = &remaining[whitespace..];
            if whitespace > 0
                && let Some((length, text)) = encoded_word(after_space)
            {
                output.extend_from_slice(text.as_bytes());
                remaining = &after_space[length..];
                continue;
            }
        }
        if let Some((length, text)) = encoded_word(remaining) {
            output.extend_from_slice(text.as_bytes());
            remaining = &remaining[length..];
            previous_word = true;
        } else {
            let next = memchr::memchr(b'=', tail).map_or(&[][..], |index| &tail[index..]);
            output.extend_from_slice(&remaining[..remaining.len() - next.len()]);
            remaining = next;
            previous_word = false;
        }
    }
    output
}
fn decode_filename(bytes: &[u8], encoding: &'static encoding_rs::Encoding) -> crate::Filename {
    use encoding_rs::DecoderResult;
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut decoded = String::new();
    let mut filename = crate::Filename::from(Vec::new());
    let mut offset = 0;
    loop {
        let remaining = &bytes[offset..];
        decoded.reserve(
            decoder
                .max_utf8_buffer_length_without_replacement(remaining.len())
                .expect("bounded MIME parameter"),
        );
        let (result, read) =
            decoder.decode_to_string_without_replacement(remaining, &mut decoded, true);
        offset += read;
        match result {
            DecoderResult::InputEmpty => break,
            DecoderResult::OutputFull => continue,
            DecoderResult::Malformed(length, after) => {
                filename.bytes.extend(decode_words(decoded.as_bytes()));
                decoded.clear();
                let end = offset - usize::from(after);
                let start = filename.bytes.len();
                filename
                    .bytes
                    .extend_from_slice(&bytes[end - usize::from(length)..end]);
                filename.malformed.push(start..filename.bytes.len());
            }
        }
    }
    filename.bytes.extend(decode_words(decoded.as_bytes()));
    filename
}

#[test]
fn malformed_stateful_filename_keeps_the_escape_and_following_text() {
    let bytes = b"a\x1b(X";
    let filename = decode_filename(bytes, encoding_rs::ISO_2022_JP);
    assert_eq!(filename.as_bytes(), bytes);
    assert_eq!(filename.malformed_ranges().len(), 1);
    assert_eq!(filename.malformed_ranges()[0], 1..2);
}

pub(crate) fn display_name(
    disposition: Option<&Structured>,
    content_type: &Structured,
) -> Result<Option<crate::Filename>, PreparationError> {
    let selected = if let Some(cd) = disposition {
        parameter_value(&cd.parameters, b"filename", false)?
    } else {
        None
    };
    let selected = match selected {
        Some(value) if !value.bytes.is_empty() => Some(value),
        _ => parameter_value(&content_type.parameters, b"name", false)?,
    };
    let Some(DecodedParameter { bytes, charset }) = selected else {
        return Ok(None);
    };
    let filename = match charset
        .as_deref()
        .and_then(encoding_rs::Encoding::for_label)
    {
        Some(encoding) => decode_filename(&bytes, encoding),
        None => decode_words(&bytes).into(),
    };
    Ok((!filename.as_bytes().is_empty()).then_some(filename))
}

#[test]
fn media_tokens_enforce_inclusive_bounds() {
    for (major, minor) in [(127, 1), (1, 127)] {
        let value = format!("{}/{}", "a".repeat(major), "b".repeat(minor));
        assert_eq!(
            structured(value.as_bytes(), true, &mut 0).unwrap().primary,
            value
        );
    }
    for (major, minor) in [(128, 1), (1, 128)] {
        let value = format!("{}/{}", "a".repeat(major), "b".repeat(minor));
        assert!(matches!(
            structured(value.as_bytes(), true, &mut 0),
            Err(PreparationError::Refused {
                kind: Refusal::LimitExceeded,
                ..
            })
        ));
    }
}

#[test]
fn parameter_forms_preserve_octets_and_refuse_structural_duplicates() {
    let value = |text: &[u8], structural| {
        let field = structured(text, false, &mut 0).unwrap();
        parameter_value(&field.parameters, b"filename", structural)
    };
    for (field, bytes, charset) in [
        (
            b"attachment; filename=ab".as_slice(),
            b"ab".as_slice(),
            None,
        ),
        (
            b"attachment; filename*=utf-8'en-US'a%20b",
            b"a b",
            Some(b"utf-8".as_slice()),
        ),
        (b"attachment; filename*1=b; filename*0=a", b"ab", None),
    ] {
        let decoded = value(field, true).unwrap().unwrap();
        assert_eq!(decoded.bytes, bytes);
        assert_eq!(decoded.charset.as_deref(), charset);
    }
    for field in [
        b"attachment; filename=ab; filename=cd".as_slice(),
        b"attachment; filename*0=ab; filename*0=cd",
    ] {
        assert!(value(field, true).is_err());
        assert_eq!(value(field, false).unwrap().unwrap().bytes, b"ab");
    }
    let gap = b"attachment; filename*0=a; filename*2=c";
    assert!(value(gap, true).is_err());
    assert!(value(gap, false).unwrap().is_none());
    assert!(
        value(b"attachment; filename**=ignored", true)
            .unwrap()
            .is_none()
    );
}

#[test]
fn parameter_comment_scan_accepts_exactly_the_nesting_limit() {
    let nested = |depth: usize| format!("a={}{}x; b=next", "(".repeat(depth), ")".repeat(depth));
    let admitted = nested(32);
    assert_eq!(
        parameter_end(admitted.as_bytes()).unwrap(),
        admitted.find(';').unwrap()
    );
    assert!(matches!(
        parameter_end(nested(33).as_bytes()),
        Err(PreparationError::Refused {
            kind: Refusal::LimitExceeded,
            ..
        })
    ));
}

#[test]
fn display_forms_follow_first_occurrence_without_duplicate_fallback() {
    let metadata = |parameters: &str| {
        let field = structured(format!("inline; {parameters}").as_bytes(), false, &mut 0).unwrap();
        let media = structured(b"text/plain", true, &mut 0).unwrap();
        display_name(Some(&field), &media)
            .unwrap()
            .map(|name| name.to_string_lossy().into_owned())
    };
    for (parameter, expected) in [
        ("filename=first; filename=second", Some("first")),
        ("filename=first; filename*=UTF-8''second", Some("first")),
        ("filename*=UTF-8''first; filename=second", Some("first")),
        (
            "filename*1=tail; filename=later; filename*0=head",
            Some("headtail"),
        ),
        (
            "filename*0=first; filename*0=other; filename*1=tail",
            Some("firsttail"),
        ),
        ("filename*=UTF-8''bad%XX; filename=valid", None),
        ("filename*1=gap; filename=valid", None),
    ] {
        assert_eq!(metadata(parameter).as_deref(), expected, "{parameter}");
    }
}
