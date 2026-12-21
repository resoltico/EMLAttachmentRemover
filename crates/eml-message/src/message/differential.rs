use super::*;
use crate::RunControl;
use mail_parser::MessageParser;
use proptest::prelude::*;

#[path = "../../tests/support/property_config.rs"]
mod property_config;
static DIFFERENTIAL_SEEDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    property_config::seed_path(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        "differential.txt",
    )
});
proptest! {
    #![proptest_config(property_config::bounded(ProptestConfig { cases:64, ..ProptestConfig::default() }, &DIFFERENTIAL_SEEDS))]
    #[test]
    fn external_parser_agrees_on_direct_entity_types_and_spans(body in "[A-Za-z0-9 =]{0,128}", file in "[A-Za-z0-9 =]{0,128}") {
        let wire = format!("MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\n{body}z\r\n--B\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment\r\n\r\n{file}z\r\n--B--\r\n");
        let control = RunControl::default();
        let ours = parse(wire.as_bytes(), &control).unwrap();
        let external = MessageParser::default().parse(wire.as_bytes()).unwrap();
        let mixed = ours.mixed.unwrap();
        let parts = external.root().root_part().children().collect::<Vec<_>>();
        prop_assert_eq!(mixed.children.len(), 2);
        prop_assert_eq!(parts.len(), 2);
        for (child, external) in mixed.children.iter().zip(parts) {
            let media = external.content_type().unwrap();
            prop_assert_eq!(&child.node.media, &format!("{}/{}", media.ctype(), media.subtype().unwrap()));
            prop_assert_eq!(&child.node.span, &(external.offset_header() as usize..external.offset_end() as usize));
        }
    }
}
