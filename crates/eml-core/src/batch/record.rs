//! Typed observations for one batch run.
use crate::{
    OperationFailure, ReviewedPlan, RunOutcome, RunStart, SettledItem, catalog::BatchTotals,
};
use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc};

/// An owned observation delivered to the batch's interface thread.
pub enum BatchEvent {
    /// Accepted inventory and initial run facts.
    Start(RunStart),
    /// Settled facts for one inventory item.
    Item(Box<SettledItem>),
    /// The Create worker began working on the indexed source.
    Copying(usize),
    /// Terminal run accounting.
    Summary(Box<RunOutcome>),
}

/// How a native run stopped delivering observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    /// The run delivered its terminal summary.
    Completed,
    /// The worker stopped at a cooperative cancellation boundary.
    Stopped,
    /// Request admission rejected the run.
    Rejected,
    /// Delivery terminated before an independently complete report.
    Incomplete,
    /// The guarded run needs a fresh review before publication.
    ReviewRequired,
    /// Cancellation interrupted guarded admission.
    ReviewInterrupted,
    /// The worker failed unexpectedly before producing a terminal result.
    Panicked,
}

/// Native results captured for presentation, independent of report serialization.
#[derive(Default)]
pub struct RunRecord {
    /// Accepted inventory, when delivered.
    pub start: Option<RunStart>,
    /// Accepted terminal events in delivery order.
    pub items: Vec<SettledItem>,
    /// In-flight Create index, when supplied.
    pub copying: Option<usize>,
    /// Terminal accounting, when delivered.
    pub summary: Option<RunOutcome>,
    /// Whether the worker can no longer deliver an observation.
    pub settled: bool,
}
impl RunRecord {
    /// Accepted inventory, when delivered.
    pub fn start(&self) -> Option<&RunStart> {
        self.start.as_ref()
    }

    /// Accepted terminal events in delivery order.
    pub fn items(&self) -> &[SettledItem] {
        &self.items
    }

    /// Terminal accounting, when delivered.
    pub fn summary(&self) -> Option<&RunOutcome> {
        self.summary.as_ref()
    }

    /// Native source of a terminal observation by its delivery position.
    pub fn source_path(&self, position: usize) -> Option<PathBuf> {
        Some(self.items.get(position)?.source.clone())
    }

    /// Qualified copy path for a terminal observation.
    pub fn reveal_path(&self, position: usize) -> Option<PathBuf> {
        if self
            .summary
            .as_ref()
            .and_then(RunOutcome::save_folder_loss)
            .is_some()
        {
            return None;
        }
        self.items.get(position)?.reveal_path().map(PathBuf::from)
    }

    /// Authoritative totals from the terminal summary.
    pub fn settled_totals(&self) -> Option<BatchTotals> {
        Some(self.summary.as_ref()?.totals())
    }

    /// Whether the accepted results account for the admitted inventory.
    pub fn results_cover_inventory(&self) -> bool {
        self.settled
            && self
                .summary
                .as_ref()
                .is_some_and(RunOutcome::results_cover_inventory)
    }
}

impl RunRecord {
    pub(super) fn captured_bytes(&self) -> usize {
        let start_bytes = self.start.as_ref().map_or(0, |start| {
            start
                .known
                .iter()
                .map(|source| {
                    size_of_val(source) + source.native.capacity() + source.display.capacity()
                })
                .sum::<usize>()
        });
        self.items.iter().fold(start_bytes, |total, item| {
            let removed = item
                .removed
                .iter()
                .map(|part| {
                    part.section.capacity()
                        + part.content_type.capacity()
                        + part.filename.as_ref().map_or(0, |name| {
                            name.as_bytes().len() + std::mem::size_of_val(name.malformed_ranges())
                        })
                })
                .sum::<usize>();
            let kept = item
                .kept
                .iter()
                .map(|part| {
                    part.section.capacity()
                        + part.content_type.capacity()
                        + part.filename.as_ref().map_or(0, |name| {
                            name.as_bytes().len() + std::mem::size_of_val(name.malformed_ranges())
                        })
                })
                .sum::<usize>();
            total
                + size_of_val(item)
                + item.source.capacity()
                + item.destination.as_ref().map_or(0, PathBuf::capacity)
                + item.section.as_ref().map_or(0, String::capacity)
                + item.removed.capacity() * size_of::<crate::RemovedPart>()
                + removed
                + item.kept.capacity() * size_of::<crate::KeptPart>()
                + kept
        })
    }
}

/// Phase of a completed record in a batch report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchRunKind {
    /// A read-only Check.
    Check,
    /// The original Create in the batch.
    Create,
    /// Create resumed after a stop.
    Continue,
}

/// An independently completed typed run in replay order.
pub struct RecordedRun<C> {
    /// One-based position in the report.
    pub ordinal: u32,
    /// Phase at the time the run was scheduled.
    pub kind: BatchRunKind,
    /// Immutable generation of the observed run.
    pub generation: u64,
    /// Its accepted typed observations.
    pub record: RunRecordHandle,
    /// Capture supplied by the interface for this complete run.
    pub capture: Capture<C>,
}

/// Interface-thread handle shared between a batch slot and the event receiver.
#[derive(Clone, Default)]
pub struct RunRecordHandle(
    /// Shared typed facts, never accessed by the native worker thread.
    pub Rc<RefCell<RunRecord>>,
);
impl RunRecordHandle {
    /// Read accepted observations without transferring their ownership.
    pub fn with_report<T>(&self, render: impl FnOnce(&RunRecord) -> T) -> T {
        render(&self.0.borrow())
    }

    /// Apply one ordered native observation.
    pub fn observe(&self, event: BatchEvent) {
        let mut report = self.0.borrow_mut();
        if report.settled {
            return;
        }
        match event {
            BatchEvent::Start(start) => report.start = Some(start),
            BatchEvent::Copying(index) => report.copying = Some(index),
            BatchEvent::Item(item) => {
                report.copying = None;
                report.items.push(*item);
            }
            BatchEvent::Summary(summary) => {
                report.copying = None;
                report.summary = Some(*summary);
            }
        }
    }

    /// Mark observation delivery complete, retaining the final accepted summary.
    pub fn finish(&self, outcome: Option<RunOutcome>) {
        let mut report = self.0.borrow_mut();
        if let Some(outcome) = outcome.filter(|_| report.summary.is_some()) {
            report.summary = Some(outcome);
        }
        report.settled = true;
    }
}

/// Interface capture result, kept separate from native typed completion.
#[derive(Clone)]
pub enum Capture<C> {
    /// Adapter-defined immutable report representation.
    Complete(C),
    /// No complete report exists for this run.
    Unavailable,
    /// Capture failed independently of native execution.
    Failed,
}

/// Completion observed by the batch after all available events were delivered.
#[derive(Clone)]
pub struct Completion<C> {
    /// How execution terminated.
    pub state: RunState,
    /// Native refusal or delivery error.
    pub failure: Option<OperationFailure>,
    /// Ordered, typed observations.
    pub report: RunRecordHandle,
    /// Independent capture result supplied by the interface.
    pub capture: Capture<C>,
    /// Reviewed plan for the next guarded operation, if any.
    pub approval: Option<Arc<ReviewedPlan>>,
}
impl<C> Completion<C> {
    /// Settle an operation rejected before delivering any inventory.
    pub fn rejected(failure: OperationFailure) -> Self {
        let report = RunRecordHandle::default();
        report.finish(None);
        Self {
            state: RunState::Rejected,
            failure: Some(failure),
            report,
            capture: Capture::Unavailable,
            approval: None,
        }
    }
}
