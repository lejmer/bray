# Overview

Bray distinguishes built-in declarations from ordinary standard-library declarations by how they enter name resolution
and how their contracts are identified.

A built-in declaration has a language-defined contract. Built-in names supplied in the ambient scope are available
without `using`, subject to target availability. References into named built-in modules, such as `core.memory`, require
a matching `using` under the ordinary cross-module dependency rules.

Standard-library declarations are ordinary declarations supplied by standard-library packages. They must be visible
through normal import and path rules before source code can use them. Selected declarations are recognized by stable
identity. Recognition neither makes them ambient nor gives a declaration with the same spelling in another package the
same contract.

This distinction keeps the language core small while giving selected library contracts a precise language-defined
meaning. The [recognition rules](standard-library-recognition.md) define how identity establishes those contracts.

## Navigation

- [Language index](../index.md)
- [Built-in and standard library index](../built-ins-and-standard-library.md)
- Next: [Built-in declarations](built-in-declarations.md)
