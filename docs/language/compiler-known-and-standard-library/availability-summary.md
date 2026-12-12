# Availability summary

This table is an [informative summary](../conventions.md#requirements-and-explanations) of the
[compiler-known declaration](compiler-known-declarations.md), [standard-library declaration](standard-library-declarations.md),
and [recognition](standard-library-recognition.md) rules. It introduces no additional availability requirements.

| Entity kind                                                                            | Compiler can reason about it   | Available without `using`                    | Uses ordinary dependency rules      |
| -------------------------------------------------------------------------------------- | ------------------------------ | -------------------------------------------- | ----------------------------------- |
| Compiler-known scalar types                                                            | yes                            | yes, when target-available                   | no                                  |
| `string`                                                                               | yes                            | yes                                          | no                                  |
| `Range<T>`                                                                             | yes                            | yes for target-available integer `T`         | no                                  |
| `DataPointer<T>`, `FunctionPointer<F>`                                                                        | yes                            | yes                                          | no                                  |
| `DevicePointer<T>`, `Uninit<T>`, `MemoryOrder`                                             | yes                            | yes, with operations subject to target rules | no                                  |
| Compiler-known type forms                                                              | yes                            | yes, when target-available                   | no                                  |
| `Result<T, E>`, `RunResult<T>`                                                         | yes                            | yes                                          | no                                  |
| `Future<T>`, `Task<T>`                                                                 | yes                            | yes                                          | no                                  |
| `PanicReport`, `ConversionError`                                                       | yes                            | yes                                          | no                                  |
| `blocking_execution()`, `compute_execution()`, `main_thread_execution()`, `same_thread_execution()` | yes                            | yes                                          | no                                  |
| Named compiler-known modules, including `core.memory`, `core.atomic` and `core.target` | yes                            | no, a matching `using` is required           | yes                                 |
| `target` properties                                                                    | yes                            | yes                                          | no                                  |
| Compiler-known traits                                                                  | yes                            | yes, when target-available                   | no                                  |
| User implementations of compiler-known traits                                          | yes                            | only when declared in the coherence domain   | yes, for external implementations   |
| Recognized standard-library functions                                                  | yes                            | no                                           | yes                                 |
| Recognized standard-library types                                                      | yes                            | no                                           | yes                                 |
| Ordinary user declarations                                                             | according to their contracts   | only in their declaration scope              | yes                                 |

## Navigation

- [Language index](../index.md)
- [Compiler-known and standard library index](../compiler-known-and-standard-library.md)
- Previous: [Recognized standard-library operations](recognized-standard-library-operations.md)
- Next: [Conformance catalog](conformance-catalog.md)
