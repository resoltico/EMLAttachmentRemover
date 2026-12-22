//! Direct-entity MIME authorization.
use eml_message::{Preparation, PreparationError, Refusal, RunControl, prepare_message};
const ROOT: &str = "Content-Type: multipart/mixed; boundary=B\r\n\r\n";
const END: &str = "--B--\r\n";
const FILE: &str = "--B\r\nContent-Disposition: attachment\r\n\r\nfile\r\n";

#[test]
fn explicit_attachment_on_any_wrapper_removes_the_entire_opaque_entity() {
    for media in [
        "multipart/mixed",
        "multipart/signed",
        "multipart/report",
        "message/global",
    ] {
        let keep = "--B\r\nContent-Type: multipart/encrypted\r\n\r\nopaque body\r\n";
        let input = format!(
            "{ROOT}{keep}--B\r\nContent-Type: {media}\r\nContent-Disposition: attachment\r\nContent-Transfer-Encoding: unknown\r\n\r\ninvalid interior\r\n{END}"
        );
        let Preparation::Edited(edit) =
            prepare_message(input.as_bytes(), &RunControl::default()).unwrap()
        else {
            panic!("expected edit")
        };
        assert_eq!(edit.as_bytes(), format!("{ROOT}{keep}{END}").as_bytes());
        assert_eq!(edit.removed()[0].content_type, media);
        assert_eq!(edit.retention().opaque_compounds, 1);
    }
}

#[test]
fn retained_reasons_are_bounded_and_inline_names_are_not_filename_only() {
    let survivors = concat!(
        "--B\r\nContent-Disposition: attachment\r\nContent-ID:\r\n\r\ncid\r\n",
        "--B\r\nContent-Disposition: attachment\r\nContent-Location:\r\n\r\nlocation\r\n",
        "--B\r\nContent-Disposition: x-extension\r\n\r\nunknown\r\n",
        "--B\r\nContent-Type: text/plain; name=body.txt\r\n\r\nnamed\r\n",
        "--B\r\nContent-Disposition: inline; filename=inline.txt\r\n\r\ninline\r\n",
    );
    let input = format!("{ROOT}{survivors}{FILE}{END}");
    let Preparation::Edited(edit) =
        prepare_message(input.as_bytes(), &RunControl::default()).unwrap()
    else {
        panic!("expected edit")
    };
    assert_eq!(
        edit.as_bytes(),
        format!("{ROOT}{survivors}{END}").as_bytes()
    );
    assert_eq!(edit.retention().possible_resources, 2);
    assert_eq!(edit.retention().unknown_dispositions, 1);
    assert_eq!(edit.retention().filename_only, 1);
}

#[test]
fn conflicting_or_unknown_sole_survivors_cannot_authorize_an_edit() {
    for headers in [
        "Content-Disposition: attachment\r\nContent-ID:\r\n",
        "Content-Disposition: x-extension\r\n",
    ] {
        let input = format!("{ROOT}--B\r\n{headers}\r\nkept\r\n{FILE}{END}");
        assert!(matches!(
            prepare_message(input.as_bytes(), &RunControl::default()),
            Err(PreparationError::Refused {
                kind: Refusal::NoSafeCopy,
                ..
            })
        ));
    }
}

#[test]
fn ambiguous_attachment_controls_never_authorize_an_edit() {
    for headers in [
        "Content-Disposition: attachment other\r\n",
        "Content-Disposition: attachment\r\nContent-Disposition: inline\r\n",
    ] {
        let input = format!("{ROOT}--B\r\n\r\nbody\r\n--B\r\n{headers}\r\nfile\r\n{END}");
        assert!(
            matches!(prepare_message(input.as_bytes(), &RunControl::default()), Err(PreparationError::Refused { kind: Refusal::Malformed, section: Some(section), .. }) if section == "2")
        );
    }
}

#[test]
fn malformed_filename_parameters_still_allow_a_byte_exact_edit() {
    let keep = "--B\r\n\r\nbody\r\n";
    for headers in [
        "Content-Disposition: attachment; filename=\"a\"junk\r\n",
        "Content-Disposition: attachment; filename=\r\n",
        "Content-Disposition: attachment; filename=a/b.txt\r\n",
        "Content-Disposition: attachment; filename=a b.txt\r\n",
        "Content-Disposition: attachment; filename=a(comment)b.txt\r\n",
        "Content-Disposition: attachment; filename=a; FILENAME=b\r\n",
        "Content-Disposition: attachment; filename=a; filename*=UTF-8''b\r\n",
        "Content-Disposition: attachment; filename*0=a; filename*0*=UTF-8''b\r\n",
        "Content-Disposition: attachment; filename*0=a; filename*2=b\r\n",
        "Content-Disposition: attachment; filename*00=a\r\n",
        "Content-Disposition: attachment; filename*=UTF-8''a%XX\r\n",
    ] {
        let input = format!("{ROOT}{keep}--B\r\n{headers}\r\nfile\r\n{END}");
        let Preparation::Edited(edit) = prepare_message(input.as_bytes(), &RunControl::default())
            .unwrap_or_else(|error| panic!("{headers:?}: {error:?}"))
        else {
            panic!("expected edit for {headers:?}");
        };
        assert_eq!(edit.as_bytes(), format!("{ROOT}{keep}{END}").as_bytes());
    }
}

#[test]
fn valid_quoted_and_continued_attachment_controls_authorize_an_edit() {
    let keep = "--B\r\nContent-Disposition: inline; filename=a b.txt\r\n\r\nbody\r\n";
    for (parameter, filename) in [
        ("filename=\"\"", None),
        ("filename=\"a b.txt\"", Some("a b.txt")),
        (
            "filename*1=\" x.txt\"; filename*0*=UTF-8'en'caf%C3%A9",
            Some("café x.txt"),
        ),
    ] {
        let input = format!(
            "{ROOT}{keep}--B\r\nContent-Disposition: attachment; {parameter}\r\n\r\nfile\r\n{END}"
        );
        let Preparation::Edited(edit) =
            prepare_message(input.as_bytes(), &RunControl::default()).unwrap()
        else {
            panic!("expected edit")
        };
        assert_eq!(edit.as_bytes(), format!("{ROOT}{keep}{END}").as_bytes());
        assert_eq!(
            edit.removed()[0]
                .filename
                .as_ref()
                .map(|name| name.to_string_lossy())
                .as_deref(),
            filename
        );
    }
}
