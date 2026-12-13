# Availability summary

This table is an [informative summary](../conventions.md#requirements-and-explanations) of the
[compiler-known declaration](compiler-known-declarations.md), [standard-library
declaration](standard-library-declarations.md), and [recognition](standard-library-recognition.md) rules. It introduces
no additional availability requirements.

| Entity kind                                          | Available without `using`            | Dependency rules apply |
|------------------------------------------------------|--------------------------------------|------------------------|
| Compiler-known scalar types                          | yes, when target-available           | no                     |
| `string`                                             | yes                                  | no                     |
| `Range<T>`                                           | yes for target-available integer `T` | no                     |
| `DataPointer<T>`, `FunctionPointer<F>`               | yes                                  | no                     |
| `DevicePointer<T>`, `Uninit<T>`, `MemoryOrder`       | yes, operations follow target rules  | no                     |
| Compiler-known type forms                            | yes, when target-available           | no                     |
| `Result<T, E>`, `RunResult<T>`                       | yes                                  | no                     |
| `Future<T>`, `Task<T>`                               | yes                                  | no                     |
| `PanicReport`, `ConversionError`                     | yes                                  | no                     |
| `blocking_execution()`, `compute_execution()`        | yes                                  | no                     |
| `main_thread_execution()`, `same_thread_execution()` | yes                                  | no                     |
| Compiler-known modules, such as `core.memory`        | no, a matching `using` is required   | yes                    |
| `target` properties                                  | yes                                  | no                     |
| Compiler-known traits                                | yes, when target-available           | no                     |
| User implementations of compiler-known traits        | only in the coherence domain         | when external          |
| Recognized standard-library functions                | no                                   | yes                    |
| Recognized standard-library types                    | no                                   | yes                    |
| Ordinary user declarations                           | only in their declaration scope      | yes                    |

The compiler can reason about every entity in the table. It reasons about an ordinary user declaration through that
declaration's contracts.

## Navigation

- [Language index](../index.md)
- [Compiler-known and standard library index](../compiler-known-and-standard-library.md)
- Previous: [Recognized standard-library operations](recognized-standard-library-operations.md)
- Next: [Conformance catalog](conformance-catalog.md)
