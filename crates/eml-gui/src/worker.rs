//! One in-process core run: typed observations to the UI, protocol bytes to export.
use eml_core::{
    Event, EventSink, InvalidRequest, OperationFailure, RunControl, RunOutcome, RunRequest,
    RunStart, SettledItem,
};
use eml_protocol::{BoundedEventBuffer, JsonSink};
use std::{
    cell::RefCell,
    io,
    rc::Rc,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
};

pub(super) type Runner = dyn Fn(&RunRequest, &RunControl, &mut RunSink) -> Result<RunOutcome, InvalidRequest>
    + Send
    + Sync;
/// The controller's runner receives core events through this checked sink.
/// Typed observations and protocol serialization are independent consumers;
/// report delivery failure cannot erase an observed publication.
pub struct RunSink {
    sender: mpsc::Sender<Observation>,
    json: Result<JsonSink<BoundedEventBuffer>, ()>,
    start_delivered: bool,
    summary_delivered: bool,
}
enum Observation {
    Start(RunStart),
    Item(Box<SettledItem>),
    Copying(usize),
    Summary(Box<RunOutcome>),
}
impl EventSink for RunSink {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        let start = matches!(event, Event::Start(_));
        let summary = matches!(event, Event::Summary(_));
        let observation = match &event {
            Event::Start(s) => Observation::Start((**s).clone()),
            Event::Item(i) => Observation::Item(Box::new(SettledItem::from(*i))),
            Event::Summary(s) => Observation::Summary(Box::new((**s).clone())),
        };
        self.sender
            .send(observation)
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        self.start_delivered |= start;
        self.summary_delivered |= summary;
        if let Ok(json) = &mut self.json
            && json.emit(event).is_err()
        {
            self.json = Err(());
        }
        Ok(())
    }
    fn copying(&mut self, index: usize) -> io::Result<()> {
        self.sender
            .send(Observation::Copying(index))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerState {
    Completed,
    Stopped,
    Rejected,
    Incomplete,
    ReviewRequired,
    ReviewInterrupted,
    Panicked,
}
#[derive(Default)]
pub(super) struct RunReport {
    start: Option<RunStart>,
    items: Vec<SettledItem>,
    pub(super) copying: Option<usize>,
    summary: Option<RunOutcome>,
    settled: bool,
}
impl RunReport {
    pub(super) fn start(&self) -> Option<&RunStart> {
        self.start.as_ref()
    }
    pub(super) fn items(&self) -> &[SettledItem] {
        &self.items
    }
    pub(super) fn summary(&self) -> Option<&RunOutcome> {
        self.summary.as_ref()
    }
    pub(super) fn source_path(&self, position: usize) -> Option<std::path::PathBuf> {
        Some(self.items.get(position)?.source.clone())
    }
    pub(super) fn reveal_path(&self, position: usize) -> Option<std::path::PathBuf> {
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
    pub(super) fn settled_totals(&self) -> Option<eml_core::vocabulary::BatchTotals> {
        Some(self.summary.as_ref()?.totals())
    }
    pub(super) fn results_cover_inventory(&self) -> bool {
        self.settled
            && self
                .summary
                .as_ref()
                .is_some_and(RunOutcome::results_cover_inventory)
    }
}
use std::path::PathBuf;
/// UI-owned facts; the worker never borrows this cell or a Slint object.
#[derive(Clone, Default)]
pub(super) struct ReportHandle(Rc<RefCell<RunReport>>);
impl ReportHandle {
    pub(super) fn with_report<T>(&self, render: impl FnOnce(&RunReport) -> T) -> T {
        render(&self.0.borrow())
    }
}
#[derive(Clone)]
pub(super) enum ReportCapture {
    Complete(Arc<[u8]>),
    Unavailable,
    Failed,
}

#[derive(Clone)]
pub(super) struct WorkerCompletion {
    pub state: WorkerState,
    pub failure: Option<OperationFailure>,
    pub report: ReportHandle,
    pub capture: ReportCapture,
    pub approval: Option<Arc<eml_core::ReviewedPlan>>,
}
impl WorkerCompletion {
    pub(super) fn rejected(failure: OperationFailure) -> Self {
        let report = ReportHandle::default();
        report.0.borrow_mut().settled = true;
        Self {
            state: WorkerState::Rejected,
            failure: Some(failure),
            report,
            capture: ReportCapture::Unavailable,
            approval: None,
        }
    }
}
enum NativeResult {
    Ran(Box<RunOutcome>, Option<Arc<eml_core::ReviewedPlan>>),
    ReviewRequired(Option<OperationFailure>),
    ReviewInterrupted,
}

struct Finished {
    outcome: Option<RunOutcome>,
    failure: Option<OperationFailure>,
    state: WorkerState,
    capture: ReportCapture,
    approval: Option<Arc<eml_core::ReviewedPlan>>,
}
pub(super) struct WorkerRun {
    control: RunControl,
    stopped: bool,
    receiver: mpsc::Receiver<Observation>,
    task: Option<JoinHandle<Finished>>,
    report: ReportHandle,
}
impl WorkerRun {
    pub(super) fn start(runner: Arc<Runner>, request: RunRequest) -> io::Result<Self> {
        Self::spawn(request, move |request, control, sink| {
            runner(request, control, sink).map(|outcome| NativeResult::Ran(Box::new(outcome), None))
        })
    }

    pub(super) fn start_reviewed(
        request: RunRequest,
        approval: Option<Arc<eml_core::ReviewedPlan>>,
    ) -> io::Result<Self> {
        Self::spawn(request, move |request, control, sink| {
            if request.mode == eml_core::RunMode::DryRun {
                let (outcome, review) = eml_core::check_review(request, control, sink)?;
                return Ok(NativeResult::Ran(Box::new(outcome), review.map(Arc::new)));
            }
            let Some(approval) = approval else {
                return Ok(NativeResult::ReviewRequired(None));
            };
            Ok(
                match eml_core::run_reviewed(request, &approval, control, sink)? {
                    eml_core::GuardedRun::Executed(execution) => {
                        let (outcome, approval) = *execution;
                        NativeResult::Ran(Box::new(outcome), Some(Arc::new(approval)))
                    }
                    eml_core::GuardedRun::ReviewRequired(failure) => {
                        NativeResult::ReviewRequired(failure)
                    }
                    eml_core::GuardedRun::Interrupted => NativeResult::ReviewInterrupted,
                },
            )
        })
    }

    fn spawn(
        request: RunRequest,
        runner: impl FnOnce(
            &RunRequest,
            &RunControl,
            &mut RunSink,
        ) -> Result<NativeResult, InvalidRequest>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        let control = RunControl::default();
        let run_control = control.clone();
        let (sender, receiver) = mpsc::channel();
        let name = if request.mode == eml_core::RunMode::DryRun {
            "eml-check"
        } else {
            "eml-create"
        };
        let task = thread::Builder::new().name(name.into()).spawn(move || {
            let mut sink = RunSink {
                sender,
                json: Ok(JsonSink::capture()),
                start_delivered: false,
                summary_delivered: false,
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runner(&request, &run_control, &mut sink)
            }));
            let (outcome, failure, state, approval) = match result {
                Ok(Ok(NativeResult::Ran(outcome, approval))) => {
                    let failure = outcome
                        .delivery_failure()
                        .map(eml_core::DeliveryFailure::operation_failure);
                    let state =
                        if failure.is_some() || !sink.start_delivered || !sink.summary_delivered {
                            WorkerState::Incomplete
                        } else if outcome.interrupted() {
                            WorkerState::Stopped
                        } else {
                            WorkerState::Completed
                        };
                    (Some(*outcome), failure, state, approval)
                }
                Ok(Ok(NativeResult::ReviewRequired(failure))) => {
                    (None, failure, WorkerState::ReviewRequired, None)
                }
                Ok(Ok(NativeResult::ReviewInterrupted)) => {
                    (None, None, WorkerState::ReviewInterrupted, None)
                }
                Ok(Err(error)) => (
                    None,
                    Some(error.into_failure()),
                    WorkerState::Rejected,
                    None,
                ),
                Err(_) => (None, None, WorkerState::Panicked, None),
            };
            let capture = match (sink.json, state) {
                (Err(()), _) => ReportCapture::Failed,
                (Ok(json), WorkerState::Completed | WorkerState::Stopped) => {
                    ReportCapture::Complete(json.into_inner().into_bytes().into())
                }
                (Ok(_), _) => ReportCapture::Unavailable,
            };
            Finished {
                outcome,
                failure,
                state,
                capture,
                approval,
            }
        })?;
        Ok(Self {
            control,
            stopped: false,
            receiver,
            task: Some(task),
            report: ReportHandle::default(),
        })
    }
    pub(super) fn report(&self) -> &ReportHandle {
        &self.report
    }
    pub(super) fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.control.request_stop();
        }
    }
    pub(super) fn poll(&mut self) -> Option<WorkerCompletion> {
        self.drain();
        let finished = self
            .task
            .take_if(|task| task.is_finished())?
            .join()
            .unwrap_or(Finished {
                outcome: None,
                failure: None,
                state: WorkerState::Panicked,
                capture: ReportCapture::Unavailable,
                approval: None,
            });
        self.drain();
        let mut report = self.report.0.borrow_mut();
        if let Some(outcome) = finished.outcome.filter(|_| report.summary.is_some()) {
            report.summary = Some(outcome);
        }
        report.settled = true;
        drop(report);
        Some(WorkerCompletion {
            state: finished.state,
            failure: finished.failure,
            report: self.report.clone(),
            capture: finished.capture,
            approval: finished.approval,
        })
    }
    fn drain(&self) {
        let mut report = self.report.0.borrow_mut();
        for observation in self.receiver.try_iter() {
            match observation {
                Observation::Start(s) => report.start = Some(s),
                Observation::Copying(index) => report.copying = Some(index),
                Observation::Item(i) => {
                    report.copying = None;
                    report.items.push(*i);
                }
                Observation::Summary(s) => {
                    report.copying = None;
                    report.summary = Some(*s);
                }
            }
        }
    }
}
impl Drop for WorkerRun {
    fn drop(&mut self) {
        if self.task.is_some() {
            self.stop();
        }
    }
}

#[cfg(test)]
#[path = "../tests/worker/projection.rs"]
mod tests;
