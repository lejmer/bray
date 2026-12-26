use std::cell::RefCell;
use std::ffi::{CStr, c_void};

use inkwell::llvm_sys::LLVMDiagnosticSeverity;
use inkwell::llvm_sys::core::{
    LLVMContextSetDiagnosticHandler, LLVMDisposeMessage, LLVMGetDiagInfoDescription, LLVMGetDiagInfoSeverity,
};
use inkwell::llvm_sys::prelude::LLVMDiagnosticInfoRef;
use inkwell::module::Module;

/// Runs an LLVM operation on `module` and returns its result with the first error that LLVM reported meanwhile.
#[expect(unsafe_code, reason = "Inkwell 0.11.0 does not expose the diagnostic handler of a context")]
pub(crate) fn collect_errors<T>(module: &Module<'_>, operation: impl FnOnce() -> T) -> (T, Option<String>) {
    let error = RefCell::new(None::<String>);
    let context = module.get_context().raw();

    // SAFETY: `error` outlives the handler, which is removed before this function returns. A context runs on one thread.
    unsafe {
        LLVMContextSetDiagnosticHandler(context, Some(record_error), std::ptr::from_ref(&error).cast_mut().cast());
    }

    let result = operation();

    // SAFETY: The context is alive, because the module borrows it.
    unsafe {
        LLVMContextSetDiagnosticHandler(context, None, std::ptr::null_mut());
    }

    (result, error.into_inner())
}

#[expect(unsafe_code, reason = "LLVM passes the diagnostic and the collected error as raw pointers")]
extern "C" fn record_error(diagnostic: LLVMDiagnosticInfoRef, error: *mut c_void) {
    // SAFETY: LLVM passes a live diagnostic together with the pointer that `collect_errors` registered.
    let (severity, error) = unsafe { (LLVMGetDiagInfoSeverity(diagnostic), &*error.cast::<RefCell<Option<String>>>()) };

    if severity != LLVMDiagnosticSeverity::LLVMDSError || error.borrow().is_some() {
        return;
    }

    // SAFETY: LLVM returns an owned string that ends with a zero byte. It is copied before it is released.
    let description = unsafe {
        let description = LLVMGetDiagInfoDescription(diagnostic);
        let text = CStr::from_ptr(description).to_string_lossy().into_owned();

        LLVMDisposeMessage(description);

        text
    };

    *error.borrow_mut() = Some(description);
}
