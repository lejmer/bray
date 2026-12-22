use std::ffi::OsString;
use std::path::PathBuf;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticProjectCommandFailure,
    DiagnosticProjectSelectionProblem, DiagnosticSnippet, SeverityKind,
};
use bray_messages::command_help as help;
use bray_messages::{DiagnosticLocale, DiagnosticRenderer};

use crate::CommandLineText;

/// Requested message locales, most preferred first, and the installed bundle that they select from.
///
/// The default selection is English.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MessageCatalogSelection {
    directory: Option<PathBuf>,
    locales: Vec<DiagnosticLocale>,
}

impl MessageCatalogSelection {
    /// Creates a selection from the bundle in `directory`.
    pub const fn new(directory: PathBuf, locales: Vec<DiagnosticLocale>) -> Self {
        Self { directory: Some(directory), locales }
    }

    /// Adds a locale that is less preferred than every locale already requested.
    pub fn with_locale(mut self, locale: DiagnosticLocale) -> Self {
        self.locales.push(locale);

        self
    }

    /// Creates a renderer for the best match between the requested locales and the bundle.
    ///
    /// # Errors
    ///
    /// Returns an error when a locale is requested and the bundle is broken.
    pub fn renderer(&self) -> Result<DiagnosticRenderer, DiagnosticProjectCommandFailure> {
        match &self.directory {
            Some(directory) => DiagnosticRenderer::negotiate(directory, &self.locales),
            None => Ok(DiagnosticRenderer::english()),
        }
    }

    /// Returns the command-line arguments that give this selection to another Bray tool.
    pub fn arguments(&self) -> Vec<OsString> {
        let directory = self.directory.iter().flat_map(|directory| {
            [
                "--message-catalogs".into(),
                directory.as_os_str().to_owned(),
            ]
        });

        let locales = self
            .locales
            .iter()
            .flat_map(|locale| ["--locale".into(), locale.as_str().into()]);

        directory.chain(locales).collect()
    }
}

/// Message language options of the tools that Bray Tack starts.
#[derive(clap::Args, Debug)]
pub struct MessageCatalogArguments {
    #[arg(
        long = "locale",
        global = true,
        value_name = "TAG",
        requires = "message_catalogs",
        help = help::LOCALE
    )]
    locales: Vec<CommandLineText>,
    #[arg(long, global = true, value_name = "DIRECTORY", help = help::MESSAGE_CATALOGS)]
    message_catalogs: Option<PathBuf>,
}

impl MessageCatalogArguments {
    /// Validates the requested locales.
    pub fn into_selection(self) -> Result<MessageCatalogSelection, DiagnosticBag> {
        let locales = message_locales(&self.locales)?;

        Ok(MessageCatalogSelection { directory: self.message_catalogs, locales })
    }

    /// Validates the requested locales and creates the renderer that they select.
    pub fn into_renderer(self) -> Result<DiagnosticRenderer, DiagnosticBag> {
        self.into_selection()?
            .renderer()
            .map_err(|failure| DiagnosticBag::single(failure.diagnostic(DiagnosticId::new(0))))
    }
}

/// Parses the values of a `--locale` option.
pub fn message_locales(values: &[CommandLineText]) -> Result<Vec<DiagnosticLocale>, DiagnosticBag> {
    values
        .iter()
        .map(|value| {
            DiagnosticLocale::try_new(value.as_str()).ok_or_else(|| {
                DiagnosticBag::single(
                    Diagnostic::new(
                        DiagnosticId::new(0),
                        DiagnosticKind::ProjectCommandSelectionInvalid,
                        SeverityKind::Error,
                    )
                    .with_arg(DiagnosticArg::project_selection_problem(
                        DiagnosticProjectSelectionProblem::InvalidLocale(DiagnosticSnippet::of(value)),
                    )),
                )
            })
        })
        .collect()
}
