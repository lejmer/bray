//! Reference runtime artifact packaging and conformance.

mod archive;
mod bootstrap;
mod command;
mod entry_smoke;
mod execution;
mod native_index;
mod native_link;
mod numeric;
mod observation_smoke;
mod package_tests;
mod product_fixture;
mod provenance;
mod reuse;
mod schedule;
mod smoke;
mod synchronous;

pub(crate) use bootstrap::{check_source, standard_library_directory};
pub(crate) use command::{Package, build_for_readiness, readiness_directory, run};
