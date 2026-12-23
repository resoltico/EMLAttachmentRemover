//! Message-preparation invariants exercised against arbitrary bytes by libFuzzer.
#![no_main]
#![forbid(unsafe_code)]
use eml_message::{Preparation, PreparationError, Refusal, RunControl, prepare_message};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    // Every success has already executed the independent runtime source authorizer
    // and byte/structure verifier. A caught internal mismatch is a fuzz finding.
    match prepare_message(input, &RunControl::default()) {
        Ok(Preparation::NoChange(_)) => (),
        Ok(Preparation::Edited(prepared)) => {
            assert!(prepared.note().entries > 0);
            assert!(prepared.note().entries <= 1000);
            assert!(prepared.note().bytes <= prepared.as_bytes().len());
            let omitted = prepared.removed().len() - prepared.note().entries;
            if omitted > 0 {
                let expected = format!("- … and {omitted} more not listed");
                assert!(
                    prepared
                        .as_bytes()
                        .split(|byte| matches!(byte, b'\r' | b'\n'))
                        .any(|line| line == expected.as_bytes())
                );
            }
            assert!(prepared.removed().len() <= 10_000);
            for removal in prepared.removed() {
                assert!(removal.section.split('.').count() <= 64);
                assert_eq!(
                    removal.decoded_bytes.is_some(),
                    removal.sha256_decoded.is_some()
                );
                assert!(removal.content_type.len() <= 255 && removal.content_type.is_ascii());
                assert!(removal.bytes <= input.len() as u64);
                if let Some(name) = &removal.filename {
                    assert!(!name.as_bytes().is_empty());
                }
            }
            assert!(
                matches!(
                    prepare_message(prepared.as_bytes(), &RunControl::default()),
                    Ok(Preparation::NoChange(_))
                ),
                "Successful preparation is not a fixed point"
            );
        }
        Err(PreparationError::Refused {
            kind: Refusal::Internal,
            ..
        }) => panic!("Independent MIME verification detected an internal mismatch"),
        Err(PreparationError::Interrupted) => {
            panic!("A fresh pure-preparation control was interrupted")
        }
        Err(PreparationError::Refused { .. }) => (),
    }
});
