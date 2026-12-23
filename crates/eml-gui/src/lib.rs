//! One-batch desktop renderer of in-process core events.
#![deny(unsafe_code)]
mod actions;
#[cfg(feature = "native")]
mod desktop;
#[cfg(feature = "native")]
pub use desktop::{run_desktop, run_desktop_with_runner};
mod callbacks;
pub mod ingress;
#[cfg(feature = "native")]
mod native_dialogs;
pub mod platform;
pub mod preferences;
mod present;
mod report_export;
mod state;
mod text_commands;
mod wording;
mod worker;
use eml_core::RunMode;
use eml_core::batch::{Command, PrimaryAction, RunTicket};
use eml_core::{OutputLocation, RequestPathError, RunRequest};
use present::RowPresentation;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use state::{Batch, Effect, Kind, Presentation, State};
use std::{
    cell::{Cell, RefCell},
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread::JoinHandle,
};
pub use worker::RunSink;
use worker::{Runner, WorkerRun, WorkerState};
#[expect(
    missing_docs,
    unreachable_pub,
    reason = "Slint generates public UI bindings"
)]
mod ui {
    slint::include_modules!();
}
pub use ui::*;
pub use wording::HOME_UNAVAILABLE;
struct Active {
    kind: Kind,
    generation: u64,
    worker: WorkerRun,
    stop_at: Option<u64>,
    estimate: state::ProgressEstimate,
}
struct SavedReport {
    path: PathBuf,
    generation: u64,
}
struct ExportJob {
    generation: u64,
    decision: Option<Rc<()>>,
    path: PathBuf,
    task: JoinHandle<io::Result<()>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenTarget {
    Main,
    #[cfg(any(feature = "native", test))]
    About,
    #[cfg(any(feature = "native", test))]
    Licenses,
}
struct OpenJob {
    target: OpenTarget,
    generation: u64,
    failure: &'static str,
    task: JoinHandle<Result<(), String>>,
}
struct Runtime {
    batch: Batch,
    presentation: Presentation,
    active: Option<Active>,
    retired_check: Option<WorkerRun>,
    force_exit: bool,
    preferences: preferences::Preferences,
    export: Option<ExportJob>,
    quit: bool,
    quitting: bool,
    quit_at: Option<u64>,
    should_exit: bool,
}
impl Runtime {
    fn projection_revision(&self) -> (u64, u64) {
        (self.batch.revision(), self.presentation.revision())
    }

    fn has_active_work(&self) -> bool {
        self.active.is_some() || self.export.is_some()
    }
}
/// Immutable bytes and unique ownership token for a native Save Report panel.
#[derive(Clone)]
pub struct ReportExport {
    epoch: u64,
    generation: u64,
    jsonl: Arc<[u8]>,
    token: Rc<()>,
    decision: Option<Rc<()>>,
}
enum BatchIntent {
    Reset,
    Ingress(Vec<PathBuf>),
}
struct PendingBatch {
    intent: BatchIntent,
    generation: u64,
    token: Rc<()>,
}
enum Notice {
    Feedback(String),
    ReportSaved,
}
impl Notice {
    fn text(&self) -> &str {
        match self {
            Self::Feedback(text) => text,
            Self::ReportSaved => eml_core::catalog::REPORT_SAVED,
        }
    }
}

/// The single owner of batch transitions, core runs and UI actions.
pub struct DesktopController {
    ui: MainWindow,
    about: AboutWindow,
    licenses: LicenseWindow,
    runtime: RefCell<Runtime>,
    runner: Option<Arc<Runner>>,
    home: PathBuf,
    rows: RefCell<Vec<present::Row>>,
    model: Rc<VecModel<EmailRow>>,
    row_locations: RefCell<std::collections::HashMap<PathBuf, (usize, Option<usize>)>>,
    problem_rows: Cell<usize>,
    row_keys: RefCell<std::collections::HashMap<String, usize>>,
    #[cfg(test)]
    row_projections: Cell<usize>,
    active_projection: Cell<Option<present::ActiveProjection>>,
    pending_save: RefCell<Option<ReportExport>>,
    pending_batch: RefCell<Option<PendingBatch>>,
    drops: RefCell<ingress::DropBatch>,
    notice: RefCell<Option<Notice>>,
    saved_report: RefCell<Option<SavedReport>>,
    open_jobs: RefCell<Vec<OpenJob>>,
    open_feedback_generation: Cell<u64>,
    panel_epoch: Cell<u64>,
    presentation_dirty: Cell<bool>,
    rendered_revision: Cell<(u64, u64)>,
}
fn now_ms() -> u64 {
    i_slint_core::animations::current_tick().as_millis()
}
impl DesktopController {
    /// Construct the production view and controller without starting work.
    pub fn new(
        runner: impl Fn(
            &RunRequest,
            &eml_core::RunControl,
            &mut RunSink,
        ) -> Result<eml_core::RunOutcome, eml_core::InvalidRequest>
        + Send
        + Sync
        + 'static,
        home: PathBuf,
        preferences: preferences::Preferences,
    ) -> Result<Rc<Self>, slint::PlatformError> {
        Self::with_runner(Some(Arc::new(runner)), home, preferences)
    }

    /// Construct the desktop controller with core-owned approval.
    pub fn new_reviewed(
        home: PathBuf,
        preferences: preferences::Preferences,
    ) -> Result<Rc<Self>, slint::PlatformError> {
        Self::with_runner(None, home, preferences)
    }

    fn with_runner(
        runner: Option<Arc<Runner>>,
        home: PathBuf,
        preferences: preferences::Preferences,
    ) -> Result<Rc<Self>, slint::PlatformError> {
        let ui = MainWindow::new()?;
        let about = AboutWindow::new()?;
        let licenses = LicenseWindow::new()?;
        ui.set_product_name(eml_core::product::DISPLAY_NAME.into());
        ui.set_words(wording::controls());
        about.set_words(wording::controls());
        licenses.set_words(wording::controls());
        licenses.set_notice(wording::controls().license_notice);
        about.set_product_name(eml_core::product::DISPLAY_NAME.into());
        about.set_version(eml_core::product::ABOUT_VERSION.as_str().into());
        about.set_copyright(wording::copyright().into());
        licenses.set_licenses(
            format!(
                "{}\n{}",
                include_str!("../../../PROJECT-NOTICE.md"),
                include_str!("../../../LICENSE")
            )
            .into(),
        );
        let destination = preferences.destination().map(Path::to_owned);
        let mut batch = Batch::default();
        batch.destination = destination;
        batch.guarded = runner.is_none();
        let c = Rc::new(Self {
            ui,
            about,
            licenses,
            runner,
            home,
            model: Rc::new(VecModel::default()),
            runtime: RefCell::new(Runtime {
                batch,
                presentation: Presentation::default(),
                active: None,
                retired_check: None,
                force_exit: false,
                preferences,
                export: None,
                quit: false,
                quitting: false,
                quit_at: None,
                should_exit: false,
            }),
            rows: RefCell::default(),
            pending_save: RefCell::default(),
            pending_batch: RefCell::default(),
            drops: RefCell::default(),
            notice: RefCell::default(),
            saved_report: RefCell::default(),
            open_jobs: RefCell::default(),
            open_feedback_generation: Cell::new(0),
            panel_epoch: Cell::new(0),
            presentation_dirty: Cell::new(true),
            row_locations: RefCell::default(),
            problem_rows: Cell::new(0),
            row_keys: RefCell::default(),
            #[cfg(test)]
            row_projections: Cell::new(0),
            active_projection: Cell::new(None),
            rendered_revision: Cell::new((0, 0)),
        });
        c.ui.set_rows(c.model.clone().into());
        c.bind();
        c.refresh();
        Ok(c)
    }
    /// Main desktop window.
    pub fn window(&self) -> MainWindow {
        self.ui.clone_strong()
    }
    /// Application About window.
    pub fn about_window(&self) -> AboutWindow {
        self.about.clone_strong()
    }
    /// Bundled license viewer.
    pub fn license_window(&self) -> LicenseWindow {
        self.licenses.clone_strong()
    }
    /// Admit native paths through the same boundary used by dialogs and documents.
    pub fn stage(&self, paths: Vec<PathBuf>) -> Result<(), RequestPathError> {
        if paths.is_empty() {
            self.message(wording::NOTHING_ADDED);
            self.refresh();
            return Ok(());
        }
        if !self.inputs_enabled() {
            self.message(wording::BUSY_ADDING);
            return Ok(());
        }
        let mut runtime = self.runtime.borrow_mut();
        let effect = runtime.batch.command(Command::Add(paths))?;
        runtime.presentation.reset();
        drop(runtime);
        self.changed(None);
        self.effect(effect);
        self.start_pending();
        self.refresh();
        Ok(())
    }
    fn changed(&self, retained_report: Option<u64>) {
        self.invalidate_open_feedback();
        self.notice.borrow_mut().take();
        self.saved_report
            .borrow_mut()
            .take_if(|saved| Some(saved.generation) != retained_report);
    }
    fn effect(&self, effect: Option<Effect>) {
        match effect {
            Some(Effect::InterruptCheck) => {
                let mut r = self.runtime.borrow_mut();
                if let Some(mut old) = r.active.take() {
                    debug_assert!(old.kind == Kind::Check && r.retired_check.is_none());
                    old.worker.stop();
                    r.retired_check = Some(old.worker);
                    r.batch.detach_check();
                }
            }
            Some(Effect::BusyAdding) => self.message(wording::BUSY_ADDING),
            None => {}
        }
    }
    /// Change the save location and schedule a fresh read-only preview.
    pub fn set_destination(&self, destination: Option<PathBuf>) {
        if !self.can_destination() {
            return;
        }
        let mut runtime = self.runtime.borrow_mut();
        let effect = match runtime
            .batch
            .command(Command::SetSaveFolder(destination.clone()))
        {
            Ok(effect) => effect,
            Err(error) => {
                drop(runtime);
                self.message(&error.to_string());
                return;
            }
        };
        let result = runtime.preferences.set_destination(destination);
        runtime.presentation.reset();
        let retained_report = report_export::exportable_generation(&runtime.batch);
        drop(runtime);
        self.changed(retained_report);
        self.effect(effect);
        if let Err(e) = result {
            self.message(&eml_core::catalog::interface_io_error(
                eml_core::catalog::InterfaceIo::SaveSettings,
                &e,
            ));
        }
        self.start_pending();
        self.refresh();
    }
    /// Clear this batch, cancelling a read-only preview if needed.
    pub fn start_over(&self) {
        if !self.can_reset() {
            return;
        }
        self.request_batch_intent(BatchIntent::Reset);
    }

    fn reset_batch(&self) {
        let mut runtime = self.runtime.borrow_mut();
        let effect = runtime.batch.reset();
        runtime.presentation.reset();
        drop(runtime);
        self.changed(None);
        self.effect(effect);
        self.refresh();
    }
    /// Remove attachments, or continue an interrupted create with the same inputs.
    pub fn start_selection(&self) {
        if !self.can_start() {
            return;
        }
        let mut runtime = self.runtime.borrow_mut();
        let command = match runtime.batch.primary_action() {
            PrimaryAction::Inactive => return,
            PrimaryAction::RemoveAttachments => Command::ApproveAndCreate,
            PrimaryAction::Continue => Command::Resume,
            PrimaryAction::CheckAgain => Command::Check,
        };
        let effect = runtime
            .batch
            .command(command)
            .expect(wording::PRIMARY_ACTION_FAILED);
        drop(runtime);
        self.effect(effect);
        self.start_pending();
        self.refresh();
    }
    fn start_pending(&self) {
        self.start_pending_with_ticket(|ticket, capture_bytes| {
            WorkerRun::from_ticket(ticket, self.runner.clone(), capture_bytes)
        });
    }

    #[cfg(test)]
    fn start_pending_with(&self, launch: impl FnOnce(RunRequest) -> io::Result<WorkerRun>) {
        self.start_pending_with_ticket(|ticket, _| launch(ticket.request));
    }

    fn start_pending_with_ticket(
        &self,
        launch: impl FnOnce(RunTicket, usize) -> io::Result<WorkerRun>,
    ) {
        let mut runtime = self.runtime.borrow_mut();
        if runtime.quitting
            || (runtime.batch.pending == Some(Kind::Check) && runtime.retired_check.is_some())
        {
            return;
        }
        let Some((kind, generation, ticket)) = runtime.batch.begin() else {
            return;
        };
        let result = ticket
            .map_err(|error| eml_core::InvalidRequest::Paths(error).into_failure())
            .and_then(|ticket| {
                let capture_bytes =
                    report_export::remaining_report_bytes(&runtime.batch, ticket.report_ordinal);
                launch(ticket, capture_bytes).map_err(eml_core::OperationFailure::delivery)
            });
        match result {
            Ok(worker) => {
                runtime.batch.slot_mut(kind).unwrap().report = Some(worker.report().clone());
                runtime.active = Some(Active {
                    kind,
                    generation,
                    worker,
                    stop_at: None,
                    estimate: state::ProgressEstimate::start(now_ms()),
                });
            }
            Err(error) => {
                if kind == Kind::Create && !runtime.batch.guarded {
                    runtime.batch.previous_create = None;
                }
                let completion = worker::WorkerCompletion::rejected(error);
                let slot = runtime.batch.slot_mut(kind).unwrap();
                slot.launch_error = true;
                slot.report = Some(completion.report.clone());
                slot.completion = Some(completion);
                runtime.batch.active = None;
            }
        }
        platform::set_busy(runtime.has_active_work());
    }
    fn interrupt(&self) {
        let mut runtime = self.runtime.borrow_mut();
        runtime.batch.stop();
        if let Some(active) = &mut runtime.active
            && active.stop_at.is_none()
        {
            active.stop_at = Some(now_ms());
            active.worker.stop();
        }
    }
    /// Cooperative create cancellation, sent once.
    pub fn stop(&self) {
        if self.can_stop() {
            self.interrupt();
            self.refresh();
        }
    }
    /// Drain typed observations and settle workers before dispatching pending work.
    pub fn tick(&self) {
        if platform::take_quit() {
            self.request_quit();
        }
        let opened = platform::take_opened();
        if !opened.is_empty() {
            self.open_documents(opened);
        }
        self.poll_open_jobs();
        {
            let mut runtime = self.runtime.borrow_mut();
            let active = runtime.active.as_mut();
            if let Some(active) = active {
                let processed = active.worker.report().with_report(|r| r.items().len());
                active.estimate.observe(now_ms(), processed as u32);
                if let Some(completion) = active.worker.poll() {
                    let stopped = completion.state == WorkerState::Stopped;
                    let (kind, generation) = (active.kind, active.generation);
                    runtime.batch.settle(kind, generation, completion, stopped);
                    if runtime.batch.review_changed {
                        runtime.presentation.filter(false);
                    }
                    runtime.active = None;
                }
            }
            if let Some(old) = &mut runtime.retired_check
                && old.poll().is_some()
            {
                runtime.retired_check = None;
            }
        }
        // A newly settled capture must be visible before a saved report can
        // approve clearing the batch.
        self.poll_export();
        {
            let mut runtime = self.runtime.borrow_mut();
            if runtime.quitting
                && (runtime.active.is_none() || runtime.force_exit)
                && runtime.export.is_none()
            {
                runtime.should_exit = true;
            }
            platform::set_busy(runtime.has_active_work());
        }
        self.start_pending();
        if self.runtime.borrow().projection_revision() != self.rendered_revision.get()
            || self.presentation_dirty.get()
            || !self.refresh_active()
        {
            self.refresh();
        }
    }
    /// Whether an owned worker, pending worker or report writer remains active.
    pub fn is_busy(&self) -> bool {
        let r = self.runtime.borrow();
        r.has_active_work() || r.batch.pending.is_some()
    }
    /// Apply create confirmation rules; obsolete checks receive cooperative stop.
    pub fn request_quit(&self) -> bool {
        let mut r = self.runtime.borrow_mut();
        if r.quitting {
            return false;
        }
        self.panel_epoch.set(self.panel_epoch.get().wrapping_add(1));
        self.drops.borrow_mut().cancel();
        if r.active.as_ref().is_some_and(|a| a.kind == Kind::Create) || r.export.is_some() {
            r.quit = true;
            drop(r);
            let _ = self.about.hide();
            let _ = self.licenses.hide();
            let _ = self.ui.show();
            self.ui.window().set_minimized(false);
            self.refresh();
            false
        } else {
            r.quitting = true;
            r.batch.pending = None;
            if let Some(mut active) = r.active.take() {
                active.worker.stop();
                debug_assert!(active.kind == Kind::Check && r.retired_check.is_none());
                r.retired_check = Some(active.worker);
                r.batch.active = None;
            }
            r.should_exit = r.export.is_none();
            let ready = r.should_exit;
            drop(r);
            self.refresh();
            ready
        }
    }
    /// Cancel the Quit sheet; late native panels remain invalid.
    pub fn cancel_quit(&self) {
        let mut r = self.runtime.borrow_mut();
        if !r.quitting {
            r.quit = false;
        }
        drop(r);
        self.refresh();
    }
    /// Stop cooperatively and wait for the create and owned exports before quitting.
    pub fn stop_and_quit(&self) {
        {
            let mut r = self.runtime.borrow_mut();
            if !r.quit {
                return;
            }
            r.quitting = true;
            r.quit_at = Some(now_ms());
            r.batch.pending = None;
        }
        self.interrupt();
        self.refresh();
    }
    /// Exit after five seconds without awaiting the create; owned exports still settle.
    pub fn quit_now(&self) {
        if !self.can_quit_now() {
            return;
        }
        let mut r = self.runtime.borrow_mut();
        r.quitting = true;
        r.force_exit = true;
        r.should_exit = r.export.is_none();
        drop(r);
        self.refresh();
    }
    /// Whether the event loop may exit, including an explicitly confirmed Quit Now.
    pub fn should_exit(&self) -> bool {
        self.runtime.borrow().should_exit
    }
    /// Transient user feedback, outside report facts.
    pub fn message(&self, text: &str) {
        self.set_notice(Notice::Feedback(
            eml_core::display::DisplayText::new(text).to_string(),
        ));
    }
    fn set_notice(&self, notice: Notice) {
        self.invalidate_open_feedback();
        self.presentation_dirty.set(true);
        *self.notice.borrow_mut() = Some(notice);
    }
    /// Informational feedback from native adapters.
    pub fn success(&self, text: &str) {
        self.message(text);
    }
    /// Native document events share the drop and panel admission rules.
    pub fn open_documents(&self, paths: Vec<PathBuf>) {
        if let Err(error) = self.admit_ingress(paths) {
            self.message(&wording::request_error(&error));
        }
    }
    fn admit_ingress(&self, paths: Vec<PathBuf>) -> Result<(), RequestPathError> {
        if self.pending_batch.borrow().is_some() {
            self.message(wording::BATCH_DECISION_PENDING);
            return Ok(());
        }
        if paths.is_empty() || !self.inputs_enabled() {
            return self.stage(paths);
        }
        RunRequest::from_absolute(paths.clone(), OutputLocation::BesideSource, RunMode::Check)?;
        self.request_batch_intent(BatchIntent::Ingress(paths));
        Ok(())
    }

    fn request_batch_intent(&self, intent: BatchIntent) {
        if let Some(generation) = self.unsaved_report_generation() {
            *self.pending_batch.borrow_mut() = Some(PendingBatch {
                intent,
                generation,
                token: Rc::new(()),
            });
            self.refresh();
        } else if self.runtime.borrow().export.is_some() {
            self.message(wording::REPORT_SAVE_IN_PROGRESS);
        } else {
            self.apply_batch_intent(intent);
        }
    }

    fn apply_batch_intent(&self, intent: BatchIntent) {
        match intent {
            BatchIntent::Reset => self.reset_batch(),
            BatchIntent::Ingress(paths) => {
                if let Err(error) = self.stage(paths) {
                    self.message(&wording::request_error(&error));
                    self.refresh();
                }
            }
        }
    }

    fn accept_ingress(&self) {
        if self.quit_pending()
            || self.runtime.borrow().export.is_some()
            || self.pending_save.borrow().is_some()
        {
            return;
        }
        let Some(generation) = self.settled_report_generation() else {
            return;
        };
        let approved = {
            let mut slot = self.pending_batch.borrow_mut();
            if let Some(pending) = slot.as_mut()
                && pending.generation != generation
            {
                // Reopen the decision for the newer report without disposing of it.
                pending.generation = generation;
                pending.token = Rc::new(());
                None
            } else {
                slot.take()
            }
        };
        if let Some(pending) = approved {
            self.apply_batch_intent(pending.intent);
        } else {
            self.refresh();
        }
    }

    fn cancel_ingress(&self) {
        if self.runtime.borrow().export.is_none() && self.pending_save.borrow().is_none() {
            self.pending_batch.borrow_mut().take();
            self.refresh();
            self.ui.invoke_focus_batch();
        }
    }
    /// Native drop hover shares admission with all other sources.
    pub fn hover_drop(&self, hovered: bool) {
        self.ui.set_drop_hovered(hovered && self.inputs_enabled());
    }
    /// Batch all paths in a single native window drop.
    pub fn deliver_drop(self: &Rc<Self>, path: PathBuf) {
        if !self.inputs_enabled() {
            self.message(wording::BUSY_ADDING);
            return;
        }
        if self.drops.borrow_mut().push(path) {
            let weak = Rc::downgrade(self);
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Some(c) = weak.upgrade() {
                    let paths = c.drops.borrow_mut().commit();
                    if let Some(paths) = paths
                        && let Err(e) = c.admit_ingress(paths)
                    {
                        c.message(&wording::request_error(&e));
                    }
                    c.hover_drop(false);
                }
            });
        }
    }
    /// Cancel a native hover without changing the current batch.
    pub fn cancel_drop(&self) {
        self.drops.borrow_mut().cancel();
        self.ui.set_drop_hovered(false);
    }
    /// Epoch used to reject native-panel results delivered after a Quit decision.
    pub fn panel_epoch(&self) -> u64 {
        self.panel_epoch.get()
    }
    /// Selected native source, never reconstructed from display text.
    pub fn selected_original(&self) -> Option<PathBuf> {
        self.runtime.borrow().presentation.selected.clone()
    }
    /// Selected copy qualified by a receipt from the current create.
    pub fn selected_copy(&self) -> Option<PathBuf> {
        let selected = self.selected_original()?;
        let index = self.row_locations.borrow().get(&selected)?.0;
        self.rows.borrow().get(index)?.copy.clone()
    }
    /// All distinct verified output roots for the current batch.
    pub fn output_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for row in self.rows.borrow().iter() {
            if let Some(parent) = row.copy.as_deref().and_then(Path::parent)
                && seen.insert(parent.to_owned())
            {
                roots.push(parent.to_owned());
            }
        }
        roots
    }
    /// Full native diagnostics for the selected row.
    pub fn clipboard_text(&self) -> Option<String> {
        let selected = self.selected_original()?;
        let index = self.row_locations.borrow().get(&selected)?.0;
        Some(self.rows.borrow().get(index)?.details())
    }
    fn selected(&self, key: &str) {
        let path = self.row_keys.borrow().get(key).and_then(|&index| {
            let rows = self.rows.borrow();
            let path = &rows[index].key;
            self.row_locations.borrow().get(path)?.1?;
            Some(path.clone())
        });
        if let Some(path) = path {
            let selected = self.runtime.borrow().presentation.selected.as_ref() == Some(&path);
            self.select_row((!selected).then_some(path));
        }
    }

    fn navigate(&self, delta: i32, edge: i32) {
        let count = self.model.row_count() as i32;
        if count == 0 {
            return;
        }
        let current = self
            .runtime
            .borrow()
            .presentation
            .selected
            .as_ref()
            .and_then(|path| self.row_locations.borrow().get(path)?.1)
            .map_or(-1, |index| index as i32);
        let target = match edge.cmp(&0) {
            std::cmp::Ordering::Less => 0,
            std::cmp::Ordering::Greater => count - 1,
            std::cmp::Ordering::Equal => {
                let start = if current >= 0 {
                    current
                } else if delta.is_negative() {
                    count
                } else {
                    -1
                };
                start.saturating_add(delta).clamp(0, count - 1)
            }
        };
        let index = self
            .model
            .row_data(target as usize)
            .and_then(|row| self.row_keys.borrow().get(row.key.as_str()).copied());
        if let Some(index) = index {
            let path = self.rows.borrow()[index].key.clone();
            self.select_row(Some(path));
        }
    }

    fn dismiss_notice(&self) {
        self.notice.borrow_mut().take();
        self.presentation_dirty.set(true);
        self.refresh();
    }

    /// Compact run guidance and full copyable technical details have separate fields.
    pub fn run_diagnostics(&self) -> Option<String> {
        let detail = self.ui.get_view().diagnostics;
        (!self.locked() && !detail.is_empty()).then(|| detail.to_string())
    }

    fn invalidate_open_feedback(&self) {
        self.open_feedback_generation
            .set(self.open_feedback_generation.get().wrapping_add(1));
    }
    fn set_open_feedback(&self, target: OpenTarget, text: &str, detail: &str) {
        let detail = eml_core::display::DisplayText::new(detail).to_string();
        match target {
            OpenTarget::Main => self.message(&eml_core::catalog::open_feedback(text, &detail)),
            #[cfg(any(feature = "native", test))]
            OpenTarget::About => {
                self.about.set_notice(text.into());
                self.about.set_notice_details(detail.into());
            }
            #[cfg(any(feature = "native", test))]
            OpenTarget::Licenses => {
                self.licenses.set_notice(text.into());
                self.licenses.set_notice_details(detail.into());
            }
        }
    }
    #[cfg(any(feature = "native", test))]
    pub(crate) fn open_advisory(
        &self,
        target: OpenTarget,
        failure: &'static str,
        open: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        if self.runtime.borrow().quitting
            || self
                .open_jobs
                .borrow()
                .iter()
                .any(|job| job.target == target)
        {
            return;
        }
        self.set_open_feedback(target, wording::OPENING, "");
        match std::thread::Builder::new()
            .name("native-open".into())
            .spawn(open)
        {
            Ok(task) => self.open_jobs.borrow_mut().push(OpenJob {
                target,
                generation: self.open_feedback_generation.get(),
                failure,
                task,
            }),
            Err(error) => self.set_open_feedback(target, failure, &error.to_string()),
        }
    }
    fn poll_open_jobs(&self) {
        let mut jobs = self.open_jobs.borrow_mut();
        let mut index = 0;
        while index < jobs.len() {
            if !jobs[index].task.is_finished() {
                index += 1;
                continue;
            }
            let job = jobs.remove(index);
            if job.target == OpenTarget::Main
                && job.generation != self.open_feedback_generation.get()
            {
                continue;
            }
            match job.task.join() {
                Ok(Ok(())) => self.set_open_feedback(job.target, eml_core::catalog::OPEN_SENT, ""),
                Ok(Err(error)) => self.set_open_feedback(job.target, job.failure, &error),
                Err(_) => {
                    self.set_open_feedback(job.target, job.failure, eml_core::catalog::OPEN_FAILED)
                }
            }
        }
    }
}
fn row_key(path: &Path) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(path.as_os_str().as_encoded_bytes())
}
fn update_path_model(
    current: ModelRc<PathChoice>,
    paths: &[PathBuf],
    selected_path: Option<&Path>,
    replace: impl FnOnce(ModelRc<PathChoice>),
) {
    let choices: Vec<_> = paths
        .iter()
        .map(|path| PathChoice {
            key: row_key(path).into(),
            label: eml_core::display::DisplayPath::new(path).to_string().into(),
            current: selected_path == Some(path),
        })
        .collect();
    if !current.iter().eq(choices.iter().cloned()) {
        replace(Rc::new(VecModel::from(choices)).into());
    }
}

#[cfg(test)]
mod tests;
