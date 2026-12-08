use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::inventory::SelectedTest;

pub(super) const REPORT_SCHEMA: u32 = 2;

#[derive(Serialize)]
pub(super) struct TestTiming {
    binary: String,
    name: String,
    completion_gap_seconds: f64,
    success: bool,
}

#[derive(Serialize)]
pub(super) struct Report {
    pub(super) schema: u32,
    pub(super) tier: String,
    pub(super) packages: String,
    pub(super) shard: usize,
    pub(super) shards: usize,
    pub(super) preparation_seconds: f64,
    pub(super) execution_seconds: f64,
    pub(super) reference_target_seconds: f64,
    pub(super) reference_target_exceeded: bool,
    pub(super) timeout_seconds: f64,
    pub(super) selected: usize,
    pub(super) success: bool,
    pub(super) tests: Vec<TestTiming>,
}

impl Report {
    pub(super) fn finish(&mut self, elapsed: Duration) {
        self.execution_seconds = elapsed.as_secs_f64();
        self.reference_target_exceeded = self.execution_seconds > self.reference_target_seconds;
        self.success &= self.tests.len() == self.selected;
    }
}

pub(super) struct Recorder {
    pending: Vec<u8>,
    last: Instant,
    binary: String,
    expected: BTreeSet<String>,
    /// A test whose result line a child process interrupted with output to the inherited standard output.
    interrupted: Option<String>,
    pub(super) tests: Vec<TestTiming>,
}

impl Recorder {
    pub(super) fn new(tests: &[SelectedTest]) -> Self {
        Self {
            pending: Vec::new(),
            last: Instant::now(),
            binary: tests[0].binary.clone(),
            expected: tests.iter().map(|test| test.name.clone()).collect(),
            interrupted: None,
            tests: Vec::new(),
        }
    }

    pub(super) fn observe(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);

        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = self.pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);

            self.line(line.trim_end(), Instant::now());
        }
    }

    fn line(&mut self, line: &str, now: Instant) {
        if line == "ok" || line == "FAILED" {
            if let Some(name) = self.interrupted.take() {
                self.record(name, line, now);
            }

            return;
        }

        let Some((name, status)) = line.strip_prefix("test ").and_then(|line| line.rsplit_once(" ... ")) else {
            return;
        };

        let name = name.strip_suffix(" - should panic").unwrap_or(name).to_owned();

        // The harness prints the name before the test runs and the result after it. A child process that writes
        // to the inherited standard output lands in between, so the result follows on a line of its own.
        if status != "ok" && status != "FAILED" {
            self.interrupted = (status != "ignored" && self.expected.contains(&name)).then_some(name);

            return;
        }

        self.record(name, status, now);
    }

    fn record(&mut self, name: String, status: &str, now: Instant) {
        self.tests.push(TestTiming {
            binary: self.binary.clone(),
            name,
            completion_gap_seconds: now.duration_since(self.last).as_secs_f64(),
            success: status == "ok",
        });

        self.last = now;
    }

    pub(super) fn complete(&self) -> bool {
        self.tests.len() == self.expected.len()
            && self.tests.iter().map(|test| test.name.clone()).collect::<BTreeSet<_>>() == self.expected
    }
}

pub(super) fn write(directory: &Path, mut report: Report) -> Result<(), String> {
    report.tests.sort_by(|left, right| {
        right
            .completion_gap_seconds
            .total_cmp(&left.completion_gap_seconds)
            .then_with(|| left.name.cmp(&right.name))
    });

    for test in report.tests.iter().take(20) {
        eprintln!(
            "+{:8.3}s completion {}::{}",
            test.completion_gap_seconds, test.binary, test.name
        );
    }

    let mut junit = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><testsuites><testsuite name=\"compiler-{}\" tests=\"{}\" failures=\"{}\" time=\"{}\">",
        report.tier,
        report.tests.len() + usize::from(!report.success),
        report.tests.iter().filter(|test| !test.success).count() + usize::from(!report.success),
        report.execution_seconds
    );

    for test in &report.tests {
        junit.push_str(&format!(
            "<testcase classname=\"{}\" name=\"{}\">{} </testcase>",
            xml(&test.binary),
            xml(&test.name),
            if test.success {
                ""
            } else {
                "<failure message=\"test failed, see run.log\"/>"
            }
        ));
    }

    if !report.success {
        junit.push_str("<testcase name=\"tier-completion\"><failure message=\"tier failed, exceeded its timeout, or did not execute its complete selection, see run.log\"/></testcase>");
    }

    junit.push_str("</testsuite></testsuites>\n");

    std::fs::write(directory.join("junit.xml"), junit)
        .map_err(|error| format!("could not write JUnit report: {error}"))?;

    crate::json::write_pretty(&directory.join("timings.json"), &report)
}

fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Recorder, SelectedTest};

    #[test]
    fn reference_timing_does_not_fail_complete_correct_results() {
        let mut report = super::Report {
            schema: super::REPORT_SCHEMA,
            tier: "fast".to_owned(),
            packages: "all".to_owned(),
            shard: 1,
            shards: 1,
            preparation_seconds: 0.0,
            execution_seconds: 0.0,
            reference_target_seconds: 1.0,
            reference_target_exceeded: false,
            timeout_seconds: 1800.0,
            selected: 0,
            success: true,
            tests: Vec::new(),
        };

        report.finish(Duration::from_secs(2));

        assert!(report.reference_target_exceeded);
        assert!(report.success);

        report.selected = 1;
        report.finish(Duration::from_secs(2));

        assert!(!report.success);
    }

    #[test]
    fn records_split_output_failures_and_should_panic_tests() {
        let tests = ["normal", "panics"].map(|name| SelectedTest {
            binary: "compiler".to_owned(),
            executable: "compiler".into(),
            directory: std::path::PathBuf::new(),
            name: name.to_owned(),
            tier: "fast".to_owned(),
        });

        let mut recorder = Recorder::new(&tests);
        let start = Instant::now();

        recorder.last = start;
        recorder.line("test normal ... FAILED", start + Duration::from_secs(2));
        recorder.observe(b"test panics - should panic ... o");

        assert!(!recorder.complete());

        recorder.last = Instant::now();
        recorder.observe(b"k\n");

        assert!(recorder.complete());
        assert!(!recorder.tests[0].success);
        assert_eq!(recorder.tests[0].completion_gap_seconds, 2.0);
        assert!(recorder.tests[1].success);
    }

    #[test]
    fn records_results_that_child_output_separates_from_the_test_name() {
        let tests = ["inherits", "next"].map(|name| SelectedTest {
            binary: "compiler".to_owned(),
            executable: "compiler".into(),
            directory: std::path::PathBuf::new(),
            name: name.to_owned(),
            tier: "fast".to_owned(),
        });

        let mut recorder = Recorder::new(&tests);

        recorder.observe(b"test inherits ... child output\nmore child output\nok\ntest next ... FAILED\n");

        assert!(recorder.complete());
        assert_eq!(recorder.tests[0].name, "inherits");
        assert!(recorder.tests[0].success);
        assert!(!recorder.tests[1].success);
    }
}
