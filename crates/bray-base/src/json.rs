/// Why and where a JSON document failed to decode.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct JsonDecodeFailure {
    kind: JsonDecodeFailureKind,
    line: Option<u64>,
    column: Option<u64>,
}

/// The category of a JSON decoding failure.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum JsonDecodeFailureKind {
    /// The input is not valid JSON.
    Syntax,
    /// The input is valid JSON whose values do not match the expected schema.
    Schema,
    /// The input ended before a value was complete.
    UnexpectedEnd,
    /// The input stream failed.
    Input,
}

impl JsonDecodeFailure {
    /// Returns the failure category.
    pub const fn kind(self) -> JsonDecodeFailureKind {
        self.kind
    }

    /// Returns the one-based line and column of the failure, when the decoder reported one.
    pub const fn location(self) -> Option<(u64, u64)> {
        match (self.line, self.column) {
            (Some(line), Some(column)) => Some((line, column)),
            _ => None,
        }
    }
}

impl From<&serde_json::Error> for JsonDecodeFailure {
    fn from(error: &serde_json::Error) -> Self {
        let kind = match error.classify() {
            serde_json::error::Category::Io => JsonDecodeFailureKind::Input,
            serde_json::error::Category::Syntax => JsonDecodeFailureKind::Syntax,
            serde_json::error::Category::Data => JsonDecodeFailureKind::Schema,
            serde_json::error::Category::Eof => JsonDecodeFailureKind::UnexpectedEnd,
        };

        // serde_json reports line zero when a failure has no position in the input.
        let position = |value: usize| u64::try_from(value).ok().filter(|value| *value > 0);

        Self {
            kind,
            line: position(error.line()),
            column: position(error.column()),
        }
    }
}
