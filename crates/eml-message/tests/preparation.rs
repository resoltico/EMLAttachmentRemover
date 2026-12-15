//! Independent synthetic golden and MIME policy contracts.
use eml_message::{
    PreparationError, Refusal, RemovalReason as Reason, RemovedPart, RunControl, prepare_message,
};
macro_rules! fixture {
    ($folder:literal, $name:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/contract/mime/",
            $folder,
            "/",
            $name,
            ".eml"
        ))
        .as_slice()
    };
}
fn removed(
    section: &str,
    media: &str,
    filename: Option<&str>,
    bytes: u64,
    reason: Reason,
) -> RemovedPart {
    RemovedPart {
        section: section.into(),
        content_type: media.into(),
        filename: filename.map(Into::into),
        bytes,
        reason,
    }
}
fn check(input: &[u8], expected: &[u8], removals: Vec<RemovedPart>) {
    let result = prepare_message(input, &RunControl::default()).unwrap();
    assert_eq!(result.as_bytes(), expected);
    assert_eq!(result.removed(), removals);
    assert!(result.stripped_fields().is_empty());
    let again = prepare_message(result.as_bytes(), &RunControl::default()).unwrap();
    assert_eq!(again.as_bytes(), expected);
    assert!(again.removed().is_empty());
    assert!(again.stripped_fields().is_empty());
}
#[test]
fn gmail_attachment() {
    check(
        fixture!("inputs", "01-gmail-attachment"),
        fixture!("golden", "01-gmail-attachment"),
        vec![removed(
            "2",
            "application/pdf",
            Some("report.pdf"),
            507,
            Reason::Attachment,
        )],
    );
}
#[test]
fn outlook_related_image() {
    check(
        fixture!("inputs", "02-outlook-related-image"),
        fixture!("golden", "02-outlook-related-image"),
        vec![removed(
            "2",
            "image/png",
            Some("image001.png"),
            351,
            Reason::RelatedResource,
        )],
    );
}
#[test]
fn apple_mail_both_html_bodies() {
    check(
        fixture!("inputs", "03-apple-mail-inline-image"),
        fixture!("golden", "03-apple-mail-inline-image"),
        vec![removed(
            "2.2",
            "image/jpeg",
            Some("IMG_0001.jpeg"),
            332,
            Reason::NonBodyPart,
        )],
    );
}
#[test]
fn calendar_invite() {
    check(
        fixture!("inputs", "04-calendar-invite"),
        fixture!("golden", "04-calendar-invite"),
        vec![
            removed("1.3", "text/calendar", None, 141, Reason::NonBodyPart),
            removed(
                "2",
                "application/ics",
                Some("invite.ics"),
                187,
                Reason::Attachment,
            ),
        ],
    );
}
#[test]
fn forwarded_inline_message() {
    check(
        fixture!("inputs", "05-forwarded-inline-message"),
        fixture!("golden", "05-forwarded-inline-message"),
        vec![removed(
            "2.2",
            "application/pdf",
            Some("report.pdf"),
            507,
            Reason::Attachment,
        )],
    );
}
#[test]
fn smime_signed_refuses_at_root() {
    assert!(matches!(
        prepare_message(
            fixture!("inputs", "06-smime-signed"),
            &RunControl::default()
        ),
        Err(PreparationError::Refused {
            kind: Refusal::Protected,
            section: None,
            ..
        })
    ));
}
#[test]
fn sloppy_qp_body_is_not_regenerated() {
    check(
        fixture!("inputs", "07-sloppy-quoted-printable"),
        fixture!("golden", "07-sloppy-quoted-printable"),
        vec![removed(
            "2",
            "application/pdf",
            Some("report.pdf"),
            507,
            Reason::Attachment,
        )],
    );
}
#[test]
fn undeclared_eightbit_body_is_not_regenerated() {
    check(
        fixture!("inputs", "08-eightbit-without-cte"),
        fixture!("golden", "08-eightbit-without-cte"),
        vec![removed(
            "2",
            "application/pdf",
            Some("report.pdf"),
            507,
            Reason::Attachment,
        )],
    );
}
#[test]
fn attachment_only_has_no_body() {
    assert!(matches!(
        prepare_message(
            fixture!("inputs", "09-attachment-only"),
            &RunControl::default()
        ),
        Err(PreparationError::Refused {
            kind: Refusal::NoBody,
            ..
        })
    ));
}
#[test]
fn named_text_without_attachment_disposition_is_removed() {
    check(
        fixture!("inputs", "10-text-file-without-disposition"),
        fixture!("golden", "10-text-file-without-disposition"),
        vec![removed(
            "2",
            "text/plain",
            Some("notes.txt"),
            51,
            Reason::Attachment,
        )],
    );
}
#[test]
fn nested_all_attachment_container_collapses() {
    check(
        fixture!("inputs", "11-all-attachment-nested-container"),
        fixture!("golden", "11-all-attachment-nested-container"),
        vec![
            removed(
                "2.1",
                "application/pdf",
                Some("report.pdf"),
                507,
                Reason::Attachment,
            ),
            removed("2.2", "image/png", Some("a.png"), 319, Reason::Attachment),
        ],
    );
}
#[test]
fn winmail_attachment() {
    check(
        fixture!("inputs", "12-winmail-dat"),
        fixture!("golden", "12-winmail-dat"),
        vec![removed(
            "2",
            "application/ms-tnef",
            Some("winmail.dat"),
            157,
            Reason::Attachment,
        )],
    );
}
#[test]
fn transport_variants_keep_exact_original_terminators() {
    let input = fixture!("inputs", "01-gmail-attachment");
    let golden = fixture!("golden", "01-gmail-attachment");
    for ending in [b"\n".as_slice(), b"\r".as_slice(), b"\r\n".as_slice()] {
        let convert = |bytes: &[u8]| {
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes.get(i..i + 2) == Some(b"\r\n") {
                    out.extend_from_slice(ending);
                    i += 2;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            out
        };
        check(
            &convert(input),
            &convert(golden),
            vec![removed(
                "2",
                "application/pdf",
                Some("report.pdf"),
                if ending.len() == 2 { 507 } else { 503 },
                Reason::Attachment,
            )],
        );
    }
}
fn refusal(input: &[u8], expected: Refusal) {
    assert!(
        matches!(prepare_message(input,&RunControl::default()),Err(PreparationError::Refused{kind,..}) if kind==expected),
        "{expected:?}: {:?}",
        prepare_message(input, &RunControl::default())
    );
}
#[test]
fn minimal_structured_roots_preserve_empty_and_binary_bodies() {
    for input in [
        b"Subject: fields only\r\n".as_slice(),
        b"Content-Type: text/html\r\n\r\n",
        b"Content-Type: text/plain\r\nContent-Disposition: attachment\r\n\r\nbody",
        b"Subject: meeting\r\rMeeting at 10:00\rfinal",
        b"From owner\rSubject: test\r\rbody",
        b"Subject: binary body\r\n\r\nbody\0bytes\xff",
    ] {
        check(input, input, vec![]);
    }
}
#[test]
fn all_protected_types_refuse_and_attachment_opacity_wins() {
    for media in [
        "multipart/signed",
        "multipart/encrypted",
        "application/pkcs7-mime",
        "application/x-pkcs7-mime",
        "application/pkcs7-signature",
        "application/x-pkcs7-signature",
        "application/pgp-encrypted",
        "application/pgp-signature",
    ] {
        refusal(
            format!("Content-Type: {media}\r\n\r\nnot parsed").as_bytes(),
            Refusal::Protected,
        );
        let input = format!(
            "Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nbody\r\n--B\r\nContent-Type: {media}\r\nContent-Disposition: attachment\r\n\r\ninvalid interior\r\n--B--\r\n"
        );
        let result = prepare_message(input.as_bytes(), &RunControl::default()).unwrap();
        assert_eq!(result.removed().len(), 1);
        assert_eq!(result.removed()[0].reason, Reason::Attachment);
    }
}
#[test]
fn malformed_control_headers_refuse_without_headerless_fallback() {
    refusal(b" orphan", Refusal::NotEmail);
    for input in [
        b"Subject: starts\r\nnot a field\r\n\r\nbody".as_slice(),
        b"Subject: starts\r\nContent-Type : text/plain\r\n\r\nbody",
    ] {
        refusal(input, Refusal::HeaderSyntax { line: 2 });
    }
    for input in [
        b"Content-Type: text/plain\r\nContent-Type: text/plain\r\n\r\nbody".as_slice(),
        b"Content-Disposition: attachment (unterminated\r\n\r\nbody",
        b"Content-Type: text/plain junk\r\n\r\nbody",
        b"Content-Disposition: attachment (comment)junk\r\n\r\nbody",
    ] {
        refusal(input, Refusal::Malformed);
    }
}
#[test]
fn opaque_attachment_interior_is_not_parsed() {
    let input=b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nbody\r\n--B\r\nContent-Type: multipart/mixed\r\nContent-Disposition: attachment; filename=\"a.pdf\"junk\r\n\r\nmalformed interior\r\n--B--\r\n";
    let result = prepare_message(input, &RunControl::default()).unwrap();
    assert_eq!(result.removed().len(), 1);
    assert_eq!(result.removed()[0].filename, None);
}
#[test]
fn related_nonfirst_root_and_irrelevant_ids() {
    let input=b"Content-Type: multipart/related; boundary=B; start=\"(lead) <root@x> (tail)\"; type=\"wrong/advisory\"\r\n\r\n--B\r\nContent-Type: multipart/signed\r\nContent-ID: <resource>\r\n\r\nopaque protected resource\r\n--B\r\nContent-Type: text/html\r\nContent-ID: <root@x>\r\n\r\n<p>body</p>\r\n--B--\r\n";
    let result = prepare_message(input, &RunControl::default()).unwrap();
    assert_eq!(result.removed()[0].section, "1");
    assert_eq!(result.removed()[0].reason, Reason::RelatedResource);
    let no_start=b"Content-Type: multipart/related; boundary=B\r\n\r\n--B\r\nContent-ID: broken irrelevant\r\n\r\nbody\r\n--B\r\nContent-Type: image/png\r\nContent-ID: broken duplicate\r\nContent-ID: irrelevant\r\n\r\nresource\r\n--B--\r\n";
    assert!(prepare_message(no_start, &RunControl::default()).is_ok());
}
#[test]
fn changed_root_and_container_stale_fields_are_complete_deletions() {
    let input=b"From owner\r\nSubject: test\r\nContent-Type: multipart/mixed; boundary=B\r\nContent-Length: 999\r\n continuation\r\nLines: 50\r\nContent-MD5: stale\r\nDKIM-Signature: stale\r\nDomainKey-Signature: stale\r\nARC-Seal: stale\r\nARC-Message-Signature: stale\r\nARC-Authentication-Results: stale\r\nX-MS-Has-Attach: yes\r\n\r\npreamble\r\n--B\r\nContent-Length: keep unchanged leaf\r\n\r\nbody\r\n--B\r\nContent-Type: image/png\r\n\r\nimage\r\n--B--\r\nepilogue";
    let expected=b"From owner\r\nSubject: test\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\npreamble\r\n--B\r\nContent-Length: keep unchanged leaf\r\n\r\nbody\r\n--B--\r\n";
    let result = prepare_message(input, &RunControl::default()).unwrap();
    assert_eq!(result.as_bytes(), expected);
    assert_eq!(
        result.stripped_fields(),
        [
            "arc-authentication-results",
            "arc-message-signature",
            "arc-seal",
            "content-length",
            "content-md5",
            "dkim-signature",
            "domainkey-signature",
            "lines",
            "x-ms-has-attach"
        ]
    );
}

#[test]
fn stale_field_removal_refuses_to_merge_retained_line_endings() {
    let input = b"Content-Type: multipart/mixed; boundary=B\rContent-Length: 1\r\n\n--B\r\nContent-Type: text/plain\r\n\r\nbody\r\n--B\r\nContent-Type: image/png\r\n\r\ndata\r\n--B--\r\n";
    assert!(matches!(
        prepare_message(input, &RunControl::default()),
        Err(PreparationError::Refused {
            kind: Refusal::Malformed,
            section: None,
            detail: "Removing stale fields would merge retained MIME line endings",
            forwarded: None,
        })
    ));
}
#[test]
fn cooperative_preparation_control_is_per_run() {
    let cancelled = RunControl::default();
    cancelled.request_stop();
    assert_eq!(
        prepare_message(b"Subject: body\n\nbody", &cancelled).unwrap_err(),
        PreparationError::Interrupted
    );
    assert!(prepare_message(b"Subject: body\n\nbody", &RunControl::default()).is_ok());
}

#[test]
fn named_text_and_prefixed_roots() {
    check(
        fixture!("inputs", "20-named-plain"),
        fixture!("golden", "20-named-plain"),
        vec![removed(
            "2",
            "text/plain",
            Some("sample.bin"),
            86,
            Reason::Attachment,
        )],
    );
    check(
        fixture!("inputs", "21-named-html"),
        fixture!("golden", "21-named-html"),
        vec![removed(
            "2",
            "text/html",
            Some("invoice.html"),
            62,
            Reason::Attachment,
        )],
    );
    check(
        fixture!("inputs", "22-extended-filename"),
        fixture!("golden", "22-extended-filename"),
        vec![removed(
            "2",
            "text/plain",
            Some("café.txt"),
            94,
            Reason::Attachment,
        )],
    );
    for name in [
        fixture!("inputs", "23-named-alternative"),
        fixture!("inputs", "24-only-named-text"),
    ] {
        check(name, name, vec![]);
    }
    check(
        fixture!("inputs", "17-leading-bom"),
        fixture!("golden", "17-leading-bom"),
        vec![removed(
            "2",
            "application/pdf",
            Some("report.pdf"),
            159,
            Reason::Attachment,
        )],
    );
    check(
        fixture!("inputs", "25-root-named-text"),
        fixture!("inputs", "25-root-named-text"),
        vec![],
    );
    check(
        fixture!("inputs", "26-bom-and-envelope"),
        fixture!("inputs", "26-bom-and-envelope"),
        vec![],
    );
    check(
        fixture!("inputs", "27-forwarded-envelope"),
        fixture!("inputs", "27-forwarded-envelope"),
        vec![],
    );
    check(
        fixture!("inputs", "28-forwarded-bom"),
        fixture!("inputs", "28-forwarded-bom"),
        vec![],
    );
    let input = fixture!("inputs", "29-forwarded-mailbox");
    assert!(matches!(
        prepare_message(input, &RunControl::default()),
        Err(PreparationError::Refused {
            kind: Refusal::MailboxFile,
            section: Some(section),
            ..
        }) if section == "2"
    ));
}

#[test]
fn mailbox_separator_requires_an_envelope_and_a_blank_preceding_line() {
    for source in [
        b"Subject: note\r\n\r\nbody\r\n\r\nFrom a person\r\nSubject: quoted header\r\n\r\nbody"
            .as_slice(),
        b"From envelope\r\nSubject: note\r\n\r\nbody\r\nFrom a person\r\nSubject: quoted header\r\n\r\nbody",
    ] {
        check(source, source, vec![]);
    }
}

#[test]
fn named_text_follows_mime_body_position() {
    check(
        fixture!("inputs", "30-alternative-named-plain"),
        fixture!("inputs", "30-alternative-named-plain"),
        vec![],
    );
    check(
        fixture!("inputs", "31-alternative-named-pair"),
        fixture!("inputs", "31-alternative-named-pair"),
        vec![],
    );
    check(
        fixture!("inputs", "32-first-inline-filename"),
        fixture!("golden", "32-first-inline-filename"),
        vec![removed(
            "2",
            "application/pdf",
            Some("r.pdf"),
            93,
            Reason::Attachment,
        )],
    );
    check(
        fixture!("inputs", "33-first-content-type-name"),
        fixture!("golden", "33-first-content-type-name"),
        vec![removed(
            "2",
            "application/pdf",
            Some("r.pdf"),
            93,
            Reason::Attachment,
        )],
    );
    check(
        fixture!("inputs", "34-later-log-and-pdf"),
        fixture!("golden", "34-later-log-and-pdf"),
        vec![
            removed("2", "text/plain", Some("log.txt"), 55, Reason::Attachment),
            removed(
                "3",
                "application/pdf",
                Some("r.pdf"),
                93,
                Reason::Attachment,
            ),
        ],
    );
    check(
        fixture!("inputs", "35-first-explicit-attachment"),
        fixture!("golden", "35-first-explicit-attachment"),
        vec![removed(
            "1",
            "text/plain",
            Some("a.txt"),
            91,
            Reason::Attachment,
        )],
    );
    check(
        fixture!("inputs", "36-first-nested-alternatives"),
        fixture!("golden", "36-first-nested-alternatives"),
        vec![removed(
            "2",
            "application/pdf",
            Some("r.pdf"),
            93,
            Reason::Attachment,
        )],
    );
    check(
        fixture!("inputs", "37-named-related-root"),
        fixture!("golden", "37-named-related-root"),
        vec![removed(
            "1",
            "text/plain",
            Some("resource.txt"),
            89,
            Reason::Attachment,
        )],
    );
}
