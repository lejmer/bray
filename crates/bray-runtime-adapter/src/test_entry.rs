use bray_runtime::native::implementation;
use bray_runtime_abi::NativeRuntimeConfiguration;

use crate::test_host;

native_adapter! {
    pub extern "C" fn bray_runtime_test_execution_configuration(
        configuration: &mut NativeRuntimeConfiguration,
    ) {
        implementation::configure_test_execution(configuration);
    }
}

native_adapter! {
    pub extern "C" fn bray_runtime_test_entry_selection(entry: u32) -> u8 {
        if !test_host::select_entry(entry) {
            return 0;
        }

        u8::from(implementation::register_host_callbacks(test_host::callbacks()).is_success())
    }
}
