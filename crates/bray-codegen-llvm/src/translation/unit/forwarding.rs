mod reports;
mod resident;

#[cfg(test)]
mod fixture;

pub(super) use reports::{ForwardedReports, ReportDestination, forwarded_reports};
pub(super) use resident::{ResidentReport, local_outcome_aliases, resident_report};
