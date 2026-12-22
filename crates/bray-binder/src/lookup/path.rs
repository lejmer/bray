mod completion;
mod core;
mod dependency;
mod imported;
mod member;
mod owner;
mod prefix;
mod route;

pub use completion::{member_name_candidates, module_path_candidates};
pub(super) use core::classify_pattern_target;
pub use core::{NameAccess, bind_surface_path_with_member_lookup};
pub(crate) use core::{
    PathBindingContext, bind_module_path, bind_source_path, surface_lookup, visible_imported_path_root,
};
pub use dependency::{access_path_tokens, using_covers_path};
pub(crate) use dependency::{lookup_dependency_declared, module_using_access};
pub use imported::ImportedPathRoot;
pub(crate) use owner::bind_owner_path;
pub use owner::{NamedPath, bind_owner_static, bind_owner_surface_path};
pub(super) use prefix::token_reference;
pub(crate) use prefix::{lookup_surface_name_with_imports, path_references};
