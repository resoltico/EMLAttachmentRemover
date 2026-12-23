//! Generated framing and policy oracle with annotated source entities.
use eml_message::{Preparation, RunControl, prepare_message};
use proptest::prelude::*;
#[path = "support/property_config.rs"]
mod property_config;
static MODEL_SEEDS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    property_config::seed_path(Path::new(env!("CARGO_MANIFEST_DIR")), "model.txt")
});
use std::path::Path;

proptest! {
    #![proptest_config(property_config::bounded(ProptestConfig { cases:96, ..ProptestConfig::default() }, &MODEL_SEEDS))]
    #[test]
    fn annotated_leaves_predict_removals_and_retained_order(
        entities in prop::collection::vec((any::<bool>(), "[a-z0-9]{1,20}"), 1..24),
        trailing in any::<bool>(),
    ) {
        let prefix = b"Content-Type: multipart/mixed; boundary=B\r\n\r\npreamble\r\n";
        let tail = if trailing { b"--B--\r\nextraneous".as_slice() } else { b"--B--\r\n \t\r\n" };
        let mut source = prefix.to_vec();
        let mut retained = prefix.to_vec();
        let mut removals = Vec::new();
        for (index, (remove, payload)) in entities.iter().enumerate() {
            let disposition = if *remove { "attachment; filename=file.txt" } else { "inline" };
            let bytes = format!("--B\r\nContent-Type: text/plain\r\nContent-Disposition: {disposition}\r\n\r\n{payload}\r\n");
            source.extend_from_slice(bytes.as_bytes());
            if *remove {
                removals.push((index + 1).to_string());
            } else {
                retained.extend_from_slice(bytes.as_bytes());
            }
        }
        source.extend_from_slice(tail);
        let control = RunControl::default();
        let result = prepare_message(&source, &control);
        if removals.is_empty() {
            prop_assert!(matches!(result, Ok(Preparation::NoChange(_))));
        } else {
            let Ok(Preparation::Edited(edit)) = result else { panic!("expected edit: {result:?}") };
            prop_assert!(edit.as_bytes().starts_with(&retained));
            prop_assert!(edit.as_bytes().ends_with(tail));
            prop_assert_eq!(edit.removed().iter().map(|p| p.section.clone()).collect::<Vec<_>>(), removals);
            prop_assert_eq!(edit.note().entries, edit.removed().len());
            prop_assert!(matches!(prepare_message(edit.as_bytes(), &control), Ok(Preparation::NoChange(_))));
        }
    }
}
