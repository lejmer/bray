use std::ffi::OsString;
use std::io::Read;

use bray_diagnostics::{DiagnosticProjectCommandFailure, DiagnosticProjectOperation};

/// Process argument selecting a compiler request on standard input. It must be the only argument.
pub const COMPILER_REQUEST_ARGUMENT: &str = "--compiler-request";

/// Encodes ordered compiler arguments without converting native paths to Unicode.
pub fn encode_compiler_request(arguments: &[OsString]) -> Vec<u8> {
    serde_json::to_vec(arguments).expect("native process arguments always serialize")
}

/// Reads compiler arguments, preserving their order and native path encoding.
pub fn read_compiler_request(
    input: impl Read,
) -> Result<Vec<OsString>, DiagnosticProjectCommandFailure> {
    serde_json::from_reader(input).map_err(|error: serde_json::Error| {
        DiagnosticProjectCommandFailure::Document {
            operation: DiagnosticProjectOperation::CompilerRequest,
            path: None,
            problem: error.classify().into(),
            detail: Some(bray_diagnostics::DiagnosticForeignText::new(&error.to_string())),
        }
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::{encode_compiler_request, read_compiler_request};

    #[test]
    fn large_requests_preserve_order_and_native_arguments() {
        let mut arguments = vec![
            OsString::from("a long path with spaces/".repeat(2000)),
            OsString::from("\"quoted\""),
            OsString::new(),
        ];

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            arguments.push(OsString::from_wide(&[0xD800, 0x61]));
        }

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            arguments.push(OsString::from_vec(vec![0xFF, 0x61]));
        }

        let request = encode_compiler_request(&arguments);

        assert_eq!(
            read_compiler_request(request.as_slice())
                .expect("fixture `read_compiler_request` call must succeed"),
            arguments
        );
    }

    #[test]
    fn malformed_requests_preserve_document_causes() {
        use bray_diagnostics::{DiagnosticDocumentParseKind, DiagnosticProjectCommandFailure};

        for (bytes, expected) in [
            ("[", DiagnosticDocumentParseKind::UnexpectedEnd),
            ("{}", DiagnosticDocumentParseKind::Schema),
        ] {
            let DiagnosticProjectCommandFailure::Document {
                path: actual_path,
                problem,
                detail,
                ..
            } = read_compiler_request(bytes.as_bytes())
                .expect_err("malformed compiler request must retain its document failure")
            else {
                panic!("expected document failure");
            };

            assert_eq!((actual_path, problem), (None, expected));
            assert!(detail.is_some());
        }
    }
}
