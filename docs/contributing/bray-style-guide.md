# Bray source style guide

This guide defines the source style for Bray source code. It applies to the standard library, examples, tests, generated
Bray source, and other Bray code maintained in this repository. It is also the default style produced by `brayfmt`.

Style does not change program meaning. The language specification determines whether source is valid, while this guide
determines how valid source should normally be written. A project can configure formatter rules where variation is
useful, but repository source follows the defaults in this guide.

## Principles

- Prefer source that is easy to scan and review over compact source.
- Organize code around domain concepts rather than implementation status or syntax categories.
- Let syntax communicate visibility, compiler recognition, and other declaration roles instead of encoding those roles
  in names.
- Use consistent layout instead of manual visual alignment.
- Keep related declarations and statements together, and use blank lines to separate changes in purpose.
- Run `bray fmt` instead of maintaining mechanical layout by hand.

`cargo xtask style` and `cargo xtask format` format the maintained Bray sources and check their names and files. The
sections below mark what the check covers. Each message says what is wrong and names its rule. Where a rule is genuinely
unreasonable for a file, state an exemption with a reason before the module declaration:

```bray
// bray-style: allow(file-too-large, reason = "one flat table of signal numbers")
```

The rules are `declaration-name`, `file-name`, `file-too-large`, `import-order`, `module-root` and `shared-state`. An
exemption that has no effect is an error.

## Source files and modules

### Small modules

A small module should initially live in a single `<name>.bray` source file.

Name a file after the central concept it owns. The check requires a `snake_case` name that doesn't number the file. A
width in bits, as in `complex_64.bray`, doesn't count as such a number. Scenario-oriented compiled source under
`xtask/fixtures` follows the repository's [compiled-fixture filename
convention](coding-conventions.md#source-filenames) instead. This physical filename exception does not change module or
declaration names.

Prefer one production module contribution per source file and use a source module declaration for it. A closely related
test or support module can follow the production items as a braced module declaration when keeping that contribution
beside the code it exercises makes the source easier to maintain.

After the first top-level braced module declaration, keep every remaining top-level contribution braced. Do not move the
production prefix into a braced module solely to colocate a later test module.

### Splitting modules

Split a module when its source file contains distinct cohesive responsibilities. Do not wait for the size limit when a
natural conceptual split already exists.

The check rejects a production source file of more than 800 lines, unless a tool generated it. Files under a `tests`
directory have no limit, although tests should still be split when that makes them easier to navigate.

Once split, the module uses a thin `<name>.bray` root and additional source files under a same-named `<name>/`
directory.

```text
src/
|- bytes.bray
|- bytes/
|  |- buffer.bray
|  |- comparison.bray
|  `- conversion.bray
|- io.bray
`- io/
   |- buffer.bray
   |- reader.bray
   |- writer.bray
   |- print.bray
   `- platform.bray
```

The directory structure organizes source contributions. It does not create nested logical modules. Every source file
under `bytes/` in this example explicitly contributes to the same module as `bytes.bray`.

Do not create semantic modules solely to reduce file size. Modules define namespaces, visibility, and other semantic
boundaries. Files define physical organization.

### Thin module roots

The thin module root contains:

- the Braydoc comment for the module,
- the module declaration,
- directives and metadata that genuinely apply to the whole module.

The check rejects a root with any other declaration. Files contributing to the module document the declarations they own
without repeating the module-level Braydoc comment.

### Concept ownership

Organize files by cohesive domain concept, not by syntax category or implementation status. A concept file should own
its public surface, implementations, internal support declarations, and closely related constants together.

Do not separate declarations from their implementations through pairs such as `<name>.bray` and `<name>_impl.bray`. The
check rejects names that describe a role instead of a concept, such as `common` or `<name>_types`.

### Source-unit independence

Each source unit carries the `using` declarations needed to understand it. Do not use the thin root as a shared import
file unless the language semantics explicitly make an import module-wide.

Do not rely on source-file ordering. Split module contributions must remain understandable and correct independently of
filesystem enumeration or compilation order.

## Naming

The check enforces the cases below and the rules about initialisms and prefixes that follow them.

Use `PascalCase` for:

- structs and unions,
- traits,
- callable types,
- union variants,
- generic type parameters,
- named implementations.

Use `snake_case` for:

- modules and module path components,
- functions,
- named constructors,
- predicates and overload families,
- fields and parameters,
- local bindings and pattern bindings.

Use `SCREAMING_SNAKE_CASE` for constant declarations, constant-valued members, and generic constant parameters.
Conventional single-letter mathematical names such as `N` already follow this form.

Treat an initialism as a word inside a name. Prefer `IoError` and `Utf8Text` over `IOError` and `UTF8Text`.

Name declarations for the operation or concept they represent. Do not add prefixes such as `support_`, `helper_`,
`internal_`, `external_`, or `compiler_` merely to describe implementation role, visibility, or compiler-known status.
The declaration syntax and catalog metadata already communicate those properties.

Use short generic names such as `T` only when their meaning is obvious throughout the declaration. Prefer a descriptive
name such as `Sink`, `Element`, or `Error` when several generic roles appear together.

## Parameters

Parameters are named by default, and `pos` needs a reason. Use it only where a reader of the call can't mistake which
argument is which:

- The value that a function works on, such as the only argument of a conversion or the text that a function reads.
- The operands of one operation, such as `lock_order(left, right)`.
- A pair with an order that everyone expects, such as a key and its value, or the start and the end of a range.

Leave the other parameters named, even if their types differ. This applies most to sizes, offsets, flags, options, and
two values of the same type whose exchange would go unnoticed, such as a source and a destination.

```bray
trusted copy<u8>(source = input, destination = output, count = length);
let bounded: i32 = value.clamp(min = 0, max = limit);
```

A foreign declaration follows the same rules, because its parameter names aren't part of the ABI.

## Layout

`brayfmt` owns the layout of Bray source: indentation, line width, braces, spacing, line breaks, and the blank lines that
have a fixed place. Run it instead of applying layout rules by hand. Its golden tests in `crates/bray-formatter/tests/`
define each rule. When you write Bray code where the formatter doesn't run, such as in documentation, follow this
example:

```bray
module app.transfer;

using std.fs;
using std.io;

@parts(Copyable)
struct Options
{
    radix: Radix;
    width: u8;
}

/// Copies bytes from a reader to a writer.
///
/// Returns the number of bytes that were copied.
func transfer<Source, Destination>(
    source: &mut Source,
    destination: &mut Destination,
    count: usize,
    policy: TransferPolicy,
) -> Result<usize, TransferError>
    with(Source: Reader)
    with(Destination: Writer)
    requires(count > 0)
{
    let mut remaining: usize = count;

    // An empty read ends the source.
    while remaining > 0
    {
        let read: usize = source.read(count = remaining)?;

        if read == 0
        {
            break;
        }
        else
        {
            remaining = remaining - read;
        }
    }

    let options = Options
    {
        radix = Radix.Decimal,
        width = 0,
    };

    match policy.kind
    {
        case Flush { flush(destination); }
        case Keep {}
        case Report(target)
        {
            write(target, options = &options);
            flush(target);
        }
    }

    return Ok(count - remaining);
}
```

The formatter keeps the tokens of a file, their order, and most of the blank lines. A string literal over several lines
moves with the line that it starts on, which does not change its value. The rest of this section covers what
it leaves to you.

### Order of declarations

Do not impose a universal alphabetical or declaration-kind order on ordinary declarations. Keep a public operation near
its supporting types and implementations when that makes the concept easier to follow.

Use the required modifier order defined for a declaration form. Module modifiers use `trusted` before visibility. Where
the language does not define an order, keep modifiers in a stable order within the surrounding API rather than changing
the order declaration by declaration.

### Paragraphs

Inside an executable block, use blank lines as semantic paragraph boundaries. Keep setup together, separate validation
from the work it guards, and separate a final returned expression from the statements that prepare it. Do not put a
blank line between near-identical statements that form one conceptual group.

Inside a declaration body, keep a homogeneous run of fields or variants together. Use one blank line between groups that
serve different purposes.

### Trailing commas

End the last entry of a wrapped comma-separated list, a struct construction, or an overload with a comma where the
grammar permits one. In a short inline list, use a trailing comma only when it expresses a grammatical distinction, such
as a single-element tuple.

## Statements and expressions

Do not add a semicolon after a block-shaped expression used directly as a block item.

Prefer early returns when they keep the successful path clear. Avoid unnecessary nested conditionals when combining
conditions or using `else if` preserves evaluation order, scope, lifecycle behavior, and comments.

Use an unqualified union variant when the expected type makes the union unambiguous, such as `return Ok(value);`. Use an
explicit path such as `Result.Ok(value)` when context does not determine the union or the qualification materially
improves clarity. The leading-dot form remains available where its expected-type shorthand is useful, but it is not the
default spelling when an unqualified variant is clear.

Use a string literal over several lines, with three quotes, when the text itself has several lines. Keep `\n` for a
single line break in a short text.

Inside a type and its implementations, write `Self` for the type itself, as in `Self(value)` and `Self.parse(text)`. The
code then stays right when the type gets another name or more generic parameters.

Use `value matches Pattern(_)` to assert a variant or structural shape. Use `if let` or `while let` when the successful
body needs a matched part.

```bray
assert(result matches Ok(_));

if let Ok(value) = result
{
    inspect(value);
}
```

## Comments and Braydoc

Use comments to explain intent, constraints, invariants, and decisions that the code does not make clear. Do not narrate
the code mechanically.

Put one space after `//` in an ordinary line comment, because the formatter does not change comment text. Keep a
trailing line comment on the same line only when it is short and directly documents that line. Otherwise, place it on
the preceding line at the indentation of the code it documents.

Place a declaration's Braydoc comment before its directives. The module Braydoc comment belongs in the thin module root.

Document public APIs in terms of purpose, observable behavior, caller obligations, and failure conditions. Do not expose
internal storage or implementation mechanics unless they materially affect callers.

## Fields

Mark a field `internal` unless users of the type should read it. Code can change an atomic value and reach a guarded
value through a shared borrow, so a program could change a public field of such a type by accident and break what the
functions of the type rely on. The check reports these fields of public types outside of tests.

## Construction APIs

Use a primary constructor when an operation exists to produce a value of one concrete type. Use a named constructor when
the type has an alternate construction path that benefits from a descriptive name. Do not wrap a constructor in a global
factory function solely to avoid constructor syntax.

Express fallibility through the constructor's result type. The check rejects a constructor named with a `try_` prefix.

Keep an operation as a function when its primary meaning is acquisition, conversion, or another domain action rather
than the construction of its returned representation. Process-global stream access and text decoding are examples of
operations that should remain functions.

Use named arguments when they distinguish several similar values or make a call's policy clear. Positional arguments
remain appropriate when their meaning is obvious from the operation and surrounding expression.

## Formatter boundary

`brayfmt` owns mechanical source layout. It does not rename declarations, reorganize modules, reorder conceptually
significant declarations, or make semantic API decisions.

An explicitly enabled syntax rewrite may change syntax only when it can prove that program behavior, scope, lifecycle
behavior, control flow, and comment ownership remain unchanged. If the proof is unavailable, the formatter leaves the
source unchanged.

Malformed source and parser recovery regions remain byte-exact rather than being partially reformatted.

The formatter preserves the first LF or CRLF line-ending style found in an existing source file. New source should use
LF unless a project requires CRLF. Every nonempty source file ends with one line ending.
