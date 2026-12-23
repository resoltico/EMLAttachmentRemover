//! Presentation state owned by the desktop adapter.
pub(super) use eml_core::batch::{Effect, Kind, ReportSource, State};
pub(super) type Batch = eml_core::batch::Batch<std::sync::Arc<[u8]>>;
#[cfg(test)]
pub(super) type Slot = eml_core::batch::Slot<std::sync::Arc<[u8]>>;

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

#[derive(Default)]
pub(super) struct Presentation {
    pub(super) problems_only: bool,
    pub(super) selected: Option<std::path::PathBuf>,
    revision: u64,
}
impl Presentation {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn filter(&mut self, enabled: bool) {
        if self.problems_only != enabled {
            self.problems_only = enabled;
            self.revision += 1;
        }
    }

    pub(super) fn select(&mut self, path: Option<std::path::PathBuf>) {
        if self.selected != path {
            self.selected = path;
            self.revision += 1;
        }
    }

    pub(super) fn reset(&mut self) {
        self.filter(false);
        self.select(None);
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

#[cfg(test)]
mod tests {
    use super::*;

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
