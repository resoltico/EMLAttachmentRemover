//! Exact settled-stream export with stale native-panel token rejection.
use super::*;
use eml_core::batch::{Capture, RecordedRun};

fn exportable_runs(batch: &Batch) -> Option<&[RecordedRun<Arc<[u8]>>]> {
    let runs = batch.report_runs();
    if batch.report_exhausted()
        || batch.exportable_report().is_none()
        || runs
            .iter()
            .any(|run| !matches!(run.capture, Capture::Complete(_)))
    {
        return None;
    }
    Some(runs)
}

pub(super) fn capture_failed(batch: &Batch) -> bool {
    batch.report_exhausted()
        || batch
            .report_runs()
            .iter()
            .any(|run| matches!(run.capture, Capture::Failed))
}

pub(super) fn exportable_generation(batch: &Batch) -> Option<u64> {
    exportable_runs(batch)?.last().map(|run| run.generation)
}

pub(super) fn remaining_report_bytes(batch: &Batch, ordinal: u32) -> usize {
    if batch.report_exhausted() {
        return 0;
    }
    let mut header = Vec::new();
    if eml_protocol::write_batch_header(&mut header, ordinal).is_err() {
        return 0;
    }
    let used = batch
        .report_runs()
        .iter()
        .try_fold(header.len(), |used, run| {
            if let Capture::Complete(bytes) = &run.capture {
                used.checked_add(bytes.len())
            } else {
                None
            }
        });
    used.map_or(0, |used| eml_protocol::MAX_RUN_BYTES.saturating_sub(used))
}

impl ReportExport {
    /// Default filename uses the user's local date.
    pub fn suggested_name(&self) -> String {
        crate::wording::report_filename(chrono::Local::now().date_naive())
    }
}
impl DesktopController {
    pub(super) fn settled_report_generation(&self) -> Option<u64> {
        let runtime = self.runtime.borrow();
        exportable_generation(&runtime.batch)
    }

    pub(super) fn settled_report(&self) -> Option<(u64, Arc<[u8]>)> {
        let runtime = self.runtime.borrow();
        let runs = exportable_runs(&runtime.batch)?;
        let generation = runs.last()?.generation;
        let mut bytes = Vec::new();
        eml_protocol::write_batch_header(&mut bytes, u32::try_from(runs.len()).ok()?).ok()?;
        for run in runs {
            if let worker::ReportCapture::Complete(capture) = &run.capture {
                bytes.extend_from_slice(capture);
            }
        }
        Some((generation, bytes.into()))
    }

    pub(super) fn unsaved_report_generation(&self) -> Option<u64> {
        use eml_core::batch::BatchRunKind;
        let runtime = self.runtime.borrow();
        let runs = exportable_runs(&runtime.batch)?;
        let latest = runs.last()?.generation;
        let productive = runs
            .iter()
            .rev()
            .find(|run| matches!(run.kind, BatchRunKind::Create | BatchRunKind::Continue))
            .map_or(latest, |run| run.generation);
        self.saved_report
            .borrow()
            .as_ref()
            .is_none_or(|saved| saved.generation < productive)
            .then_some(latest)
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
            Err(error) => self.message(&eml_core::catalog::interface_io_error(
                eml_core::catalog::InterfaceIo::SaveReport,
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
                    .settled_report_generation()
                    .is_some_and(|generation| generation == job.generation);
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
            Ok(Err(error)) => self.message(&eml_core::catalog::interface_io_error(
                eml_core::catalog::InterfaceIo::SaveReport,
                &error,
            )),
            Err(_) => self.message(eml_core::catalog::REPORT_WRITER_STOPPED),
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
