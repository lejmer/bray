use bray_diagnostics::DiagnosticProcessTermination as Termination;

/// Exit code of a Windows program that Ctrl+C ends.
const INTERRUPTED_EXCEPTION: u32 = 0xC000_013A;

pub(super) fn format_english_program_end(program: &str, termination: Termination) -> String {
    let (cause, name, requested) = match termination {
        Termination::Signal(signal) => (
            format!("signal {signal}"),
            signal_name(signal),
            // Another program or the user sends these signals. The others report a fault in the program.
            matches!(signal, 1 | 2 | 9 | 13 | 14 | 15),
        ),
        Termination::Exception(code) => (
            format!("exception 0x{code:08X}"),
            exception_name(code),
            code == INTERRUPTED_EXCEPTION,
        ),
    };

    let action = if requested {
        "was ended by"
    } else {
        "crashed with"
    };

    let name = name.map_or_else(String::new, |name| format!(" ({name})"));

    format!("{program} {action} {cause}{name}")
}

/// Names the signals that end a program and have the same number on every supported target.
fn signal_name(signal: i64) -> Option<&'static str> {
    Some(match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => return None,
    })
}

fn exception_name(code: u32) -> Option<&'static str> {
    Some(match code {
        0x8000_0003 => "breakpoint",
        0xC000_0005 => "access violation",
        0xC000_001D => "illegal instruction",
        0xC000_0094 => "integer division by zero",
        0xC000_00FD => "stack overflow",
        INTERRUPTED_EXCEPTION => "interrupted",
        0xC000_0374 => "heap corruption",
        0xC000_0409 => "fast fail",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::Termination;

    #[test]
    fn the_end_of_a_program_names_the_signal_or_the_exception_code() {
        for (termination, expected) in [
            (Termination::Signal(11), "app crashed with signal 11 (SIGSEGV)"),
            (Termination::Signal(64), "app crashed with signal 64"),
            (Termination::Signal(15), "app was ended by signal 15 (SIGTERM)"),
            (
                Termination::Exception(0xC000_0005),
                "app crashed with exception 0xC0000005 (access violation)",
            ),
            (Termination::Exception(0xC0FF_EE00), "app crashed with exception 0xC0FFEE00"),
            (
                Termination::Exception(super::INTERRUPTED_EXCEPTION),
                "app was ended by exception 0xC000013A (interrupted)",
            ),
        ] {
            assert_eq!(super::format_english_program_end("app", termination), expected);
        }
    }
}
