//! Independent semantic tree -> wire/expected-copy oracle. No production parser,
//! policy constants, classification helpers or edit vectors are used by the oracle.
use eml_message::{
    PreparationError, Refusal, RemovalReason, RemovedPart, RunControl, prepare_message,
};
use proptest::prelude::*;
#[path = "support/property_config.rs"]
mod property_config;
use std::{collections::BTreeSet, path::Path, sync::LazyLock};
static MODEL_SEEDS: LazyLock<String> = LazyLock::new(|| {
    property_config::seed_path(Path::new(env!("CARGO_MANIFEST_DIR")), "model.txt")
});
#[derive(Clone, Copy, Debug)]
enum Disposition {
    Absent,
    Inline,
    Attachment,
    Extension,
}
impl Disposition {
    fn is_attachment(self) -> bool {
        matches!(self, Self::Attachment | Self::Extension)
    }
}
fn dispositions() -> impl Strategy<Value = Disposition> {
    prop::sample::select(vec![
        Disposition::Absent,
        Disposition::Inline,
        Disposition::Attachment,
        Disposition::Extension,
    ])
}
#[derive(Clone, Debug)]
enum Shape {
    Leaf(u8, Vec<u8>),
    Multipart(u8, bool, Vec<Model>),
    Forward(bool, Box<Model>),
}
#[derive(Clone, Debug)]
struct Model {
    shape: Shape,
    disposition: Disposition,
    named: bool,
    stale: bool,
    transport: u8,
}
fn models() -> BoxedStrategy<Model> {
    let payload = prop::collection::vec(
        prop::sample::select(vec![0, 255, b'a', b'=', b'<', b'>', 0xc3, 0x85]),
        0..24,
    );
    let leaf = (
        0u8..7,
        payload,
        dispositions(),
        any::<bool>(),
        any::<bool>(),
        0u8..3,
    )
        .prop_map(
            |(kind, payload, disposition, named, stale, transport)| Model {
                shape: Shape::Leaf(kind, payload),
                disposition,
                named,
                stale,
                transport,
            },
        );
    leaf.prop_recursive(4, 64, 4, |inner| {
        prop_oneof![
            (
                0u8..6,
                any::<bool>(),
                prop::collection::vec(inner.clone(), 1..4),
                dispositions(),
                any::<bool>(),
                0u8..3
            )
                .prop_map(|(kind, last, children, disposition, stale, transport)| {
                    Model {
                        shape: Shape::Multipart(kind, last, children),
                        disposition,
                        named: false,
                        stale,
                        transport,
                    }
                }),
            (any::<bool>(), inner, dispositions(), any::<bool>(), 0u8..3).prop_map(
                |(identity, child, disposition, stale, transport)| Model {
                    shape: Shape::Forward(identity, Box::new(child)),
                    disposition,
                    named: false,
                    stale,
                    transport
                }
            ),
        ]
    })
    .boxed()
}
struct Rendered {
    wire: Vec<u8>,
    prefix: Vec<u8>,
    fields: Vec<(&'static str, Vec<u8>)>,
    separator: Vec<u8>,
    media: &'static str,
    disposition: Disposition,
    named: bool,
    root: bool,
    section: String,
    kind: RenderedKind,
}
enum RenderedKind {
    Leaf,
    Multi {
        prefix: Vec<u8>,
        frames: Vec<(Vec<u8>, Rendered, Vec<u8>)>,
        suffix: Vec<u8>,
        selected: Option<usize>,
    },
    Forward {
        identity: bool,
        child: Box<Rendered>,
    },
}
fn indexed(prefix: &str, index: usize) -> String {
    if prefix.is_empty() {
        index.to_string()
    } else {
        format!("{prefix}.{index}")
    }
}
fn render(
    model: &Model,
    root: bool,
    section: String,
    cid: Option<String>,
    omit_type: bool,
    counter: &mut usize,
) -> Rendered {
    let ending = match model.transport {
        0 => b"\r\n".as_slice(),
        1 => b"\n".as_slice(),
        _ => b"\r".as_slice(),
    };
    let number = *counter;
    *counter += 1;
    let boundary = format!("model_{number}_end");
    let media = match &model.shape {
        Shape::Leaf(kind, _) => match kind {
            0 => "text/plain",
            1 => "text/html",
            2 => "image/png",
            3 => "text/calendar",
            4 => "application/pkcs7-mime",
            5 => "multipart/signed",
            _ => "application/pdf",
        },
        Shape::Multipart(kind, ..) => match kind {
            0 => "multipart/mixed",
            1 => "multipart/alternative",
            2 => "multipart/related",
            3 => "multipart/digest",
            4 => "multipart/report",
            _ => "multipart/x-other",
        },
        Shape::Forward(..) => "message/rfc822",
    };
    let fields = render_fields(model, &boundary, cid, omit_type, ending, media);
    let mut body = Vec::new();
    let kind = match &model.shape {
        Shape::Leaf(_, payload) => {
            body.extend(payload);
            RenderedKind::Leaf
        }
        Shape::Multipart(kind, last, children) => {
            let mut prefix = b"model preamble".to_vec();
            prefix.extend(ending);
            body.extend(&prefix);
            let mut frames = Vec::new();
            for (index, child) in children.iter().enumerate() {
                let opening = format!("--{boundary} \t")
                    .into_bytes()
                    .into_iter()
                    .chain(ending.iter().copied())
                    .collect::<Vec<_>>();
                let child = render(
                    child,
                    false,
                    indexed(&section, index + 1),
                    (*kind == 2).then(|| format!("child_{}", index + 1)),
                    *kind == 3 && matches!(child.shape, Shape::Forward(..)),
                    counter,
                );
                body.extend(&opening);
                body.extend(&child.wire);
                // A CR-ending empty child followed by an LF-only parent frame
                // would merge into one CRLF and change entity ownership. Keep
                // this model's frames independently delimited; mixed transport
                // still occurs in the child and container's own physical lines.
                body.extend(b"\r\n");
                frames.push((opening, child, b"\r\n".to_vec()));
            }
            let mut suffix = format!("--{boundary}--\t").into_bytes();
            suffix.extend(ending);
            suffix.extend(b"model epilogue");
            body.extend(&suffix);
            RenderedKind::Multi {
                prefix,
                frames,
                suffix,
                selected: (*kind == 2).then_some(if *last { children.len() - 1 } else { 0 }),
            }
        }
        Shape::Forward(identity, child) => {
            let child_section = if matches!(child.shape, Shape::Multipart(..)) {
                section.clone()
            } else {
                indexed(&section, 1)
            };
            let child = Box::new(render(child, true, child_section, None, false, counter));
            body.extend(&child.wire);
            RenderedKind::Forward {
                identity: *identity,
                child,
            }
        }
    };
    let mut prefix = Vec::new();
    if root && model.stale {
        prefix.extend(b"\xef\xbb\xbf");
    }
    let mut wire = prefix.clone();
    for (_, field) in &fields {
        wire.extend(field);
    }
    wire.extend(ending);
    wire.extend(&body);
    Rendered {
        wire,
        prefix,
        fields,
        separator: ending.to_vec(),
        media,
        disposition: model.disposition,
        named: model.named || !matches!(model.disposition, Disposition::Absent),
        root,
        section,
        kind,
    }
}
fn render_fields(
    model: &Model,
    boundary: &str,
    cid: Option<String>,
    omit_type: bool,
    ending: &[u8],
    media: &'static str,
) -> Vec<(&'static str, Vec<u8>)> {
    let mut fields = Vec::new();
    let mut add = |name: &'static str, value: String| {
        let mut bytes = format!("{name}: {value}").into_bytes();
        bytes.extend(ending);
        fields.push((name, bytes));
    };
    let mut content_type = media.to_owned();
    if let Shape::Multipart(kind, last, children) = &model.shape {
        content_type.push_str(&format!("; boundary={boundary}"));
        if *kind == 2 && *last {
            content_type.push_str(&format!("; start=\"<child_{}>\"", children.len()));
        }
    }
    if model.named {
        content_type.push_str("; name=part.bin");
    }
    if !omit_type {
        add("Content-Type", content_type);
    }
    if !matches!(model.disposition, Disposition::Absent) {
        let token = match model.disposition {
            Disposition::Inline => "inline",
            Disposition::Attachment => "attachment",
            Disposition::Extension => "x-unknown",
            Disposition::Absent => unreachable!(),
        };
        add("Content-Disposition", format!("{token}; filename=part.bin"));
    }
    if let Some(cid) = cid {
        add("Content-ID", format!("<{cid}>"));
    }
    if let Shape::Forward(identity, _) = &model.shape {
        add(
            "Content-Transfer-Encoding",
            if *identity { "8bit" } else { "base64" }.into(),
        );
    }
    if model.stale {
        for name in [
            "Content-Length",
            "Lines",
            "Content-MD5",
            "DKIM-Signature",
            "DomainKey-Signature",
            "ARC-Seal",
            "ARC-Message-Signature",
            "ARC-Authentication-Results",
            "X-MS-Has-Attach",
        ] {
            add(name, "stale-model-value".into());
        }
    }
    // Keep a header when a digest child omits Content-Type.
    add("Subject", "synthetic model entity".into());
    fields
}
struct Expected {
    copy: Option<Vec<u8>>,
    removals: Vec<RemovedPart>,
    stripped: BTreeSet<String>,
}
fn removal(node: &Rendered, reason: RemovalReason) -> Expected {
    Expected {
        copy: None,
        removals: vec![RemovedPart {
            section: node.section.clone(),
            content_type: node.media.into(),
            filename: node.named.then(|| "part.bin".into()),
            bytes: node.wire.len() as u64,
            reason,
        }],
        stripped: BTreeSet::new(),
    }
}
fn named_text(node: &Rendered) -> bool {
    !node.root && matches!(node.media, "text/plain" | "text/html") && node.named
}
fn expected(node: &Rendered, enclosed: bool, body_position: bool) -> Result<Expected, Refusal> {
    let positioned_text = body_position && ["text/plain", "text/html"].contains(&node.media);
    let attached = if positioned_text {
        matches!(node.disposition, Disposition::Attachment)
    } else {
        node.disposition.is_attachment() || named_text(node)
    };
    if !node.root && attached {
        return Ok(removal(node, RemovalReason::Attachment));
    }
    if ["multipart/signed", "application/pkcs7-mime"].contains(&node.media) {
        return Err(Refusal::Protected);
    }
    if node.media == "multipart/report" {
        return Err(Refusal::UnsupportedMime);
    }
    if ["text/plain", "text/html"].contains(&node.media) {
        return Ok(Expected {
            copy: Some(node.wire.clone()),
            removals: vec![],
            stripped: BTreeSet::new(),
        });
    }
    let mut body = Vec::new();
    let mut removals = Vec::new();
    let mut stripped = BTreeSet::new();
    let mut body_count = 0;
    let mut changed = false;
    match &node.kind {
        RenderedKind::Leaf => return Ok(removal(node, RemovalReason::NonBodyPart)),
        RenderedKind::Forward {
            identity: false, ..
        } => return Ok(removal(node, RemovalReason::NonBodyPart)),
        RenderedKind::Forward {
            identity: true,
            child,
        } => {
            let result = expected(child, enclosed, true)?;
            removals = result.removals;
            stripped = result.stripped;
            if let Some(copy) = result.copy {
                changed = copy != child.wire;
                body = copy;
                body_count = 1;
            }
        }
        RenderedKind::Multi {
            prefix,
            frames,
            suffix,
            selected,
        } => {
            body.extend(prefix);
            for (index, (opening, child, framing)) in frames.iter().enumerate() {
                let result =
                    if selected.is_some_and(|selected| selected != index) && !named_text(child) {
                        removal(child, RemovalReason::RelatedResource)
                    } else {
                        let position = match node.media {
                            "multipart/alternative" => true,
                            "multipart/related" => *selected == Some(index),
                            "multipart/mixed" | "multipart/x-other" => index == 0,
                            _ => false,
                        };
                        expected(child, true, body_position && position)?
                    };
                removals.extend(result.removals);
                stripped.extend(result.stripped);
                if let Some(copy) = result.copy {
                    body.extend(opening);
                    body.extend(copy);
                    body.extend(framing);
                    body_count += 1;
                }
            }
            // Every generated multipart has an epilogue, so its copy always changes.
            let ending = suffix.len() - b"model epilogue".len();
            let close_end = if enclosed {
                suffix[..ending]
                    .iter()
                    .rposition(|b| !matches!(b, b'\r' | b'\n'))
                    .unwrap()
                    + 1
            } else {
                ending
            };
            body.extend(&suffix[..close_end]);
            removals.push(RemovedPart {
                section: node.section.clone(),
                content_type: "application/octet-stream".into(),
                filename: None,
                bytes: (suffix.len() - close_end) as u64,
                reason: RemovalReason::AfterMessageEnd,
            });
            changed = true;
        }
    }
    if body_count == 0 {
        return Ok(Expected {
            copy: None,
            removals,
            stripped: BTreeSet::new(),
        });
    }
    let mut copy = node.prefix.clone();
    for (name, wire) in &node.fields {
        let common = ["Content-Length", "Lines", "Content-MD5"].contains(name);
        let root_only = [
            "DKIM-Signature",
            "DomainKey-Signature",
            "ARC-Seal",
            "ARC-Message-Signature",
            "ARC-Authentication-Results",
            "X-MS-Has-Attach",
        ]
        .contains(name);
        if changed && (common || (node.root && root_only)) {
            stripped.insert(name.to_ascii_lowercase());
        } else {
            copy.extend(wire);
        }
    }
    copy.extend(&node.separator);
    copy.extend(body);
    Ok(Expected {
        copy: Some(copy),
        removals,
        stripped,
    })
}
fn model_config() -> ProptestConfig {
    let mut config = ProptestConfig::default();
    // PROPTEST_CASES can extend scheduled coverage without weakening normal checks
    // or allowing an unbounded campaign through an inherited environment value.
    config.cases = config.cases.clamp(256, 4096);
    property_config::bounded(config, &MODEL_SEEDS)
}
proptest! {
    #![proptest_config(model_config())]
    #[test] fn semantic_model_preserves_all_authorized_bytes(model in models()) {
        let rendered=render(&model,true,String::new(),None,false,&mut 0);
        let oracle=expected(&rendered, false, true);let actual=prepare_message(&rendered.wire,&RunControl::default());
        match oracle {
            Err(kind)=>prop_assert!(matches!(actual,Err(PreparationError::Refused{kind:actual,..}) if actual==kind), "Expected the model refusal"),
            Ok(Expected{copy:None,..})=>prop_assert!(matches!(actual,Err(PreparationError::Refused{kind:Refusal::NoBody,..})), "Expected no supported body"),
            Ok(Expected{copy:Some(copy),removals,stripped})=>{
                let actual=actual.map_err(|error|TestCaseError::fail(error.to_string()))?;
                prop_assert!(
                    actual.as_bytes() == copy.as_slice(),
                    "Prepared bytes differ from model: prepared length {}; model length {}",
                    actual.as_bytes().len(), copy.len()
                );
                prop_assert_eq!(actual.removed(),removals.as_slice());
                let stripped: Vec<_> = stripped.into_iter().collect();
                prop_assert_eq!(actual.stripped_fields(),stripped.as_slice());
                let again=prepare_message(actual.as_bytes(),&RunControl::default()).map_err(|error|TestCaseError::fail(error.to_string()))?;
                prop_assert!(
                    again.as_bytes() == actual.as_bytes(),
                    "Fixed-point bytes differ: second length {}; first length {}",
                    again.as_bytes().len(), actual.as_bytes().len()
                );
                prop_assert!(again.removed().is_empty());prop_assert!(again.stripped_fields().is_empty());
            }
        }
    }
}

#[test]
fn body_position_examples_agree_with_the_semantic_model() {
    fn leaf(kind: u8, named: bool, disposition: Disposition) -> Model {
        Model {
            shape: Shape::Leaf(kind, b"example body".to_vec()),
            disposition,
            named,
            stale: false,
            transport: 0,
        }
    }
    fn multipart(kind: u8, last: bool, children: Vec<Model>) -> Model {
        Model {
            shape: Shape::Multipart(kind, last, children),
            disposition: Disposition::Absent,
            named: false,
            stale: false,
            transport: 0,
        }
    }
    use Disposition::{Absent, Attachment, Inline};
    let plain = leaf(0, false, Absent);
    let html = leaf(1, false, Absent);
    let named_plain = leaf(0, true, Absent);
    let inline_plain = leaf(0, false, Inline);
    let named_html = leaf(1, true, Absent);
    let attached_plain = leaf(0, false, Attachment);
    let pdf = leaf(6, false, Attachment);
    let alternative = multipart(1, false, vec![named_plain.clone(), html.clone()]);
    let mixed = |children| multipart(0, false, children);
    for (model, attachments) in [
        (alternative.clone(), 0),
        (
            multipart(1, false, vec![named_plain.clone(), named_html.clone()]),
            0,
        ),
        (mixed(vec![inline_plain.clone(), pdf.clone()]), 1),
        (mixed(vec![named_plain.clone(), pdf.clone()]), 1),
        (
            mixed(vec![plain.clone(), named_plain.clone(), pdf.clone()]),
            2,
        ),
        (mixed(vec![plain.clone(), named_plain.clone()]), 1),
        (mixed(vec![plain.clone(), named_html.clone()]), 1),
        (mixed(vec![plain, attached_plain.clone()]), 1),
        (mixed(vec![attached_plain, html]), 1),
        (mixed(vec![alternative, pdf]), 1),
        (mixed(vec![inline_plain.clone(), inline_plain]), 1),
        (mixed(vec![named_plain.clone(), named_plain.clone()]), 1),
        (multipart(2, true, vec![named_plain, named_html]), 1),
    ] {
        let wire = render(&model, true, String::new(), None, false, &mut 0);
        let oracle = expected(&wire, false, true).unwrap();
        let actual = prepare_message(&wire.wire, &RunControl::default()).unwrap();
        assert_eq!(actual.as_bytes(), oracle.copy.unwrap(), "{model:?}");
        assert_eq!(actual.removed(), oracle.removals, "{model:?}");
        assert_eq!(
            actual
                .removed()
                .iter()
                .filter(|part| part.reason == RemovalReason::Attachment)
                .count(),
            attachments,
            "{model:?}"
        );
    }
}
