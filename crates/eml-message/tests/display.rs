//! Display metadata does not grant MIME roles or choose operational paths.
use eml_message::{Preparation, RemovalReason, RunControl, prepare_message};
fn metadata(parameters: &str) -> Option<String> {
    let wire = format!(
        "Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nbody\r\n--B\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; {parameters}\r\n\r\nx\r\n--B--\r\n"
    );
    let Preparation::Edited(result) =
        prepare_message(wire.as_bytes(), &RunControl::default()).unwrap()
    else {
        panic!("expected edit")
    };
    assert_eq!(result.removed().len(), 1);
    assert_eq!(result.removed()[0].reason, RemovalReason::Attachment);
    result.removed()[0]
        .filename
        .as_ref()
        .map(|name| name.to_string_lossy().into_owned())
}
#[test]
fn declared_display_charsets_and_encoded_words() {
    for (parameter, expected) in [
        ("filename*=UTF-8''%E2%82%AC.pdf", "€.pdf"),
        ("filename*=iso-8859-1''caf%E9.pdf", "café.pdf"),
        ("filename*=unknown''caf%C3%A9.pdf", "café.pdf"),
        ("filename=\"=?UTF-8?B?4oKsLnBkZg==?=\"", "€.pdf"),
        ("filename=\"=?ISO-8859-1?Q?caf=E9.pdf?=\"", "café.pdf"),
        ("filename=\"=?UTF-8?Q?a_b.pdf?=\"", "a b.pdf"),
        ("filename=\"=?UTF-8?B?broken!?=\"", "=?UTF-8?B?broken!?="),
    ] {
        assert_eq!(
            metadata(parameter).as_deref(),
            Some(expected),
            "{parameter}"
        );
    }
}
#[test]
fn display_controls_and_scalar_limit() {
    assert_eq!(
        metadata("filename*=UTF-8''a%00b%C2%85c%7F.pdf"),
        Some("a\0b\u{0085}c\u{007f}.pdf".into())
    );
    let symbols = "😀".repeat(256);
    let name = metadata(&format!("filename=\"{symbols}\"")).unwrap();
    assert_eq!(name, symbols);
    assert_eq!(
        metadata("filename=\"quote\\\"back\\\\slash.pdf\""),
        Some("quote\"back\\slash.pdf".into())
    );
}
#[test]
fn display_comments_and_malformed_encoded_prefixes_are_bounded() {
    assert_eq!(metadata("filename=a.pdf (tail)"), Some("a.pdf".into()));
    let malformed = "=?a?B?x".repeat(16_000);
    let result = metadata(&format!("filename=\"{malformed}\"")).unwrap();
    assert_eq!(result, malformed);
}
#[test]
fn adjacent_encoded_words_suppress_only_interword_lws() {
    for (value, expected) in [
        ("=?UTF-8?B?YQ==?= =?UTF-8?B?Yg==?=", "ab"),
        ("=?UTF-8?B?YQ==?=  \t =?UTF-8?Q?b?=", "ab"),
        ("=?UTF-8?Q?a?=\r\n \t=?UTF-8?Q?b?=", "ab"),
        ("=?UTF-8?Q?a?= ordinary", "a ordinary"),
        ("ordinary =?UTF-8?Q?b?=", "ordinary b"),
        ("=?UTF-8?Q?a?= =?UTF-8?B?broken!?=", "a =?UTF-8?B?broken!?="),
    ] {
        assert_eq!(
            metadata(&format!("filename=\"{value}\"")).as_deref(),
            Some(expected),
            "{value}"
        );
    }
}
#[test]
fn invalid_encoded_word_syntax_remains_literal() {
    for value in [
        "=?UTF-8?Q?this is text?=",
        "=?UTF-8?Q?a\tb?=",
        "=?UTF-8?Q?a?b?=",
        "=?UTF-8?Q?é?=",
        "=?UTF-8?Q??=",
        "=?UTF-8?Q?=XX?=",
    ] {
        assert_eq!(
            metadata(&format!("filename=\"{value}\"")).as_deref(),
            Some(value)
        );
    }
}
#[test]
fn long_encoded_filename_words_preserve_decoded_bytes() {
    let prefix = "a".repeat(64);
    let value = format!("=?UTF-8?Q?{prefix}=0D=0Ab.pdf?=");
    assert!(value.len() > 75);
    assert_eq!(
        metadata(&format!("filename=\"{value}\"")),
        Some(format!("{prefix}\r\nb.pdf"))
    );
}
#[test]
fn encoded_word_exact_75_byte_boundary_and_empty_b_word() {
    let valid = format!("=?UTF-8?Q?{}?=", "a".repeat(63));
    assert_eq!(valid.len(), 75);
    assert_eq!(
        metadata(&format!("filename=\"{valid}\"")),
        Some("a".repeat(63))
    );
    assert_eq!(
        metadata("filename=\"=?UTF-8?B??=\""),
        Some("=?UTF-8?B??=".into())
    );
}
#[test]
fn invalid_charset_tokens_stay_literal_and_preserve_neighboring_lws() {
    for (value, expected) in [
        ("=? UTF-8?Q?x?=", "=? UTF-8?Q?x?="),
        ("=?UTF-8\t?Q?x?=", "=?UTF-8\t?Q?x?="),
        ("=??Q?x?=", "=??Q?x?="),
        ("=?UTF-8?Q?a?= =? UTF-8?Q?x?=", "a =? UTF-8?Q?x?="),
    ] {
        assert_eq!(
            metadata(&format!("filename=\"{value}\"")).as_deref(),
            Some(expected)
        );
    }
}
