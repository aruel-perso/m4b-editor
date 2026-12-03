use m4b_editor_core::ExportPhase;
use std::time::{Duration, Instant};

pub const LABELS: [&str; 4] = ["Preparation", "Encoding", "Finalization", "Verification"];

#[derive(Default)]
struct Row {
    started: Option<Instant>,
    visited: bool,
    elapsed: Duration,
    sample: Option<(f32, Instant)>,
    seconds_per_fraction: Option<f64>,
    samples: u32,
}

pub struct Timing {
    started: Instant,
    rows: [Row; 4],
    active: Option<usize>,
    range: Option<(f32, f32)>,
    prepared_audio: bool,
    finished: Option<Duration>,
}

impl Timing {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            rows: Default::default(),
            active: None,
            range: None,
            prepared_audio: false,
            finished: None,
        }
    }

    pub fn phase(&mut self, phase: &ExportPhase, now: Instant) {
        let (index, range) = match phase {
            ExportPhase::CheckingSources => (0, None),
            ExportPhase::PreparingTrack(_) => {
                self.prepared_audio = true;
                // The decode progress has no samples for the staged probes
                // or chapter rebuild, which are part of the same UI phase.
                (0, None)
            }
            ExportPhase::Encoding => (1, Some((if self.prepared_audio { 0.45 } else { 0. }, 0.95))),
            ExportPhase::CheckingOutput | ExportPhase::Publishing => (2, None),
            ExportPhase::VerifyingAudio => (3, Some((0.95, 0.99))),
        };
        if self.active != Some(index) {
            self.stop_row(now);
            self.active = Some(index);
            self.rows[index].started = Some(now);
            self.rows[index].visited = true;
        }
        if self.range != range {
            self.rows[index].sample = range.map(|_| (0., now));
        }
        self.range = range;
    }

    pub fn progress(&mut self, value: f32, now: Instant) {
        let (Some((start, end)), Some(index)) = (self.range, self.active) else {
            return;
        };
        let fraction = ((value - start) / (end - start)).clamp(0., 1.);
        let row = &mut self.rows[index];
        if let Some((previous, at)) = row.sample {
            let work = fraction - previous;
            let elapsed = now.saturating_duration_since(at);
            if work >= 0.005 && elapsed >= Duration::from_millis(400) {
                let rate = elapsed.as_secs_f64() / f64::from(work);
                row.seconds_per_fraction = Some(row.seconds_per_fraction.map_or(rate, |old| {
                    if elapsed >= Duration::from_secs(10) {
                        rate
                    } else {
                        old * 0.6 + rate * 0.4
                    }
                }));
                row.sample = Some((fraction, now));
                row.samples += 1;
            }
        }
    }

    fn stop_row(&mut self, now: Instant) {
        if let Some(index) = self.active.take() {
            let row = &mut self.rows[index];
            if let Some(started) = row.started.take() {
                row.elapsed += now.saturating_duration_since(started);
            }
        }
    }

    pub fn finish(&mut self, now: Instant) {
        self.stop_row(now);
        self.finished = Some(now.saturating_duration_since(self.started));
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.finished
            .unwrap_or_else(|| now.saturating_duration_since(self.started))
    }

    pub fn row_elapsed(&self, index: usize, now: Instant) -> Option<Duration> {
        let row = &self.rows[index];
        row.started
            .map(|start| row.elapsed + now.saturating_duration_since(start))
            .or_else(|| row.visited.then_some(row.elapsed))
    }

    pub fn is_active(&self, index: usize) -> bool {
        self.active == Some(index)
    }

    pub fn remaining(&self, index: usize, now: Instant) -> Option<Duration> {
        let row = &self.rows[index];
        let (fraction, sample) = row.sample?;
        let age = now.saturating_duration_since(sample);
        if !self.is_active(index) || row.samples < 2 || age >= Duration::from_secs(10) {
            return None;
        }
        let left =
            Duration::try_from_secs_f64(row.seconds_per_fraction? * f64::from(1. - fraction))
                .ok()?;
        left.checked_sub(age)
    }
}

pub fn display(time: Duration) -> String {
    let seconds = time.as_secs();
    let minutes = seconds / 60;
    if minutes < 60 {
        format!("{minutes:02}:{:02}", seconds % 60)
    } else {
        format!("{}:{:02}:{:02}", minutes / 60, minutes % 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_never_share_rates_and_terminal_durations_freeze() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut timing = Timing::new(start);
        timing.phase(&ExportPhase::CheckingSources, at(0));
        timing.phase(&ExportPhase::PreparingTrack(1), at(2));
        timing.progress(0.15, at(4));
        assert_eq!(timing.remaining(0, at(4)), None);
        timing.progress(0.30, at(6));
        assert_eq!(timing.remaining(0, at(6)), None);
        assert_eq!(timing.row_elapsed(1, at(6)), None);
        timing.phase(&ExportPhase::PreparingTrack(2), at(6));
        timing.phase(&ExportPhase::Encoding, at(8));
        assert_eq!(timing.row_elapsed(0, at(8)), Some(Duration::from_secs(8)));
        assert_eq!(timing.remaining(1, at(8)), None);
        timing.progress(0.50, at(20));
        timing.progress(0.55, at(32));
        assert!(timing.remaining(1, at(32)).unwrap().as_secs() >= 90);
        timing.progress(0.75, at(34));
        assert!(timing.remaining(1, at(34)).unwrap().as_secs() < 50);
        assert_eq!(timing.remaining(1, at(44)), None);
        timing.phase(&ExportPhase::CheckingOutput, at(45));
        timing.phase(&ExportPhase::VerifyingAudio, at(47));
        timing.phase(&ExportPhase::Publishing, at(49));
        timing.finish(at(50));
        assert_eq!(timing.row_elapsed(2, at(75)), Some(Duration::from_secs(3)));
        assert_eq!(timing.row_elapsed(3, at(75)), Some(Duration::from_secs(2)));
        assert_eq!(timing.elapsed(at(75)), Duration::from_secs(50));
    }

    #[test]
    fn remux_timing_uses_full_encoding_range_and_keeps_unstarted_rows_pending() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut timing = Timing::new(start);
        timing.phase(&ExportPhase::CheckingSources, at(0));
        timing.phase(&ExportPhase::Encoding, at(1));
        timing.progress(0.10, at(3));
        timing.progress(0.20, at(5));
        assert!(timing.remaining(1, at(5)).is_some());
        timing.finish(at(6));
        assert_eq!(timing.row_elapsed(1, at(10)), Some(Duration::from_secs(5)));
        assert_eq!(timing.remaining(1, at(10)), None);
        assert_eq!(timing.row_elapsed(3, at(10)), None);
    }
}

#[cfg(test)]
#[test]
fn review_preparation_probe_delay_has_unknown_remaining() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut timing = Timing::new(start);
    timing.phase(&ExportPhase::PreparingTrack(1), at(0));
    timing.progress(0.2, at(4000));
    timing.progress(0.44, at(8000));
    // A staged WAV probe can take seconds with no decode progress.
    assert_eq!(timing.remaining(0, at(8010)), None);
    assert_eq!(
        timing.row_elapsed(0, at(12000)),
        Some(Duration::from_secs(12))
    );
}
