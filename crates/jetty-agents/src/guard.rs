//! The panic guard around every adapter call.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Runs `f`, turning a panic into `None` (logged with the call's label and the panic message): a
/// misbehaving adapter loses its terminal, never the host (standards §2, panics).
pub(crate) fn guarded<R>(what: &str, f: impl FnOnce() -> R) -> Option<R> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => Some(r),
        Err(payload) => {
            tracing::error!(what, message = message(&*payload), "agent adapter panicked");
            None
        }
    }
}

/// The text a panic carried, or a note that it was not text.
fn message(payload: &(dyn Any + Send)) -> &str {
    if let Some(s) = payload.downcast_ref::<&str>() {
        s
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s
    } else {
        "(the panic payload was not text)"
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{panic_any, resume_unwind};

    use super::*;

    fn payload_of(f: impl FnOnce() + std::panic::UnwindSafe) -> Box<dyn Any + Send> {
        catch_unwind(f).unwrap_err()
    }

    #[test]
    fn a_str_or_string_payload_is_the_message() {
        assert_eq!(message(&*payload_of(|| panic!("literal"))), "literal");
        let n = 3;
        assert_eq!(
            message(&*payload_of(|| panic!("formatted {n}"))),
            "formatted 3"
        );
    }

    #[test]
    fn another_payload_is_said_not_to_be_text() {
        assert_eq!(
            message(&*payload_of(|| panic_any(7_u8))),
            "(the panic payload was not text)"
        );
    }

    #[test]
    fn a_panic_is_none_and_a_value_is_some() {
        assert_eq!(guarded("ok", || 5), Some(5));
        assert_eq!(
            guarded("boom", || -> u8 { resume_unwind(Box::new("x")) }),
            None
        );
    }
}
