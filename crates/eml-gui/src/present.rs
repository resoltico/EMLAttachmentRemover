//! Stable native row identity and projection of accepted worker observations.
use crate::{
    preferences::SettingsStatus,
    state::{Batch, Kind, State},
    wording::{self as words},
};
use eml_core::{
    OperationFailure, SettledItem,
    vocabulary::{BatchTotals, Outcome, Severity, fields, format_bytes},
};
use std::{collections::HashMap, path::PathBuf};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowStatus {
    Settled(Outcome),
    Waiting,
    Copying,
    Missing,
    StartFailed,
    UnprocessedAfterFailure,
}
impl RowStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Settled(o) => o.label(),
            Self::Waiting => words::WAITING,
            Self::Copying => words::COPYING,
            Self::Missing => words::MISSING,
            Self::StartFailed => words::START_FAILED,
            Self::UnprocessedAfterFailure => Outcome::NotProcessed.label(),
        }
    }
    fn explanation(self) -> &'static str {
        match self {
            Self::Settled(o) => o.explanation(),
            Self::Waiting => words::WAITING_DETAIL,
            Self::Copying => words::COPYING_DETAIL,
            Self::Missing => words::MISSING_DETAIL,
            Self::StartFailed => words::LAUNCH_FAILED,
            Self::UnprocessedAfterFailure => eml_core::vocabulary::NOT_PROCESSED_AFTER_FAILURE,
        }
    }
    pub(crate) fn severity(self) -> Severity {
        match self {
            Self::Settled(o) => o.severity(),
            Self::Waiting | Self::Copying => Severity::Pending,
            Self::Missing | Self::UnprocessedAfterFailure => Severity::Neutral,
            Self::StartFailed => Severity::Failure,
        }
    }
    fn tone(self) -> crate::Tone {
        match self.severity() {
            Severity::Neutral => crate::Tone::Muted,
            Severity::Pending => crate::Tone::Accent,
            Severity::Success => crate::Tone::Ok,
            Severity::Attention => crate::Tone::Warn,
            Severity::Failure => crate::Tone::Bad,
        }
    }
}
pub(super) struct Row {
    pub key: PathBuf,
    pub item: SettledItem,
    pub kind: Kind,
    pub status: RowStatus,
    pub copy: Option<PathBuf>,
}
impl Row {
    pub(super) fn label(&self) -> &'static str {
        match self.status {
            RowStatus::Settled(outcome) => outcome.label_for(self.item.failure.as_ref()),
            _ => self.status.label(),
        }
    }
    fn spoken_status(&self) -> &'static str {
        match self.status {
            RowStatus::Settled(outcome) => outcome.spoken_status(self.item.failure.as_ref()),
            RowStatus::Copying => words::COPYING_SPOKEN,
            _ => self.status.label(),
        }
    }
    pub(super) fn problem(&self) -> bool {
        self.status.severity().is_problem()
    }
    fn explanation(&self) -> String {
        let base = if self.status == RowStatus::Settled(self.item.outcome()) {
            self.item.failure.as_ref().map_or_else(
                || self.status.explanation().to_owned(),
                eml_core::OperationFailure::explanation,
            )
        } else {
            self.status.explanation().to_owned()
        };
        let mut lines = vec![base];
        // A waiting/missing/unconfirmed replacement must not reuse old outcome claims.
        if self.status == RowStatus::Settled(self.item.outcome()) {
            let meaning = eml_core::vocabulary::classify(&self.item.facts);
            lines.extend(meaning.consequences.iter().map(|c| c.text().to_owned()));
        }
        lines.join("\n")
    }
    fn notice(&self) -> &'static str {
        if self.status == RowStatus::Settled(self.item.outcome()) {
            eml_core::vocabulary::classify(&self.item.facts)
                .related_notice
                .unwrap_or("")
        } else {
            ""
        }
    }
    pub(super) fn size_text(&self) -> String {
        match (
            self.item.source_bytes.as_ref(),
            self.item.copy_bytes.as_ref(),
        ) {
            (Some(a), Some(b)) if !self.item.removed.is_empty() => {
                format!("{} → {}", format_bytes(*a), format_bytes(*b))
            }
            (Some(a), _) => format_bytes(*a),
            _ => "—".into(),
        }
    }
    pub(super) fn details(&self) -> String {
        let mut text = format!(
            "{}: {}\n{}: {}\n{}: {}\n",
            fields::SOURCE,
            eml_core::display::DisplayPath::new(&self.key),
            fields::DESTINATION,
            self.item
                .destination
                .as_ref()
                .map(|p| eml_core::display::DisplayPath::new(p).to_string())
                .unwrap_or_default(),
            fields::STATUS,
            self.label()
        );
        text += match self.kind {
            Kind::Check => words::CHECK_METADATA,
            Kind::Create => words::CREATE_METADATA,
        };
        text += &self.explanation();
        text.push('\n');
        if let Some(error) = &self.item.failure {
            text += &words::failure_details(error);
        }
        let facts = &self.item.facts;
        if facts.cleanup.state != eml_core::CleanupState::NotNeeded {
            text += &format!(
                "{}: {}\n",
                fields::CLEANUP,
                eml_core::vocabulary::cleanup_label(facts.cleanup.state)
            );
            if let Some(code) = facts.cleanup.native_code {
                text += &format!("{}: {code}\n", fields::NATIVE_CODE);
            }
            if let Some(name) = &facts.cleanup.residual_name {
                text += &format!(
                    "{}: {}\n",
                    fields::RESIDUAL_RESOURCE,
                    eml_core::display::DisplayPath::new(std::path::Path::new(&name))
                );
            }
        }
        if let Some(n) = self.item.source_bytes.as_ref() {
            text += &format!("{}: {n}\n", fields::SOURCE_BYTES);
        }
        if let Some(n) = self.item.copy_bytes.as_ref() {
            text += &format!("{}: {n}\n", fields::COPY_BYTES);
        }
        for part in &self.item.removed {
            text += &format!(
                "{}: {} ({}, {}, {})\n",
                eml_core::display::DisplayText::new(&part.section),
                words::attachment_name(part),
                eml_core::display::DisplayText::new(&part.content_type),
                format_bytes(part.bytes),
                part.reason
            );
        }
        if !self.notice().is_empty() {
            text += self.notice();
            text.push('\n');
        }
        text
    }
}
pub(super) fn rows(batch: &Batch) -> Vec<Row> {
    let absent_create_status = batch
        .create
        .as_ref()
        .filter(|slot| {
            !slot
                .completion
                .as_ref()
                .is_some_and(|c| c.state == crate::worker::WorkerState::Rejected)
        })
        .map(|slot| {
            if batch.state() == State::Removing {
                return RowStatus::Waiting;
            }
            let run_failed = slot.report.as_ref().is_some_and(|handle| {
                handle.with_report(|report| {
                    report
                        .summary()
                        .is_some_and(|summary| summary.run_error().is_some())
                })
            });
            if run_failed {
                return RowStatus::UnprocessedAfterFailure;
            }
            if batch.state() == State::Stopped {
                return RowStatus::Settled(Outcome::NotProcessed);
            }
            if slot.launch_error {
                return RowStatus::StartFailed;
            }
            let complete = slot
                .completion
                .as_ref()
                .filter(|c| c.failure.is_none())
                .map(|c| {
                    c.report
                        .with_report(crate::worker::RunReport::results_cover_inventory)
                })
                .unwrap_or(false);
            if complete {
                RowStatus::Missing
            } else {
                RowStatus::Settled(Outcome::Unknown)
            }
        });
    let mut rows: HashMap<PathBuf, Row> = HashMap::new();
    for (kind, handle, previous) in [
        (
            Kind::Check,
            batch.check.as_ref().and_then(|s| s.report.as_ref()),
            false,
        ),
        (Kind::Create, batch.previous_create.as_ref(), true),
        (
            Kind::Create,
            batch.create.as_ref().and_then(|s| s.report.as_ref()),
            false,
        ),
    ] {
        let Some(handle) = handle else {
            continue;
        };
        handle.with_report(|report| {
            if !previous && let Some(start) = report.start() {
                for source in start.known.iter() {
                    let key = source.native.clone();
                    let status = if kind == Kind::Create {
                        if batch.state() == State::Removing && report.copying == Some(source.index)
                        {
                            RowStatus::Copying
                        } else {
                            absent_create_status.unwrap_or(RowStatus::Waiting)
                        }
                    } else if report
                        .summary()
                        .is_some_and(|summary| summary.run_error().is_some())
                    {
                        RowStatus::UnprocessedAfterFailure
                    } else {
                        RowStatus::Waiting
                    };
                    if let Some(row) = rows.get_mut(&key) {
                        if kind == Kind::Create
                            && row.kind == Kind::Check
                            && (matches!(
                                status,
                                RowStatus::UnprocessedAfterFailure
                                    | RowStatus::Settled(Outcome::NotProcessed)
                            ) || !row.item.outcome().severity().is_problem())
                        {
                            row.status = status;
                        }
                    } else {
                        rows.insert(
                            key.clone(),
                            Row {
                                key,
                                item: source.unobserved(),
                                kind,
                                status,
                                copy: None,
                            },
                        );
                    }
                }
            }
            for (index, item) in report.items().iter().enumerate() {
                let Some(key) = report.source_path(index) else {
                    continue;
                };
                let outcome = item.outcome();
                let status = if let Some(fallback) =
                    absent_create_status.filter(|_| kind == Kind::Check || previous)
                {
                    if batch.state() == State::Removing
                        && (outcome.severity() == Severity::Failure || previous)
                    {
                        RowStatus::Settled(outcome)
                    } else {
                        fallback
                    }
                } else {
                    RowStatus::Settled(outcome)
                };
                if previous && !matches!(batch.state(), State::Removing) {
                    continue;
                }
                let mut item = item.clone();
                if let Some(previous_row) = rows.get(&key)
                    && kind == Kind::Create
                    && item.source_bytes.is_none()
                {
                    item.source_bytes = previous_row.item.source_bytes;
                    item.copy_bytes = previous_row.item.copy_bytes;
                    item.removed.clone_from(&previous_row.item.removed);
                }
                rows.insert(
                    key.clone(),
                    Row {
                        key,
                        item,
                        kind,
                        status,
                        copy: (kind == Kind::Create)
                            .then(|| report.reveal_path(index))
                            .flatten(),
                    },
                );
            }
        });
    }
    let mut result: Vec<Row> = rows.into_values().collect();
    result.sort_by(|a, b| {
        a.item
            .index
            .cmp(&b.item.index)
            .then_with(|| a.key.cmp(&b.key))
    });
    result
}
fn run_failure(batch: &Batch) -> Option<OperationFailure> {
    let slot = batch.create.as_ref().or(batch.check.as_ref())?;
    if slot
        .completion
        .as_ref()
        .is_some_and(|c| c.state == crate::worker::WorkerState::Panicked)
    {
        return None;
    }
    if let Some(failure) = slot.completion.as_ref().and_then(|c| c.failure.as_ref()) {
        return Some(failure.clone());
    }
    slot.report.as_ref()?.with_report(|r| {
        r.summary()
            .and_then(eml_core::RunOutcome::run_error)
            .cloned()
    })
}
pub(super) fn folder_unavailable(batch: &Batch) -> bool {
    batch.with_copy_observations(eml_core::save_folder_unavailable)
}
fn folder_notice(batch: &Batch) -> String {
    if folder_unavailable(batch) {
        batch.destination.as_ref().map_or_else(String::new, |p| {
            eml_core::vocabulary::output_folder_unavailable(p)
        })
    } else {
        String::new()
    }
}
pub(super) fn banner(batch: &Batch) -> String {
    let Some(slot) = batch.create.as_ref().or(batch.check.as_ref()) else {
        return String::new();
    };
    if slot.launch_error {
        return words::LAUNCH_FAILED.into();
    }
    if let Some(error) = run_failure(batch) {
        return error.explanation();
    }
    if slot.completion.as_ref().is_some_and(|c| {
        matches!(
            c.state,
            crate::worker::WorkerState::Panicked | crate::worker::WorkerState::Incomplete
        )
    }) {
        return eml_core::vocabulary::RUN_INCOMPLETE.into();
    }
    String::new()
}
impl crate::DesktopController {
    pub(super) fn refresh(&self) {
        use crate::*;
        let mut r = self.runtime.borrow_mut();
        let rows = rows(&r.batch);
        if !rows.iter().any(Row::problem) {
            r.batch.filter(false);
        }
        if r.batch.selected.as_ref().is_some_and(|key| {
            !rows
                .iter()
                .any(|row| &row.key == key && (!r.batch.problems_only || row.problem()))
        }) {
            r.batch.select(None);
        }
        let progress = r
            .batch
            .slot(if r.batch.create.is_some() {
                Kind::Create
            } else {
                Kind::Check
            })
            .and_then(|s| s.report.as_ref())
            .map(|h| {
                h.with_report(|report| {
                    (
                        report.items().len(),
                        report
                            .start()
                            .map(|s| (s.total as u32, s.collection_complete)),
                    )
                })
            })
            .unwrap_or((0, None));
        let (done, inventory) = progress;
        let total = inventory.map(|(total, _complete)| total);
        let totals = BatchTotals::from(
            rows.iter().map(|row| {
                (
                    match row.status {
                        RowStatus::Settled(o) => Some(o),
                        RowStatus::UnprocessedAfterFailure => Some(Outcome::NotProcessed),
                        _ => None,
                    },
                    row.item.removed.len(),
                    row.item
                        .source_bytes
                        .map(|_| row.item.removed.iter().map(|part| part.bytes).sum()),
                )
            }),
            0,
        )
        .with_unclassified_failures(
            rows.iter()
                .filter(|row| row.status == RowStatus::StartFailed)
                .count(),
        );
        let stopped_totals = (r.batch.state() == State::Stopped)
            .then(|| {
                r.batch
                    .create
                    .as_ref()?
                    .report
                    .as_ref()?
                    .with_report(crate::worker::RunReport::settled_totals)
            })
            .flatten();
        let skipped = r
            .batch
            .create
            .as_ref()
            .or(r.batch.check.as_ref())
            .and_then(|s| s.report.as_ref())
            .and_then(|h| h.with_report(|report| report.start().map(|s| s.skipped)))
            .and_then(eml_core::vocabulary::skipped_summary);
        let mut header = wording::header(
            &r.batch,
            &totals,
            inventory,
            stopped_totals.as_ref(),
            done,
            run_failure(&r.batch).as_ref(),
            rows.iter()
                .filter(|r| r.status == RowStatus::Missing)
                .count(),
        );
        if let Some(skipped) = skipped {
            if !header.summary.is_empty() {
                header.summary.push_str(" · ");
            }
            header.summary.push_str(&skipped);
        }
        let visible: Vec<_> = rows
            .iter()
            .filter(|row| !r.batch.problems_only || row.problem())
            .map(|row| {
                let display = &row.key;
                let name = eml_core::display::DisplayPath::new(Path::new(
                    display.file_name().unwrap_or(display.as_os_str()),
                ))
                .to_string();
                let (prefix, suffix) = name.rsplit_once('.').map_or_else(
                    || (name.clone(), String::new()),
                    |(a, b)| (a.to_owned(), format!(".{b}")),
                );
                let names: Vec<_> = row
                    .item
                    .removed
                    .iter()
                    .take(2)
                    .map(wording::attachment_name)
                    .collect();
                let folder = display.parent().map_or(String::new(), |p| {
                    p.strip_prefix(&self.home).map_or_else(
                        |_| eml_core::display::DisplayPath::new(p).to_string(),
                        |relative| {
                            if relative.as_os_str().is_empty() {
                                "~".into()
                            } else {
                                format!("~/{}", eml_core::display::DisplayPath::new(relative))
                            }
                        },
                    )
                });
                let size_text = row.size_text();
                let attachment_count = row.item.source_bytes.map(|_| row.item.removed.len());
                let description = wording::row_description(&folder, attachment_count, &size_text);
                let accessible_label = eml_core::vocabulary::accessible_email_label(
                    &name,
                    row.spoken_status(),
                    attachment_count,
                );
                let attachments = match attachment_count {
                    None => wording::UNKNOWN_ATTACHMENTS.into(),
                    Some(0) => wording::NO_ATTACHMENTS_CHIP.into(),
                    Some(count) => eml_core::vocabulary::attachment_count(count),
                };
                EmailRow {
                    source_size: row
                        .item
                        .source_bytes
                        .as_ref()
                        .map(|n| format_bytes(*n))
                        .unwrap_or_default()
                        .into(),
                    copy_size: row
                        .item
                        .copy_bytes
                        .as_ref()
                        .map(|n| format_bytes(*n))
                        .unwrap_or_default()
                        .into(),
                    size_reduction_known: !row.item.removed.is_empty()
                        && row.item.source_bytes.as_ref().is_some()
                        && row.item.copy_bytes.as_ref().is_some(),
                    description: description.into(),
                    accessible_label: accessible_label.into(),
                    has_chips: !names.is_empty(),
                    key: row_key(&row.key).into(),
                    name: name.into(),
                    prefix: prefix.into(),
                    suffix: suffix.into(),
                    folder_prefix: folder
                        .rsplit_once('/')
                        .map_or("", |(p, _)| &folder[..p.len() + 1])
                        .into(),
                    folder_suffix: folder.rsplit('/').next().unwrap_or(&folder).into(),
                    folder: folder.into(),
                    chip1: names.first().cloned().unwrap_or(attachments).into(),
                    chip2: names.get(1).cloned().unwrap_or_default().into(),
                    more: if row.item.removed.len() > 2 {
                        format!("+{}", row.item.removed.len() - 2)
                    } else {
                        String::new()
                    }
                    .into(),
                    size_text: size_text.into(),
                    status: row.label().into(),
                    tone: row.status.tone(),
                    selected: Some(&row.key) == r.batch.selected.as_ref(),
                }
            })
            .collect();
        // Reuse controls for unchanged keys and insert streamed rows in worker index order.
        for (index, row) in visible.iter().enumerate() {
            if self
                .model
                .row_data(index)
                .is_some_and(|old| old.key == row.key)
            {
                if self.model.row_data(index).as_ref() != Some(row) {
                    self.model.set_row_data(index, row.clone());
                }
            } else {
                self.model.insert(index, row.clone());
            }
        }
        while self.model.row_count() > visible.len() {
            self.model.remove(visible.len());
        }
        let detail = rows
            .iter()
            .find(|row| Some(&row.key) == r.batch.selected.as_ref())
            .map(|row| EmailDetail {
                visible: true,
                name: eml_core::display::DisplayPath::new(Path::new(
                    row.key.file_name().unwrap_or_default(),
                ))
                .to_string()
                .into(),
                sentence: row.explanation().into(),
                notice: row.notice().into(),
                path_prefix: {
                    let path = row.copy.as_ref().unwrap_or(&row.key);
                    path.parent().map_or(String::new(), |p| {
                        format!("{}/", eml_core::display::DisplayPath::new(p))
                    })
                }
                .into(),
                path_suffix: row
                    .copy
                    .as_ref()
                    .unwrap_or(&row.key)
                    .file_name()
                    .map(|n| eml_core::display::DisplayPath::new(Path::new(n)).to_string())
                    .unwrap_or_default()
                    .into(),
                path: eml_core::display::DisplayPath::new(row.copy.as_ref().unwrap_or(&row.key))
                    .to_string()
                    .into(),
                parts: Rc::new(VecModel::from(
                    row.item
                        .removed
                        .iter()
                        .map(wording::attachment)
                        .collect::<Vec<_>>(),
                ))
                .into(),
                can_show_copy: row.copy.is_some(),
            })
            .unwrap_or_default();
        let state = r.batch.state();
        let stopping = r.active.as_ref().is_some_and(|a| a.stop_at.is_some());
        let estimate = r
            .active
            .as_ref()
            .and_then(|a| a.estimate.remaining(now_ms(), total));
        let mut view = BatchView {
            selected_index: visible
                .iter()
                .position(|row| row.selected)
                .map_or(-1, |i| i as i32),
            state: state.into(),
            editing: matches!(state, State::Checking | State::Ready),
            title: header.title.into(),
            summary: header.summary.into(),
            problems: header.problems.into(),
            banner: banner(&r.batch).into(),
            diagnostics: run_failure(&r.batch)
                .map(|e| words::failure_details(&e))
                .unwrap_or_default()
                .into(),
            notice: self
                .notice
                .borrow()
                .as_ref()
                .filter(|(_, at)| now_ms().saturating_sub(*at) < 6000)
                .map_or_else(
                    || {
                        if state != State::Empty
                            && r.preferences.status() == SettingsStatus::Unsaved
                        {
                            wording::SETTINGS_UNSAVED.to_owned()
                        } else {
                            String::new()
                        }
                    },
                    |(notice, _)| notice.text().to_owned(),
                )
                .into(),
            primary: if state == State::Stopped {
                eml_core::vocabulary::CONTINUE_COPY.into()
            } else {
                eml_core::vocabulary::remove_attachments_label().into()
            },
            footer_notice: {
                let unavailable = folder_notice(&r.batch);
                if !unavailable.is_empty() {
                    unavailable
                } else if r
                    .batch
                    .create
                    .as_ref()
                    .or(r.batch.check.as_ref())
                    .and_then(|slot| slot.completion.as_ref())
                    .is_some_and(|completion| {
                        matches!(completion.capture, worker::ReportCapture::Failed)
                    })
                {
                    eml_core::vocabulary::REPORT_CAPTURE_FAILED.into()
                } else if r.preferences.status() == SettingsStatus::Unreadable {
                    wording::SETTINGS_UNREADABLE.into()
                } else {
                    String::new()
                }
            }
            .into(),
            destination_full: r
                .batch
                .destination
                .as_ref()
                .map_or_else(String::new, |p| {
                    eml_core::display::DisplayPath::new(p).to_string()
                })
                .into(),
            footer: wording::footer(state).into(),
            destination: r
                .batch
                .destination
                .as_ref()
                .map_or_else(
                    || wording::NEXT_TO.into(),
                    |p| {
                        eml_core::display::DisplayPath::new(Path::new(
                            p.file_name().unwrap_or(p.as_os_str()),
                        ))
                        .to_string()
                    },
                )
                .into(),
            progress: if total.is_none_or(|n| n == 0) {
                0.0
            } else {
                done as f32 / total.unwrap() as f32
            },
            progress_text: total
                .map_or_else(
                    || wording::STARTING.into(),
                    |n| wording::progress(done, n, estimate),
                )
                .into(),
            filtered: r.batch.problems_only,
            quit: r.quit,
            confirm_ingress: self.pending_ingress.borrow().is_some() && !r.quit,
            quit_committed: r.quitting,
            export_running: r.export.is_some(),
            stopping,
            ..Default::default()
        };
        let recent = r
            .preferences
            .recent_destinations()
            .iter()
            .map(|p| eml_core::display::DisplayPath::new(p).to_string())
            .collect::<Vec<_>>();
        let revision = r.batch.revision();
        drop(r);
        *self.rows.borrow_mut() = rows;
        view.can_add = self.inputs_enabled();
        view.can_start = self.can_start();
        view.can_stop = self.can_stop();
        view.can_reset = self.can_reset();
        view.can_export = self.can_save_report();
        view.can_output = self.can_show_output();
        view.can_filter = self.can_filter();
        view.can_reveal_report = self.can_show_report();
        view.can_copy = self.can_copy_details();
        view.quit_now = self.can_quit_now();
        self.ui.set_view(view);
        self.ui.set_detail(detail);
        self.ui.set_recent_destinations(strings(recent));
        self.ui.set_output_roots(strings(
            self.output_roots()
                .iter()
                .map(|p| eml_core::display::DisplayPath::new(p).to_string()),
        ));
        if !self.inputs_enabled() {
            self.ui.set_drop_hovered(false);
        }
        self.rendered_revision.set(revision);
        self.presentation_dirty.set(false);
    }
}
