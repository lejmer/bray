# Summary

This summary is informative. The detailed rules include:

- [built-in declarations](built-in-declarations.md).
- [standard-library recognition](standard-library-recognition.md).
- [conformance catalog](conformance-catalog.md).

Built-in declarations have language-defined identity and contracts. Built-in behavior has no Bray body and preserves
ordinary declaration contracts.

Ambient built-in names are available without `using` when target-available. References into named built-in modules
require matching using declarations. The ambient `target` path exposes selected target properties without occupying
`std`.

Standard-library declarations are ordinary package declarations. Recognition uses their stable identity rather than
spelling and preserves ordinary import and path rules. Built-in behavior, target properties, and recognized
standard-library behavior must preserve the observable semantics specified by their rules.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Conformance catalog](conformance-catalog.md)
