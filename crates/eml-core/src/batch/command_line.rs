//! One-command batch execution with implicit approval of the native plan.
use super::{Batch, BatchEvent, Capture, Completion, Kind, RunState};
use crate::{
    Event, EventSink, InvalidRequest, RunControl, RunMode, RunOutcome, RunRequest, RunResult,
    Session, SessionRequest, SessionResult,
};
use std::io;

struct BatchSink<'a, S> {
    batch: &'a mut Batch,
    kind: Kind,
    generation: u64,
    sink: &'a mut S,
}

impl<S: EventSink> EventSink for BatchSink<'_, S> {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        let observation = match &event {
            Event::Start(start) => BatchEvent::Start((**start).clone()),
            Event::Item(item) => BatchEvent::Item(Box::new(crate::SettledItem::from(*item))),
            Event::Summary(summary) => BatchEvent::Summary(Box::new((**summary).clone())),
        };
        self.batch.observe(self.kind, self.generation, observation);
        self.sink.emit(event)
    }
}

impl Batch {
    /// Execute a one-command batch. Create implicitly approves its own native
    /// plan while retaining the same core outcome and event ordering as Check.
    pub fn execute_command_line(
        request: RunRequest,
        use_native_patterns: bool,
        control: &RunControl,
        sink: &mut impl EventSink,
    ) -> Result<RunOutcome, InvalidRequest> {
        let mode = request.mode;
        let mut batch = Self::from_request(request).map_err(InvalidRequest::Paths)?;
        batch.guarded = false;
        batch.pending = Some(match mode {
            RunMode::Check => Kind::Check,
            RunMode::Create => Kind::Create,
        });
        let (kind, generation, ticket) = batch.begin().expect("new batch has scheduled work");
        let ticket = ticket.map_err(InvalidRequest::Paths)?;
        batch.control = Some(control.clone());
        #[cfg(windows)]
        let session = if use_native_patterns {
            SessionRequest::CommandPaths(&ticket.request)
        } else {
            SessionRequest::Run(&ticket.request)
        };
        #[cfg(not(windows))]
        let session = {
            let _ = use_native_patterns;
            SessionRequest::Run(&ticket.request)
        };
        let result = Session::execute(
            session,
            control,
            &mut BatchSink {
                batch: &mut batch,
                kind,
                generation,
                sink,
            },
        )?;
        let SessionResult::Run(outcome) = result else {
            unreachable!("standalone session returns a run outcome")
        };
        let stopped = outcome.result() == RunResult::Interrupted;
        let report = batch.active_record(kind, generation).unwrap_or_default();
        report.finish(Some(outcome.clone()));
        let state = if stopped {
            RunState::Stopped
        } else if outcome.delivery_failure().is_some() {
            RunState::Incomplete
        } else {
            RunState::Completed
        };
        batch.settle(
            kind,
            generation,
            Completion {
                state,
                failure: None,
                report,
                capture: Capture::Unavailable,
                approval: None,
            },
            stopped,
        );
        Ok(outcome)
    }
}
