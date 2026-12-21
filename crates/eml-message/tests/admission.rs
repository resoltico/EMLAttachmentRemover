//! Message-root admission is distinct from MIME-part defaults and payload validation.
use eml_message::{Preparation, PreparationError, Refusal, RunControl, prepare_message};

#[test]
fn non_messages_cannot_acquire_an_implicit_plain_text_root() {
    for wire in [
        b"".as_slice(),
        b"\r\n",
        b"\n\nbody",
        b"not an email at all\0\xff",
        b"plain text",
        b"not a header\r\nSubject: too late\r\n\r\nbody",
        b": empty name\r\n\r\nbody",
        b"Bad name: value\n\nbody",
        b"X\0Y: value\n\nbody",
        b" Subject: orphan\n\nbody",
        b"From owner\n\nbody",
    ] {
        assert!(
            matches!(
                prepare_message(wire, &RunControl::default()),
                Err(PreparationError::Refused {
                    kind: Refusal::NotEmail,
                    section: None,
                    ..
                })
            ),
            "{wire:?}"
        );
    }
}

#[test]
fn minimal_exports_are_exact_and_repeatable_without_full_rfc_validation() {
    for wire in [
        b"From: a@example.test\r\nDate: Fri, 6 Nov 2026 12:00:00 +0200\r\n\r\n".as_slice(),
        b"Subject:",
        b"Subject: only\n",
        b"Subject: folded\n continuation\n\ntext",
        b"X-Private: value\r\n\r\nbody",
        b"Content-Type: text/html\n\n<p>body</p>",
        b"From owner\rSubject: export\r\rbody",
        b"\xef\xbb\xbfSubject: BOM\n\nbody",
        b"\xef\xbb\xbfFrom owner\rSubject: export\r\rbody",
        b"Subject: bytes\n\n\0\xff",
        "Subject: Sveiki\r\n\r\nLabdien, pasaule! 🌍".as_bytes(),
    ] {
        for _ in 0..2 {
            assert!(matches!(
                prepare_message(wire, &RunControl::default()),
                Ok(Preparation::NoChange(_))
            ));
        }
    }
}
