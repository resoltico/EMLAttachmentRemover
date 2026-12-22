//! Exact settled-stream export with stale native-panel token rejection.
use super::*;
impl ReportExport {
    /// Default filename uses the user's local date.
    pub fn suggested_name(&self) -> String {
        crate::wording::report_filename(chrono::Local::now().date_naive())
    }
}
impl DesktopController {
    pub(super) fn settled_report(&self) -> Option<(u64, Arc<[u8]>)> {
        let runtime = self.runtime.borrow();
        let batch = &runtime.batch;
        let capture = |slot: &state::Slot| match &slot.completion.as_ref()?.capture {
            worker::ReportCapture::Complete(bytes) => Some((slot.generation, bytes.clone())),
            worker::ReportCapture::Failed | worker::ReportCapture::Unavailable => None,
        };
        if let Some(create) = &batch.create {
            return capture(create);
        }
        let stopped = batch.previous_create.as_ref().and_then(capture);
        if stopped.is_some() {
            return stopped;
        }
        batch
            .check
            .as_ref()
            .and_then(capture)
            .or_else(|| batch.previous_check.as_ref().and_then(capture))
    }

    pub(super) fn unsaved_report_generation(&self) -> Option<u64> {
        self.settled_report()
            .map(|(generation, _)| generation)
            .filter(|generation| {
                self.saved_report
                    .borrow()
                    .as_ref()
                    .is_none_or(|saved| saved.generation != *generation)
            })
    }

    /// Most recently selected report folder, separate from the copy location.
    pub fn report_directory(&self) -> PathBuf {
        self.runtime
            .borrow()
            .preferences
            .last_report_folder()
            .map_or_else(|| self.home.clone(), Path::to_owned)
    }
    /// Pin exact settled bytes during one native Save panel lifetime.
    pub fn capture_export(&self) -> Option<ReportExport> {
        if !self.can_save_report() {
            return None;
        }
        let (generation, jsonl) = self.settled_report()?;
        let source = ReportExport {
            epoch: self.panel_epoch(),
            generation,
            jsonl,
            token: Rc::new(()),
            decision: self
                .pending_batch
                .borrow()
                .as_ref()
                .filter(|pending| pending.generation == generation)
                .map(|pending| pending.token.clone()),
        };
        *self.pending_save.borrow_mut() = Some(source.clone());
        self.refresh();
        Some(source)
    }
    pub(super) fn owns_export_panel(&self, source: &ReportExport) -> bool {
        self.pending_save
            .borrow()
            .as_ref()
            .is_some_and(|p| Rc::ptr_eq(&p.token, &source.token))
    }
    /// Cancellation cannot invalidate a newer save panel.
    pub fn cancel_export(&self, source: &ReportExport) {
        if self.owns_export_panel(source) {
            self.pending_save.borrow_mut().take();
            self.refresh();
        }
    }
    /// Save to a path already approved by a native panel, including replacement.
    pub fn start_export(&self, path: PathBuf) {
        if let Some(source) = self.capture_export() {
            self.start_captured_export(source, path);
        }
    }
    /// Write only the current native panel's captured report.
    pub fn start_captured_export(&self, source: ReportExport, path: PathBuf) {
        if !self.owns_export_panel(&source) {
            return;
        }
        if self.quit_pending() || source.epoch != self.panel_epoch() {
            self.cancel_export(&source);
            return;
        }
        self.pending_save.borrow_mut().take();
        if !path.is_absolute() {
            self.message(wording::ABSOLUTE_REPORT);
            return;
        }
        let mut r = self.runtime.borrow_mut();
        if r.export.is_some() {
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = r.preferences.set_report_folder(parent.to_owned());
        }
        let target = path.clone();
        let generation = source.generation;
        let decision = source.decision;
        match std::thread::Builder::new()
            .name("report-export".into())
            .spawn(move || export_report(&path, &source.jsonl))
        {
            Ok(task) => {
                r.export = Some(ExportJob {
                    path: target,
                    task,
                    generation,
                    decision,
                })
            }
            Err(error) => self.message(&eml_core::vocabulary::interface_io_error(
                eml_core::vocabulary::InterfaceIo::SaveReport,
                &error,
            )),
        }
        platform::set_busy(r.has_active_work());
        drop(r);
        self.refresh();
    }
    pub(super) fn poll_export(&self) {
        let mut r = self.runtime.borrow_mut();
        let Some(job) = r.export.take_if(|job| job.task.is_finished()) else {
            return;
        };
        drop(r);
        match job.task.join() {
            Ok(Ok(())) => {
                let current = self
                    .settled_report()
                    .is_some_and(|(generation, _)| generation == job.generation);
                *self.saved_report.borrow_mut() = Some(SavedReport {
                    path: job.path,
                    generation: job.generation,
                });
                self.set_notice(Notice::ReportSaved);
                let matches_intent = job.decision.as_ref().is_some_and(|token| {
                    self.pending_batch.borrow().as_ref().is_some_and(|pending| {
                        pending.generation == job.generation && Rc::ptr_eq(token, &pending.token)
                    })
                });
                if current && matches_intent && !self.quit_pending() {
                    self.accept_ingress();
                }
            }
            Ok(Err(error)) => self.message(&eml_core::vocabulary::interface_io_error(
                eml_core::vocabulary::InterfaceIo::SaveReport,
                &error,
            )),
            Err(_) => self.message(eml_core::vocabulary::REPORT_WRITER_STOPPED),
        }
    }
    /// Native path of the most recent successful report save.
    pub fn saved_report_path(&self) -> Option<PathBuf> {
        self.saved_report
            .borrow()
            .as_ref()
            .map(|saved| saved.path.clone())
    }
}

use std::io::Write;
/// Save the exact JSONL from a complete capture.
/// The caller supplies an approved absolute target, including replacement.
/// The final name exposes only complete, file-synchronized bytes. This does not
/// promise that the directory entry survives power loss. A crash can leave an
/// owned private staging file beside the requested destination.
fn export_report(path: &Path, jsonl: &[u8]) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut stage = tempfile::Builder::new()
        .prefix(".emlattachmentremover-report-")
        .suffix(".tmp")
        .tempfile_in(directory)?;
    if let Err(error) = stage
        .as_file_mut()
        .write_all(jsonl)
        .and_then(|()| stage.as_file().sync_all())
    {
        return Err(discard(stage, error));
    }
    stage
        .persist(path)
        .map(|_| ())
        .map_err(|failure| discard(failure.file, failure.error))
}

fn discard(stage: tempfile::NamedTempFile, error: io::Error) -> io::Error {
    let path = stage.path().to_path_buf();
    match stage.close() {
        Ok(()) => error,
        Err(cleanup) => eml_core::report_cleanup_failure(error, path, cleanup),
    }
}

#[test]
fn report_writer_refuses_an_absolute_target_without_a_parent() {
    let root = Path::new(std::path::MAIN_SEPARATOR_STR);
    assert_eq!(
        export_report(root, b"complete report").unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[cfg(test)]
#[path = "../tests/worker/report_export.rs"]
mod tests;
