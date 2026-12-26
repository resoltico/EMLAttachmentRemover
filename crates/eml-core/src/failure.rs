//! Authored workflow diagnostics retaining the exact native/validation cause.
use crate::{AdmissionLimit, ErrorCode, ErrorPhase, Refusal};
use std::path::PathBuf;
use std::{io, sync::Arc};

/// Numeric native context for bounded frontend diagnostics; never a semantic code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeDiagnostic {
    /// Raw host OS error number.
    OsCode(i32),
    /// Exact primary NTSTATUS and secondary Win32 translation.
    #[cfg(windows)]
    NtStatus {
        /// Signed completed native status.
        status: i32,
        /// Secondary translation, never the primary status.
        win32: u32,
    },
}
impl std::fmt::Display for NativeDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OsCode(code) => write!(f, "OS error {code}"),
            #[cfg(windows)]
            Self::NtStatus { status, win32 } => {
                write!(f, "NTSTATUS 0x{:08X}; Win32 {win32}", *status as u32)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum FailureContext {
    Operation,
    OnlyExistingCopies(usize),
    SelectionLimit,
    DepthLimit,
    Message(Refusal, Option<String>),
    SaveFolder(PathBuf),
    UnsupportedSaveFolder(PathBuf),
    SaveFolderLink(PathBuf),
    LostSaveFolder(PathBuf),
    LostSourceFolder(PathBuf),
    WorkingFolder(PathBuf),
    Discovery(PathBuf),
    ReviewSource(PathBuf),
    ChangedReviewSources(Arc<[PathBuf]>),
    SharedMirror,
    BlockedMirror(PathBuf, bool),
    ExistingCopy,
    OccupiedCopy(PathBuf),
    #[cfg(windows)]
    WindowsPath(crate::fs::PathRefusal, Option<PathBuf>),
    #[cfg(windows)]
    UnmatchedPattern,
}

/// Typed operation failure, independent of output, publication or cleanup facts.
/// Construction stays private to business operations; frontends only observe it.
#[derive(Clone, Debug)]
pub struct OperationFailure {
    code: ErrorCode,
    phase: ErrorPhase,
    detail: &'static str,
    context: FailureContext,
    cause: Option<Arc<io::Error>>,
    cleanup: Option<Arc<crate::CleanupReceipt>>,
}
impl OperationFailure {
    pub(super) fn no_inputs(existing_copies: usize) -> Self {
        let mut failure = Self::new(
            ErrorCode::NoInputs,
            ErrorPhase::Collection,
            "Discovery found no work items",
        );
        if existing_copies > 0 {
            failure.context = FailureContext::OnlyExistingCopies(existing_copies);
        }
        failure
    }
    pub(super) fn for_occupied_copy(mut self, path: PathBuf) -> Self {
        self.context = FailureContext::OccupiedCopy(path);
        self
    }
    /// Observed spelling of a copy that occupies the requested destination.
    pub fn occupied_copy_path(&self) -> Option<&std::path::Path> {
        match &self.context {
            FailureContext::OccupiedCopy(path) => Some(path),
            _ => None,
        }
    }
    pub(super) fn for_existing_copy(mut self) -> Self {
        self.context = FailureContext::ExistingCopy;
        self
    }
    #[cfg(windows)]
    pub(super) fn unmatched_pattern() -> Self {
        let mut failure = Self::new(
            ErrorCode::ReadFailed,
            ErrorPhase::Admission,
            "No .eml files match the selected wildcard",
        );
        failure.context = FailureContext::UnmatchedPattern;
        failure
    }
    pub(super) fn for_shared_mirror(mut self) -> Self {
        self.context = FailureContext::SharedMirror;
        self
    }
    pub(super) fn for_review_source(mut self, path: PathBuf) -> Self {
        if matches!(self.context, FailureContext::Operation) {
            self.context = FailureContext::ReviewSource(path);
        }
        self
    }
    pub(super) fn for_changed_review_sources(mut self, mut paths: Vec<PathBuf>) -> Self {
        paths.sort_unstable();
        paths.dedup();
        self.context = FailureContext::ChangedReviewSources(paths.into());
        self
    }
    /// Original paths whose source evidence changed after the completed Check.
    pub fn changed_review_sources(&self) -> &[PathBuf] {
        match &self.context {
            FailureContext::ChangedReviewSources(paths) => paths,
            _ => &[],
        }
    }
    /// First source associated with a changed Check result.
    pub fn review_source(&self) -> Option<&std::path::Path> {
        match &self.context {
            FailureContext::ReviewSource(path) => Some(path),
            FailureContext::ChangedReviewSources(paths) => paths.first().map(PathBuf::as_path),
            _ => None,
        }
    }
    pub(super) fn for_blocked_mirror(mut self, path: PathBuf, link: bool) -> Self {
        self.context = FailureContext::BlockedMirror(path, link);
        self
    }
    pub(super) fn at_discovery(mut self, path: PathBuf) -> Self {
        self.context = FailureContext::Discovery(path);
        self
    }
    /// Native selection or entry whose unresolved topology stopped discovery.
    pub fn discovery_path(&self) -> Option<&std::path::Path> {
        match &self.context {
            FailureContext::Discovery(path) => Some(path),
            _ => None,
        }
    }
    #[cfg(windows)]
    pub(super) fn windows_path(reason: crate::fs::PathRefusal) -> Self {
        let mut failure = Self::new(
            ErrorCode::ReadFailed,
            ErrorPhase::Admission,
            match reason {
                crate::fs::PathRefusal::DeviceName => {
                    "Reserved Windows device name; rename the file or select its containing folder"
                }
                crate::fs::PathRefusal::Namespace => "Unsupported Windows path expression",
            },
        );
        failure.context = FailureContext::WindowsPath(reason, None);
        failure
    }
    #[cfg(windows)]
    pub(super) fn windows_save_folder(reason: crate::fs::PathRefusal, path: PathBuf) -> Self {
        let mut failure = Self::windows_path(reason);
        failure.context = FailureContext::WindowsPath(reason, Some(path));
        failure
    }
    /// A frontend event/report adapter failed. This grants no publication facts
    /// and cannot erase receipts already observed before delivery ended.
    pub fn delivery(error: impl Into<Arc<io::Error>>) -> Self {
        let mut failure = Self::new(
            ErrorCode::OutputFailed,
            ErrorPhase::Delivery,
            crate::catalog::DELIVERY_DETAIL,
        );
        failure.cause = Some(error.into());
        failure
    }
    /// Cleanup observed by the operation that produced this failure.
    pub fn cleanup(&self) -> Option<&crate::CleanupReceipt> {
        self.cleanup.as_deref()
    }
    pub(super) fn with_cleanup(mut self, cleanup: crate::CleanupReceipt) -> Self {
        self.cleanup = Some(Arc::new(cleanup));
        self
    }
    pub(super) fn without_cleanup(mut self) -> Self {
        self.cleanup = None;
        self
    }
    /// Plain core-owned guidance, preserving the facts responsible for failure.
    pub fn explanation(&self) -> String {
        crate::catalog::operation_explanation(self, &self.context)
    }
    /// Plain core-owned guidance during a read-only Check.
    pub fn check_explanation(&self) -> String {
        crate::catalog::operation_check_explanation(self, &self.context)
    }
    /// Short human label selected from the same typed context as the explanation.
    pub fn label(&self) -> &'static str {
        crate::catalog::operation_label(self.code, self.phase, &self.context)
    }
    /// Whether an explicit work-item count (rather than a path/depth bound) was exceeded.
    pub fn is_selection_limit(&self) -> bool {
        matches!(self.context, FailureContext::SelectionLimit)
    }
    /// MIME preparation bound that prevented a copy, if any.
    pub fn mime_limit(&self) -> Option<AdmissionLimit> {
        match self.context {
            FailureContext::Message(Refusal::LimitExceeded(limit), _) => Some(limit),
            _ => None,
        }
    }
    /// Refusal for discovery of another item beyond the collection cap.
    pub fn item_limit() -> Self {
        let mut error = Self::new(
            ErrorCode::InputLimitExceeded,
            ErrorPhase::Collection,
            "Collected work exceeds the item bound",
        );
        error.context = FailureContext::SelectionLimit;
        error
    }
    pub(super) fn mark_depth_limit(&mut self) {
        self.context = FailureContext::DepthLimit;
    }
    pub(super) fn for_message(mut self, refusal: Refusal) -> Self {
        self.context = FailureContext::Message(refusal, None);
        self
    }
    pub(super) fn in_mime_section(mut self, section: Option<String>) -> Self {
        if let FailureContext::Message(_, message_section) = &mut self.context {
            *message_section = section;
        }
        self
    }
    pub(super) fn for_save_folder(mut self, path: PathBuf) -> Self {
        self.context = FailureContext::SaveFolder(path);
        self
    }
    pub(super) fn unsupported_save_folder(path: PathBuf) -> Self {
        let mut failure = Self::new(
            ErrorCode::DestinationUnsupported,
            ErrorPhase::Admission,
            "Save folder filesystem lacks no-replace renames",
        );
        failure.context = FailureContext::UnsupportedSaveFolder(path);
        failure
    }
    /// Directory whose observed capabilities preclude publishing new copies.
    pub fn unsupported_save_folder_path(&self) -> Option<&std::path::Path> {
        match &self.context {
            FailureContext::UnsupportedSaveFolder(path) => Some(path),
            _ => None,
        }
    }
    pub(super) fn for_output_binding(mut self, path: PathBuf, link: bool) -> Self {
        self.context = if link {
            FailureContext::SaveFolderLink(path)
        } else {
            FailureContext::SaveFolder(path)
        };
        self
    }
    pub(super) fn for_working_folder(mut self, path: PathBuf) -> Self {
        self.context = FailureContext::WorkingFolder(path);
        self
    }
    pub(super) fn for_lost_save_folder(mut self, path: PathBuf) -> Self {
        self.context = FailureContext::LostSaveFolder(path);
        self
    }
    pub(super) fn for_lost_source_folder(mut self, path: PathBuf) -> Self {
        self.context = FailureContext::LostSourceFolder(path);
        self
    }
    pub(super) fn is_lost_save_folder(&self) -> bool {
        matches!(self.context, FailureContext::LostSaveFolder(_))
    }
    pub(super) fn is_lost_source_folder(&self) -> bool {
        matches!(self.context, FailureContext::LostSourceFolder(_))
    }
    pub(super) fn review_rejection_explanation(&self) -> String {
        let folder = match &self.context {
            FailureContext::LostSaveFolder(path) => Some(path.as_path()),
            FailureContext::SaveFolder(path) | FailureContext::SaveFolderLink(path)
                if self.is_save_folder_unavailable() =>
            {
                Some(path.as_path())
            }
            _ => None,
        };
        folder.map_or_else(
            || self.explanation(),
            crate::catalog::review_save_folder_unavailable,
        )
    }
    /// Whether a configured save folder could not be opened or rebound.
    pub fn is_save_folder_unavailable(&self) -> bool {
        self.is_lost_save_folder()
            || (self.code == ErrorCode::BindFailed
                && matches!(
                    self.context,
                    FailureContext::SaveFolder(_) | FailureContext::SaveFolderLink(_)
                ))
    }
    /// A refusal verdict, rather than a misleading partial inventory count.
    pub fn refusal_headline(&self) -> Option<String> {
        (self.code == ErrorCode::InputLimitExceeded)
            .then(|| crate::catalog::limit_headline(&self.context))
    }
    /// Core diagnostic fields for pre-stream refusals; native errors remain numeric.
    pub fn diagnostic(&self) -> String {
        let native = self
            .native_diagnostic()
            .map_or_else(String::new, |n| format!(" ({n})"));
        format!(
            "{}\n[{}: {} · {}: {} · {}: {}{native}]",
            self.explanation(),
            crate::catalog::fields::CODE,
            self.code,
            crate::catalog::fields::PHASE,
            self.phase,
            crate::catalog::fields::DETAIL,
            self.detail
        )
    }
    /// Exact numeric cause without unbounded/localized io::Error text or payload.
    pub fn native_diagnostic(&self) -> Option<NativeDiagnostic> {
        let error = self.native_error()?;
        #[cfg(windows)]
        if let Some((status, win32)) = crate::fs::rename_status(error) {
            return Some(NativeDiagnostic::NtStatus { status, win32 });
        }
        error.raw_os_error().map(NativeDiagnostic::OsCode)
    }
    pub(super) fn with_context(
        mut self,
        code: ErrorCode,
        phase: ErrorPhase,
        detail: &'static str,
    ) -> Self {
        check_phase(code, phase);
        self.code = code;
        self.phase = phase;
        self.detail = checked_detail(detail);
        self
    }
    /// Stable semantic code, never inferred from native error prose.
    pub fn code(&self) -> ErrorCode {
        self.code
    }
    /// Operation that actually failed.
    pub fn phase(&self) -> ErrorPhase {
        self.phase
    }
    /// Authored context without payload or a lossy path authority.
    pub fn detail(&self) -> &'static str {
        self.detail
    }
    /// Exact native/validation error, including structured native status payloads.
    pub fn native_error(&self) -> Option<&io::Error> {
        self.cause.as_deref()
    }
    pub(super) fn new(code: ErrorCode, phase: ErrorPhase, detail: &'static str) -> Self {
        check_phase(code, phase);
        Self {
            code,
            phase,
            detail: checked_detail(detail),
            context: FailureContext::Operation,
            cause: None,
            cleanup: None,
        }
    }
    pub(super) fn io(
        code: ErrorCode,
        phase: ErrorPhase,
        detail: &'static str,
        error: io::Error,
    ) -> Self {
        let mut failure = Self::new(code, phase, detail);
        failure.cause = Some(Arc::new(error));
        failure
    }
}
impl std::fmt::Display for OperationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.detail)?;
        if let Some(error) = &self.cause {
            write!(f, ": {error}")?;
        }
        Ok(())
    }
}
impl std::error::Error for OperationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_deref().map(|error| error as _)
    }
}

fn check_phase(code: ErrorCode, phase: ErrorPhase) {
    assert!(
        code.allows_phase(phase),
        "Invalid operation diagnostic {code}/{phase}"
    );
}

fn checked_detail(detail: &'static str) -> &'static str {
    debug_assert!(
        !detail.trim_end().ends_with('.'),
        "Operation detail ends with a period"
    );
    detail
}

#[cfg(test)]
#[test]
#[should_panic(expected = "Operation detail ends with a period")]
fn a_punctuated_detail_is_rejected_at_construction() {
    OperationFailure::new(
        ErrorCode::BindFailed,
        ErrorPhase::Existing,
        "Unbound folder.",
    );
}

#[test]
fn destination_phases_avoid_source_read_wording() {
    for &phase in ErrorPhase::ALL {
        if !matches!(
            phase,
            ErrorPhase::Existing
                | ErrorPhase::Stage
                | ErrorPhase::Write
                | ErrorPhase::Sync
                | ErrorPhase::Address
                | ErrorPhase::Cleanup
        ) {
            continue;
        }
        for &code in ErrorCode::ALL {
            if code.allows_phase(phase) {
                let error = OperationFailure::new(code, phase, "Destination operation failed");
                assert_ne!(error.label(), "Can’t be read", "{code} / {phase}");
                assert!(
                    !error.explanation().contains("file couldn’t be read"),
                    "{code} / {phase}"
                );
            }
        }
    }
}

#[derive(Debug)]
struct ReportCleanupFailure {
    primary: io::Error,
    path: PathBuf,
    cleanup: io::Error,
}
impl std::fmt::Display for ReportCleanupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::catalog::report_cleanup_explanation(
            &self.primary,
            &self.path,
            &self.cleanup,
        ))
    }
}
impl std::error::Error for ReportCleanupFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.primary)
    }
}
/// Preserve primary/cleanup native errors while core owns the diagnostic wording.
pub fn report_cleanup_failure(primary: io::Error, path: PathBuf, cleanup: io::Error) -> io::Error {
    io::Error::new(
        primary.kind(),
        ReportCleanupFailure {
            primary,
            path,
            cleanup,
        },
    )
}
pub(super) fn report_cleanup_details(error: &io::Error) -> Option<String> {
    error
        .get_ref()?
        .downcast_ref::<ReportCleanupFailure>()
        .map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_cleanup_diagnostic_keeps_the_primary_native_cause() {
        let error = report_cleanup_failure(
            io::Error::from_raw_os_error(13),
            PathBuf::from("staging.tmp"),
            io::Error::from_raw_os_error(5),
        );
        let primary = std::error::Error::source(error.get_ref().unwrap())
            .unwrap()
            .downcast_ref::<io::Error>()
            .unwrap();
        assert_eq!(primary.raw_os_error(), Some(13));
        let diagnostic = error.to_string();
        assert!(diagnostic.contains("staging.tmp"));
        assert!(diagnostic.contains("[Cleanup: OS error 5]"));
    }

    #[test]
    fn save_folder_recovery_requires_the_folder_admission_context() {
        for (kind, guidance) in [
            (io::ErrorKind::NotADirectory, "isn’t a folder"),
            (io::ErrorKind::NotFound, "isn’t available"),
        ] {
            let failure = OperationFailure::io(
                ErrorCode::BindFailed,
                ErrorPhase::Admission,
                "Save folder could not be opened",
                kind.into(),
            );
            assert!(!failure.is_save_folder_unavailable());
            let failure = failure.for_save_folder("chosen".into());
            assert!(failure.is_save_folder_unavailable());
            assert!(failure.explanation().contains(guidance));
        }
        let conflict = OperationFailure::new(
            ErrorCode::OutputOverlap,
            ErrorPhase::Admission,
            "Output overlaps an input",
        )
        .for_save_folder("chosen".into());
        assert!(!conflict.is_save_folder_unavailable());
    }

    #[test]
    fn raw_message_size_and_mime_complexity_have_distinct_guidance() {
        use crate::MimeBound;
        for (bound, guidance) in [
            (MimeBound::MessageBytes, "256 MiB"),
            (MimeBound::Parts, "10,000 inspected parts"),
            (MimeBound::Nesting, "64 levels"),
        ] {
            let failure = OperationFailure::new(
                ErrorCode::LimitExceeded,
                ErrorPhase::Prepare,
                "Message exceeds a resource limit",
            )
            .for_message(Refusal::LimitExceeded(AdmissionLimit::Source(bound)));
            assert!(failure.explanation().contains(guidance));
        }
    }

    #[test]
    fn write_explanations_follow_typed_native_causes() {
        #[cfg(unix)]
        let cases = [
            (
                rustix::io::Errno::NOSPC.raw_os_error(),
                "The save folder’s disk is full.",
            ),
            (
                rustix::io::Errno::ROFS.raw_os_error(),
                "The save folder is on a read-only disk.",
            ),
            (
                rustix::io::Errno::ACCESS.raw_os_error(),
                "You don’t have permission to save in this folder.",
            ),
            (
                rustix::io::Errno::DQUOT.raw_os_error(),
                "The save folder’s disk is full.",
            ),
        ];
        #[cfg(windows)]
        let cases = [
            (112, "The save folder’s disk is full."),
            (19, "The save folder is on a read-only disk."),
            (5, "You don’t have permission to save in this folder."),
            (39, "The save folder’s disk is full."),
        ];
        for (code, expected) in cases {
            let failure = OperationFailure::io(
                ErrorCode::WriteFailed,
                ErrorPhase::Write,
                "The copy could not be written",
                io::Error::from_raw_os_error(code),
            );
            assert_eq!(failure.explanation(), expected);
            assert_eq!(
                failure.native_diagnostic(),
                Some(NativeDiagnostic::OsCode(code))
            );
            let staging = OperationFailure::io(
                ErrorCode::BindFailed,
                ErrorPhase::Stage,
                "Destination could not be bound",
                io::Error::from_raw_os_error(code),
            );
            assert_eq!(staging.explanation(), expected);
        }
    }

    #[test]
    fn read_explanations_name_the_native_cause() {
        #[cfg(windows)]
        let cases: &[(&[i32], &str)] = &[
            (&[2, 3], "could not be found"),
            (&[123], "not a valid Windows path"),
            (&[32, 33], "open in another program"),
            (&[5], "denied permission"),
            (&[50], "does not support what the tool needs"),
            (&[53, 67], "server or network path could not be reached"),
            (&[1117], "operation could not be completed"),
        ];
        #[cfg(unix)]
        use rustix::io::Errno;
        #[cfg(unix)]
        let cases: &[(&[i32], &str)] = &[
            (&[Errno::NOENT.raw_os_error()], "could not be found"),
            (
                &[Errno::ACCESS.raw_os_error(), Errno::PERM.raw_os_error()],
                "denied permission",
            ),
            (
                &[Errno::NOTSUP.raw_os_error()],
                "does not support what the tool needs",
            ),
            (
                &[
                    Errno::HOSTUNREACH.raw_os_error(),
                    Errno::NETUNREACH.raw_os_error(),
                ],
                "server or network path could not be reached",
            ),
            (
                &[Errno::IO.raw_os_error()],
                "operation could not be completed",
            ),
        ];
        for &(codes, fragment) in cases {
            for &code in codes {
                let failure = OperationFailure::io(
                    ErrorCode::ReadFailed,
                    ErrorPhase::Read,
                    "Synthetic native read failure",
                    io::Error::from_raw_os_error(code),
                );
                let explanation = failure.explanation();
                assert!(explanation.contains(fragment), "{code}: {explanation}");
                assert_eq!(
                    explanation.contains("permission"),
                    fragment.contains("permission")
                );
                assert_eq!(
                    failure.native_diagnostic(),
                    Some(NativeDiagnostic::OsCode(code))
                );
            }
        }
    }
}

#[test]
#[should_panic(expected = "Invalid operation diagnostic")]
fn diagnostic_construction_refuses_an_incompatible_phase() {
    let _ = OperationFailure::new(
        ErrorCode::AddressChanged,
        ErrorPhase::Admission,
        "An address changed",
    );
}

#[test]
#[should_panic(expected = "Invalid operation diagnostic")]
fn diagnostic_reclassification_refuses_an_incompatible_phase() {
    let _ = OperationFailure::new(
        ErrorCode::BindFailed,
        ErrorPhase::Read,
        "An address could not be opened",
    )
    .with_context(
        ErrorCode::AddressChanged,
        ErrorPhase::Existing,
        "An address changed",
    );
}
