use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Once;

use serde_json::{Value, json};

/// A compiler panic that the server contained to one request or one document update.
///
/// A panic is a compiler bug. Containing it keeps the server answering, and the panic text and location reach the
/// client in the failed response or notification, so the bug stays visible.
#[derive(Debug)]
pub(crate) struct ContainedPanic {
    message: String,
    location: Option<String>,
}

impl ContainedPanic {
    pub(crate) fn data(&self) -> Value {
        json!({
            "reason": "panic",
            "message": self.message,
            "location": self.location,
        })
    }
}

// rust-style: allow(global-mutable-state, reason = "Rust reports the location of a panic only to the panic hook, which takes no context")
thread_local! {
    /// The location of the latest panic on this thread, which only the panic hook can observe.
    static PANIC_LOCATION: Cell<Option<String>> = const { Cell::new(None) };
}

/// Runs `work` and turns a panic that escapes it into a [`ContainedPanic`].
///
/// The previous panic hook still runs, so the panic is also written to standard error.
pub(crate) fn contain<T>(work: impl FnOnce() -> T) -> Result<T, ContainedPanic> {
    install_location_hook();

    PANIC_LOCATION.set(None);

    catch_unwind(AssertUnwindSafe(work)).map_err(|payload| ContainedPanic {
        message: payload_message(payload.as_ref()),
        location: PANIC_LOCATION.take(),
    })
}

/// Installs, once per process, a panic hook that records the panic location for [`contain`].
///
/// The hook is process-wide because Rust reports a panic location only to the hook. It records the location in a
/// thread-local slot and then calls the hook it replaced.
fn install_location_hook() {
    // rust-style: allow(global-mutable-state, reason = "the panic hook belongs to the process, so it is installed once")
    static INSTALL: Once = Once::new();

    INSTALL.call_once(|| {
        let previous = std::panic::take_hook();

        std::panic::set_hook(Box::new(move |info| {
            PANIC_LOCATION.set(info.location().map(ToString::to_string));
            previous(info);
        }));
    });
}

fn payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&'static str>() {
        return (*message).to_owned();
    }

    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }

    String::from("panic payload without text")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::contain;

    #[test]
    fn a_contained_panic_keeps_its_text_and_location() {
        let line = line!() + 1;
        let panic = contain(|| panic!("injected panic {}", 7)).expect_err("the work panics");

        assert_eq!(
            panic.data(),
            json!({
                "reason": "panic",
                "message": "injected panic 7",
                "location": format!("{}:{line}:32", file!()),
            })
        );
    }

    #[test]
    fn work_that_returns_keeps_its_result() {
        assert_eq!(contain(|| 7).ok(), Some(7));
    }
}
