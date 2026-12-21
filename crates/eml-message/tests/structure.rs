//! Outer MIME admission grammar.
use eml_message::{Preparation, PreparationError, Refusal, RunControl, prepare_message};
#[test]
fn physical_header_names_use_ftext_and_the_first_colon() {
    for byte in (0x21_u8..=0x7e).filter(|byte| *byte != b':') {
        let mut valid = vec![byte];
        valid.extend_from_slice(b": value:with:colons\r\n\r\nbody");
        assert!(matches!(
            prepare_message(&valid, &RunControl::default()),
            Ok(Preparation::NoChange(_))
        ));
        let mut wire = vec![byte];
        wire.extend_from_slice(b": value:with:colons\r\nnot a field\r\n");
        refusal(&wire, Refusal::HeaderSyntax { line: 2 });
    }
    for byte in [0, b' ', b'\t', 0x7f, 0x80, 0xff] {
        let mut wire = vec![b'X', byte, b'Y'];
        wire.extend_from_slice(b": value\r\nnot a field\r\n");
        refusal(&wire, Refusal::NotEmail);
    }
    refusal(
        b"X:Y: still a value\r\nnot a field\r\n",
        Refusal::HeaderSyntax { line: 2 },
    );
    let wire = b":not a field\r\nContent-Type: multipart/signed\r\n";
    refusal(wire, Refusal::NotEmail);
}
#[test]
fn message_root_envelopes_require_a_following_field() {
    refusal(
        b"From owner\r\nSubject: valid field\r\nnot a field\r\n",
        Refusal::HeaderSyntax { line: 2 },
    );
    for wire in [
        b"From owner\r\nnot a field\r\nContent-Type: multipart/signed\r\n".as_slice(),
        b"From owner\r\n Subject: not a field\r\n",
    ] {
        refusal(wire, Refusal::NotEmail);
    }

    let forward = b"Content-Type: message/rfc822\r\n\r\nFrom owner\r\nnot a header";
    assert!(matches!(
        prepare_message(forward, &RunControl::default()),
        Ok(Preparation::NoChange(_))
    ));
}

fn refusal(wire: &[u8], expected: Refusal) {
    assert!(
        matches!(prepare_message(wire, &RunControl::default()), Err(PreparationError::Refused { kind, .. }) if kind == expected)
    );
}
