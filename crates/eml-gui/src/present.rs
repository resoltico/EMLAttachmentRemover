//! Stable native row identity and projection of accepted worker observations.
use crate::{
    preferences::SettingsStatus,
    state::{Batch, Kind, State},
    wording,
};
use eml_core::{
    OperationFailure, SettledItem,
    vocabulary::{BatchTotals, Outcome, RemovalMode, Severity, classify, fields, format_bytes},
};
use slint::{Model, VecModel};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};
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
            Self::Waiting => wording::WAITING,
            Self::Copying => wording::COPYING,
            Self::Missing => wording::MISSING,
            Self::StartFailed => wording::START_FAILED,
            Self::UnprocessedAfterFailure => Outcome::NotProcessed.label(),
        }
    }
    fn explanation(self) -> &'static str {
        match self {
            Self::Settled(o) => o.explanation(),
            Self::Waiting => wording::WAITING_DETAIL,
            Self::Copying => wording::COPYING_DETAIL,
            Self::Missing => wording::MISSING_DETAIL,
            Self::StartFailed => wording::LAUNCH_FAILED,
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
    pub historical: bool,
}
impl Row {
    fn observed(item: SettledItem, kind: Kind, copy: Option<PathBuf>) -> Self {
        Self {
            key: item.source.clone(),
            status: RowStatus::Settled(item.outcome()),
            item,
            kind,
            copy,
            historical: false,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        if self.historical {
            return eml_core::vocabulary::EARLIER_COPY;
        }
        match self.status {
            RowStatus::Settled(outcome) => outcome.short_label_for(self.item.failure.as_ref()),
            _ => self.status.label(),
        }
    }
    fn spoken_status(&self) -> &'static str {
        if self.historical {
            return eml_core::vocabulary::EARLIER_COPY;
        }
        match self.status {
            RowStatus::Settled(outcome) => outcome.spoken_status(self.item.failure.as_ref()),
            RowStatus::Copying => wording::COPYING_SPOKEN,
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
        let mut lines = Vec::new();
        if self.historical {
            lines.push(eml_core::vocabulary::EARLIER_COPY_DETAIL.to_owned());
        }
        lines.push(base);
        // A waiting/missing/unconfirmed replacement must not reuse old outcome claims.
        if self.status == RowStatus::Settled(self.item.outcome()) {
            let meaning = eml_core::vocabulary::classify(&self.item.facts);
            lines.extend(meaning.consequences.iter().map(|c| c.text().to_owned()));
        }
        lines.join("\n")
    }
    fn notice(&self) -> String {
        if self.status == RowStatus::Settled(self.item.outcome())
            && let Some(retention) = self.item.retention
        {
            return eml_core::vocabulary::retention_notices(retention)
                .collect::<Vec<_>>()
                .join("\n");
        }
        String::new()
    }
    fn visible_copy_bytes(&self) -> Option<u64> {
        if self.item.removal_count > 0
            && self.item.source_bytes.as_ref().is_some()
            && matches!(
                self.status,
                RowStatus::Settled(
                    Outcome::Ready
                        | Outcome::WillVerify
                        | Outcome::CopySaved
                        | Outcome::AlreadyExists
                        | Outcome::NeedsChecking
                )
            )
        {
            self.item.copy_bytes.as_ref().copied()
        } else {
            None
        }
    }

    pub(super) fn size_text(&self) -> String {
        match (self.item.source_bytes.as_ref(), self.visible_copy_bytes()) {
            (Some(a), Some(b)) => format!("{} → {}", format_bytes(*a), format_bytes(b)),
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
            Kind::Check => wording::CHECK_METADATA,
            Kind::Create => wording::CREATE_METADATA,
        };
        text += &self.explanation();
        text.push('\n');
        if let Some(error) = &self.item.failure {
            text += &wording::failure_details(error);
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
        if let Some(n) = self.visible_copy_bytes() {
            text += &format!("{}: {n}\n", fields::COPY_BYTES);
        }
        if self.visible_copy_bytes().is_some()
            && classify(&self.item.facts).removal_mode != RemovalMode::Selected
            && let Some(reduction) = self.item.copy_size_reduction()
        {
            text += &format!("{}: {}\n", fields::NET_REDUCTION, format_bytes(reduction));
        }
        for part in &self.item.removed {
            text += &format!(
                "{}: {} ({}, {}, {})\n",
                eml_core::display::DisplayText::new(&part.section),
                wording::attachment_name(part),
                eml_core::display::DisplayText::new(&part.content_type),
                format_bytes(part.bytes),
                part.reason
            );
        }
        let notice = self.notice();
        if !notice.is_empty() {
            text += &notice;
            text.push('\n');
        }
        text
    }
}
pub(super) fn rows(batch: &Batch) -> Vec<Row> {
    let absent_create_status = batch.create.as_ref().map(|slot| {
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
        if slot.launch_error
            || slot
                .completion
                .as_ref()
                .is_some_and(|c| c.state == crate::worker::WorkerState::Rejected)
        {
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
    let mut order = HashMap::new();
    for (kind, handle, previous) in [
        (
            Kind::Check,
            batch.displayed_check().and_then(|s| s.report.as_ref()),
            false,
        ),
        (
            Kind::Create,
            batch
                .previous_create
                .as_ref()
                .and_then(|s| s.report.as_ref()),
            true,
        ),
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
                    order.insert(key.clone(), (kind, source.index));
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
                    if rows.get(&key).is_some_and(|row| {
                        row.historical && kind == Kind::Create && status != RowStatus::Copying
                    }) {
                        continue;
                    }
                    rows.insert(
                        key.clone(),
                        Row {
                            key,
                            item: source.unobserved(),
                            kind,
                            status,
                            copy: None,
                            historical: false,
                        },
                    );
                }
            }
            for (index, item) in report.items().iter().enumerate() {
                let Some(key) = report.source_path(index) else {
                    continue;
                };
                let copy = (kind == Kind::Create)
                    .then(|| report.reveal_path(index))
                    .flatten();
                if previous && (!matches!(batch.state(), State::Removing) || copy.is_none()) {
                    continue;
                }
                let fallback = absent_create_status.filter(|_| kind == Kind::Check);
                let mut row = if let Some(status) = fallback {
                    let source = eml_core::KnownSource {
                        index: item.index,
                        native: key.clone(),
                        display: key.clone(),
                    };
                    Row {
                        key: key.clone(),
                        item: source.unobserved(),
                        kind,
                        status,
                        copy: None,
                        historical: false,
                    }
                } else {
                    Row::observed(item.clone(), kind, copy)
                };
                row.historical = previous;
                if !previous {
                    order.insert(key.clone(), (kind, item.index));
                }
                rows.insert(key, row);
            }
        });
    }
    let mut result: Vec<Row> = rows.into_values().collect();
    let current_kind = if batch.create.is_some() {
        Kind::Create
    } else {
        Kind::Check
    };
    result.sort_by(|a, b| {
        let rank = |row: &Row| {
            order
                .get(&row.key)
                .filter(|(kind, _)| *kind == current_kind)
                .map(|(_, index)| *index)
                .unwrap_or(usize::MAX)
        };
        rank(a).cmp(&rank(b)).then_with(|| a.key.cmp(&b.key))
    });
    result
}

fn run_failure(batch: &Batch) -> Option<OperationFailure> {
    if let Some(rejection) = &batch.rejection {
        return Some(rejection.clone());
    }
    let slot = batch.displayed_run()?;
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
    let Some(slot) = batch.displayed_run() else {
        return String::new();
    };
    if slot.launch_error {
        return wording::LAUNCH_FAILED.into();
    }
    if batch.review_changed {
        return match run_failure(batch) {
            Some(error) => format!(
                "{} {}",
                eml_core::vocabulary::REVIEW_CHANGED,
                error.explanation()
            ),
            None => eml_core::vocabulary::REVIEW_CHANGED.into(),
        };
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
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ActiveProjection {
    inventory: Option<(u32, bool)>,
    completed: usize,
    copying: Option<usize>,
    has_summary: bool,
}
impl ActiveProjection {
    fn from_report(report: &crate::worker::RunReport) -> Self {
        Self {
            inventory: report
                .start()
                .map(|start| (start.total as u32, start.collection_complete)),
            completed: report.items().len(),
            copying: report.copying,
            has_summary: report.summary().is_some(),
        }
    }
}

impl crate::DesktopController {
    // Update only the previous/current copying row and newly settled rows.
    // Inventory, summary, filter membership, and batch transitions can affect the whole view.
    pub(super) fn refresh_active(&self) -> bool {
        let runtime = self.runtime.borrow();
        let Some(active) = &runtime.active else {
            return true;
        };
        let Some(before) = self.active_projection.get() else {
            return false;
        };
        active.worker.report().with_report(|report| {
            let latest = ActiveProjection::from_report(report);
            if latest.inventory != before.inventory
                || latest.has_summary != before.has_summary
                || latest.completed < before.completed
            {
                return false;
            }
            if latest == before {
                let mut view = self.ui.get_view();
                let quit_now = self.can_quit_now();
                let progress = latest
                    .inventory
                    .filter(|_| active.kind == Kind::Create)
                    .map(|(total, _)| {
                        wording::progress(
                            latest.completed,
                            total,
                            active.estimate.remaining(crate::now_ms(), Some(total)),
                        )
                    });
                if view.quit_now != quit_now
                    || progress
                        .as_ref()
                        .is_some_and(|text| view.progress_text.as_str() != text)
                {
                    view.quit_now = quit_now;
                    if let Some(progress) = progress {
                        view.progress_text = progress.into();
                    }
                    self.ui.set_view(view);
                }
                return true;
            }
            let Some(start) = report.start() else {
                return false;
            };
            let mut rows = self.rows.borrow_mut();
            let locations = self.row_locations.borrow();
            let mut updates = Vec::new();
            for item in &report.items()[before.completed..] {
                let copy = (active.kind == Kind::Create)
                    .then(|| item.reveal_path().map(PathBuf::from))
                    .flatten();
                updates.push(Row::observed(item.clone(), active.kind, copy));
            }
            if before.copying != latest.copying {
                for (index, status) in [
                    (before.copying, RowStatus::Waiting),
                    (latest.copying, RowStatus::Copying),
                ] {
                    if let Some(index) = index
                        && !report.items()[before.completed..]
                            .iter()
                            .any(|item| item.index == index)
                    {
                        let Some(source) = start.known.get(index) else {
                            return false;
                        };
                        updates.push(Row {
                            key: source.native.clone(),
                            item: source.unobserved(),
                            kind: active.kind,
                            status,
                            copy: None,
                            historical: false,
                        });
                    }
                }
            }
            if updates.iter().any(|row| {
                locations.get(&row.key).is_none_or(|&(position, _)| {
                    runtime.batch.problems_only && rows[position].problem() != row.problem()
                })
            }) {
                return false;
            }
            let mut problems = self.problem_rows.get();
            let mut detail = None;
            for row in updates {
                let (index, visible) = locations[&row.key];
                problems =
                    problems + usize::from(row.problem()) - usize::from(rows[index].problem());
                if let Some(index) = visible {
                    self.model.set_row_data(
                        index,
                        self.render_row(&row, runtime.batch.selected.as_ref()),
                    );
                }
                if Some(&row.key) == runtime.batch.selected.as_ref() {
                    detail = Some(Self::render_detail(&row));
                }
                rows[index] = row;
            }
            self.problem_rows.set(problems);
            self.active_projection.set(Some(latest));
            if let Some(detail) = detail {
                self.ui.set_detail(detail);
            }
            let mut view = self.ui.get_view();
            view.can_filter = problems > 0 && !self.locked();
            view.problems = wording::problem_filter(problems, view.filtered).into();
            if let Some((total, complete)) = latest.inventory {
                view.progress = if total > 0 {
                    latest.completed as f32 / total as f32
                } else {
                    0.0
                };
                view.progress_text = wording::progress(
                    latest.completed,
                    total,
                    active.estimate.remaining(crate::now_ms(), Some(total)),
                )
                .into();
                if active.kind == Kind::Check {
                    let header = wording::header(
                        &runtime.batch,
                        &BatchTotals::default(),
                        Some((total, complete)),
                        latest.completed,
                        start.run_error.as_ref(),
                        0,
                    );
                    view.summary = header.summary.into();
                    if let Some(skipped) = eml_core::vocabulary::skipped_summary(start.skipped) {
                        view.summary = format!("{} · {skipped}", view.summary).into();
                    }
                }
            }
            self.ui.set_view(view);
            true
        })
    }

    fn render_row(&self, row: &Row, selected: Option<&PathBuf>) -> crate::EmailRow {
        use crate::EmailRow;
        #[cfg(test)]
        self.row_projections.set(self.row_projections.get() + 1);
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
        let copy_bytes = row.visible_copy_bytes();
        let removals = row.item.removals();
        let description = format!("{folder}; {size_text}");
        let accessible_label =
            eml_core::vocabulary::accessible_email_label(&name, row.spoken_status(), removals);
        let removals_chip = eml_core::vocabulary::Removals::chip(removals);
        EmailRow {
            source_size: row
                .item
                .source_bytes
                .as_ref()
                .map(|n| format_bytes(*n))
                .unwrap_or_default()
                .into(),
            copy_size: copy_bytes.map(format_bytes).unwrap_or_default().into(),
            size_reduction_known: copy_bytes.is_some(),
            description: description.into(),
            accessible_label: accessible_label.into(),
            has_chips: !names.is_empty(),
            key: crate::row_key(&row.key).into(),
            name: name.into(),
            prefix: prefix.into(),
            suffix: suffix.into(),
            folder_prefix: folder
                .rsplit_once('/')
                .map_or("", |(p, _)| &folder[..p.len() + 1])
                .into(),
            folder_suffix: folder.rsplit('/').next().unwrap_or(&folder).into(),
            folder: folder.into(),
            chip1: names.first().cloned().unwrap_or(removals_chip).into(),
            chip2: names.get(1).cloned().unwrap_or_default().into(),
            more: if row.item.removal_count > 2 {
                format!("+{}", row.item.removal_count - 2)
            } else {
                String::new()
            }
            .into(),
            size_text: size_text.into(),
            status: row.label().into(),
            tone: row.status.tone(),
            selected: Some(&row.key) == selected,
        }
    }
    fn render_detail(row: &Row) -> crate::EmailDetail {
        use crate::EmailDetail;
        EmailDetail {
            visible: true,
            name: eml_core::display::DisplayPath::new(Path::new(
                row.key.file_name().unwrap_or_default(),
            ))
            .to_string()
            .into(),
            sentence: row.explanation().into(),
            notice: {
                let mut notice = row.notice();
                let omitted = row
                    .item
                    .removal_count
                    .saturating_sub(row.item.removed.len());
                if omitted > 0 {
                    if !notice.is_empty() {
                        notice.push('\n');
                    }
                    notice.push_str(&eml_core::vocabulary::omitted_removal_detail(omitted));
                }
                notice.into()
            },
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
        }
    }

    pub(super) fn select_row(&self, selected: Option<PathBuf>) {
        let mut runtime = self.runtime.borrow_mut();
        if runtime.batch.selected == selected {
            return;
        }
        let synchronized = self.rendered_revision.get() == runtime.batch.revision();
        let previous = runtime.batch.selected.clone();
        runtime.batch.select(selected.clone());
        let revision = runtime.batch.revision();
        drop(runtime);
        if !synchronized {
            self.refresh();
            return;
        }
        let rows = self.rows.borrow();
        let locations = self.row_locations.borrow();
        for key in previous.iter().chain(selected.iter()) {
            if let Some(&(index, Some(position))) = locations.get(key) {
                self.model
                    .set_row_data(position, self.render_row(&rows[index], selected.as_ref()));
            }
        }
        let current = selected.as_ref().and_then(|key| locations.get(key));
        let mut view = self.ui.get_view();
        view.selected_index = current
            .and_then(|(_, visible)| *visible)
            .map_or(-1, |i| i as i32);
        view.can_copy = current.is_some() && !self.locked();
        self.ui.set_detail(
            current
                .map(|(index, _)| Self::render_detail(&rows[*index]))
                .unwrap_or_default(),
        );
        self.ui.set_view(view);
        self.rendered_revision.set(revision);
    }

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
        let active = r.active.as_ref().map(|active| {
            active
                .worker
                .report()
                .with_report(ActiveProjection::from_report)
        });
        let progress = r
            .batch
            .displayed_run()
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
        let totals = r
            .batch
            .displayed_run()
            .and_then(|slot| slot.report.as_ref())
            .and_then(|handle| handle.with_report(crate::worker::RunReport::settled_totals))
            .unwrap_or_else(|| {
                BatchTotals::from(
                    rows.iter().map(|row| {
                        (
                            match row.status {
                                RowStatus::Settled(o) => Some(o),
                                RowStatus::UnprocessedAfterFailure => Some(Outcome::NotProcessed),
                                _ => None,
                            },
                            row.item.removals().unwrap_or_default(),
                        )
                    }),
                    0,
                )
                .with_unclassified_failures(
                    rows.iter()
                        .filter(|row| row.status == RowStatus::StartFailed)
                        .count(),
                )
            });
        let skipped = r
            .batch
            .displayed_run()
            .and_then(|s| s.report.as_ref())
            .and_then(|h| h.with_report(|report| report.start().map(|s| s.skipped)))
            .and_then(eml_core::vocabulary::skipped_summary);
        let mut header = wording::header(
            &r.batch,
            &totals,
            inventory,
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
        let mut locations = self.row_locations.borrow_mut();
        locations.clear();
        let mut keys = self.row_keys.borrow_mut();
        keys.clear();
        let mut next = 0;
        for (index, row) in rows.iter().enumerate() {
            let position = (!r.batch.problems_only || row.problem()).then(|| {
                let position = next;
                next += 1;
                position
            });
            locations.insert(row.key.clone(), (index, position));
            keys.insert(row_key(&row.key), index);
        }
        self.problem_rows
            .set(rows.iter().filter(|row| row.problem()).count());
        self.active_projection.set(active);
        let visible: Vec<_> = rows
            .iter()
            .filter(|row| !r.batch.problems_only || row.problem())
            .map(|row| self.render_row(row, r.batch.selected.as_ref()))
            .collect();
        let shared = self.model.row_count().min(visible.len());
        let keys_unchanged = visible[..shared].iter().enumerate().all(|(index, row)| {
            self.model
                .row_data(index)
                .is_some_and(|old| old.key == row.key)
        });
        if keys_unchanged {
            for (index, row) in visible.iter().enumerate() {
                if index >= shared {
                    self.model.push(row.clone());
                } else if self.model.row_data(index).as_ref() != Some(row) {
                    self.model.set_row_data(index, row.clone());
                }
            }
            while self.model.row_count() > visible.len() {
                self.model.remove(self.model.row_count() - 1);
            }
        } else {
            self.model.set_vec(visible.clone());
        }
        let detail = rows
            .iter()
            .find(|row| Some(&row.key) == r.batch.selected.as_ref())
            .map(Self::render_detail)
            .unwrap_or_default();
        let state = r.batch.state();
        let stopping = r.active.as_ref().is_some_and(|a| a.stop_at.is_some());
        let estimate = r
            .active
            .as_ref()
            .and_then(|a| a.estimate.remaining(now_ms(), total));
        let report = r.batch.exportable_report();
        let (decision_body, decision_action) = self
            .pending_batch
            .borrow()
            .as_ref()
            .map(|pending| {
                wording::report_decision(
                    pending.generation,
                    report.as_ref().map(|report| report.generation),
                )
            })
            .unwrap_or_default();
        let mut view = BatchView {
            decision_body: decision_body.into(),
            decision_action: decision_action.into(),
            selected_index: visible
                .iter()
                .position(|row| row.selected)
                .map_or(-1, |i| i as i32),
            state: state.into(),
            editing: matches!(state, State::Checking | State::Ready),
            title: header.title.into(),
            problem: header.problem.into(),
            summary: header.summary.into(),
            problems: header.problems.into(),
            banner: banner(&r.batch).into(),
            diagnostics: {
                let mut diagnostics = run_failure(&r.batch)
                    .map(|e| wording::failure_details(&e))
                    .unwrap_or_default();
                if let Some(report) = r
                    .batch
                    .displayed_run()
                    .and_then(|slot| slot.report.as_ref())
                {
                    report.with_report(|report| {
                        if let Some(loss) = report
                            .summary()
                            .and_then(eml_core::RunOutcome::additional_folder_loss)
                        {
                            diagnostics.push_str(&wording::failure_details(loss));
                        }
                    });
                }
                diagnostics.into()
            },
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
            primary: wording::primary(
                state,
                r.batch.problems_only
                    && r.batch.copy_availability() == eml_core::CopyAvailability::Available,
            )
            .into(),
            footer_notice: {
                let unavailable = folder_notice(&r.batch);
                let retained_notice = report
                    .map(|report| report.source)
                    .and_then(wording::retained_report_notice);
                if let Some(notice) = retained_notice {
                    if unavailable.is_empty() {
                        notice.into()
                    } else {
                        format!("{unavailable} {notice}")
                    }
                } else if !unavailable.is_empty() {
                    unavailable
                } else if r
                    .batch
                    .displayed_run()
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
            confirm_ingress: self.pending_batch.borrow().is_some() && !r.quit,
            quit_committed: r.quitting,
            export_running: r.export.is_some(),
            stopping,
            ..Default::default()
        };
        let recent = r.preferences.recent_destinations().to_vec();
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
        update_path_model(self.ui.get_recent_destinations(), &recent, |model| {
            self.ui.set_recent_destinations(model);
        });
        update_path_model(self.ui.get_output_roots(), &self.output_roots(), |model| {
            self.ui.set_output_roots(model);
        });
        if !self.inputs_enabled() {
            self.ui.set_drop_hovered(false);
        }
        self.rendered_revision.set(revision);
        self.presentation_dirty.set(false);
    }
}
