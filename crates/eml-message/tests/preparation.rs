//! Corpus outcomes, byte-exact copies and forwarded message preservation.
mod corpus;

#[test]
fn every_corpus_input_matches_its_exact_outcome_and_fixed_point() {
    corpus::verify(eml_message::prepare_message);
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
