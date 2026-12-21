//! Physical framing during direct-entity edits.
use eml_message::{Preparation, PreparationError, Refusal, RunControl, prepare_message};

#[test]
fn changed_root_strips_only_its_stale_fields_and_keeps_mixed_framing() {
    for eol in ["\r", "\n", "\r\n"] {
        let root = [
            "Subject: test",
            "Content-Type: multipart/mixed; boundary=B",
            "",
            "preamble",
        ]
        .join(eol);
        let stale = [
            "DKIM-Signature: stale",
            " Folded",
            "Content-Length: 42",
            "Lines: 5",
            "Content-MD5: stale",
            "",
        ]
        .join(eol);
        let keep = [
            "--B",
            "Content-Type: multipart/report",
            "Content-Length: internal",
            "",
            "opaque tail",
            "",
        ]
        .join(eol);
        let drop = ["--B", "Content-Disposition: attachment", "", "file", ""].join(eol);
        let end = ["--B-- \t", " \t", ""].join(eol);
        let input = format!("{stale}{root}{eol}{keep}{drop}{end}");
        let Preparation::Edited(edit) =
            prepare_message(input.as_bytes(), &RunControl::default()).unwrap()
        else {
            panic!("expected edit")
        };
        assert_eq!(
            edit.as_bytes(),
            format!("{root}{eol}{keep}{end}").as_bytes()
        );
        assert_eq!(
            edit.stripped_fields(),
            ["content-length", "content-md5", "dkim-signature", "lines"]
        );
    }
}

#[test]
fn retained_opaque_epilogue_is_exact_and_outer_tail_is_refused_only_for_an_edit() {
    let root = "Content-Type: multipart/mixed; boundary=B\r\n\r\n";
    let kept = "--B\r\nContent-Type: multipart/alternative; boundary=A\r\n\r\n--A\r\n\r\nbody\r\n--A--\rretained opaque tail\n";
    let remove = "--B\r\nContent-Disposition: attachment\r\n\r\nfile\r\n";
    let closing = "--B--\r\n";
    let input = format!("{root}{kept}{remove}{closing}");
    let Preparation::Edited(edit) =
        prepare_message(input.as_bytes(), &RunControl::default()).unwrap()
    else {
        panic!("expected edit")
    };
    assert_eq!(edit.as_bytes(), format!("{root}{kept}{closing}").as_bytes());
    let trailing = format!("{input}unknown");
    assert!(matches!(
        prepare_message(trailing.as_bytes(), &RunControl::default()),
        Err(PreparationError::Refused {
            kind: Refusal::TrailingContent,
            ..
        })
    ));
    let unchanged = format!("{root}{kept}{closing}unknown");
    assert!(matches!(
        prepare_message(unchanged.as_bytes(), &RunControl::default()),
        Ok(Preparation::NoChange(_))
    ));
}

#[test]
fn root_controls_and_delimiters_fail_before_any_edit() {
    for (header, body) in [
        ("boundary=B; boundary=A", "--B\r\n\r\nbody\r\n--B--\r\n"),
        ("boundary=B", "--B\r\n\r\nbody\r\n--BX--\r\n"),
        ("boundary=B", "--B--\r\n"),
        (
            "boundary=B\r\nContent-Transfer-Encoding: base64",
            "--B\r\n\r\nbody\r\n--B--\r\n",
        ),
        (
            "boundary=B\r\nContent-Transfer-Encoding: 8bit\r\nContent-Transfer-Encoding: binary",
            "--B\r\n\r\nbody\r\n--B--\r\n",
        ),
    ] {
        let input = format!("Content-Type: multipart/mixed; {header}\r\n\r\n{body}");
        assert!(matches!(
            prepare_message(input.as_bytes(), &RunControl::default()),
            Err(PreparationError::Refused {
                kind: Refusal::Malformed,
                ..
            })
        ));
    }
}

#[test]
fn refusing_stale_field_splice_prevents_cr_and_lf_from_merging() {
    let input = b"Content-Type: multipart/mixed; boundary=B\rDKIM-Signature: stale\r\n\n--B\r\n\r\nbody\r\n--B\r\nContent-Disposition: attachment\r\n\r\nfile\r\n--B--\r\n";
    assert!(matches!(
        prepare_message(input, &RunControl::default()),
        Err(PreparationError::Refused {
            kind: Refusal::Malformed,
            detail: "Removing authorized spans would merge retained MIME line endings",
            ..
        })
    ));
}

#[test]
fn adjacent_delimiters_preserve_an_empty_default_entity() {
    let input = b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n--B\r\nContent-Disposition: attachment\r\n\r\nfile\r\n--B--\r\n";
    let Preparation::Edited(edit) = prepare_message(input, &RunControl::default()).unwrap() else {
        panic!("expected edit")
    };
    assert_eq!(
        edit.as_bytes(),
        b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n--B--\r\n"
    );
}
