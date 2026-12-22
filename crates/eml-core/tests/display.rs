//! Independent human display oracles over native units and controls.
use eml_core::display::{DisplayPath, DisplayText};
use std::path::Path;
#[cfg(windows)]
use std::{ffi::OsString, path::PathBuf};

#[test]
fn display_path_matches_hand_authored_control_and_printable_oracles() {
    let path = Path::new("mail/\n\r\t\u{1b}[31m\u{85}\u{2028}\u{2029}\u{202e}\u{2066}.eml");
    #[cfg(unix)]
    let expected =
        r"mail/<U+000A><U+000D><U+0009><U+001B>[31m<U+0085><U+2028><U+2029><U+202E><U+2066>.eml";
    #[cfg(windows)]
    let expected =
        r"mail\<U+000A><U+000D><U+0009><U+001B>[31m<U+0085><U+2028><U+2029><U+202E><U+2066>.eml";
    assert_eq!(DisplayPath::new(path).to_string(), expected);
    let printable = "mail/日本語/👩\u{200d}💻/a\\b-'\".eml";
    #[cfg(unix)]
    let expected = r#"mail/日本語/👩<U+200D>💻/a\b-'".eml"#;
    #[cfg(windows)]
    let expected = r#"mail\日本語\👩<U+200D>💻\a\b-'".eml"#;
    assert_eq!(DisplayPath::new(Path::new(printable)).to_string(), expected);
}

#[test]
fn human_text_preserves_readable_scripts_and_exposes_formatting_controls() {
    let input = "日本語-مرحبا-\u{202e}report\n\u{2066}file\u{2069}.eml";
    let expected = r"日本語-مرحبا-<U+202E>report<U+000A><U+2066>file<U+2069>.eml";
    assert_eq!(DisplayText::new(input).to_string(), expected);
    assert_eq!(DisplayPath::new(Path::new(input)).to_string(), expected);
    assert_eq!(
        DisplayText::new("日本語 مرحبا 👩‍💻").to_string(),
        "日本語 مرحبا 👩<U+200D>💻"
    );
}

#[test]
fn display_path_leaves_no_c0_c1_line_or_bidi_controls_in_display() {
    for unit in (0..=0x1f)
        .chain(0x7f..=0x9f)
        .chain([0x061c, 0x200e, 0x200f])
        .chain(0x2028..=0x202e)
        .chain(0x2066..=0x2069)
    {
        let character = char::from_u32(unit).unwrap();
        let input = format!("before{character}after");
        let displayed = DisplayPath::new(Path::new(&input)).to_string();
        assert!(!displayed.contains(character), "unescaped U+{unit:04X}");
        let escaped = format!("<U+{unit:04X}>");
        assert_eq!(displayed, format!("before{escaped}after"));
    }
}

#[test]
#[cfg(unix)]
fn display_path_preserves_invalid_bytes_without_impersonating_filename_text() {
    use std::os::unix::ffi::OsStrExt;
    let cases: &[(&[u8], &str)] = &[
        (b"odd-\xff.eml", "odd-<0xFF>.eml"),
        (b"odd-\xfe.eml", "odd-<0xFE>.eml"),
        ("odd-�.eml".as_bytes(), "odd-�.eml"),
        (b"odd-<0xFF>.eml", "odd-<<0xFF>.eml"),
        (b"\xe6\x97\xa5\xff\xc3\xa9\xe2\x82", "日<0xFF>é<0xE2><0x82>"),
        (b"\x80\xf0\x9f", "<0x80><0xF0><0x9F>"),
        (b"valid?/#/a\\b", r"valid?/#/a\b"),
    ];
    for (bytes, expected) in cases {
        let path = Path::new(std::ffi::OsStr::from_bytes(bytes));
        assert_eq!(DisplayPath::new(path).to_string(), *expected, "{bytes:?}");
    }
}

#[test]
#[cfg(windows)]
fn display_path_preserves_surrogate_pairs_and_distinguishes_unpaired_units() {
    use std::os::windows::ffi::OsStringExt;
    for (units, expected) in [
        (vec![0xD800], "<U+D800>"),
        (vec![0xD801], "<U+D801>"),
        (vec![0xFFFD], "�"),
        ("<U+D800>".encode_utf16().collect(), "<<U+D800>"),
        (
            r"C:\ordinary/folder/a.eml".encode_utf16().collect(),
            r"C:\ordinary\folder\a.eml",
        ),
        (
            vec![0x43, 0x3A, 0x5C, 0xD83D, 0xDC69, 0x200D, 0xD83D, 0xDCBB],
            "C:\\👩<U+200D>💻",
        ),
    ] {
        let path = PathBuf::from(OsString::from_wide(&units));
        assert_eq!(DisplayPath::new(&path).to_string(), expected);
    }
}

#[test]
fn native_unit_markers_do_not_double_escape_controls_or_change_text_formatting() {
    assert_eq!(
        DisplayPath::new(Path::new("<literal>\n\u{202e}\\n")).to_string(),
        r"<<literal><U+000A><U+202E>\n"
    );
    assert_eq!(
        DisplayText::new("<literal>\n").to_string(),
        "<<literal><U+000A>"
    );
}

#[test]
fn required_filename_controls_and_literals_use_one_grammar() {
    for (input, expected) in [
        ("a<b", "a<<b"),
        ("lit\\nx", "lit\\nx"),
        ("lit\nx", "lit<U+000A>x"),
        ("\\u{1b}", "\\u{1b}"),
        ("\u{1b}[31m", "<U+001B>[31m"),
        ("invoice\u{202e}fdp.exe", "invoice<U+202E>fdp.exe"),
        ("zw\u{200b}x", "zw<U+200B>x"),
        ("\u{feff}x", "<U+FEFF>x"),
        ("soft\u{ad}hyphen", "soft<U+00AD>hyphen"),
        ("tag\u{e0041}", "tag<U+E0041>"),
        ("para\u{2029}x", "para<U+2029>x"),
        ("Café 日本 ✓", "Café 日本 ✓"),
        ("a\0b.pdf", "a<U+0000>b.pdf"),
    ] {
        assert_eq!(DisplayText::new(input).to_string(), expected);
        assert_eq!(DisplayPath::new(Path::new(input)).to_string(), expected);
    }
    assert_eq!(
        DisplayText::from_bytes(b"bad\xff\xfe.eml").to_string(),
        "bad<0xFF><0xFE>.eml"
    );
}
