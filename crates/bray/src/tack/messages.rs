use std::path::Path;

use bray_diagnostics::DiagnosticBag;
use bray_messages::{DiagnosticLocale, DiagnosticRenderer};
use bray_tooling::MessageCatalogSelection;

use super::error::operation_diagnostics;
use super::model::TackCommandKind;
use super::toolchain::Toolchain;

/// Selects the message languages that `command` gives to the tools it starts, and the renderer for its own
/// diagnostics.
///
/// The toolchain is not consulted without a requested locale. The language server is the exception, because its client
/// can still request one. It also reports a broken bundle to that client itself, so only the other commands fail here.
pub(super) fn select_messages(
    toolchain_root: Option<&Path>,
    locales: Vec<DiagnosticLocale>,
    command: TackCommandKind,
) -> Result<(MessageCatalogSelection, DiagnosticRenderer), DiagnosticBag> {
    let serves_language = command == TackCommandKind::LanguageServer;

    if locales.is_empty() && !serves_language {
        return Ok((MessageCatalogSelection::default(), DiagnosticRenderer::english()));
    }

    let toolchain = Toolchain::select(toolchain_root.map(Path::to_path_buf))?;
    let messages = MessageCatalogSelection::new(toolchain.message_catalogs(), locales);

    let renderer = match messages.renderer() {
        Err(problem) if !serves_language => return Err(operation_diagnostics(problem)),
        renderer => renderer.unwrap_or_default(),
    };

    Ok((messages, renderer))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io::{Cursor, Read, Write};
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::sync::Mutex;

    use bray_diagnostics::DiagnosticKind;
    use bray_messages::{DiagnosticRenderer, write_translated_bundle};
    use bray_testing::assert_goal_state_diagnostic_kind;
    use tempfile::TempDir;

    use crate::tack::execute::run_tack_result_with_input;
    use crate::tack::result::TackRunResult;
    use crate::tack::tool::{ToolExecutionError, ToolExecutor, ToolOutput, ToolRequest};
    use crate::test_support::ProjectWorkspace;

    #[test]
    fn requested_locales_reach_the_compiler_in_order() {
        let toolchain = ToolchainFixture::translated(&["de", "fr"]);

        let (result, requests) = toolchain.run(&["--locale", "FR-ca", "--locale", "de", "check"]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");
        assert_eq!(message_arguments(&requests), toolchain.message_arguments(&["fr-CA", "de"]));
    }

    #[test]
    fn requested_locales_reach_the_formatter() {
        let toolchain = ToolchainFixture::translated(&["de"]);

        let (result, requests) = toolchain.run(&["fmt", "--locale", "de"]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");
        assert_eq!(message_arguments(&requests), toolchain.message_arguments(&["de"]));
    }

    #[test]
    fn tools_get_no_message_options_without_a_requested_locale() {
        let toolchain = ToolchainFixture::broken();

        for command in ["check", "fmt"] {
            let (result, requests) = toolchain.run(&[command]);

            assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{command}: {result:#?}");
            assert_eq!(message_arguments(&requests), Vec::<OsString>::new(), "{command}");
        }
    }

    #[test]
    fn the_language_server_gets_the_bundle_without_a_requested_locale() {
        let toolchain = ToolchainFixture::translated(&["de"]);

        let (result, requests) = toolchain.run(&["lsp"]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");
        assert_eq!(message_arguments(&requests), toolchain.message_arguments(&[]));
    }

    #[test]
    fn a_broken_bundle_does_not_stop_the_language_server() {
        let toolchain = ToolchainFixture::broken();

        let (result, requests) = toolchain.run(&["--locale", "de", "lsp"]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");
        assert_eq!(message_arguments(&requests), toolchain.message_arguments(&["de"]));
    }

    #[test]
    fn a_broken_bundle_stops_a_command_before_it_starts_a_tool() {
        let toolchain = ToolchainFixture::broken();

        let (result, requests) = toolchain.run(&["--locale", "de", "check"]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);
        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::ProjectCommandFailed);
        assert_eq!(requests, Vec::<Vec<OsString>>::new());
    }

    #[test]
    fn a_locale_that_is_not_installed_selects_english() {
        let toolchain = ToolchainFixture::translated(&["de"]);

        let (result, _) = toolchain.run(&["--locale", "ja", "check"]);

        assert_eq!(result.exit_code(), ExitCode::SUCCESS, "{result:#?}");
        assert_eq!(result.renderer(), DiagnosticRenderer::english());
    }

    #[test]
    fn command_failures_are_reported_in_the_requested_locale() {
        let toolchain = ToolchainFixture::translated(&["de"]);

        let (result, _) = toolchain.run(&["--locale", "de", "check", "--package", "example.absent"]);

        let diagnostic = bray_testing::single_diagnostic(result.diagnostics());

        assert_eq!(result.exit_code(), ExitCode::FAILURE);

        assert!(result.renderer().render(diagnostic).message().starts_with("de "), "{result:#?}");
    }

    #[test]
    fn option_failures_are_reported_in_the_requested_locale() {
        let toolchain = ToolchainFixture::translated(&["de"]);

        for arguments in [
            ["--cpu-count", "0", "check"],
            ["--profile", "summary", "lsp"],
        ] {
            let (result, requests) = toolchain.run(&[&["--locale", "de"], arguments.as_slice()].concat());

            let diagnostic = bray_testing::single_diagnostic(result.diagnostics());

            assert_eq!(result.exit_code(), ExitCode::FAILURE, "{arguments:?}");
            assert_eq!(requests, Vec::<Vec<OsString>>::new(), "{arguments:?}");

            assert!(
                result.renderer().render(diagnostic).message().starts_with("de "),
                "{arguments:?}: {result:#?}"
            );
        }
    }

    #[test]
    fn a_locale_outside_the_bcp_47_grammar_is_rejected() {
        let toolchain = ToolchainFixture::translated(&["de"]);

        let (result, requests) = toolchain.run(&["--locale", "de_DE", "check"]);

        assert_eq!(result.exit_code(), ExitCode::FAILURE);
        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::ProjectCommandSelectionInvalid);
        assert_eq!(requests, Vec::<Vec<OsString>>::new());
    }

    /// A toolchain root that holds only a bundle of translated messages.
    struct ToolchainFixture {
        root: TempDir,
    }

    impl ToolchainFixture {
        fn translated(locales: &[&str]) -> Self {
            let fixture = Self { root: bray_testing::temporary_directory() };

            write_translated_bundle(&fixture.bundle(), locales);

            fixture
        }

        fn broken() -> Self {
            let fixture = Self::translated(&["de", "fr"]);

            std::fs::remove_file(fixture.bundle().join("messages-fr.json")).expect("catalog must be removed");

            fixture
        }

        fn bundle(&self) -> PathBuf {
            self.root.path().join("share").join("bray").join("messages")
        }

        fn message_arguments(&self, locales: &[&str]) -> Vec<OsString> {
            // The toolchain makes its root absolute, which also replaces `/` separators on Windows.
            let bundle = std::path::absolute(self.bundle()).expect("the bundle path must be valid");

            let mut arguments = vec!["--message-catalogs".into(), bundle.into_os_string()];

            for locale in locales {
                arguments.extend(["--locale".into(), OsString::from(locale)]);
            }

            arguments
        }

        /// Runs Bray Tack in a basic workspace and returns the arguments of every tool it started.
        fn run(&self, arguments: &[&str]) -> (TackRunResult, Vec<Vec<OsString>>) {
            let workspace = ProjectWorkspace::basic();
            let executor = ArgumentExecutor::default();

            let selection = [
                "bray".into(),
                "--workspace".into(),
                workspace.path().as_os_str().to_owned(),
                "--toolchain-root".into(),
                self.root.path().as_os_str().to_owned(),
            ];

            let result = run_tack_result_with_input(
                selection.into_iter().chain(arguments.iter().map(OsString::from)),
                &executor,
                Cursor::new(Vec::new()),
            );

            (result, executor.requests.into_inner().expect("no tool request panics"))
        }
    }

    fn message_arguments(requests: &[Vec<OsString>]) -> Vec<OsString> {
        let [arguments] = requests else {
            panic!("one tool must be started: {requests:#?}");
        };

        arguments
            .windows(2)
            .filter(|pair| pair[0] == "--message-catalogs" || pair[0] == "--locale")
            .flatten()
            .cloned()
            .collect()
    }

    /// Records the arguments of each tool and reports success.
    #[derive(Default)]
    struct ArgumentExecutor {
        requests: Mutex<Vec<Vec<OsString>>>,
    }

    impl ToolExecutor for ArgumentExecutor {
        fn capture(&self, request: ToolRequest) -> Result<ToolOutput, ToolExecutionError> {
            self.requests
                .lock()
                .expect("no tool request panics")
                .push(request.arguments().to_vec());

            Ok(ToolOutput::new(true, String::new(), String::new()))
        }

        fn serve(
            &self,
            request: ToolRequest,
            _input: Box<dyn Read + Send>,
            _output: &mut dyn Write,
        ) -> Result<ToolOutput, ToolExecutionError> {
            self.capture(request)
        }
    }
}
