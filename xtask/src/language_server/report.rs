use std::fmt::Write;
use std::time::Duration;

use serde::Serialize;

/// The measured latencies and what they depend on.
#[derive(Debug, Serialize)]
pub(super) struct Report {
    /// The Cargo profile that built the server.
    pub(super) profile: String,
    pub(super) target: String,
    pub(super) available_parallelism: usize,
    pub(super) samples: usize,
    pub(super) documents: Vec<DocumentReport>,
}

#[derive(Debug, Serialize)]
pub(super) struct DocumentReport {
    pub(super) path: String,
    pub(super) lines: usize,
    /// The longest time that the median of `keystroke_to_diagnostics` may take.
    pub(super) limit_ms: f64,
    pub(super) keystroke_to_diagnostics: Latency,
    pub(super) keystroke_to_completion: Latency,
    /// The first request for a version of the document that the server has already checked.
    pub(super) semantic_tokens: Latency,
    /// Another request for the same version.
    pub(super) repeated_semantic_tokens: Latency,
    /// The longest time that a message waits between a keystroke and its diagnostics before the server handles it.
    pub(super) event_loop_wait: Latency,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(super) struct Latency {
    median_ms: f64,
    maximum_ms: f64,
}

impl Latency {
    /// Summarizes at least one sample.
    pub(super) fn of(mut samples: Vec<Duration>) -> Self {
        samples.sort_unstable();

        let maximum = *samples.last().expect("a latency summarizes at least one sample");

        Self {
            median_ms: milliseconds(samples[samples.len() / 2]),
            maximum_ms: milliseconds(maximum),
        }
    }
}

fn milliseconds(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 100_000.0).round() / 100.0
}

impl Report {
    /// Lays the report out as a Markdown table of medians and maxima in milliseconds.
    pub(super) fn table(&self) -> String {
        let mut table = String::from(
            "| Median (maximum) in ms | Diagnostics | Completion | Semantic tokens | Repeated tokens | Event-loop wait |\n\
             | -- | -- | -- | -- | -- | -- |",
        );

        for document in &self.documents {
            let _ = write!(table, "\n| `{}`, {} lines |", document.path, document.lines);

            for latency in [
                document.keystroke_to_diagnostics,
                document.keystroke_to_completion,
                document.semantic_tokens,
                document.repeated_semantic_tokens,
                document.event_loop_wait,
            ] {
                let _ = write!(table, " {:.1} ({:.1}) |", latency.median_ms, latency.maximum_ms);
            }
        }

        table
    }

    /// Fails when the diagnostics of a document take longer than its limit.
    pub(super) fn check(&self) -> Result<(), String> {
        let slow = self
            .documents
            .iter()
            .filter(|document| document.keystroke_to_diagnostics.median_ms > document.limit_ms)
            .map(|document| {
                format!(
                    "the diagnostics of {} took {:.1} ms after a keystroke, but may take {:.0} ms",
                    document.path, document.keystroke_to_diagnostics.median_ms, document.limit_ms
                )
            })
            .collect::<Vec<_>>();

        if slow.is_empty() {
            Ok(())
        } else {
            Err(slow.join("\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{DocumentReport, Latency, Report};

    #[test]
    fn a_latency_reports_the_median_and_the_maximum() {
        let samples = [30, 10, 20].map(Duration::from_millis).to_vec();

        assert_eq!(Latency::of(samples), Latency { median_ms: 20.0, maximum_ms: 30.0 });
    }

    #[test]
    fn diagnostics_within_the_limit_pass_the_check() {
        assert_eq!(report(250).check(), Ok(()));
    }

    #[test]
    fn diagnostics_beyond_the_limit_fail_the_check() {
        assert_eq!(
            report(251).check(),
            Err("the diagnostics of slow.bray took 251.0 ms after a keystroke, but may take 250 ms".to_owned())
        );
    }

    fn report(diagnostics_ms: u64) -> Report {
        let latency = Latency::of(vec![Duration::from_millis(diagnostics_ms)]);

        Report {
            profile: "ci".to_owned(),
            target: "test".to_owned(),
            available_parallelism: 4,
            samples: 1,
            documents: vec![DocumentReport {
                path: "slow.bray".to_owned(),
                lines: 1,
                limit_ms: 250.0,
                keystroke_to_diagnostics: latency,
                keystroke_to_completion: latency,
                semantic_tokens: latency,
                repeated_semantic_tokens: latency,
                event_loop_wait: latency,
            }],
        }
    }
}
