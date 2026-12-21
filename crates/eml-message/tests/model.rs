//! Generated exact-copy oracle. Inputs are annotated by construction.
use eml_message::{Preparation, PreparationError, Refusal, RunControl, prepare_message};
use proptest::prelude::*;
#[path = "support/property_config.rs"]
mod property_config;
static MODEL_SEEDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    property_config::seed_path(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        "model.txt",
    )
});
const ENTITIES: [(&str, bool, bool); 6] = [
    ("Content-Type: text/plain; name=body.txt\r\n", true, false),
    ("Content-Type: multipart/signed\r\n", true, false),
    (
        "Content-Type: message/global\r\nContent-Disposition: inline\r\n",
        true,
        false,
    ),
    (
        "Content-Disposition: attachment\r\nContent-Location:\r\n",
        false,
        false,
    ),
    ("Content-Disposition: unfamiliar\r\n", false, false),
    (
        "Content-Type: multipart/mixed\r\nContent-Disposition: attachment\r\n",
        false,
        true,
    ),
];
proptest! {
    #![proptest_config(property_config::bounded(ProptestConfig { cases:96, ..ProptestConfig::default() }, &MODEL_SEEDS))]
    #[test]
    fn annotations_predict_exact_projection_or_non_edit(
        entities in prop::collection::vec((0usize..6, "[a-z0-9]{0,20}"), 1..24),
        trailing in any::<bool>(),
    ) {
        let prefix = b"Content-Type: multipart/mixed; boundary=B\r\n\r\npreamble\r\n";
        let tail = if trailing { b"--B--\r\nextraneous".as_slice() } else { b"--B--\r\n \t\r\n" };
        let mut source = prefix.to_vec();
        let mut expected = prefix.to_vec();
        let mut removals = Vec::new();
        let mut safe = false;
        for (index, (annotation, payload)) in entities.iter().enumerate() {
            let (headers, supplies_survivor, remove) = ENTITIES[*annotation];
            let bytes = format!("--B\r\n{headers}\r\n{payload}\r\n");
            source.extend_from_slice(bytes.as_bytes());
            if remove {
                removals.push((index + 1).to_string());
            } else {
                expected.extend_from_slice(bytes.as_bytes());
                safe |= supplies_survivor;
            }
        }
        source.extend_from_slice(tail);
        expected.extend_from_slice(tail);
        let control = RunControl::default();
        let result = prepare_message(&source, &control);
        if removals.is_empty() {
            prop_assert!(matches!(result, Ok(Preparation::NoChange(_))));
        } else if !safe || trailing {
            let expected = if safe { Refusal::TrailingContent } else { Refusal::NoSafeCopy };
            let Err(PreparationError::Refused { kind, .. }) = result else { panic!("expected refusal") };
            prop_assert_eq!(kind, expected);
        } else {
            let Ok(Preparation::Edited(edit)) = result else { panic!("expected edit: {result:?}") };
            prop_assert_eq!(edit.as_bytes(), expected);
            prop_assert_eq!(edit.removed().iter().map(|p| p.section.clone()).collect::<Vec<_>>(), removals);
            prop_assert!(matches!(prepare_message(edit.as_bytes(), &control), Ok(Preparation::NoChange(_))));
        }
    }
}
