use bray_diagnostics::{DiagnosticExternalToolFailureKind, DiagnosticExternalToolOperation};

pub(crate) const fn format_english_external_tool_operation(operation: DiagnosticExternalToolOperation) -> &'static str {
    match operation {
        DiagnosticExternalToolOperation::ResponseFileWrite => "write the response file",
        DiagnosticExternalToolOperation::ResponseFileRemove => "remove the response file",
        DiagnosticExternalToolOperation::ProcessSpawn => "start the linker process",
        DiagnosticExternalToolOperation::ProcessSignal => "signal the linker process",
        DiagnosticExternalToolOperation::ProcessWait => "wait for the linker process",
        DiagnosticExternalToolOperation::StandardOutputPipe => "open the standard-output pipe",
        DiagnosticExternalToolOperation::StandardErrorPipe => "open the standard-error pipe",
        DiagnosticExternalToolOperation::StandardInputDelivery => "write standard input",
        DiagnosticExternalToolOperation::StandardOutputCapture => "read standard output",
        DiagnosticExternalToolOperation::StandardErrorCapture => "read standard error",
        DiagnosticExternalToolOperation::StandardOutputReader => "join the standard-output reader",
        DiagnosticExternalToolOperation::StandardErrorReader => "join the standard-error reader",
    }
}

pub(crate) const fn format_english_external_tool_failure(kind: DiagnosticExternalToolFailureKind) -> &'static str {
    match kind {
        DiagnosticExternalToolFailureKind::Io => "host I/O failure",
        DiagnosticExternalToolFailureKind::SynchronizationPoisoned => "host synchronization state is unavailable",
        DiagnosticExternalToolFailureKind::OutputCapture => "output capture failed",
    }
}

pub(crate) fn format_english_external_tool_exit(exit: &bray_diagnostics::DiagnosticExternalToolExit) -> String {
    let mut rendered = exit.code().map_or_else(
        || "without a portable exit code".to_owned(),
        |code| format!("with exit code {code}"),
    );

    append_external_tool_stream(&mut rendered, "standard error", exit.standard_error());
    append_external_tool_stream(&mut rendered, "standard output", exit.standard_output());

    rendered
}

fn append_external_tool_stream(
    rendered: &mut String,
    name: &str,
    capture: &bray_diagnostics::DiagnosticExternalToolStreamCapture,
) {
    if capture.original_byte_count() == 0 {
        return;
    }

    rendered.push_str(", ");
    rendered.push_str(name);
    rendered.push_str(" (");
    rendered.push_str(&capture.captured_byte_count().to_string());
    rendered.push_str(" of ");
    rendered.push_str(&capture.original_byte_count().to_string());
    rendered.push_str(" bytes captured");

    if capture.omitted_byte_count() > 0 {
        rendered.push_str(", ");
        rendered.push_str(&capture.omitted_byte_count().to_string());
        rendered.push_str(" omitted");
    }

    if capture.is_lossy_utf8() {
        rendered.push_str(", invalid UTF-8 replaced");
    }

    rendered.push_str("):\n");
    rendered.push_str(&super::super::source::format_english_foreign_block(capture.text()));
}
