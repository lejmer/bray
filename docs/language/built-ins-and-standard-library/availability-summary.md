# Availability summary

This table is an [informative summary](../conventions.md#requirements-and-explanations) of the [built-in
declaration](built-in-declarations.md), [standard-library declaration](standard-library-declarations.md), and
[recognition](standard-library-recognition.md) rules. It introduces no additional availability requirements.

| Entity kind                                          | Available without `using`            | Dependency rules apply |
|------------------------------------------------------|--------------------------------------|------------------------|
| Built-in scalar types | yes, when target-available | no |
| `string`                                             | yes                                  | no                     |
| `Range<T>`                                           | yes for target-available integer `T` | no                     |
| `DataPointer<T>`, `FunctionPointer<F>`               | yes                                  | no                     |
| `DevicePointer<T>`, `Uninit<T>`, `MemoryOrder`       | yes, operations follow target rules  | no                     |
| Built-in type forms | yes, when target-available | no |
| `Result<T, E>`, `RunResult<T>`                       | yes                                  | no                     |
| `Future<T>`, `Task<T>`                               | yes                                  | no                     |
| `PanicReport`, `ConversionError`                     | yes                                  | no                     |
| `main_thread_execution()`, `same_thread_execution()` | yes                                  | no                     |
| Type conditions, such as `transferable<T>()`         | yes                                  | no                     |
| Built-in modules, such as `core.memory` | no, a matching `using` is required | yes |
| `target` properties                                  | yes                                  | no                     |
| Built-in traits                                      | yes, when target-available           | no                     |
| Built-in implementations, such as `u32(Equatable<u32>)` | yes, in every coherence domain    | no                     |
| User implementations of built-in traits              | only in the coherence domain         | when external          |
| Recognized standard-library functions                | no                                   | yes                    |
| Recognized standard-library types                    | no                                   | yes                    |
| Ordinary user declarations                           | only in their declaration scope      | yes                    |

Checking uses the contracts of every entity in the table. For an ordinary user declaration, these are the declaration's
own contracts.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Recognized standard-library operations](recognized-standard-library-operations.md)
- Next: [Conformance catalog](conformance-catalog.md)
