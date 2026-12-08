macro_rules! define_diagnostic_runtime_roles {
    ($( $role:ident { $documentation:literal, $name:literal, $($contract:tt)* })+) => {
        /// Private execution ABI role of the Bray runtime, named in compiler and runtime diagnostics.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum DiagnosticRuntimeRole { $( #[doc = $documentation] $role, )+ }

        impl DiagnosticRuntimeRole {
            /// Every runtime role in catalog order.
            pub const ALL: [Self; [$(stringify!($role)),+].len()] = [$(Self::$role,)+];

            /// Returns the stable machine key for this role.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$role => $name,)+ }
            }
        }
    };
}

bray_runtime_abi::runtime_role_catalog!(define_diagnostic_runtime_roles);
