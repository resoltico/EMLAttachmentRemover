//! One-list product language; protocol diagnostics remain verbatim in exports.
use crate::state::{Batch, ReportSource, State};
use eml_core::vocabulary::{
    BatchTotals, HeadlineMode, ORIGINALS_UNCHANGED, REMOVALS, format_bytes,
};
pub(super) struct Header {
    pub title: String,
    pub summary: String,
    pub problem: String,
    pub problems: String,
}
pub(super) fn header(
    batch: &Batch,
    totals: &BatchTotals,
    inventory: Option<(u32, bool)>,
    checked: usize,
    failure: Option<&eml_core::OperationFailure>,
    missing: usize,
) -> Header {
    let total = inventory.map(|(total, _complete)| total);
    let problems = totals.problems();
    let pill = problem_filter(problems, batch.problems_only).into();
    let incomplete_create = batch
        .create
        .as_ref()
        .and_then(|slot| slot.completion.as_ref())
        .is_some_and(|completion| {
            matches!(
                completion.state,
                crate::worker::WorkerState::Incomplete
                    | crate::worker::WorkerState::Rejected
                    | crate::worker::WorkerState::Panicked
            )
        });
    let mut problem = None;
    let (title, parts) = match batch.state() {
        State::Empty => (String::new(), vec![]),
        State::Checking => (
            if total.is_none() {
                "Looking for emails…"
            } else {
                "Checking emails…"
            }
            .into(),
            total
                .map(|n| {
                    vec![
                        format!(
                            "{} of {} checked",
                            eml_core::vocabulary::format_count(checked),
                            eml_core::vocabulary::format_count(n as usize)
                        ),
                        "nothing is written yet".into(),
                    ]
                })
                .unwrap_or_default(),
        ),
        State::Ready => {
            let mut h = totals.check_headline(
                inventory
                    .filter(|(n, complete)| *complete || *n > 0)
                    .map(|(n, _)| n as usize),
                failure,
            );
            problem = h.take_problem();
            (h.verdict, h.parts)
        }
        State::Removing => (
            "Removing attachments…".into(),
            vec![ORIGINALS_UNCHANGED.into()],
        ),
        State::Stopped => {
            let mut h = totals.run_headline(HeadlineMode::Stopped, failure);
            problem = h.take_problem();
            (h.verdict, h.parts)
        }
        State::Done => {
            let mut h = totals.run_headline(HeadlineMode::Done { incomplete_create }, failure);
            problem = h.take_problem();
            if missing > 0 {
                h.parts.push(format!(
                    "{} no longer found",
                    eml_core::vocabulary::format_count(missing)
                ));
            }
            (h.verdict, h.parts)
        }
    };
    Header {
        title,
        problem: problem.unwrap_or_default(),
        summary: parts.join(" · "),
        problems: pill,
    }
}

pub(super) fn problem_filter(problems: usize, filtered: bool) -> &'static str {
    if problems == 0 {
        ""
    } else if filtered {
        "Show all emails"
    } else {
        "Show problems only"
    }
}

pub(super) fn estimate(seconds: Option<u64>) -> String {
    match seconds {
        None => "Estimating time…".into(),
        Some(0..=59) => "Less than a minute".into(),
        Some(seconds) => format!(
            "About {} {}",
            eml_core::vocabulary::format_count(seconds.div_ceil(60) as usize),
            if seconds.div_ceil(60) == 1 {
                "minute"
            } else {
                "minutes"
            }
        ),
    }
}

pub(super) fn controls() -> crate::AppWords {
    crate::AppWords {
        new_batch_title: "Save this batch’s report?".into(),
        about_title: format!("About {product}", product = eml_core::product::DISPLAY_NAME).into(),
        version_prefix: "Version ".into(),
        select_all: "Select All".into(),
        application_icon: "Application icon".into(),
        purpose: eml_core::product::PURPOSE.into(),
        project_website: "Project website".into(),
        hide_details: "Hide details".into(),
        details: "Details…".into(),
        processing_details: "Processing details".into(),
        website_details: "Website opening details".into(),
        license_title: "Software and artwork licenses".into(),
        license_notice:
            "Third-party terms and source references are included with the application.".into(),
        license_terms: "Software and artwork license terms".into(),
        notices_details: "Notices opening details".into(),
        third_party: "Third-party licenses…".into(),
        show_report: "Show".into(),
        show_saved_report: "Show Saved Report".into(),
        add_files: "Add Files…".into(),
        add_folder: "Add Folder…".into(),
        start_over: "Start Over".into(),
        empty_title: "Drop emails or folders here".into(),
        empty_body: eml_core::product::PURPOSE.into(),
        email: "Email".into(),
        emails: "Emails".into(),
        details_label: "Email details".into(),
        attachments: REMOVALS.into(),
        size: "Size".into(),
        status: eml_core::vocabulary::fields::STATUS.into(),
        show_copy: "Show Copy".into(),
        show_original: "Show Original".into(),
        copy_details: "Copy Details".into(),
        save_copies: "Save copies".into(),
        next_to: "Next to originals".into(),
        choose_folder: "Choose Folder…".into(),
        destination_hint: format!("as name{} · never overwrites", eml_core::COPY_SUFFIX).into(),
        stop: "Stop".into(),
        stopping: "Stopping…".into(),
        show_output: crate::platform::file_manager_label().into(),
        file: "File".into(),
        edit: "Edit".into(),
        batch: "Batch".into(),
        window: "Window".into(),
        help: "Help".into(),
        save_report: "Save Report…".into(),
        close: "Close Window".into(),
        copy: "Copy".into(),
        problems_only: "Show Problems Only".into(),
        minimize: "Minimize".into(),
        website: "Project Website".into(),
        licenses: "Licenses".into(),
        quit_title: "Stop and quit?".into(),
        quit_body: format!("Copies already saved are kept. {ORIGINALS_UNCHANGED}").into(),
        export_body: "A report is still being saved. The app quits when it finishes.".into(),
        cancel: "Cancel".into(),
        stop_quit: "Stop and Quit".into(),
        quit_now: "Quit Now".into(),
    }
}

pub(super) const BUSY_ADDING: &str = "Wait for this batch to finish before adding more emails.";
pub(super) const NEXT_TO: &str = "Next to originals";
pub(super) const ABSOLUTE_REPORT: &str = "Choose an absolute report path.";
#[cfg(feature = "native")]
pub(super) const LAUNCH_HELP: &str = "\
Usage: EMLAttachmentRemover [PATH …]

Starts the desktop app and opens each PATH.

Options:
  -h, --help     Print this help and exit
  -V, --version  Print the version and exit
";

pub(super) const SETTINGS_UNREADABLE: &str =
    "Saved settings couldn’t be read. Choose a save option to replace them.";
pub(super) const SETTINGS_UNSAVED: &str = "Settings couldn’t be saved. Your choices apply for this session. Choose a save option to try again.";
pub(super) fn footer(state: State) -> String {
    match state {
        State::Stopped => "Continue checks existing copies and saves the remaining copies.".into(),
        State::Done => format!("{ORIGINALS_UNCHANGED} Drop more emails to start a new batch."),
        _ => String::new(),
    }
}
pub(super) fn progress(done: usize, total: u32, remaining: Option<u64>) -> String {
    format!(
        "{} of {} done · {}",
        eml_core::vocabulary::format_count(done),
        eml_core::vocabulary::format_count(total as usize),
        estimate(remaining)
    )
}
pub(super) fn attachment(part: &eml_core::RemovedPart) -> crate::AttachmentView {
    crate::AttachmentView {
        name: attachment_name(part).into(),
        kind: part.content_type.as_str().into(),
        size: format_bytes(part.bytes).into(),
    }
}

pub(super) const NOTHING_ADDED: &str = "Nothing was added.";

pub(super) fn request_error(error: &eml_core::RequestPathError) -> String {
    error.to_string()
}

#[cfg(any(feature = "native", test))]
pub(super) const OPENING: &str = "Opening…";

pub(super) fn attachment_name(part: &eml_core::RemovedPart) -> String {
    eml_core::vocabulary::part_name(part).to_string()
}
pub(super) const WAITING: &str = "Waiting";
pub(super) const WAITING_DETAIL: &str = "Waiting to be copied.";
pub(super) const MISSING: &str = "No longer found";
pub(super) const MISSING_DETAIL: &str = "This file was no longer there when the copies were made.";
pub(super) const START_FAILED: &str = "Couldn’t copy";
pub(super) const LAUNCH_FAILED: &str = "Couldn’t start processing. Try again.";
pub(super) const STARTING: &str = "Starting…";
pub(super) const CHECK_METADATA: &str = "Metadata from: read-only check\n";
pub(super) const CREATE_METADATA: &str = "Metadata from: attachment removal\n";

pub(crate) const INVALID_SAVED_FOLDERS: &str = "Saved folders must use absolute, NUL-free native paths within the path limits; at most three recent destinations are supported.";

pub(crate) const CONFIG_UNAVAILABLE: &str = "Cannot locate the configuration folder";

pub(crate) const SETTINGS_PARENT_MISSING: &str = "Settings file has no parent";

pub(crate) const ABSOLUTE_LAUNCH_DIRECTORY: &str =
    "Launch operands need an absolute working directory";

#[cfg(all(feature = "native", target_os = "macos"))]
pub(crate) const BUNDLE_CONTENTS_MISSING: &str = "Desktop executable has no Contents directory";

pub(crate) fn report_filename(date: impl std::fmt::Display) -> String {
    format!("EML emails {date}.jsonl")
}

pub(crate) const REVISION_EXHAUSTED: &str = "batch revision exhausted";

pub(crate) const GENERATION_EXHAUSTED: &str = "worker generation exhausted";

/// Failure to locate the desktop home folder.
pub const HOME_UNAVAILABLE: &str = "Cannot locate your home folder";

#[cfg(all(feature = "native", target_os = "macos"))]
pub(crate) const QUIT_MAIN_THREAD: &str = "Quit adapter requires the main thread";

#[cfg(all(feature = "native", target_os = "macos"))]
pub(crate) const DELEGATE_MISSING: &str = "Winit application delegate is absent";

#[cfg(all(feature = "native", target_os = "macos"))]
pub(crate) const QUIT_DELEGATE_UNSUPPORTED: &str =
    "Cannot install the Quit adapter on this application delegate";

#[cfg(all(feature = "native", target_os = "macos"))]
pub(crate) const QUIT_INSTALL_FAILED: &str = "Could not install the Quit adapter";

#[cfg(all(feature = "native", target_os = "macos"))]
pub(crate) const DOCUMENT_DELEGATE_UNSUPPORTED: &str =
    "Cannot install document opening on this application delegate";

#[cfg(all(feature = "native", target_os = "macos"))]
pub(crate) const DOCUMENT_INSTALL_FAILED: &str = "Could not install document opening";

pub(crate) const SHOW_FINDER: &str = "Show in Finder";

pub(crate) const SHOW_FILE_MANAGER: &str = "Show in File Manager";

#[cfg(feature = "native")]
pub(super) const EML_FILTER: &str = "EML messages";
#[cfg(feature = "native")]
pub(super) const REPORT_FILTER: &str = "JSON Lines report";

pub(super) fn failure_details(error: &eml_core::OperationFailure) -> String {
    use eml_core::vocabulary::fields;
    let detail = eml_core::display::DisplayText::new(error.detail());
    let native = error
        .native_diagnostic()
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    let mut details = format!(
        "{}: {}\n{}: {}\n{}: {detail}{native}\n",
        fields::CODE,
        error.code(),
        fields::PHASE,
        error.phase(),
        fields::DETAIL
    );
    if let Some(cleanup) = error.cleanup() {
        use std::fmt::Write as _;
        let _ = writeln!(
            details,
            "{}: {}",
            fields::CLEANUP,
            eml_core::vocabulary::cleanup_label(cleanup.state)
        );
        if let Some(code) = cleanup.native_code {
            let _ = writeln!(details, "{}: {code}", fields::NATIVE_CODE);
        }
        if let Some(name) = &cleanup.residual_name {
            let path = eml_core::display::DisplayPath::new(std::path::Path::new(name));
            let _ = writeln!(details, "{}: {path}", fields::RESIDUAL_RESOURCE);
        }
    }
    details
}

/// The project notice owns the copyright statement; the UI only selects it.
pub(super) fn copyright() -> String {
    include_str!("../../../PROJECT-NOTICE.md")
        .lines()
        .find(|line| line.starts_with("Copyright"))
        .expect("Project notice must include the owner copyright")
        .to_owned()
}

#[test]
fn estimate_wording_covers_unknown_subminute_and_rounded_minutes() {
    for (seconds, expected) in [
        (None, "Estimating time…"),
        (Some(59), "Less than a minute"),
        (Some(60), "About 1 minute"),
        (Some(61), "About 2 minutes"),
        (Some(60_000), "About 1,000 minutes"),
    ] {
        assert_eq!(estimate(seconds), expected);
    }
}

#[test]
fn suggested_report_name_keeps_the_supplied_date_and_jsonl_suffix() {
    assert_eq!(report_filename("2026-01-02"), "EML emails 2026-01-02.jsonl");
}

pub(super) const COPYING: &str = "Copying…";
pub(super) const COPYING_SPOKEN: &str = "Copying";
pub(super) const COPYING_DETAIL: &str = "Processing this email.";

pub(super) fn retained_report_notice(source: ReportSource) -> Option<&'static str> {
    match source {
        ReportSource::Current => None,
        ReportSource::EarlierCheck => Some("Save Report exports the previous Check."),
        ReportSource::StoppedCreate => Some("Save Report exports the previous stopped run."),
    }
}

pub(super) fn report_decision(pending: u64, current: Option<u64>) -> (String, &'static str) {
    match current {
        Some(generation) if generation == pending => (
            format!("The current results and report from run {generation} will be cleared."),
            "Discard Report",
        ),
        Some(generation) => (
            format!(
                "A newer report from run {generation} is available. Review it before clearing the batch."
            ),
            "Review New Report",
        ),
        None => ("The report is unavailable.".into(), "Review Report"),
    }
}
pub(super) const BATCH_DECISION_PENDING: &str =
    "Finish the current report decision before adding more emails.";
pub(super) const REPORT_SAVE_IN_PROGRESS: &str =
    "Wait for Save Report to finish before changing the batch.";

pub(super) fn primary(state: State, full_batch: bool) -> &'static str {
    match (state, full_batch) {
        (State::Stopped, true) => "Continue Full Batch",
        (State::Stopped, false) => eml_core::vocabulary::CONTINUE_COPY,
        (_, true) => "Remove from Full Batch",
        (_, false) => eml_core::vocabulary::remove_attachments_label(),
    }
}
