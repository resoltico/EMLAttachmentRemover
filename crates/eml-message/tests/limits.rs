//! Resource boundaries independent of the production parser's counting helpers.
use eml_message::{
    AdmissionLimit, MimeBound, Preparation, PreparationError, Refusal, RunControl, prepare_message,
};
fn accepted(bytes: &[u8]) {
    assert!(matches!(
        prepare_message(bytes, &RunControl::default()),
        Ok(Preparation::NoChange(_))
    ));
}
fn limited(bytes: &[u8], expected: MimeBound) {
    let result = prepare_message(bytes, &RunControl::default());
    assert!(
        matches!(
            result,
            Err(PreparationError::Refused {
                kind: Refusal::LimitExceeded(AdmissionLimit::Source(observed)),
                ..
            }) if observed == expected
        ),
        "{result:?}"
    );
}
fn multipart(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut wire = b"Content-Type: multipart/mixed; boundary=B\r\n\r\n".to_vec();
    for part in parts {
        wire.extend_from_slice(b"--B\r\n");
        wire.extend(part);
        wire.extend_from_slice(b"\r\n");
    }
    wire.extend_from_slice(b"--B--\r\n");
    wire
}
#[test]
fn raw_message_at_and_above_limit() {
    let max = 256 * 1024 * 1024;
    assert_eq!(MimeBound::MessageBytes.max(), max);
    let mut wire = b"Subject: size boundary\r\n\r\n".to_vec();
    wire.resize(max, b'x');
    accepted(&wire);
    wire.push(b'x');
    limited(&wire, MimeBound::MessageBytes);
}
#[test]
fn descended_entities_obey_depth_limit_and_opaque_interiors_do_not() {
    let wrap = |count| {
        let mut child = b"Content-Type: text/plain\r\n\r\nbody".to_vec();
        for n in 0..count {
            let mut wire =
                format!("Content-Type: multipart/mixed; boundary=Z{n}\r\n\r\n--Z{n}\r\n")
                    .into_bytes();
            wire.extend(child);
            wire.extend(format!("\r\n--Z{n}--").into_bytes());
            child = wire;
        }
        child
    };
    accepted(&wrap(63));
    limited(&wrap(64), MimeBound::Nesting);
    let mut opaque = b"Content-Type: application/pkcs7-mime\r\n\r\n".to_vec();
    opaque.extend(wrap(200));
    accepted(&opaque);
}
#[test]
fn entity_count_at_and_above_limit() {
    let mut parts = vec![b"\r\nx".to_vec(); 9999];
    accepted(&multipart(&parts));
    parts.push(b"\r\nx".to_vec());
    limited(&multipart(&parts), MimeBound::Parts);
}
#[test]
fn header_fields_per_entity_at_and_above_limit() {
    let mut wire = b"X: y\r\n".repeat(4096);
    accepted(&wire);
    wire.extend_from_slice(b"X: y\r\n");
    limited(&wire, MimeBound::HeaderFields);
}
#[test]
fn header_fields_total_at_and_above_limit() {
    let mut parts = vec![b"X: y\r\n".repeat(4096); 15];
    parts.push(b"X: y\r\n".repeat(4095));
    for part in &mut parts {
        part.extend_from_slice(b"\r\nx");
    }
    accepted(&multipart(&parts));
    parts[15].splice(0..0, b"X: y\r\n".iter().copied());
    limited(&multipart(&parts), MimeBound::TotalHeaderFields);
}
#[test]
fn header_block_byte_limit_excludes_separator() {
    let mut wire = b"X:".to_vec();
    wire.extend(vec![b'x'; 1024 * 1024 - 4]);
    wire.extend_from_slice(b"\r\n\r\nbody");
    accepted(&wire);
    wire.insert(2, b'x');
    limited(&wire, MimeBound::HeaderBytes);
}
#[test]
fn aggregate_header_bytes_at_and_above_limit() {
    let root = b"Content-Type: multipart/mixed; boundary=B\r\n".len();
    let mut parts = Vec::new();
    for n in 0..8 {
        let bytes = 1024 * 1024 - if n == 7 { root } else { 0 };
        let mut part = b"X:".to_vec();
        part.extend(vec![b'x'; bytes - 4]);
        part.extend_from_slice(b"\r\n\r\nx");
        parts.push(part);
    }
    accepted(&multipart(&parts));
    parts[7].insert(2, b'x');
    limited(&multipart(&parts), MimeBound::TotalHeaderBytes);
}
#[test]
fn parameter_piece_limits_include_empty_pieces() {
    let field =
        |count| format!("Content-Type: text/plain{}\r\n\r\nbody", ";".repeat(count)).into_bytes();
    accepted(&field(256));
    limited(&field(257), MimeBound::Parameters);
    let mut parts = vec![field(256); 127];
    parts.push(field(255));
    accepted(&multipart(&parts));
    parts[127] = field(256);
    limited(&multipart(&parts), MimeBound::TotalParameters);
}
#[test]
fn comment_nesting_at_and_above_limit() {
    let field = |count| {
        format!(
            "Content-Type: {}{}text/plain\r\n\r\nbody",
            "(".repeat(count),
            ")".repeat(count)
        )
    };
    accepted(field(32).as_bytes());
    limited(field(33).as_bytes(), MimeBound::CommentNesting);
}
#[test]
fn continuation_segments_are_bounded_without_large_index_allocation() {
    let boundary = |last: &str| {
        let mut media = String::from("Content-Type: multipart/mixed; boundary*0=B");
        for n in 1..128 {
            media.push_str(&format!("; boundary*{n}=\"\""));
        }
        format!("{media}{last}\r\n\r\n--B\r\n\r\nbody\r\n--B--\r\n")
    };
    accepted(boundary("").as_bytes());
    limited(
        boundary("; boundary*128=x").as_bytes(),
        MimeBound::ContinuationIndex,
    );
    limited(
        boundary("; boundary*999999999999999999999999=x").as_bytes(),
        MimeBound::ContinuationIndex,
    );
}

#[test]
fn filename_continuations_beyond_the_display_limit_do_not_block_removal() {
    let mut disposition = String::from("Content-Disposition: attachment");
    for n in 0..129 {
        disposition.push_str(&format!("; filename*{n}=x"));
    }
    let body = b"\r\nbody".to_vec();
    let input = multipart(&[
        body.clone(),
        format!("{disposition}\r\n\r\nfile").into_bytes(),
    ]);
    let Preparation::Edited(edit) = prepare_message(&input, &RunControl::default()).unwrap() else {
        panic!("expected edit");
    };
    assert!(
        edit.as_bytes()
            .starts_with(b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nbody\r\n")
    );
    assert!(edit.as_bytes().ends_with(b"--B--\r\n"));
}
#[test]
fn media_type_tokens_are_bounded_before_metadata() {
    let wire = |count| {
        multipart(&[
            b"\r\nbody".to_vec(),
            format!(
                "Content-Type: {}/{}\r\nContent-Disposition: attachment\r\n\r\nx",
                "x".repeat(count),
                "y".repeat(count)
            )
            .into_bytes(),
        ])
    };
    let Preparation::Edited(good) = prepare_message(&wire(127), &RunControl::default()).unwrap()
    else {
        panic!("expected edit")
    };
    assert_eq!(good.removed()[0].content_type.len(), 255);
    limited(&wire(128), MimeBound::MediaTokenBytes);
}
#[test]
fn multipart_boundary_length_is_nonempty_and_at_most_70_bytes() {
    let wire = |length| {
        let boundary = "B".repeat(length);
        format!(
            "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n--{boundary}\r\n\r\nbody\r\n--{boundary}--"
        )
    };
    accepted(wire(70).as_bytes());
    for length in [0, 71] {
        assert!(matches!(
            prepare_message(wire(length).as_bytes(), &RunControl::default()),
            Err(PreparationError::Refused {
                kind: Refusal::Malformed,
                detail: "Multipart boundary is invalid",
                ..
            })
        ));
    }
}
