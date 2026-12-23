//! Direct-entity MIME authorization.
use eml_message::{Preparation, PreparationError, Refusal, RunControl, prepare_message};
const ROOT: &str = "Content-Type: multipart/mixed; boundary=B\r\n\r\n";
const END: &str = "--B--\r\n";
const FILE: &str = "--B\r\nContent-Disposition: attachment\r\n\r\nfile\r\n";

#[test]
fn attached_unprotected_multipart_can_be_removed_without_parsing_its_payload() {
    for media in ["multipart/mixed", "multipart/report"] {
        let keep = "--B\r\n\r\nbody\r\n";
        let input = format!(
            "{ROOT}{keep}--B\r\nContent-Type: {media}\r\nContent-Disposition: attachment\r\n\r\ninvalid interior\r\n{END}"
        );
        let Preparation::Edited(edit) =
            prepare_message(input.as_bytes(), &RunControl::default()).unwrap()
        else {
            panic!("expected edit")
        };
        assert!(
            edit.as_bytes()
                .starts_with(format!("{ROOT}{keep}").as_bytes())
        );
        assert!(edit.as_bytes().ends_with(END.as_bytes()));
        assert_eq!(edit.removed()[0].content_type, media);
        assert_eq!(edit.removed()[0].decoded_bytes, None);
    }
}

#[test]
fn extension_and_missing_disposition_types_are_attachments() {
    for disposition in ["x-extension", "filename=f.txt"] {
        let input = format!(
            "{ROOT}--B\r\nContent-Type: application/octet-stream\r\nContent-Disposition: {disposition}\r\n\r\nfile\r\n{FILE}{END}"
        );
        let Preparation::Edited(edit) =
            prepare_message(input.as_bytes(), &RunControl::default()).unwrap()
        else {
            panic!("expected edit")
        };
        assert_eq!(edit.removed().len(), 2);
        assert_eq!(edit.note().entries, 2);
        assert!(matches!(
            prepare_message(edit.as_bytes(), &RunControl::default()),
            Ok(Preparation::NoChange(_))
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
        assert!(
            edit.as_bytes()
                .starts_with(format!("{ROOT}{keep}").as_bytes())
        );
        assert!(edit.as_bytes().ends_with(END.as_bytes()));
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
        assert!(
            edit.as_bytes()
                .starts_with(format!("{ROOT}{keep}").as_bytes())
        );
        assert!(edit.as_bytes().ends_with(END.as_bytes()));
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
