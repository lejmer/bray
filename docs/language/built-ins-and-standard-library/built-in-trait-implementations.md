# Built-in trait implementations

Built-in traits can be implemented by ordinary packages when the trait contract permits it.

An implementation of a built-in trait is still an ordinary implementation declaration.

It participates in a coherence domain only when it is declared in that domain or explicitly imported into it according
to implementation coherence rules.

A package dependency does not silently activate dependency implementations for built-in traits.

The compiler recognizes the trait identity and member contracts.

It does not infer implementations from names, structure, or similar-looking members.

Implementations of built-in traits obey ordinary implementation visibility, coherence, overload-family, import,
ownership, borrowing, contract, and target availability rules.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Previous: [Built-in surface](built-in-surface.md)
- Next: [Standard-library declarations](standard-library-declarations.md)
