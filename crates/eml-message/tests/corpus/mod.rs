//! Public corpus expectations are authored independently from the preparer.
use eml_message::{
    AdmissionLimit, KeptPart, MimeBound, NoteAnchor, Preparation, PreparationError, Refusal,
    RunControl,
};
use serde::Deserialize;
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    protects: String,
    outcome: Outcome,
    refusal: Option<String>,
    limit: Option<ExpectedLimit>,
    anchor: Option<Anchor>,
    #[serde(rename = "changed_from_v13")]
    _changed_from_v13: Option<String>,
    #[serde(default)]
    stripped_fields: Vec<String>,
    #[serde(default)]
    removed: Vec<Part>,
    #[serde(default)]
    kept: Vec<Part>,
    #[serde(default)]
    warning: Warning,
}

#[derive(Deserialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Edited,
    NoChange,
    Refused,
}

#[derive(Deserialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
enum Anchor {
    Append,
    Wrap,
    ReplaceRoot,
}

#[derive(Deserialize, PartialEq, Debug)]
struct Part {
    section: String,
    content_type: String,
    filename: Option<String>,
    reason: String,
    encoded_bytes: Option<u64>,
    decoded_bytes: Option<u64>,
}

#[derive(Default, Deserialize)]
struct Warning {
    attachments_kept: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedLimit {
    kind: LimitKind,
    max: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum LimitKind {
    Nesting,
    CopyGrowth,
}

impl ExpectedLimit {
    fn assert_matches(&self, refusal: Refusal, name: &str) {
        let bound = match (&self.kind, refusal) {
            (
                LimitKind::Nesting,
                Refusal::LimitExceeded(AdmissionLimit::Source(MimeBound::Nesting)),
            ) => MimeBound::Nesting,
            (LimitKind::CopyGrowth, Refusal::LimitExceeded(AdmissionLimit::CopyGrowth(bound))) => {
                bound
            }
            _ => panic!("{name}: unexpected limit refusal {refusal:?}"),
        };
        assert_eq!(bound.max(), self.max, "{name}: limit maximum");
    }
}

fn assert_kept(expected: &[Part], actual: &[KeptPart], name: &str) {
    let actual: Vec<_> = actual
        .iter()
        .map(|part| Part {
            section: part.section.clone(),
            content_type: part.content_type.clone(),
            filename: part
                .filename
                .as_ref()
                .map(|value| value.to_string_lossy().into_owned()),
            reason: part.reason.as_str().into(),
            encoded_bytes: Some(part.encoded_bytes),
            decoded_bytes: None,
        })
        .collect();
    assert_eq!(expected, actual, "{name}: kept parts");
}

fn case_names(directory: &Path, extension: &str) -> BTreeSet<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == extension))
        .map(|path| path.file_stem().unwrap().to_str().unwrap().into())
        .collect()
}

fn section_path(section: &str) -> Vec<u32> {
    section
        .split('.')
        .map(|component| {
            assert!(!component.starts_with('0'), "invalid section {section}");
            component.parse().expect("section component is an integer")
        })
        .collect()
}

fn refusal_code(kind: Refusal) -> &'static str {
    match kind {
        Refusal::Malformed | Refusal::HeaderSyntax { .. } | Refusal::NotEmail => "MALFORMED",
        Refusal::MailboxFile => "MAILBOX_FILE",
        Refusal::LimitExceeded(_) => "LIMIT_EXCEEDED",
        Refusal::Internal => "INTERNAL",
    }
}

pub(super) fn verify(
    prepare: impl Fn(&[u8], &RunControl) -> Result<Preparation, PreparationError>,
) {
    let contract = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/contract/mime");
    let inputs = case_names(&contract.join("inputs"), "eml");
    let expected = case_names(&contract.join("expected"), "toml");
    assert!(!inputs.is_empty(), "no MIME corpus inputs");
    assert_eq!(inputs, expected, "missing or orphan expectations");

    let control = RunControl::default();
    let mut edited = BTreeSet::new();
    for name in expected {
        let manifest =
            fs::read_to_string(contract.join("expected").join(format!("{name}.toml"))).unwrap();
        let case: Expected =
            toml::from_str(&manifest).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(
            !case.protects.trim().is_empty(),
            "{name}: missing protection"
        );
        assert_eq!(
            case.outcome == Outcome::Refused,
            case.refusal.is_some(),
            "{name}"
        );
        assert!(
            case.limit.is_none() || case.refusal.as_deref() == Some("LIMIT_EXCEEDED"),
            "{name}: limit must describe a limit refusal"
        );
        assert_eq!(
            case.outcome == Outcome::Edited,
            case.anchor.is_some(),
            "{name}"
        );
        assert_eq!(
            case.outcome == Outcome::Edited,
            !case.removed.is_empty(),
            "{name}"
        );
        let sections: Vec<_> = case
            .removed
            .iter()
            .map(|part| section_path(&part.section))
            .collect();
        assert!(
            sections.is_sorted_by(|left, right| left < right),
            "{name}: sections must be unique and ordered"
        );
        let input = fs::read(contract.join("inputs").join(format!("{name}.eml"))).unwrap();
        match (case.outcome, prepare(&input, &control)) {
            (Outcome::Edited, Ok(Preparation::Edited(edit))) => {
                let anchor = match edit.anchor() {
                    NoteAnchor::Append => Anchor::Append,
                    NoteAnchor::Wrap => Anchor::Wrap,
                    NoteAnchor::ReplaceRoot => Anchor::ReplaceRoot,
                };
                assert_eq!(case.anchor, Some(anchor), "{name}");
                let golden = fs::read(contract.join("golden").join(format!("{name}.eml"))).unwrap();
                assert!(
                    edit.as_bytes() == golden,
                    "{name}: copy differs from golden"
                );
                assert_eq!(edit.stripped_fields(), case.stripped_fields, "{name}");
                let removals = edit
                    .removed()
                    .iter()
                    .map(|part| Part {
                        section: part.section.clone(),
                        content_type: part.content_type.clone(),
                        filename: part
                            .filename
                            .as_ref()
                            .map(|value| value.to_string_lossy().into_owned()),
                        reason: part.reason.as_str().into(),
                        encoded_bytes: Some(part.bytes),
                        decoded_bytes: part.decoded_bytes,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(removals, case.removed, "{name}");
                assert_kept(&case.kept, edit.kept(), &name);
                assert_eq!(
                    case.warning.attachments_kept,
                    edit.attachments_kept(),
                    "{name}"
                );
                assert!(
                    matches!(
                        prepare(edit.as_bytes(), &control),
                        Ok(Preparation::NoChange(_))
                    ),
                    "{name}"
                );
                edited.insert(name);
            }
            (Outcome::NoChange, Ok(Preparation::NoChange(unchanged))) => {
                assert_kept(&case.kept, &unchanged.kept, &name);
                assert_eq!(
                    case.warning.attachments_kept, unchanged.attachments_kept,
                    "{name}"
                );
            }
            (Outcome::Refused, Err(PreparationError::Refused { kind, .. })) => {
                assert_eq!(Some(refusal_code(kind)), case.refusal.as_deref(), "{name}");
                if let Some(limit) = case.limit {
                    limit.assert_matches(kind, &name);
                }
            }
            (expected, actual) => panic!("{name}: expected {expected:?}, observed {actual:?}"),
        }
    }
    assert_eq!(
        case_names(&contract.join("golden"), "eml"),
        edited,
        "missing or orphan goldens"
    );
    println!("MIME corpus: {} verified", inputs.len());
}
