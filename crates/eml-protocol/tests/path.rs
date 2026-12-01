//! Output transport oracles contain independently reviewed native bytes, not file I/O.
#![cfg(any(unix, windows))]
use base64::{Engine, engine::general_purpose::STANDARD};
use eml_protocol::PathValue;
use eml_protocol::records::{NativePathRecord, PathEncoding};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

#[test]
fn ascii_path_matches_the_hand_authored_wire_value() {
    let path = Path::new("mail/a.eml");
    let actual = serde_json::to_string(&PathValue::new(path, path)).unwrap();
    #[cfg(unix)]
    let expected = r#"{"display":"mail/a.eml","native":{"encoding":"unix-bytes","base64":"bWFpbC9hLmVtbA=="}}"#;
    #[cfg(windows)]
    let expected = r#"{"display":"mail/a.eml","native":{"encoding":"windows-utf16le","base64":"bQBhAGkAbAAvAGEALgBlAG0AbAA="}}"#;
    assert_eq!(actual, expected);
}

#[test]
fn nonunicode_native_units_remain_distinct_from_lossy_display() {
    #[cfg(unix)]
    let (path, expected) = {
        use std::os::unix::ffi::OsStringExt;
        (
            PathBuf::from(OsString::from_vec(vec![0x61, 0xff, 0x62])),
            r#"{"display":"a�b","native":{"encoding":"unix-bytes","base64":"Yf9i"}}"#,
        )
    };
    #[cfg(windows)]
    let (path, expected) = {
        use std::os::windows::ffi::OsStringExt;
        (
            PathBuf::from(OsString::from_wide(&[0x61, 0xd800, 0x62])),
            r#"{"display":"a�b","native":{"encoding":"windows-utf16le","base64":"YQAA2GIA"}}"#,
        )
    };
    assert_eq!(
        serde_json::to_string(&PathValue::new(&path, &path)).unwrap(),
        expected
    );
}

#[test]
fn output_preserves_spelling_and_json_strings_do_not_introduce_physical_lf() {
    for spelling in [
        "alias/.././mail.eml",
        "mail/\n\u{85}\u{2028}\u{2029}\u{1b}\\\".eml",
    ] {
        let path = Path::new(spelling);
        let encoded = serde_json::to_string(&PathValue::new(path, path)).unwrap();
        assert!(!encoded.as_bytes().contains(&b'\n'));
        let object: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(object["display"], spelling);
        if spelling.contains('\u{2028}') {
            assert!(encoded.contains('\u{85}'));
            assert!(encoded.contains('\u{2028}'));
            assert!(encoded.contains('\u{2029}'));
            assert!(encoded.contains(r"\n"));
            assert!(encoded.contains(r"\u001b"));
        }
    }
}

#[test]
fn distinct_core_display_and_native_facts_match_hand_authored_wire_bytes() {
    let actual =
        serde_json::to_string(&PathValue::new(Path::new("A"), Path::new("request alias"))).unwrap();
    #[cfg(unix)]
    let expected =
        r#"{"display":"request alias","native":{"encoding":"unix-bytes","base64":"QQ=="}}"#;
    #[cfg(windows)]
    let expected =
        r#"{"display":"request alias","native":{"encoding":"windows-utf16le","base64":"QQA="}}"#;
    assert_eq!(actual, expected);
}

#[test]
fn record_navigation_rejects_foreign_native_units_and_enforces_exact_byte_budget() {
    let (native, foreign) = if cfg!(windows) {
        (PathEncoding::WindowsUtf16Le, PathEncoding::UnixBytes)
    } else {
        (PathEncoding::UnixBytes, PathEncoding::WindowsUtf16Le)
    };
    // Both encodings could interpret these two nonzero bytes.
    let small = |encoding| NativePathRecord {
        encoding,
        base64: "YWE=".into(),
    };
    assert!(small(native).native_path().is_some());
    assert!(small(foreign).native_path().is_none());
    let bytes = vec![b'a'; 8_388_608 + 2];
    let exact = NativePathRecord {
        encoding: native,
        base64: STANDARD.encode(&bytes[..8_388_608]),
    };
    assert!(exact.native_path().is_some());
    for excess in [1, 2] {
        let oversized = NativePathRecord {
            encoding: native,
            base64: STANDARD.encode(&bytes[..8_388_608 + excess]),
        };
        assert!(oversized.native_path().is_none());
    }
}
