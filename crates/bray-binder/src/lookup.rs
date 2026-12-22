mod access;
mod binding;
mod category;
mod diagnostic;
mod implementation;
mod path;
mod pattern;
#[cfg(test)]
mod test_support;

pub use access::{can_access_symbol, check_member_access, using_scope_contains};
pub(crate) use binding::{combine_name_lookups, lookup_surface_name, lookup_unqualified_name};
pub(crate) use category::{ResolvedName, ResolvedTypeName, ResolvedValueName, classify_type};
pub(crate) use diagnostic::{NameReference, lookup_diagnostic, runtime_value_diagnostic, unresolved_name};
pub use implementation::{BoundImplementationUsing, bind_implementation_using, bind_named_trait_implementation_path};
pub use path::{
    ImportedPathRoot, NameAccess, NamedPath, access_path_tokens, bind_owner_static, bind_owner_surface_path,
    bind_surface_path_with_member_lookup, member_name_candidates, module_path_candidates, using_covers_path,
};
pub(crate) use path::{
    PathBindingContext, bind_module_path, bind_owner_path, bind_source_path, lookup_dependency_declared,
    lookup_surface_name_with_imports, module_using_access, path_references, surface_lookup, visible_imported_path_root,
};
