use std::ffi::OsStr;

/// Text the user passed as one command-line argument value.
///
/// Only the argument parser creates it, from the process arguments. Commands convert it into
/// a domain value through that value's checked constructor and quote it when the conversion
/// fails.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CommandLineText(Box<str>);

impl CommandLineText {
    /// Returns the exact argument text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl bray_diagnostics::DiagnosticSnippetSource for CommandLineText {
    fn diagnostic_snippet(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.as_str())
    }
}

impl clap::builder::ValueParserFactory for CommandLineText {
    type Parser = CommandLineTextParser;

    fn value_parser() -> Self::Parser {
        CommandLineTextParser
    }
}

/// Argument parser that creates command-line text from one process argument.
#[derive(Clone, Copy, Debug)]
pub struct CommandLineTextParser;

impl clap::builder::TypedValueParser for CommandLineTextParser {
    type Value = CommandLineText;

    fn parse_ref(
        &self,
        command: &clap::Command,
        argument: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<Self::Value, clap::Error> {
        clap::builder::StringValueParser::new()
            .parse_ref(command, argument, value)
            .map(|text| CommandLineText(text.into_boxed_str()))
    }
}
