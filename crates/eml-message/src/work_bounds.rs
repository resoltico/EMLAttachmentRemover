//! Private deterministic measurements of actual preparation work.
use crate::{PreparationError, RunControl};
use std::{cell::RefCell, collections::BTreeMap};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Stage {
    #[default]
    SourceParse,
    Planning,
    Authorization,
    CandidateCopy,
    ExactComparison,
    CandidateParse,
    FixedPoint,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Work {
    Physical,
    Classification,
    Padding,
    Copy,
    Comparison,
    Node,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct Measurement {
    pub(crate) bytes: BTreeMap<(Stage, Work), usize>,
    pub(crate) max_unit: usize,
    stage: Stage,
    events: usize,
    stop: Option<(Stage, Work, usize)>,
}
thread_local! {static MEASURED: RefCell<Measurement> = RefCell::new(Measurement::default());}
pub(crate) fn stage(stage: Stage) {
    MEASURED.with_borrow_mut(|m| m.stage = stage);
}
pub(crate) fn record(
    kind: Work,
    bytes: usize,
    control: &RunControl,
) -> Result<(), PreparationError> {
    MEASURED.with_borrow_mut(|m| {
        *m.bytes.entry((m.stage, kind)).or_default() += bytes;
        m.max_unit = m.max_unit.max(if kind == Work::Node { 0 } else { bytes });
        if m.stop
            .is_some_and(|(stage, work, _)| stage == m.stage && work == kind)
        {
            m.events += 1;
            if m.stop.is_some_and(|(_, _, event)| m.events >= event) {
                control.request_stop();
            }
        }
    });
    control.checkpoint()
}
fn reset(stop: Option<(Stage, Work, usize)>) {
    MEASURED.with_borrow_mut(|m| {
        *m = Measurement {
            stop,
            ..Measurement::default()
        }
    });
}
pub(crate) fn measured() -> Measurement {
    MEASURED.with_borrow(Clone::clone)
}

fn message(size: usize) -> Vec<u8> {
    let mut bytes = b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: message/global\r\n\r\n".to_vec();
    bytes.resize(bytes.len() + size, b'x');
    bytes.extend_from_slice(b"\r\n--B\r\nContent-Disposition: attachment\r\n\r\nfile\r\n--B--\r\n");
    bytes
}

#[test]
fn opaque_scanning_and_verification_have_linear_bounded_work() {
    for size in [0, 65_538, 4 * 1024 * 1024] {
        let wire = message(size);
        reset(None);
        assert!(matches!(
            crate::prepare_message(&wire, &RunControl::default()),
            Ok(crate::Preparation::Edited(_))
        ));
        let m = measured();
        assert_eq!(m.bytes[&(Stage::SourceParse, Work::Node)], 3);
        assert_eq!(m.bytes[&(Stage::CandidateParse, Work::Node)], 2);
        assert!(m.max_unit <= 64 * 1024);
        assert!(m.bytes.values().sum::<usize>() <= 5 * wire.len());
    }
}

#[test]
fn interruption_during_scan_copy_and_comparison_never_yields_candidate() {
    let wire = message(5 * 64 * 1024);
    for (stage, work) in [
        (Stage::SourceParse, Work::Physical),
        (Stage::CandidateCopy, Work::Copy),
        (Stage::ExactComparison, Work::Comparison),
        (Stage::CandidateParse, Work::Physical),
    ] {
        reset(Some((stage, work, 3)));
        assert!(
            matches!(
                crate::prepare_message(&wire, &RunControl::default()),
                Err(PreparationError::Interrupted)
            ),
            "{stage:?}"
        );
    }
}
