//! Corpus outcomes, byte-exact copies and forwarded message preservation.
mod corpus;

#[test]
fn every_corpus_input_matches_its_exact_outcome_and_fixed_point() {
    corpus::verify(eml_message::prepare_message);
}

#[test]
fn encoded_forward_stays_exact_while_readable_forward_is_edited() {
    fn forward_payload(message: &[u8]) -> &[u8] {
        let start = memchr::memmem::find(message, b"Content-Type: message/global\r\n").unwrap();
        let wrapper = &message[start..];
        let payload = memchr::memmem::find(wrapper, b"\r\n\r\n").unwrap() + 4;
        let rest = &wrapper[payload..];
        let end = memchr::memmem::find(rest, b"\r\n--TOP").unwrap();
        &rest[..end]
    }

    let raw = include_bytes!("../../../tests/contract/mime/golden/40-forward-8bit.eml");
    let encoded = include_bytes!("../../../tests/contract/mime/golden/41-forward-base64.eml");
    let original = include_bytes!("../../../tests/contract/mime/inputs/41-forward-base64.eml");
    assert_eq!(forward_payload(encoded), forward_payload(original));
    assert!(memchr::memmem::find(forward_payload(raw), b"Content-Type: text/plain").is_some());
    assert!(
        memchr::memmem::find(forward_payload(raw), b"Content-Disposition: attachment").is_none()
    );
}
