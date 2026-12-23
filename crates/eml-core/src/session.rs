//! One execution boundary for native runs and reviewed plans.
use crate::{
    EventSink, GuardedRun, InvalidRequest, ReviewedPlan, RunControl, RunOutcome, RunRequest,
};

/// The observation or native operation requested for one run.
pub enum SessionRequest<'a> {
    /// Execute a standalone native run in the request's declared mode.
    Run(&'a RunRequest),
    /// Check a selection whose configured save folder may be unavailable.
    Preview(&'a RunRequest),
    /// Check a selection and capture a native approval for actionable work.
    Check(&'a RunRequest),
    /// Execute Create or Continue against the same approved work.
    Reviewed {
        /// Current native selection, configuration and Create mode.
        request: &'a RunRequest,
        /// Approved source and copy evidence from Check or the preceding run.
        approved: &'a ReviewedPlan,
    },
    /// Execute native command-line selections with final-component wildcards.
    #[cfg(windows)]
    CommandPaths(&'a RunRequest),
}

/// Completion of one session, including native authority when applicable.
pub enum SessionResult {
    /// A standalone run's terminal facts.
    Run(RunOutcome),
    /// A completed Check and its approval for the observed actionable cohort.
    Check {
        /// Terminal facts from the Check stream.
        outcome: RunOutcome,
        /// Present when the Check established admissible work.
        approval: Option<ReviewedPlan>,
    },
    /// Result of a reviewed Create or Continue.
    Reviewed(GuardedRun),
}

/// Performs one bounded native workflow through a typed event sink.
pub struct Session;

impl Session {
    /// Execute the exact requested operation and return its terminal facts.
    pub fn execute(
        request: SessionRequest<'_>,
        control: &RunControl,
        sink: &mut impl EventSink,
    ) -> Result<SessionResult, InvalidRequest> {
        match request {
            SessionRequest::Run(request) => {
                crate::run::run(request, control, sink).map(SessionResult::Run)
            }
            SessionRequest::Preview(request) => {
                crate::run::preview(request, control, sink).map(SessionResult::Run)
            }
            SessionRequest::Check(request) => crate::run::check_review(request, control, sink)
                .map(|(outcome, approval)| SessionResult::Check { outcome, approval }),
            SessionRequest::Reviewed { request, approved } => {
                crate::run::run_reviewed(request, approved, control, sink)
                    .map(SessionResult::Reviewed)
            }
            #[cfg(windows)]
            SessionRequest::CommandPaths(request) => {
                crate::run::run_command_paths(request, control, sink).map(SessionResult::Run)
            }
        }
    }
}
