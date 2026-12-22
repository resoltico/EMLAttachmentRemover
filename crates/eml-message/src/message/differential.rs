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
    fn external_parser_agrees_on_direct_entities_and_exact_candidate(
        body in "[A-Za-z0-9 =]{0,128}",
        file in "[A-Za-z0-9 =]{0,128}",
        lf in any::<bool>(),
        opaque in any::<bool>(),
        attachment_first in any::<bool>(),
    ) {
        let newline = if lf { "\n" } else { "\r\n" };
        let root = format!("MIME-Version: 1.0{newline}Content-Type: multipart/mixed;{newline} boundary=\"B-42\"{newline}{newline}preamble{newline}");
        let (media, retained_payload) = if opaque {
            ("multipart/alternative; boundary=I", format!("--I{newline}Content-Type: text/plain{newline}{newline}{body}{newline}--I--"))
        } else {
            ("text/plain", body)
        };
        let retained = format!("--B-42{newline}Content-Type: {media}{newline}{newline}{retained_payload}{newline}");
        let cut = format!("--B-42{newline}Content-Type: application/octet-stream{newline}Content-Disposition: attachment;{newline} filename*0=label; filename*1=.bin{newline}{newline}{file}{newline}");
        let closing = format!("--B-42--{newline}");
        let (first, second) = if attachment_first { (&cut, &retained) } else { (&retained, &cut) };
        let wire = format!("{root}{first}{second}{closing}");
        let golden = format!("{root}{retained}{closing}");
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
        let crate::Preparation::Edited(edit) = crate::prepare_message(wire.as_bytes(), &control).unwrap() else {
            unreachable!("the annotated attachment must be removable")
        };
        prop_assert_eq!(edit.as_bytes(), golden.as_bytes());
        let candidate = MessageParser::default().parse(edit.as_bytes()).unwrap();
        let survived = candidate.root().root_part().children().collect::<Vec<_>>();
        prop_assert_eq!(survived.len(), 1);
        prop_assert_eq!(survived[0].raw_body(), retained_payload.as_bytes());
    }
}
