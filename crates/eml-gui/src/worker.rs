//! One in-process core run: typed observations to the UI, protocol bytes to export.
use eml_core::{
    Event, EventSink, InvalidRequest, OperationFailure, RunControl, RunOutcome, RunRequest,
    SettledItem,
    batch::{BatchEvent, BatchRunKind, RunTicket},
};
use eml_protocol::{BoundedEventBuffer, JsonSink, RunDescriptor, RunKind};
use std::{
    io,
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
    sender: mpsc::Sender<BatchEvent>,
    json: Result<JsonSink<BoundedEventBuffer>, ()>,
    start_delivered: bool,
    summary_delivered: bool,
}
impl EventSink for RunSink {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        let start = matches!(event, Event::Start(_));
        let summary = matches!(event, Event::Summary(_));
        let observation = match &event {
            Event::Start(s) => BatchEvent::Start((**s).clone()),
            Event::Item(i) => BatchEvent::Item(Box::new(SettledItem::from(*i))),
            Event::Summary(s) => BatchEvent::Summary(Box::new((**s).clone())),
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
            .send(BatchEvent::Copying(index))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}
#[cfg(test)]
pub(super) use eml_core::batch::RunRecord as RunReport;
pub(super) use eml_core::batch::{RunRecordHandle as ReportHandle, RunState as WorkerState};
pub(super) type ReportCapture = eml_core::batch::Capture<Arc<[u8]>>;
pub(super) type WorkerCompletion = eml_core::batch::Completion<Arc<[u8]>>;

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
    receiver: mpsc::Receiver<BatchEvent>,
    task: Option<JoinHandle<Finished>>,
    report: ReportHandle,
}
impl WorkerRun {
    #[cfg(test)]
    pub(super) fn start(runner: Arc<Runner>, request: RunRequest) -> io::Result<Self> {
        let kind = if request.mode == eml_core::RunMode::Check {
            RunKind::Check
        } else {
            RunKind::Create
        };
        Self::spawn(
            request,
            RunControl::default(),
            RunDescriptor { kind, ordinal: 1 },
            eml_protocol::MAX_RUN_BYTES,
            move |request, control, sink| {
                runner(request, control, sink)
                    .map(|outcome| NativeResult::Ran(Box::new(outcome), None))
            },
        )
    }

    pub(super) fn from_ticket(
        ticket: RunTicket,
        runner: Option<Arc<Runner>>,
        capture_bytes: usize,
    ) -> io::Result<Self> {
        let RunTicket {
            request,
            control,
            approval,
            report_kind,
            report_ordinal,
        } = ticket;
        let descriptor = RunDescriptor {
            kind: match report_kind {
                BatchRunKind::Check => RunKind::Check,
                BatchRunKind::Create => RunKind::Create,
                BatchRunKind::Continue => RunKind::Continue,
            },
            ordinal: report_ordinal,
        };
        Self::spawn(
            request,
            control,
            descriptor,
            capture_bytes,
            move |request, control, sink| {
                if let Some(runner) = runner {
                    return runner(request, control, sink)
                        .map(|outcome| NativeResult::Ran(Box::new(outcome), None));
                }
                let operation = if request.mode == eml_core::RunMode::Check {
                    eml_core::SessionRequest::Check(request)
                } else {
                    let Some(approval) = approval.as_ref() else {
                        return Ok(NativeResult::ReviewRequired(None));
                    };
                    eml_core::SessionRequest::Reviewed {
                        request,
                        approved: approval,
                    }
                };
                Ok(
                    match eml_core::Session::execute(operation, control, sink)? {
                        eml_core::SessionResult::Check { outcome, approval } => {
                            NativeResult::Ran(Box::new(outcome), approval.map(Arc::new))
                        }
                        eml_core::SessionResult::Reviewed(eml_core::GuardedRun::Executed(
                            execution,
                        )) => {
                            let (outcome, approval) = *execution;
                            NativeResult::Ran(Box::new(outcome), Some(Arc::new(approval)))
                        }
                        eml_core::SessionResult::Reviewed(
                            eml_core::GuardedRun::ReviewRequired(failure),
                        ) => NativeResult::ReviewRequired(failure),
                        eml_core::SessionResult::Reviewed(eml_core::GuardedRun::Interrupted) => {
                            NativeResult::ReviewInterrupted
                        }
                        eml_core::SessionResult::Run(_) => {
                            unreachable!("{}", crate::wording::SESSION_KIND_MISMATCH)
                        }
                    },
                )
            },
        )
    }

    fn spawn(
        request: RunRequest,
        control: RunControl,
        descriptor: RunDescriptor,
        capture_bytes: usize,
        runner: impl FnOnce(
            &RunRequest,
            &RunControl,
            &mut RunSink,
        ) -> Result<NativeResult, InvalidRequest>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        let run_control = control.clone();
        let (sender, receiver) = mpsc::channel();
        let name = if request.mode == eml_core::RunMode::Check {
            "eml-check"
        } else {
            "eml-create"
        };
        let task = thread::Builder::new().name(name.into()).spawn(move || {
            let mut sink = RunSink {
                sender,
                json: Ok(JsonSink::new(BoundedEventBuffer::new(capture_bytes)).for_run(descriptor)),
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
        self.report.finish(finished.outcome);
        Some(WorkerCompletion {
            state: finished.state,
            failure: finished.failure,
            report: self.report.clone(),
            capture: finished.capture,
            approval: finished.approval,
        })
    }
    fn drain(&self) {
        for observation in self.receiver.try_iter() {
            self.report.observe(observation);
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
use eml_core::RunStart;
#[cfg(test)]
use std::rc::Rc;
#[cfg(test)]
#[path = "../tests/worker/projection.rs"]
mod tests;
