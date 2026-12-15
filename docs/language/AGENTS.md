# Writing in the language specification

When writing in the language specification, keep the prose compiler and implementation agnostic. Never mention the
compiler or any part of an implementation, such as an optimizer, code generation, a linker, a toolchain or diagnostics.
Keep the prose focused on the language specification itself.

State rules about programs, such as "is rejected" or "is provable", without naming who checks them. Name a conforming
implementation only for a duty, as [conventions](conventions.md#validity-execution-and-implementation) defines it. Do
not write "the implementation" for it, because that phrase names `impl` declarations. Say built-in for declarations and
behavior that the language supplies.

The documentation tests reject links outside the repository and repository paths that Git does not track.
