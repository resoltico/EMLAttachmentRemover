//! Public corpus expectations are authored independently from the preparer.
use eml_message::{Preparation, PreparationError, RemovalReason, RunControl, prepare_message};
use std::path::Path;

#[test]
fn every_corpus_input_matches_its_exact_outcome_and_fixed_point() {
    let contract = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/contract/mime");
    let manifest = std::fs::read_to_string(contract.join("outcomes.txt")).unwrap();
    let control = RunControl::default();
    let mut known = std::collections::BTreeSet::new();
    for row in manifest.lines() {
        let row = row.split_once(" | ").map_or(row, |(outcome, _)| outcome);
        let fields: Vec<_> = row.split_ascii_whitespace().collect();
        let name = fields[1];
        assert!(known.insert(name));
        let input = std::fs::read(contract.join("inputs").join(name)).unwrap();
        let actual = prepare_message(&input, &control);
        match (fields[0], actual) {
            ("edited", Ok(Preparation::Edited(edit))) => {
                let golden = std::fs::read(contract.join("golden").join(name)).unwrap();
                assert_eq!(edit.as_bytes(), golden, "{name}");
                assert_eq!(
                    edit.removed()
                        .iter()
                        .map(|part| (part.section.as_str(), part.reason))
                        .collect::<Vec<_>>(),
                    fields[2..]
                        .iter()
                        .map(|section| (*section, RemovalReason::Attachment))
                        .collect::<Vec<_>>(),
                    "{name}"
                );
                assert!(
                    matches!(
                        prepare_message(edit.as_bytes(), &control),
                        Ok(Preparation::NoChange(_))
                    ),
                    "{name}"
                );
            }
            ("no_change", Ok(Preparation::NoChange(_))) => {}
            ("refused", Err(PreparationError::Refused { kind, .. })) => {
                let code = match kind {
                    eml_message::Refusal::NoSafeCopy => "NO_SAFE_COPY",
                    eml_message::Refusal::TrailingContent => "TRAILING_CONTENT",
                    eml_message::Refusal::MailboxFile => "MAILBOX_FILE",
                    eml_message::Refusal::Malformed => "MALFORMED",
                    _ => panic!("{name}: unexpected {kind:?}"),
                };
                assert_eq!(code, fields[2], "{name}");
            }
            (expected, actual) => panic!("{name}: expected {expected}, observed {actual:?}"),
        }
    }
    let inputs = std::fs::read_dir(contract.join("inputs"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(inputs.len(), 51);
    assert_eq!(known.len(), inputs.len());
}

#[test]
fn forward_wrappers_are_retained_exactly_and_decode_to_the_same_embedded_message() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    fn forward_payload(message: &[u8]) -> &[u8] {
        let start = memchr::memmem::find(message, b"Content-Type: message/global\r\n").unwrap();
        let wrapper = &message[start..];
        let payload = memchr::memmem::find(wrapper, b"\r\n\r\n").unwrap() + 4;
        let outer_end = message
            .rsplit(|byte| *byte == b'\n')
            .find(|line| line.starts_with(b"--"))
            .unwrap();
        let end = memchr::memmem::rfind(message, outer_end).unwrap() - start;
        let end = end - 2;
        &wrapper[payload..end]
    }
    let raw = include_bytes!("../../../tests/contract/mime/golden/40-forward-8bit.eml");
    let encoded = include_bytes!("../../../tests/contract/mime/golden/41-forward-base64.eml");
    // Literal forward boundaries separate transfer decoding from outer-tree comparison.
    let encoded = forward_payload(encoded);
    let joined = encoded
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect::<Vec<_>>();
    let decoded = STANDARD.decode(joined).unwrap();
    let raw = forward_payload(raw);
    assert_eq!(
        decoded.strip_suffix(b"\r\n").unwrap_or(&decoded),
        raw.strip_suffix(b"\r\n").unwrap_or(raw)
    );
    assert!(memchr::memmem::find(&decoded, b"Content-Disposition: attachment").is_some());
}
