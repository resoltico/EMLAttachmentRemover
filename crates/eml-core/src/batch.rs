//! Pure batch transitions and typed observations. Interfaces own execution and report serialization.
use std::{path::PathBuf, sync::Arc};
mod command_line;
mod record;
mod view;
use crate::{OutputLocation, RequestPathError, RunControl, RunMode, RunRequest};

const MAX_RECORDED_RUNS: usize = 32;
const MAX_CAPTURED_BATCH_BYTES: usize = 128 * 1024 * 1024;

pub use record::{
    BatchEvent, BatchRunKind, Capture, Completion, RecordedRun, RunRecord, RunRecordHandle,
    RunState,
};
pub use view::{BatchView, CHECK_AGAIN, PrimaryAction, Row, RowStatus};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// The requested run phase.
pub enum Kind {
    /// Read-only inspection of a selection.
    Check,
    /// Create or verify copies.
    Create,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Lifecycle state for a selected batch.
pub enum State {
    /// No selected paths remain.
    Empty,
    /// Check is scheduled or active.
    Checking,
    /// Check settled and results are visible.
    Ready,
    /// Create is active.
    Removing,
    /// Create was stopped cooperatively.
    Stopped,
    /// Create settled.
    Done,
}
/// One run and its typed observations.
pub struct Slot<C> {
    /// Monotonically increasing run identity.
    pub generation: u64,
    /// Accepted typed worker observations.
    pub report: Option<RunRecordHandle>,
    /// Observed terminal state.
    pub completion: Option<Completion<C>>,
    /// Worker launch failed before a run could start.
    pub launch_error: bool,
    /// The worker stopped cooperatively.
    pub stopped: bool,
}
impl<C> Slot<C> {
    /// Whether this slot has reached a terminal state.
    pub fn settled(&self) -> bool {
        self.completion.is_some() || self.launch_error
    }
    /// Adapter report data and its unique generation.
    pub fn capture(&self) -> Option<(u64, &C)> {
        match &self.completion.as_ref()?.capture {
            Capture::Complete(bytes) => Some((self.generation, bytes)),
            Capture::Failed | Capture::Unavailable => None,
        }
    }
}
#[derive(Clone, Copy)]
/// Why an exportable report remains available.
pub enum ReportSource {
    /// Most recent complete report.
    Current,
    /// Previous Check retained while rechecking.
    EarlierCheck,
    /// Stopped Create retained during recovery.
    StoppedCreate,
}
/// Reference to one adapter report capture.
pub struct ExportableReport<'a, C> {
    /// Monotonically increasing run identity.
    pub generation: u64,
    /// Adapter-supplied report data.
    pub bytes: &'a C,
    /// Which completed report the adapter can export.
    pub source: ReportSource,
    /// Phase associated with the capture.
    pub kind: Kind,
}

/// Commands recognised by an interface-owned batch.
pub enum Command {
    /// Admit additional native input paths.
    Add(Vec<PathBuf>),
    /// Change the explicit save folder and invalidate the review.
    SetSaveFolder(Option<PathBuf>),
    /// Request a fresh review based on the current selection.
    Check,
    /// Run Create against the review.
    ApproveAndCreate,
    /// Continue a cooperatively stopped Create.
    Resume,
    /// Clear the selection and captured results.
    Reset,
}

/// Data transferred to a worker when the batch starts a run.
pub struct RunTicket {
    /// Immutable native request selected by the batch.
    pub request: RunRequest,
    /// Cooperative stop handle owned by this batch and shared by the worker.
    pub control: RunControl,
    /// The latest reviewed plan for a guarded Create.
    pub approval: Option<Arc<crate::ReviewedPlan>>,
    /// Phase exposed to report adapters.
    pub report_kind: BatchRunKind,
    /// One-based position if this run reaches a complete report.
    pub report_ordinal: u32,
}
#[derive(Default)]
/// Selection, review, run sequencing, and retained reports.
pub struct Batch<C = ()> {
    /// Accepted native operands in selection order.
    pub inputs: Vec<PathBuf>,
    /// Explicit save folder, when chosen.
    pub destination: Option<PathBuf>,
    /// Latest Check run.
    pub check: Option<Slot<C>>,
    /// Latest Create run.
    pub create: Option<Slot<C>>,
    /// Earlier Create retained while continuing or recovering.
    pub previous_create: Option<Slot<C>>,
    /// Earlier complete Check retained while rechecking.
    pub previous_check: Option<Slot<C>>,
    continuing: bool,
    /// Require a reviewed plan for Create.
    pub guarded: bool,
    /// The reviewed inputs changed and require rechecking.
    pub review_changed: bool,
    /// Last guarded refusal while rechecking.
    pub rejection: Option<crate::OperationFailure>,
    /// Kind and generation of the active run.
    pub active: Option<(Kind, u64)>,
    /// Next run awaiting dispatch.
    pub pending: Option<Kind>,
    sequence: u64,
    control: Option<RunControl>,
    rechecking_count: Option<usize>,
    saved_copies: std::collections::BTreeMap<PathBuf, crate::SettledItem>,
    published_copies: Option<crate::published_copies::PublishedCopies>,
    revision: u64,
    working_directory: Option<PathBuf>,
    completed_runs: Vec<RecordedRun<C>>,
    recorded_bytes: usize,
    report_exhausted: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Work the interface performs in response to a transition.
pub enum Effect {
    /// The worker must retire an obsolete Check.
    InterruptCheck,
    /// Selection is locked by active Create.
    BusyAdding,
}
impl<C> Batch<C> {
    /// Create a batch from a validated command-line request without resolving its paths.
    pub fn from_request(request: RunRequest) -> Result<Self, RequestPathError> {
        request.validate_path_limits()?;
        Ok(Self {
            inputs: request.paths,
            destination: match request.output {
                OutputLocation::BesideSource => None,
                OutputLocation::Directory(path) => Some(path),
            },
            check: None,
            create: None,
            previous_create: None,
            previous_check: None,
            continuing: false,
            guarded: true,
            review_changed: false,
            rejection: None,
            active: None,
            pending: Some(Kind::Check),
            sequence: 0,
            control: None,
            rechecking_count: None,
            saved_copies: std::collections::BTreeMap::new(),
            published_copies: None,
            revision: 0,
            working_directory: Some(request.working_directory),
            completed_runs: Vec::new(),
            recorded_bytes: 0,
            report_exhausted: false,
        })
    }

    /// Apply a command without starting or blocking a native worker.
    pub fn command(&mut self, command: Command) -> Result<Option<Effect>, RequestPathError> {
        Ok(match command {
            Command::Add(paths) => {
                if self.state() == State::Removing {
                    return Ok(Some(Effect::BusyAdding));
                }
                if paths.is_empty() {
                    return Ok(None);
                }
                let mut combined = if matches!(self.state(), State::Done | State::Stopped) {
                    Vec::new()
                } else {
                    self.inputs.clone()
                };
                let mut seen: std::collections::HashSet<_> = combined.iter().cloned().collect();
                for path in paths {
                    if seen.insert(path.clone()) {
                        combined.push(path);
                        if combined.len() > crate::MAX_COLLECTED_ITEMS {
                            return Err(RequestPathError::TooManyInputs);
                        }
                    }
                }
                let request = RunRequest::from_absolute(combined, self.output(), RunMode::Check)?;
                self.replace_inputs(request.paths)
            }
            Command::SetSaveFolder(destination) => {
                if let Some(path) = &destination {
                    crate::validate_save_folder_path(path)?;
                }
                self.change_destination(destination)
            }
            Command::Check => {
                self.retain_check_capture();
                self.recheck()
            }
            Command::ApproveAndCreate | Command::Resume => self.remove(),
            Command::Reset => self.reset(),
        })
    }

    fn output(&self) -> OutputLocation {
        self.destination
            .clone()
            .map_or(OutputLocation::BesideSource, OutputLocation::Directory)
    }

    /// Take the next scheduled run and its admitted worker inputs.
    pub fn begin(&mut self) -> Option<(Kind, u64, Result<RunTicket, RequestPathError>)> {
        let approval = self.approval();
        let (kind, generation) = self.start()?;
        let mode = if kind == Kind::Check {
            RunMode::Check
        } else {
            RunMode::Create
        };
        let request = if let Some(working_directory) = self.working_directory.as_ref() {
            let request = RunRequest {
                paths: self.inputs.clone(),
                output: self.output(),
                working_directory: working_directory.clone(),
                mode,
            };
            request.validate_path_limits().map(|()| request)
        } else {
            RunRequest::from_absolute(self.inputs.clone(), self.output(), mode)
        };
        let ticket = request.map(|request| RunTicket {
            request,
            control: self
                .control
                .as_ref()
                .expect("started batch has control")
                .clone(),
            approval: approval.map(|mut approval| {
                if let Some(history) = &self.published_copies
                    && !approval.published_copies.same_batch(history)
                {
                    Arc::make_mut(&mut approval).published_copies = history.clone();
                }
                approval
            }),
            report_kind: self.report_kind(kind),
            report_ordinal: self.next_report_ordinal(),
        });
        Some((kind, generation, ticket))
    }

    /// Signal the active run to stop cooperatively.
    pub fn stop(&self) {
        if let Some(control) = &self.control {
            control.request_stop();
        }
    }

    /// Forget the canceled check's generation after the interface retires it.
    pub fn detach_check(&mut self) {
        if self.active.is_some_and(|(kind, _)| kind == Kind::Check) {
            self.active = None;
            self.control = None;
        }
    }

    /// Complete typed runs eligible to be serialized in order.
    pub fn report_runs(&self) -> &[RecordedRun<C>] {
        &self.completed_runs
    }

    /// The complete-batch capture exceeded its run or memory bound.
    pub fn report_exhausted(&self) -> bool {
        self.report_exhausted
    }

    fn report_kind(&self, kind: Kind) -> BatchRunKind {
        match kind {
            Kind::Check => BatchRunKind::Check,
            Kind::Create if self.continuing => BatchRunKind::Continue,
            Kind::Create => BatchRunKind::Create,
        }
    }

    fn next_report_ordinal(&self) -> u32 {
        u32::try_from(self.completed_runs.len() + 1).expect("batch run bound fits u32")
    }

    fn retain_run(&mut self, kind: Kind, generation: u64, completion: &Completion<C>)
    where
        C: Clone,
    {
        if self.report_exhausted
            || !matches!(completion.state, RunState::Completed | RunState::Stopped)
        {
            return;
        }
        let bytes = completion.report.with_report(|run| {
            (run.start().is_some() && run.summary().is_some()).then(|| run.captured_bytes())
        });
        let Some(bytes) = bytes else { return };
        let charged = self.recorded_bytes.saturating_add(bytes);
        if self.completed_runs.len() >= MAX_RECORDED_RUNS || charged > MAX_CAPTURED_BATCH_BYTES {
            self.report_exhausted = true;
            self.completed_runs.clear();
            self.recorded_bytes = 0;
            return;
        }
        self.completed_runs.push(RecordedRun {
            ordinal: self.next_report_ordinal(),
            kind: self.report_kind(kind),
            generation,
            record: completion.report.clone(),
            capture: completion.capture.clone(),
        });
        self.recorded_bytes = charged;
    }

    /// Incremented when the batch model needs rerendering.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Invalidate the prior batch projection.
    pub fn touch(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("Batch revision exceeded its representable range");
    }
    /// Compute the current lifecycle state.
    pub fn state(&self) -> State {
        if self.inputs.is_empty() {
            State::Empty
        } else if matches!(self.active, Some((Kind::Create, _))) {
            State::Removing
        } else if self
            .create
            .as_ref()
            .and_then(|s| s.completion.as_ref())
            .and_then(|c| c.failure.as_ref())
            .or(self.rejection.as_ref())
            .is_some_and(crate::OperationFailure::is_save_folder_unavailable)
        {
            State::Ready
        } else if self.create.as_ref().is_some_and(Slot::settled) {
            if self.create.as_ref().is_some_and(|slot| slot.stopped) {
                State::Stopped
            } else {
                State::Done
            }
        } else if self.pending.is_some()
            || matches!(self.active, Some((Kind::Check, _)))
            || !self.check.as_ref().is_some_and(Slot::settled)
        {
            State::Checking
        } else {
            State::Ready
        }
    }
    /// Latest approval usable for the pending Create.
    pub fn approval(&self) -> Option<std::sync::Arc<crate::ReviewedPlan>> {
        if self.active.is_some() || self.pending == Some(Kind::Check) {
            return None;
        }
        let slot = match &self.create {
            Some(create) if create.stopped => create,
            Some(_) => return None,
            None => self.check.as_ref()?,
        };
        slot.completion.as_ref()?.approval.clone()
    }

    fn retained_stopped_report(&self) -> Option<(u64, &C)> {
        let started = self
            .create
            .as_ref()
            .and_then(|slot| slot.report.as_ref())
            .is_some_and(|handle| handle.with_report(|report| report.start().is_some()));
        if started {
            return None;
        }
        self.previous_create
            .as_ref()
            .filter(|slot| slot.stopped)?
            .capture()
    }

    /// Select the most relevant completed report.
    pub fn exportable_report(&self) -> Option<ExportableReport<'_, C>> {
        let ((generation, bytes), source, kind) =
            if let Some(stopped) = self.retained_stopped_report() {
                (stopped, ReportSource::StoppedCreate, Kind::Create)
            } else if let Some(create) = &self.create {
                (create.capture()?, ReportSource::Current, Kind::Create)
            } else if let Some(check) = self.check.as_ref().and_then(Slot::capture) {
                (check, ReportSource::Current, Kind::Check)
            } else {
                (
                    self.previous_check.as_ref()?.capture()?,
                    ReportSource::EarlierCheck,
                    Kind::Check,
                )
            };
        Some(ExportableReport {
            generation,
            bytes,
            source,
            kind,
        })
    }

    /// Check supplying the currently visible preview.
    pub fn displayed_check(&self) -> Option<&Slot<C>> {
        if !self.review_changed {
            return self.check.as_ref();
        }
        self.check
            .as_ref()
            .filter(|slot| {
                self.previous_check.is_none()
                    || slot
                        .report
                        .as_ref()
                        .is_some_and(|handle| handle.with_report(|r| r.start().is_some()))
            })
            .or(self.previous_check.as_ref())
    }

    /// Run owning the current result presentation.
    pub fn displayed_run(&self) -> Option<&Slot<C>> {
        self.create.as_ref().or_else(|| self.displayed_check())
    }

    /// Core-owned decision about whether Create is available.
    pub fn copy_availability(&self) -> crate::CopyAvailability {
        use crate::{CopyAvailability, CopyPreview};
        if self.guarded {
            return if self.approval().is_some() {
                CopyAvailability::Available
            } else {
                CopyAvailability::Inactive
            };
        }
        let decide = |preview: CopyPreview<'_>| {
            self.with_copy_observations(|start, failure| {
                preview.availability(
                    !self.inputs.is_empty(),
                    self.destination.is_some(),
                    start,
                    failure,
                )
            })
        };
        let check = self.check.as_ref().and_then(|slot| slot.report.as_ref());
        match self.state() {
            State::Checking => check.map_or_else(
                || decide(CopyPreview::Pending(None)),
                |handle| handle.with_report(|report| decide(CopyPreview::Pending(report.start()))),
            ),
            State::Ready => check.map_or_else(
                || decide(CopyPreview::Inactive),
                |handle| {
                    handle.with_report(|report| {
                        decide(CopyPreview::Settled(report.items(), report.summary()))
                    })
                },
            ),
            State::Stopped => decide(CopyPreview::Retry),
            State::Empty | State::Removing | State::Done => decide(CopyPreview::Inactive),
        }
    }
    /// Whether the explicit save folder mirrors discovered selected subfolders.
    pub fn mirrors_folders(&self) -> bool {
        if self.destination.is_none() {
            return false;
        }
        let selected: std::collections::HashSet<_> =
            self.inputs.iter().map(PathBuf::as_path).collect();
        self.displayed_check()
            .and_then(|slot| slot.report.as_ref())
            .is_some_and(|handle| {
                handle.with_report(|run| {
                    run.start().is_some_and(|start| {
                        start.known.iter().any(|source| {
                            [&source.native, &source.display].into_iter().any(|path| {
                                path.ancestors()
                                    .skip(1)
                                    .any(|ancestor| selected.contains(ancestor))
                            })
                        })
                    })
                })
            })
    }

    /// Read current inventory and save-folder failure observations.
    pub fn with_copy_observations<T>(
        &self,
        observe: impl FnOnce(Option<&crate::RunStart>, Option<&crate::OperationFailure>) -> T,
    ) -> T {
        let slot = self.displayed_run();
        let failure = slot
            .and_then(|slot| slot.completion.as_ref())
            .and_then(|completion| completion.failure.as_ref())
            .or(self.rejection.as_ref());
        match slot.and_then(|slot| slot.report.as_ref()) {
            Some(handle) => handle.with_report(|report| {
                observe(
                    report.start(),
                    failure.or_else(|| {
                        report
                            .summary()
                            .and_then(crate::RunOutcome::save_folder_loss)
                    }),
                )
            }),
            None => observe(None, failure),
        }
    }
    /// The current slot for a run phase.
    pub fn slot_mut(&mut self, kind: Kind) -> Option<&mut Slot<C>> {
        match kind {
            Kind::Check => self.check.as_mut(),
            Kind::Create => self.create.as_mut(),
        }
    }
    /// Install the complete selection after native request admission.
    pub fn replace_inputs(&mut self, paths: Vec<PathBuf>) -> Option<Effect> {
        if self.state() == State::Removing {
            return Some(Effect::BusyAdding);
        }
        if matches!(self.state(), State::Done | State::Stopped) {
            self.reset();
        }
        self.inputs = paths;
        self.changed()
    }
    /// Discard reports tied to a previous selection.
    pub fn changed(&mut self) -> Option<Effect> {
        self.previous_create = None;
        self.previous_check = None;
        self.saved_copies.clear();
        self.published_copies = None;
        self.completed_runs.clear();
        self.recorded_bytes = 0;
        self.report_exhausted = false;
        self.recheck()
    }
    /// Change save placement and schedule fresh inspection.
    pub fn change_destination(&mut self, destination: Option<PathBuf>) -> Option<Effect> {
        self.destination = destination;
        self.saved_copies.clear();
        self.published_copies = None;
        self.retain_check_capture();
        self.recheck()
    }
    fn retain_check_capture(&mut self) {
        if self.check.as_ref().and_then(Slot::capture).is_some()
            || (self.review_changed && self.previous_check.is_none())
        {
            self.previous_check = self.check.take();
        }
    }
    fn recheck(&mut self) -> Option<Effect> {
        self.touch();
        self.check = None;
        self.create = None;
        self.review_changed = false;
        self.rejection = None;
        self.pending = (!self.inputs.is_empty()).then_some(Kind::Check);
        self.active
            .filter(|(kind, _)| *kind == Kind::Check)
            .map(|_| Effect::InterruptCheck)
    }
    /// Clear selection and reports.
    pub fn reset(&mut self) -> Option<Effect> {
        self.inputs.clear();
        self.changed()
    }
    /// Schedule Create after Check settles or is retired.
    pub fn remove(&mut self) -> Option<Effect> {
        self.touch();
        self.pending = Some(Kind::Create);
        self.active
            .filter(|(kind, _)| *kind == Kind::Check)
            .map(|_| Effect::InterruptCheck)
    }
    /// Identify and register the next scheduled phase.
    pub fn start(&mut self) -> Option<(Kind, u64)> {
        if self.active.is_some() {
            return None;
        }
        let kind = self.pending.take()?;
        self.rechecking_count = if kind == Kind::Create && self.approval().is_some() {
            self.with_copy_observations(|start, _| start.map(|start| start.email_count))
        } else {
            None
        };
        self.touch();
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect("Batch generation exceeded its representable range");
        let generation = self.sequence;
        let slot = Some(Slot {
            generation,
            report: None,
            completion: None,
            launch_error: false,
            stopped: false,
        });
        match kind {
            Kind::Check => {
                self.retain_check_capture();
                self.check = slot;
            }
            Kind::Create => {
                self.continuing = self.create.as_ref().is_some_and(|slot| slot.stopped)
                    || !self.saved_copies.is_empty();
                if self.create.is_some() {
                    self.previous_create = self.create.take();
                }
                self.create = slot;
            }
        }
        self.control = Some(RunControl::default());
        self.active = Some((kind, generation));
        self.active
    }
    /// Deliver a typed event to the matching active generation.
    pub fn observe(&mut self, kind: Kind, generation: u64, event: BatchEvent) {
        if self.active == Some((kind, generation))
            && let Some(slot) = self.slot_mut(kind)
        {
            slot.report
                .get_or_insert_with(RunRecordHandle::default)
                .observe(event);
        }
    }

    /// Read the report for the matching active generation.
    pub fn active_record(&self, kind: Kind, generation: u64) -> Option<RunRecordHandle> {
        if self.active != Some((kind, generation)) {
            return None;
        }
        let slot = match kind {
            Kind::Check => self.check.as_ref(),
            Kind::Create => self.create.as_ref(),
        }?;
        slot.report.clone()
    }

    /// Accept the matching generation’s terminal observation.
    pub fn settle(&mut self, kind: Kind, generation: u64, completion: Completion<C>, stopped: bool)
    where
        C: Clone,
    {
        if self.active != Some((kind, generation)) {
            return;
        }
        self.touch();
        self.active = None;
        self.control = None;
        self.rechecking_count = None;
        self.retain_run(kind, generation, &completion);
        let before_inventory = completion
            .report
            .with_report(|report| report.start().is_none());
        if kind == Kind::Create && self.guarded {
            if completion.state == RunState::ReviewInterrupted {
                self.create = if self.continuing {
                    self.previous_create.take()
                } else {
                    None
                };
                return;
            }
            if completion.state == RunState::ReviewRequired
                || (before_inventory
                    && completion
                        .failure
                        .as_ref()
                        .is_some_and(|failure| failure.is_save_folder_unavailable()))
            {
                self.create = None;
                self.review_changed = true;
                self.rejection = completion.failure;
                self.pending = (!self
                    .rejection
                    .as_ref()
                    .is_some_and(crate::OperationFailure::is_save_folder_unavailable))
                .then_some(Kind::Check);
                return;
            }
        }
        if kind == Kind::Create && (!self.guarded || !before_inventory) {
            self.review_changed = false;
            self.rejection = None;
            if let Some(approval) = &completion.approval {
                self.published_copies = Some(approval.published_copies.clone());
            }
            completion.report.with_report(|report| {
                for item in report.items() {
                    if self.saved_copies.len() >= crate::MAX_COLLECTED_ITEMS {
                        break;
                    }
                    if item.outcome() == crate::catalog::Outcome::CopySaved
                        && item.reveal_path().is_some()
                    {
                        self.saved_copies.insert(item.source.clone(), item.clone());
                    }
                }
            });
            self.previous_create = None;
            self.previous_check = None;
        }
        if kind == Kind::Check && matches!(&completion.capture, Capture::Complete(_)) {
            self.previous_check = None;
        }
        if let Some(slot) = self
            .slot_mut(kind)
            .filter(|slot| slot.generation == generation)
        {
            slot.stopped = stopped;
            slot.completion = Some(completion);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continue_ticket_keeps_the_batch_history_across_a_fresh_check() {
        struct Sink;
        impl crate::EventSink for Sink {
            fn emit(&mut self, _: crate::Event<'_>) -> std::io::Result<()> {
                Ok(())
            }
        }

        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("a.eml");
        std::fs::write(
            &source,
            include_bytes!("../../../tests/contract/mime/inputs/01-gmail-attachment.eml"),
        )
        .unwrap();
        let mut batch = Batch::<()>::default();
        batch.replace_inputs(vec![source]);
        let history = crate::published_copies::PublishedCopies::default();
        batch.published_copies = Some(history.clone());
        let (kind, generation, ticket) = batch.begin().unwrap();
        let ticket = ticket.unwrap();
        let (_, new_approval) =
            crate::check_review(&ticket.request, &ticket.control, &mut Sink).unwrap();
        let new_approval = new_approval.unwrap();
        assert!(!new_approval.published_copies.same_batch(&history));
        batch.settle(
            kind,
            generation,
            Completion {
                state: RunState::Completed,
                failure: None,
                report: RunRecordHandle::default(),
                capture: Capture::Unavailable,
                approval: Some(Arc::new(new_approval)),
            },
            false,
        );
        batch.remove();
        let (_, _, ticket) = batch.begin().unwrap();
        assert!(
            ticket
                .unwrap()
                .approval
                .unwrap()
                .published_copies
                .same_batch(&history)
        );
    }

    #[test]
    fn pending_create_after_a_settled_check_is_not_ready() {
        let mut batch = Batch::<()>::default();
        batch.replace_inputs(vec!["/one.eml".into()]);
        let (kind, generation) = batch.start().unwrap();
        batch.settle(
            kind,
            generation,
            Completion {
                state: RunState::Completed,
                failure: None,
                report: RunRecordHandle::default(),
                capture: Capture::Unavailable,
                approval: None,
            },
            false,
        );
        assert_eq!(batch.state(), State::Ready);
        assert!(batch.check.as_ref().unwrap().settled());
        assert_eq!(batch.remove(), None);
        assert!(batch.active.is_none());
        assert_eq!(batch.pending, Some(Kind::Create));
        assert_eq!(batch.state(), State::Checking);
        assert_eq!(batch.start().unwrap().0, Kind::Create);
        assert_eq!(batch.state(), State::Removing);
    }

    #[test]
    fn stale_generation_cannot_settle_or_replace_the_current_worker() {
        let completion = Completion {
            state: RunState::Completed,
            failure: None,
            report: RunRecordHandle::default(),
            capture: Capture::Unavailable,
            approval: None,
        };
        let mut batch = Batch::<()>::default();
        batch.replace_inputs(vec!["/mail.eml".into()]);
        let (kind, generation) = batch.start().unwrap();
        batch.settle(kind, generation + 1, completion.clone(), false);
        assert_eq!(batch.active, Some((kind, generation)));
        assert!(!batch.check.as_ref().unwrap().settled());
        batch.settle(kind, generation, completion.clone(), false);
        assert_eq!(batch.state(), State::Ready);
        batch.changed();
        let (kind, generation) = batch.start().unwrap();
        assert_eq!(batch.reset(), Some(Effect::InterruptCheck));
        batch.settle(kind, generation, completion, false);
        assert_eq!(batch.state(), State::Empty);
        assert!(batch.check.is_none());
        assert!(batch.pending.is_none());
    }

    #[test]
    fn only_a_current_create_completion_releases_the_previous_report() {
        let completion = Completion {
            state: RunState::Completed,
            failure: None,
            report: RunRecordHandle::default(),
            capture: Capture::Unavailable,
            approval: None,
        };
        let mut batch = Batch::<()>::default();
        batch.replace_inputs(vec!["/mail.eml".into()]);
        let (kind, generation) = batch.start().unwrap();
        assert_eq!(kind, Kind::Check);
        batch.settle(kind, generation, completion.clone(), false);

        batch.remove();
        let (kind, generation) = batch.start().unwrap();
        assert_eq!(kind, Kind::Create);
        batch.create.as_mut().unwrap().report = Some(completion.report.clone());
        batch.settle(kind, generation, completion.clone(), true);
        assert_eq!(batch.state(), State::Stopped);

        batch.remove();
        let (kind, generation) = batch.start().unwrap();
        assert_eq!(kind, Kind::Create);
        assert!(batch.previous_create.is_some());
        batch.settle(kind, generation - 1, completion.clone(), false);
        assert!(batch.previous_create.is_some());
        assert_eq!(batch.state(), State::Removing);
        batch.settle(kind, generation, completion, false);
        assert!(batch.previous_create.is_none());
        assert_eq!(batch.state(), State::Done);
    }

    #[test]
    fn changes_collapse_and_create_waits_for_check_settlement() {
        let mut batch = Batch::<()>::default();
        assert_eq!(batch.state(), State::Empty);
        batch.replace_inputs(vec!["/a.eml".into()]);
        batch.replace_inputs(vec!["/a.eml".into(), "/b.eml".into()]);
        batch.replace_inputs(vec!["/a.eml".into(), "/b.eml".into(), "/c.eml".into()]);
        assert_eq!(batch.inputs.len(), 3);
        assert_eq!(batch.pending, Some(Kind::Check));
        assert_eq!(batch.start(), Some((Kind::Check, 1)));
        assert_eq!(batch.state(), State::Checking);
        assert_eq!(batch.remove(), Some(Effect::InterruptCheck));
        assert_eq!(batch.start(), None);
        batch.active = None;
        assert_eq!(batch.start(), Some((Kind::Create, 2)));
        assert_eq!(batch.state(), State::Removing);
        assert_eq!(
            batch.replace_inputs(vec!["/refused.eml".into()]),
            Some(Effect::BusyAdding)
        );
        assert_eq!(batch.inputs.len(), 3);
        batch.active = None;
        batch.create.as_mut().unwrap().launch_error = true;
        assert_eq!(batch.state(), State::Done);
        batch.create.as_mut().unwrap().stopped = true;
        assert_eq!(batch.state(), State::Stopped);
        batch.replace_inputs(vec!["/replacement.eml".into()]);
        assert_eq!(batch.inputs, vec![PathBuf::from("/replacement.eml")]);
        assert!(batch.create.is_none());
        batch.reset();
        assert_eq!(batch.state(), State::Empty);
    }
}
