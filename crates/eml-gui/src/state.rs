//! One batch's pure transitions. Worker ownership lives in the controller.
use crate::worker::{ReportCapture, ReportHandle, WorkerCompletion, WorkerState};
use std::{path::PathBuf, sync::Arc};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Check,
    Create,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Empty,
    Checking,
    Ready,
    Removing,
    Stopped,
    Done,
}
impl From<State> for crate::BatchState {
    fn from(state: State) -> Self {
        match state {
            State::Empty => Self::Empty,
            State::Checking => Self::Checking,
            State::Ready => Self::Ready,
            State::Removing => Self::Removing,
            State::Stopped => Self::Stopped,
            State::Done => Self::Done,
        }
    }
}
pub(super) struct Slot {
    pub generation: u64,
    pub report: Option<ReportHandle>,
    pub completion: Option<WorkerCompletion>,
    pub launch_error: bool,
    pub stopped: bool,
}
impl Slot {
    pub(super) fn settled(&self) -> bool {
        self.completion.is_some() || self.launch_error
    }
    pub(super) fn capture(&self) -> Option<(u64, &Arc<[u8]>)> {
        match &self.completion.as_ref()?.capture {
            ReportCapture::Complete(bytes) => Some((self.generation, bytes)),
            ReportCapture::Failed | ReportCapture::Unavailable => None,
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum ReportSource {
    Current,
    EarlierCheck,
    StoppedCreate,
}
pub(super) struct ExportableReport<'a> {
    pub generation: u64,
    pub bytes: &'a Arc<[u8]>,
    pub source: ReportSource,
}

#[derive(Default)]
pub(super) struct Batch {
    pub inputs: Vec<PathBuf>,
    pub destination: Option<PathBuf>,
    pub check: Option<Slot>,
    pub create: Option<Slot>,
    pub previous_create: Option<Slot>,
    pub previous_check: Option<Slot>,
    continuing: bool,
    pub guarded: bool,
    pub review_changed: bool,
    pub rejection: Option<eml_core::OperationFailure>,
    pub active: Option<(Kind, u64)>,
    pub pending: Option<Kind>,
    pub problems_only: bool,
    pub selected: Option<PathBuf>,
    sequence: u64,
    revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Effect {
    InterruptCheck,
    BusyAdding,
}
impl Batch {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
    pub(super) fn touch(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect(crate::wording::REVISION_EXHAUSTED);
    }
    pub(super) fn filter(&mut self, enabled: bool) {
        if self.problems_only != enabled {
            self.problems_only = enabled;
            self.touch();
        }
    }
    pub(super) fn select(&mut self, path: Option<PathBuf>) {
        if self.selected != path {
            self.selected = path;
            self.touch();
        }
    }
    pub(super) fn state(&self) -> State {
        if self.inputs.is_empty() {
            State::Empty
        } else if matches!(self.active, Some((Kind::Create, _))) {
            State::Removing
        } else if self
            .create
            .as_ref()
            .and_then(|s| s.completion.as_ref())
            .and_then(|c| c.failure.as_ref())
            .is_some_and(eml_core::OperationFailure::is_save_folder_unavailable)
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
    pub(super) fn approval(&self) -> Option<std::sync::Arc<eml_core::ReviewedPlan>> {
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

    fn retained_stopped_report(&self) -> Option<(u64, &Arc<[u8]>)> {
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

    pub(super) fn exportable_report(&self) -> Option<ExportableReport<'_>> {
        let ((generation, bytes), source) = if let Some(stopped) = self.retained_stopped_report() {
            (stopped, ReportSource::StoppedCreate)
        } else if let Some(create) = &self.create {
            (create.capture()?, ReportSource::Current)
        } else if let Some(check) = self.check.as_ref().and_then(Slot::capture) {
            (check, ReportSource::Current)
        } else {
            (
                self.previous_check.as_ref()?.capture()?,
                ReportSource::EarlierCheck,
            )
        };
        Some(ExportableReport {
            generation,
            bytes,
            source,
        })
    }

    pub(super) fn displayed_check(&self) -> Option<&Slot> {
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

    pub(super) fn displayed_run(&self) -> Option<&Slot> {
        self.create.as_ref().or_else(|| self.displayed_check())
    }

    pub(super) fn copy_availability(&self) -> eml_core::CopyAvailability {
        use eml_core::{CopyAvailability, CopyPreview};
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
    pub(super) fn with_copy_observations<T>(
        &self,
        observe: impl FnOnce(Option<&eml_core::RunStart>, Option<&eml_core::OperationFailure>) -> T,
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
                            .and_then(eml_core::RunOutcome::save_folder_loss)
                    }),
                )
            }),
            None => observe(None, failure),
        }
    }
    pub(super) fn slot_mut(&mut self, kind: Kind) -> Option<&mut Slot> {
        match kind {
            Kind::Check => self.check.as_mut(),
            Kind::Create => self.create.as_mut(),
        }
    }
    /// Install the complete selection after native request admission.
    pub(super) fn replace_inputs(&mut self, paths: Vec<PathBuf>) -> Option<Effect> {
        if self.state() == State::Removing {
            return Some(Effect::BusyAdding);
        }
        if matches!(self.state(), State::Done | State::Stopped) {
            self.reset();
        }
        self.inputs = paths;
        self.changed()
    }
    pub(super) fn changed(&mut self) -> Option<Effect> {
        self.previous_create = None;
        self.previous_check = None;
        self.recheck()
    }
    pub(super) fn change_destination(&mut self, destination: Option<PathBuf>) -> Option<Effect> {
        self.destination = destination;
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
        self.problems_only = false;
        self.selected = None;
        self.pending = (!self.inputs.is_empty()).then_some(Kind::Check);
        self.active
            .filter(|(kind, _)| *kind == Kind::Check)
            .map(|_| Effect::InterruptCheck)
    }
    pub(super) fn reset(&mut self) -> Option<Effect> {
        self.inputs.clear();
        self.changed()
    }
    pub(super) fn remove(&mut self) -> Option<Effect> {
        self.touch();
        self.pending = Some(Kind::Create);
        self.active
            .filter(|(kind, _)| *kind == Kind::Check)
            .map(|_| Effect::InterruptCheck)
    }
    pub(super) fn start(&mut self) -> Option<(Kind, u64)> {
        if self.active.is_some() {
            return None;
        }
        let kind = self.pending.take()?;
        self.touch();
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect(crate::wording::GENERATION_EXHAUSTED);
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
                self.continuing = self.create.as_ref().is_some_and(|slot| slot.stopped);
                if self.create.is_some() {
                    self.previous_create = self.create.take();
                }
                self.review_changed = false;
                self.rejection = None;
                self.create = slot;
            }
        }
        self.active = Some((kind, generation));
        self.active
    }
    pub(super) fn settle(
        &mut self,
        kind: Kind,
        generation: u64,
        completion: WorkerCompletion,
        stopped: bool,
    ) {
        if self.active != Some((kind, generation)) {
            return;
        }
        self.touch();
        self.active = None;
        let before_inventory = completion
            .report
            .with_report(|report| report.start().is_none());
        if kind == Kind::Create && self.guarded {
            if completion.state == WorkerState::ReviewInterrupted {
                self.create = if self.continuing {
                    self.previous_create.take()
                } else {
                    None
                };
                return;
            }
            if completion.state == WorkerState::ReviewRequired
                || (before_inventory
                    && completion
                        .failure
                        .as_ref()
                        .is_some_and(|failure| failure.is_save_folder_unavailable()))
            {
                self.create = None;
                self.review_changed = true;
                self.rejection = completion.failure;
                self.problems_only = false;
                self.pending = Some(Kind::Check);
                return;
            }
        }
        if kind == Kind::Create && (!self.guarded || !before_inventory) {
            self.previous_create = None;
            self.previous_check = None;
        }
        if kind == Kind::Check && matches!(&completion.capture, ReportCapture::Complete(_)) {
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
    fn pending_create_after_a_settled_check_is_not_ready() {
        let mut batch = Batch::default();
        batch.replace_inputs(vec!["/one.eml".into()]);
        let (kind, generation) = batch.start().unwrap();
        batch.settle(
            kind,
            generation,
            WorkerCompletion {
                state: crate::worker::WorkerState::Completed,
                failure: None,
                report: ReportHandle::default(),
                capture: crate::worker::ReportCapture::Unavailable,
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
        let completion = WorkerCompletion {
            state: crate::worker::WorkerState::Completed,
            failure: None,
            report: ReportHandle::default(),
            capture: crate::worker::ReportCapture::Unavailable,
            approval: None,
        };
        let mut batch = Batch::default();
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
        let completion = WorkerCompletion {
            state: crate::worker::WorkerState::Completed,
            failure: None,
            report: ReportHandle::default(),
            capture: crate::worker::ReportCapture::Unavailable,
            approval: None,
        };
        let mut batch = Batch::default();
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
        let mut batch = Batch::default();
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

    #[test]
    fn progress_uses_only_advancing_samples_after_both_thresholds() {
        let mut too_few = ProgressEstimate::start(1_000);
        too_few.observe(4_000, 9);
        assert_eq!(too_few.remaining(4_000, Some(170)), None);
        let mut estimate = ProgressEstimate::start(1_000);
        assert_eq!(estimate.remaining(4_000, Some(170)), None);
        estimate.observe(2_000, 10);
        assert_eq!(estimate.remaining(3_999, Some(170)), None);
        assert_eq!(estimate.remaining(4_000, None), None);
        assert_eq!(estimate.remaining(4_000, Some(170)), Some(16));
        estimate.observe(2_000, 30);
        estimate.observe(1_999, 30);
        estimate.observe(3_000, 10);
        estimate.observe(3_500, 9);
        assert_eq!(estimate.remaining(4_000, Some(170)), Some(16));
        estimate.observe(4_000, 50);
        // Ten items per second followed by twenty blends to twelve.
        assert_eq!(estimate.remaining(4_000, Some(170)), Some(10));
        assert_eq!(estimate.remaining(4_000, Some(51)), Some(1));
        assert_eq!(estimate.remaining(4_000, Some(49)), Some(0));
    }
}

#[derive(Default)]
pub(super) struct ProgressEstimate {
    started: u64,
    sampled: u64,
    completed: u32,
    rate: Option<f64>,
}
impl ProgressEstimate {
    pub(super) fn start(now: u64) -> Self {
        Self {
            started: now,
            sampled: now,
            ..Default::default()
        }
    }
    pub(super) fn observe(&mut self, now: u64, completed: u32) {
        if completed > self.completed && now > self.sampled {
            let rate = f64::from(completed - self.completed) * 1000.0 / (now - self.sampled) as f64;
            self.rate = Some(
                self.rate
                    .map_or(rate, |previous| previous * 0.8 + rate * 0.2),
            );
            self.sampled = now;
            self.completed = completed;
        }
    }
    pub(super) fn remaining(&self, now: u64, total: Option<u32>) -> Option<u64> {
        let total = total?;
        if self.completed < 10 || now.saturating_sub(self.started) < 3000 {
            return None;
        }
        self.rate
            .map(|rate| (f64::from(total.saturating_sub(self.completed)) / rate).ceil() as u64)
    }
}
