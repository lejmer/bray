# use-bray-language reference coverage

This fixture maps every nonterminal in `docs/language/syntax-grammar.ebnf` to the use-bray-language reference whose
domain covers the form, and to an excerpt of a `bray` example in that reference that shows it. The documentation tests
check that every nonterminal has one row in grammar order, that the reference exists and is not a grammar index, and that
the excerpt occurs in one example of the reference. Whitespace differences, including line breaks, do not matter.

A form whose only use is rejected has a `rejected` row. Its excerpt must come from a block whose first line is a
`// Rejected:` comment, and an ordinary row never matches such a block.

When the syntax grammar changes, update this fixture and the reference examples in the same change.

## Compilation unit

| Grammar nonterminal | Reference                 | Example         |
|---------------------|---------------------------|-----------------|
| `compilation-unit`  | `modules-and-packages.md` | `module codec;` |

## Source units

| Grammar nonterminal              | Reference                 | Example         |
|----------------------------------|---------------------------|-----------------|
| `source-unit`                    | `modules-and-packages.md` | `module codec;` |
| `source-unit-module-declaration` | `modules-and-packages.md` | `module api;`   |

## Module declarations

| Grammar nonterminal        | Reference                 | Example                                                    |
|----------------------------|---------------------------|------------------------------------------------------------|
| `block-module-declaration` | `modules-and-packages.md` | `module codec.model { struct Metadata { version: u32; } }` |
| `module-body`              | `modules-and-packages.md` | `{ struct Metadata { version: u32; } }`                    |
| `module-item`              | `modules-and-packages.md` | `using codec;`                                             |
| `module-path`              | `modules-and-packages.md` | `internal module codec.detail;`                            |

## Declaration contexts

| Grammar nonterminal        | Reference         | Example                                                   |
|----------------------------|-------------------|-----------------------------------------------------------|
| `module-level-declaration` | `declarations.md` | `const VERSION: usize = 1;`                               |
| `type-member-declaration`  | `declarations.md` | `func current() -> &T { return &self.value; }`            |
| `trait-member-declaration` | `declarations.md` | `func length() -> usize;`                                 |
| `block-level-declaration`  | `declarations.md` | `let bounded: usize = clamp(value, limit = LOCAL_LIMIT);` |

## Module directives

| Grammar nonterminal | Reference                 | Example                      |
|---------------------|---------------------------|------------------------------|
| `module-directives` | `modules-and-packages.md` | `@test`                      |
| `module-directive`  | `modules-and-packages.md` | `@test`                      |
| `directive-marker`  | `modules-and-packages.md` | `@test`                      |
| `target-directive`  | `modules-and-packages.md` | `@target(target.atomic.U64)` |
| `test-directive`    | `testing.md`              | `@test`                      |

## Module modifiers

| Grammar nonterminal   | Reference                | Example                            |
|-----------------------|--------------------------|------------------------------------|
| `module-modifiers`    | `declarations.md`        | `trusted internal`                 |
| `trusted-modifier`    | `contracts-and-trust.md` | `trusted module contract_example;` |
| `visibility-modifier` | `declarations.md`        | `internal mut`                     |

## Using and export declarations

| Grammar nonterminal  | Reference                 | Example                |
|----------------------|---------------------------|------------------------|
| `using-declaration`  | `modules-and-packages.md` | `using codec;`         |
| `export-declaration` | `modules-and-packages.md` | `export codec.Packet;` |

## Paths

| Grammar nonterminal | Reference                 | Example       |
|---------------------|---------------------------|---------------|
| `path`              | `modules-and-packages.md` | `codec.model` |

## Expression roots and precedence structure

| Grammar nonterminal                   | Reference                    | Example                                                     |
|---------------------------------------|------------------------------|-------------------------------------------------------------|
| `expression`                          | `expressions.md`             | `0..4`                                                      |
| `assignment-expression`               | `expressions.md`             | `scalar = 1`                                                |
| `assignment-continuation`             | `expressions.md`             | `index += 1`                                                |
| `assignment-operator`                 | `expressions.md`             | `bits ^= 2`                                                 |
| `non-assignment-expression`           | `expressions.md`             | `value + 1`                                                 |
| `range-expression`                    | `expressions.md`             | `0..4`                                                      |
| `range-bound-expression`              | `expressions.md`             | `0..4`                                                      |
| `condition-expression`                | `expressions.md`             | `if value < 0 { continue; }`                                |
| `assignable-expression`               | `expressions.md`             | `scalar = 1`                                                |
| `logical-or-expression`               | `expressions.md`             | `true \|\| false && true`                                   |
| `logical-and-expression`              | `expressions.md`             | `false && true`                                             |
| `comparison-expression`               | `expressions.md`             | `value < 0`                                                 |
| `bitwise-or-expression`               | `expressions.md`             | `bits \| 1`                                                 |
| `bitwise-xor-expression`              | `expressions.md`             | `(bits \| 1) ^ bits & 3`                                    |
| `bitwise-and-expression`              | `expressions.md`             | `bits & 3`                                                  |
| `shift-expression`                    | `expressions.md`             | `bits << 1`                                                 |
| `additive-expression`                 | `expressions.md`             | `value + 1`                                                 |
| `multiplicative-expression`           | `expressions.md`             | `1 * 4`                                                     |
| `unary-expression`                    | `expressions.md`             | `~bits`                                                     |
| `exponentiation-expression`           | `expressions.md`             | `scalar ** 2`                                               |
| `postfix-expression`                  | `expressions.md`             | `retry()`                                                   |
| `access-expression`                   | `expressions.md`             | `self.value`                                                |
| `access-root-expression`              | `expressions.md`             | `self.value`                                                |
| `internal-access-expression`          | `expressions.md`             | `internal expression_example.detail.limit`                  |
| `grouped-access-expression`           | `expressions.md`             | `(point).x`                                                 |
| `access-postfix-operation`            | `expressions.md`             | `.join`                                                     |
| `member-access-operation`             | `expressions.md`             | `.join`                                                     |
| `member-selector`                     | `expressions.md`             | `.join`                                                     |
| `element-index-operation`             | `expressions.md`             | `[index]`                                                   |
| `primary-expression`                  | `expressions.md`             | `0xff`                                                      |
| `access-primary-expression`           | `expressions.md`             | `bits`                                                      |
| `postfix-operation`                   | `expressions.md`             | `(id)`                                                      |
| `call-operation`                      | `callables.md`               | `("10")`                                                    |
| `slice-index-operation`               | `expressions.md`             | `[..]`                                                      |
| `slice-selector`                      | `expressions.md`             | `[..]`                                                      |
| `nullable-propagation-operation`      | `expressions.md`             | `find_user(id)?`                                            |
| `conversion-operation`                | `conversions.md`             | `as i64`                                                    |
| `trait-qualified-member-operation`    | `types.md`                   | `A(Iterator).Element`                                       |
| `full-struct-construction-expression` | `expressions.md`             | `Point { x = 1.0, y = 2.0, }`                               |
| `literal-expression`                  | `expressions.md`             | `0xff`                                                      |
| `boolean-literal`                     | `expressions.md`             | `true`                                                      |
| `unit-expression`                     | `expressions.md`             | `unit`                                                      |
| `absence-expression`                  | `expressions.md`             | `none`                                                      |
| `grouped-expression`                  | `expressions.md`             | `(point)`                                                   |
| `leading-dot-variant-expression`      | `expressions.md`             | `.Empty`                                                    |
| `borrow-expression`                   | `ownership-and-borrowing.md` | `&pair`                                                     |
| `trust-boundary-expression`           | `contracts-and-trust.md`     | `trusted readable_byte(pointer)`                            |
| `assertion-expression`                | `contracts-and-trust.md`     | `assert(length <= capacity)`                                |
| `result-propagation-expression`       | `expressions.md`             | `try result`                                                |
| `catch-expression`                    | `expressions.md`             | `catch { let user: User = parse_user(input); yield user; }` |
| `await-expression`                    | `async-and-concurrency.md`   | `await pending`                                             |
| `with-expression`                     | `lifecycle.md`               | `with transaction: Transaction = database`                  |

## Completion expressions

| Grammar nonterminal   | Reference        | Example                         |
|-----------------------|------------------|---------------------------------|
| `yield-expression`    | `expressions.md` | `yield`                         |
| `return-expression`   | `expressions.md` | `return`                        |
| `panic-expression`    | `expressions.md` | `panic("zero is not accepted")` |
| `break-expression`    | `expressions.md` | `break`                         |
| `continue-expression` | `expressions.md` | `continue`                      |

## Argument lists

| Grammar nonterminal            | Reference      | Example         |
|--------------------------------|----------------|-----------------|
| `argument-list`                | `callables.md` | `("10")`        |
| `argument-sequence`            | `callables.md` | `(text, radix)` |
| `positional-argument-sequence` | `callables.md` | `(text, radix)` |
| `named-argument-sequence`      | `callables.md` | `(amount = 2)`  |
| `positional-argument`          | `callables.md` | `(text, radix)` |
| `named-argument`               | `callables.md` | `index = 1`     |

## Struct construction bodies

| Grammar nonterminal                            | Reference        | Example                 |
|------------------------------------------------|------------------|-------------------------|
| `struct-construction-body`                     | `expressions.md` | `{ x = 1.0, y = 2.0, }` |
| `struct-field-initializer-sequence`            | `expressions.md` | `{ x = 1.0, y = 2.0, }` |
| `struct-field-initializer`                     | `expressions.md` | `x = 1.0`               |
| `expected-type-struct-construction-expression` | `expressions.md` | `{ x = 1.0, y = 2.0, }` |

## Type-form construction expressions

| Grammar nonterminal                 | Reference        | Example     |
|-------------------------------------|------------------|-------------|
| `type-form-construction-expression` | `expressions.md` | `box(full)` |
| `box-construction-expression`       | `expressions.md` | `box(full)` |

## Tuple expressions

| Grammar nonterminal     | Reference        | Example      |
|-------------------------|------------------|--------------|
| `tuple-expression`      | `expressions.md` | `(integer,)` |
| `tuple-expression-tail` | `expressions.md` | `(integer,)` |

## Array expressions

| Grammar nonterminal                 | Reference        | Example                                       |
|-------------------------------------|------------------|-----------------------------------------------|
| `array-expression`                  | `expressions.md` | `[0; 4]`                                      |
| `element-array-expression`          | `expressions.md` | `[1, 2, 3]`                                   |
| `array-element-sequence`            | `expressions.md` | `[1, 2, 3]`                                   |
| `repeated-element-array-expression` | `expressions.md` | `[0; 4]`                                      |
| `array-generator-expression`        | `expressions.md` | `[ each value in 0..4 { yield value * 2; } ]` |

## Generator expressions

| Grammar nonterminal              | Reference        | Example                                                     |
|----------------------------------|------------------|-------------------------------------------------------------|
| `general-generator-expression`   | `expressions.md` | `{ each value in move tested_values { yield value > 0; } }` |
| `generator-iteration-expression` | `expressions.md` | `each value in 0..4 { yield value * 2; }`                   |

## Block expressions

| Grammar nonterminal         | Reference        | Example                                                                 |
|-----------------------------|------------------|-------------------------------------------------------------------------|
| `block-expression`          | `expressions.md` | `{ break; }`                                                            |
| `block-item`                | `expressions.md` | `break;`                                                                |
| `block-shaped-expression`   | `expressions.md` | `match consume shape { case Circle(center = _, radius = value) { yield` |
| `sequenced-expression`      | `expressions.md` | `break;`                                                                |
| `local-binding-declaration` | `patterns.md`    | `let value: i32 = 1;`                                                   |
| `discard-statement`         | `patterns.md`    | `_ = unit;`                                                             |

## Control-flow expressions

| Grammar nonterminal      | Reference        | Example                                                                 |
|--------------------------|------------------|-------------------------------------------------------------------------|
| `conditional-expression` | `expressions.md` | `if value < 0 { continue; }`                                            |
| `conditional-test`       | `expressions.md` | `if value < 0 { continue; }`                                            |
| `binding-condition`      | `expressions.md` | `if let Ok(value) = result && ready(value)`                             |
| `conditional-else`       | `expressions.md` | `else { yield from_block; }`                                            |
| `match-expression`       | `expressions.md` | `match consume shape { case Circle(center = _, radius = value) { yield` |
| `match-subject`          | `expressions.md` | `shape`                                                                 |
| `match-body`             | `expressions.md` | `{ case Circle(center = _, radius = value) { yield value; } case`       |
| `match-arm`              | `expressions.md` | `case Rectangle(..) \| Empty { yield 0.0; }`                            |
| `while-expression`       | `expressions.md` | `while remaining > 0 { remaining -= 1; }`                               |
| `for-expression`         | `expressions.md` | `for value in mut values { update(value); }`                            |
| `iteration-source`       | `expressions.md` | `0..4`                                                                  |
| `iteration-source-mode`  | `expressions.md` | `for value in mut values { update(value); }`                            |
| `loop-expression`        | `expressions.md` | `loop { break; }`                                                       |

## Pattern roots

| Grammar nonterminal                          | Reference                | Example                                                             |
|----------------------------------------------|--------------------------|---------------------------------------------------------------------|
| `irrefutable-pattern`                        | `patterns.md`            | `file`                                                              |
| `case-pattern`                               | `patterns.md`            | `2.0i`                                                              |
| `irrefutable-pattern-primary`                | `patterns.md`            | `file`                                                              |
| `case-pattern-primary`                       | `patterns.md`            | `2.0i`                                                              |
| `shared-pattern-primary`                     | `patterns.md`            | `_`                                                                 |
| `irrefutable-recursive-pattern`              | `patterns.md`            | `(only,)`                                                           |
| `case-recursive-pattern`                     | `patterns.md`            | `.Failed(code = code, ..)`                                          |
| `discard-pattern`                            | `patterns.md`            | `_`                                                                 |
| `mutable-binding-pattern`                    | `patterns.md`            | `mut counter`                                                       |
| `literal-pattern`                            | `patterns.md`            | `2.0i`                                                              |
| `nullable-absent-pattern`                    | `patterns.md`            | `none`                                                              |
| `irrefutable-nullable-present-pattern`       | `patterns.md`            | rejected `let ?value = maybe;`                                      |
| `case-nullable-present-pattern`              | `patterns.md`            | `?{ id, name, .. }`                                                 |
| `irrefutable-box-pattern`                    | `patterns.md`            | `box(message)`                                                      |
| `case-box-pattern`                           | `patterns.md`            | `box(Envelope { header, .. })`                                      |
| `leading-dot-irrefutable-pattern`            | `patterns.md`            | `.Sample(sensor, value = measured)`                                 |
| `leading-dot-case-pattern`                   | `patterns.md`            | `.Failed(code = code, ..)`                                          |
| `path-irrefutable-pattern`                   | `patterns.md`            | `Point { x, y }`                                                    |
| `path-case-pattern`                          | `patterns.md`            | `Event.Idle`                                                        |
| `path-irrefutable-pattern-continuation`      | `patterns.md`            | `Point { x, y }`                                                    |
| `path-case-pattern-continuation`             | `patterns.md`            | `Ok(_)`                                                             |
| `expected-type-irrefutable-product-pattern`  | `patterns.md`            | `{ id, name, .. }`                                                  |
| `expected-type-case-product-pattern`         | `patterns.md`            | `{ id, .. }`                                                        |
| `grouped-irrefutable-pattern`                | `patterns.md`            | `(grouped)`                                                         |
| `grouped-case-pattern`                       | `patterns.md`            | `(Loaded(value) \| Cached(value))`                                  |
| `irrefutable-tuple-pattern`                  | `patterns.md`            | `(only,)`                                                           |
| `irrefutable-tuple-pattern-tail`             | `patterns.md`            | `(only,)`                                                           |
| `case-tuple-pattern`                         | `patterns.md`            | `(_, _)`                                                            |
| `case-tuple-pattern-tail`                    | `patterns.md`            | `(_, _)`                                                            |
| `irrefutable-array-pattern`                  | `patterns.md`            | `[head, ..]`                                                        |
| `irrefutable-array-pattern-entry-sequence`   | `patterns.md`            | `[head, ..]`                                                        |
| `irrefutable-array-pattern-entry`            | `patterns.md`            | `[head, ..]`                                                        |
| `case-array-pattern`                         | `patterns.md`            | `[0, ..]`                                                           |
| `case-array-pattern-entry-sequence`          | `patterns.md`            | `[0, ..]`                                                           |
| `case-array-pattern-entry`                   | `patterns.md`            | `[0, ..]`                                                           |
| `irrefutable-product-pattern-body`           | `patterns.md`            | `Point { x, y }`                                                    |
| `irrefutable-product-pattern-entry-sequence` | `patterns.md`            | `Point { x, y }`                                                    |
| `irrefutable-product-pattern-entry`          | `patterns.md`            | `Point { x, y }`                                                    |
| `product-field-irrefutable-pattern`          | `patterns.md`            | `Point { x, y = vertical }`                                         |
| `case-product-pattern-body`                  | `patterns.md`            | `{ id, .. }`                                                        |
| `case-product-pattern-entry-sequence`        | `patterns.md`            | `{ id, .. }`                                                        |
| `case-product-pattern-entry`                 | `patterns.md`            | `{ id, .. }`                                                        |
| `product-field-case-pattern`                 | `patterns.md`            | `{ id, name = "root", .. }`                                         |
| `irrefutable-payload-pattern-body`           | `patterns.md`            | `.Sample(sensor, value = measured)`                                 |
| `irrefutable-payload-pattern-entry-sequence` | `patterns.md`            | `.Sample(sensor, value = measured)`                                 |
| `irrefutable-payload-pattern-entry`          | `patterns.md`            | `.Sample(sensor, value = measured)`                                 |
| `named-irrefutable-payload-pattern`          | `patterns.md`            | `.Sample(sensor, value = measured)`                                 |
| `case-payload-pattern-body`                  | `patterns.md`            | `Ok(_)`                                                             |
| `case-payload-pattern-entry-sequence`        | `patterns.md`            | `Data(_, ..)`                                                       |
| `case-payload-pattern-entry`                 | `patterns.md`            | `Ok(_)`                                                             |
| `named-case-payload-pattern`                 | `patterns.md`            | `.Failed(code = code, ..)`                                          |
| `remaining-pattern`                          | `patterns.md`            | `[0, ..]`                                                           |
| `constant-expression`                        | `declarations.md`        | `const VERSION: usize = 1;`                                         |
| `predicate-expression`                       | `contracts-and-trust.md` | `requires(offset <= length)`                                        |
| `guard-expression`                           | `patterns.md`            | `case Data(payload, ..) when payload.is_ready() { yield payload; }` |
| `comparison-operator`                        | `expressions.md`         | `value < 0`                                                         |
| `shift-operator`                             | `expressions.md`         | `bits << 1`                                                         |
| `additive-operator`                          | `expressions.md`         | `value + 1`                                                         |
| `multiplicative-operator`                    | `expressions.md`         | `1 * 4`                                                             |
| `unary-operator`                             | `expressions.md`         | `~bits`                                                             |

## Type expressions

| Grammar nonterminal               | Reference                    | Example                       |
|-----------------------------------|------------------------------|-------------------------------|
| `type-expression`                 | `types.md`                   | `Heap`                        |
| `prefix-type-expression`          | `types.md`                   | `&Self`                       |
| `borrow-type-expression`          | `ownership-and-borrowing.md` | `&[u8]`                       |
| `box-type-expression`             | `types.md`                   | `box Self`                    |
| `view-type-expression`            | `types.md`                   | `view Sink`                   |
| `callable-type-expression`        | `types.md`                   | `func(pos value: i32) -> i32` |
| `postfix-type-expression`         | `types.md`                   | `Range<i32>`                  |
| `type-postfix-operation`          | `types.md`                   | `Value?`                      |
| `nullable-type-operation`         | `types.md`                   | `Value?`                      |
| `inherent-type-member-operation`  | `types.md`                   | `Sequence<u8>.Cursor`         |
| `qualified-type-member-operation` | `types.md`                   | `I(Iterator).Element`         |
| `type-primary-expression`         | `types.md`                   | `Heap`                        |
| `self-type-expression`            | `types.md`                   | `Self`                        |
| `unit-type-expression`            | `types.md`                   | `unit`                        |
| `grouped-type-expression`         | `types.md`                   | `(Value)`                     |
| `tuple-type-expression`           | `types.md`                   | `(Value,)`                    |
| `tuple-type-tail`                 | `types.md`                   | `(Value,)`                    |
| `slice-type-expression`           | `types.md`                   | `[u8]`                        |
| `array-type-expression`           | `types.md`                   | `[T; N]`                      |
| `array-extent`                    | `types.md`                   | `[T; N]`                      |
| `trait-application`               | `types.md`                   | `Sink`                        |
| `generic-argument-list`           | `types.md`                   | `<u8>`                        |
| `generic-argument-sequence`       | `types.md`                   | `<Value, Error>`              |
| `generic-argument`                | `types.md`                   | `Vec2`                        |
| `type-form-argument-list`         | `types.md`                   | `[Heap]`                      |
| `type-form-argument-sequence`     | `types.md`                   | `box[Heap] Node`              |
| `type-form-argument`              | `types.md`                   | `Heap`                        |

## Typed identifiers and type annotations

| Grammar nonterminal | Reference         | Example    |
|---------------------|-------------------|------------|
| `typed-identifier`  | `declarations.md` | `N: usize` |
| `type-annotation`   | `declarations.md` | `: &T`     |

## Callable parameters

| Grammar nonterminal   | Reference      | Example                                          |
|-----------------------|----------------|--------------------------------------------------|
| `parameter-list`      | `callables.md` | `(pos value: T)`                                 |
| `variadic-parameter`  | `callables.md` | `(pos format: DataPointer<std.ffi.c.Char>, ...)` |
| `parameter-sequence`  | `callables.md` | `(pos left: i32, pos right: i32)`                |
| `parameter`           | `callables.md` | `index: usize`                                   |
| `parameter-modifiers` | `callables.md` | `pos mut`                                        |
| `parameter-modifier`  | `callables.md` | `pos mut`                                        |
| `parameter-default`   | `callables.md` | `amount: i32 = 1`                                |

## Callable contract clauses

| Grammar nonterminal                    | Reference                    | Example                                                        |
|----------------------------------------|------------------------------|----------------------------------------------------------------|
| `callable-contract-clauses`            | `contracts-and-trust.md`     | `func guarded_identity(pos value: bool) -> bool when(value) {` |
| `callable-contract-clause`             | `contracts-and-trust.md`     | `requires(offset <= length)`                                   |
| `executes-clause`                      | `contracts-and-trust.md`     | `executes(pure, total)`                                        |
| `when-clause`                          | `contracts-and-trust.md`     | `when(value) { executes(pure, total) ensures(result) }`        |
| `guarded-guarantee-clause`             | `contracts-and-trust.md`     | `when(value) { executes(pure, total) ensures(result) }`        |
| `requires-clause`                      | `contracts-and-trust.md`     | `requires(offset <= length)`                                   |
| `ensures-clause`                       | `contracts-and-trust.md`     | `ensures(result)`                                              |
| `with-clause`                          | `contracts-and-trust.md`     | `with(T: Copyable, N > 0)`                                     |
| `uses-clause`                          | `callables.md`               | `uses(raw_memory)`                                             |
| `borrows-clause`                       | `ownership-and-borrowing.md` | `borrows(first, second)`                                       |
| `writes-clause`                        | `callables.md`               | `writes(counter.value, log.length)`                            |
| `access-path-sequence`                 | `callables.md`               | `writes(counter.value, log.length)`                            |
| `dependency-entry-sequence`            | `ownership-and-borrowing.md` | `borrows(first, second)`                                       |
| `dependency-entry`                     | `ownership-and-borrowing.md` | `borrows(&item.name)`                                          |
| `predicate-expression-sequence`        | `contracts-and-trust.md`     | `requires(length <= capacity, requested <= capacity - length)` |
| `static-predicate-expression-sequence` | `contracts-and-trust.md`     | `with(T: Copyable, N > 0)`                                     |
| `static-predicate-expression`          | `contracts-and-trust.md`     | `with(T: Copyable, N > 0)`                                     |
| `trait-satisfaction-constraint`        | `contracts-and-trust.md`     | `with(T: Copyable, N > 0)`                                     |
| `trusted-capability-sequence`          | `callables.md`               | `uses(raw_memory)`                                             |
| `trusted-capability`                   | `callables.md`               | `uses(raw_memory)`                                             |

## Constant declarations

| Grammar nonterminal    | Reference         | Example                        |
|------------------------|-------------------|--------------------------------|
| `constant-declaration` | `declarations.md` | `const VERSION: usize = 1;`    |
| `constant-modifiers`   | `declarations.md` | `internal const DEFAULT_LIMIT` |

## Static declarations

| Grammar nonterminal            | Reference         | Example                            |
|--------------------------------|-------------------|------------------------------------|
| `static-declaration`           | `declarations.md` | `static PROCESS_TOTAL: usize = 0;` |
| `static-directives`            | `declarations.md` | `@thread_local`                    |
| `static-directive`             | `declarations.md` | `@thread_local`                    |
| `thread-local-directive`       | `declarations.md` | `@thread_local`                    |
| `static-declaration-modifiers` | `declarations.md` | `extern trusted`                   |
| `static-declaration-modifier`  | `declarations.md` | `extern trusted`                   |
| `static-declaration-tail`      | `declarations.md` | `static PROCESS_TOTAL: usize = 0;` |

## Generic parameters

| Grammar nonterminal          | Reference         | Example          |
|------------------------------|-------------------|------------------|
| `generic-parameter-list`     | `declarations.md` | `<Mode>`         |
| `generic-parameter-sequence` | `declarations.md` | `<T, U>`         |
| `generic-parameter`          | `declarations.md` | `Mode`           |
| `generic-type-parameter`     | `declarations.md` | `Mode`           |
| `generic-const-parameter`    | `declarations.md` | `const N: usize` |

## Predicate declarations

| Grammar nonterminal            | Reference                | Example                                           |
|--------------------------------|--------------------------|---------------------------------------------------|
| `predicate-declaration`        | `contracts-and-trust.md` | `predicate nonempty(length: usize) = length > 0;` |
| `predicate-modifiers`          | `contracts-and-trust.md` | `trusted predicate readable_byte`                 |
| `predicate-modifier`           | `contracts-and-trust.md` | `trusted predicate readable_byte`                 |
| `predicate-declaration-tail`   | `contracts-and-trust.md` | `predicate nonempty(length: usize) = length > 0;` |
| `predicate-parameter-list`     | `contracts-and-trust.md` | `(length: usize)`                                 |
| `predicate-parameter-sequence` | `contracts-and-trust.md` | `(value: &Self, offset: usize)`                   |
| `predicate-parameter`          | `contracts-and-trust.md` | `count: usize`                                    |

## Callable contract declarations

| Grammar nonterminal             | Reference         | Example                                                                |
|---------------------------------|-------------------|------------------------------------------------------------------------|
| `callable-contract-declaration` | `declarations.md` | `callable Mapper<T, U> = func(pos value: T) -> U;`                     |
| `callable-contract-modifiers`   | `declarations.md` | `internal callable OrderedPredicate<T>`                                |
| `callable-contract-constraints` | `declarations.md` | `callable OrderedPredicate<T> with(T: Comparable<T>) = func(pos left:` |

## Type declarations

| Grammar nonterminal       | Reference                              | Example                                                           |
|---------------------------|----------------------------------------|-------------------------------------------------------------------|
| `type-declaration`        | `types.md`                             | `internal struct FILE;`                                           |
| `struct-declaration`      | `types.md`                             | `internal struct FILE;`                                           |
| `struct-declaration-tail` | `types.md`                             | `struct Counter { mut value: i64; }`                              |
| `union-declaration`       | `types.md`                             | `union List<T> { Node(pos value: T, next: box Self); Empty; }`    |
| `type-directives`         | `types.md`                             | `@copy`                                                           |
| `type-directive`          | `types.md`                             | `@copy`                                                           |
| `layout-directive`        | `targets-layout-abi-and-raw-memory.md` | `@layout(c)`                                                      |
| `copy-directive`          | `types.md`                             | `@copy`                                                           |
| `type-modifiers`          | `types.md`                             | `internal struct FILE;`                                           |
| `type-constraints`        | `types.md`                             | `@copy struct FixedBuffer<T, const N: usize> with(T: Copyable) {` |

## Struct bodies

| Grammar nonterminal        | Reference  | Example                           |
|----------------------------|------------|-----------------------------------|
| `struct-body`              | `types.md` | `{ mut value: i64; }`             |
| `struct-body-item`         | `types.md` | `x: r64;`                         |
| `struct-field-declaration` | `types.md` | `x: r64;`                         |
| `field-modifiers`          | `types.md` | `internal mut`                    |
| `field-default`            | `types.md` | `internal mut cursor: usize = 0;` |

## Union bodies

| Grammar nonterminal            | Reference                              | Example                                          |
|--------------------------------|----------------------------------------|--------------------------------------------------|
| `union-body`                   | `types.md`                             | `{ Node(pos value: T, next: box Self); Empty; }` |
| `union-body-item`              | `types.md`                             | `Empty;`                                         |
| `union-variant-declaration`    | `types.md`                             | `Empty;`                                         |
| `variant-directives`           | `targets-layout-abi-and-raw-memory.md` | `@tag(0)`                                        |
| `variant-directive`            | `targets-layout-abi-and-raw-memory.md` | `@tag(0)`                                        |
| `tag-directive`                | `targets-layout-abi-and-raw-memory.md` | `@tag(0)`                                        |
| `union-variant-payload`        | `types.md`                             | `(value: r32)`                                   |
| `union-payload-field-sequence` | `types.md`                             | `(pos value: T, next: box Self)`                 |
| `union-payload-field`          | `types.md`                             | `value: r32`                                     |
| `payload-field-modifiers`      | `types.md`                             | `mut attempts: usize = 1`                        |

## Type member declarations

| Grammar nonterminal                | Reference  | Example                                        |
|------------------------------------|------------|------------------------------------------------|
| `type-callable-member-declaration` | `types.md` | `mut func next() -> Element? { return none; }` |
| `type-callable-member-modifiers`   | `types.md` | `static func empty() -> Self`                  |
| `type-callable-member-modifier`    | `types.md` | `static func empty() -> Self`                  |

## Constructors

| Grammar nonterminal                   | Reference      | Example                                                              |
|---------------------------------------|----------------|----------------------------------------------------------------------|
| `type-constructor-member-declaration` | `lifecycle.md` | `internal construct detached(pos handle: Handle) -> Self { return {` |
| `constructor-member-modifiers`        | `lifecycle.md` | `internal construct detached`                                        |
| `constructor-member-modifier`         | `lifecycle.md` | `internal construct detached`                                        |

## Lifecycle members

| Grammar nonterminal                        | Reference      | Example                                                                 |
|--------------------------------------------|----------------|-------------------------------------------------------------------------|
| `type-lifecycle-member-declaration`        | `lifecycle.md` | `destruct() { record_packet_close(&self.receipt); }`                    |
| `finalizer-member-declaration`             | `lifecycle.md` | `finalize() -> Result<unit, FlushError> { return flush_buffer(&mut`     |
| `destructor-member-declaration`            | `lifecycle.md` | `destruct() { record_packet_close(&self.receipt); }`                    |
| `scope-enter-member-declaration`           | `lifecycle.md` | `mut enter() -> Result<FileLease, ResourceError> { return`              |
| `scope-exit-member-declaration`            | `lifecycle.md` | `async exit(pos lease: FileLease) { await release_file_lease(lease); }` |
| `async-capable-lifecycle-member-modifiers` | `lifecycle.md` | `async exit(pos lease: FileLease)`                                      |
| `async-capable-lifecycle-member-modifier`  | `lifecycle.md` | `async exit(pos lease: FileLease)`                                      |
| `scope-enter-member-modifiers`             | `lifecycle.md` | `mut enter()`                                                           |
| `scope-enter-member-modifier`              | `lifecycle.md` | `mut enter()`                                                           |
| `sync-lifecycle-member-modifiers`          | `lifecycle.md` | `trusted destruct()`                                                    |
| `sync-lifecycle-member-modifier`           | `lifecycle.md` | `trusted destruct()`                                                    |
| `empty-parameter-list`                     | `lifecycle.md` | `destruct();`                                                           |
| `single-parameter-list`                    | `lifecycle.md` | `async exit(pos lease: FileLease) { await release_file_lease(lease); }` |

## Trait declarations

| Grammar nonterminal | Reference  | Example                                                               |
|---------------------|------------|-----------------------------------------------------------------------|
| `trait-declaration` | `types.md` | `internal trait Reader<Mode> { type Element; mut func read_next() ->` |
| `trait-modifiers`   | `types.md` | `internal trait Reader<Mode>`                                         |
| `trait-constraints` | `types.md` | `trait Collection<Item, const LIMIT: usize> with(Item: Copyable) {`   |
| `trait-body`        | `types.md` | `{ type Element; mut func read_next() -> Element?; }`                 |
| `trait-refinement-declaration` | `types.md` | `trait PureShape = Shape { func area() -> r64 executes(pure, total); }` |
| `trait-restated-member-declaration` | `types.md` | `func area() -> r64 executes(pure, total);` |

## Trait callable members

| Grammar nonterminal                 | Reference  | Example                         |
|-------------------------------------|------------|---------------------------------|
| `trait-callable-member-declaration` | `types.md` | `func count() -> usize;`        |
| `trait-callable-member-modifiers`   | `types.md` | `static func create() -> Self;` |
| `trait-callable-member-modifier`    | `types.md` | `static func create() -> Self;` |
| `trait-callable-member-tail`        | `types.md` | `func count() -> usize;`        |

## Trait constant members

| Grammar nonterminal                 | Reference  | Example               |
|-------------------------------------|------------|-----------------------|
| `trait-constant-member-declaration` | `types.md` | `const CATEGORY: u8;` |

## Trait type members

| Grammar nonterminal             | Reference  | Example        |
|---------------------------------|------------|----------------|
| `trait-type-member-declaration` | `types.md` | `type Cursor;` |

## Trait predicate members

| Grammar nonterminal                  | Reference                | Example                                                    |
|--------------------------------------|--------------------------|------------------------------------------------------------|
| `trait-predicate-member-declaration` | `types.md`               | `predicate valid(value: &Self);`                           |
| `trait-predicate-member-modifiers`   | `contracts-and-trust.md` | `trusted predicate readable(value: &Self, offset: usize);` |
| `trait-predicate-member-tail`        | `types.md`               | `predicate valid(value: &Self);`                           |

## Trait lifecycle requirements

| Grammar nonterminal                         | Reference      | Example                                            |
|---------------------------------------------|----------------|----------------------------------------------------|
| `trait-lifecycle-requirement-declaration`   | `lifecycle.md` | `destruct();`                                      |
| `trait-finalizer-requirement-declaration`   | `lifecycle.md` | `async finalize() -> Result<unit, ResourceError>;` |
| `trait-destructor-requirement-declaration`  | `lifecycle.md` | `destruct();`                                      |
| `trait-scope-enter-requirement-declaration` | `lifecycle.md` | `mut enter() -> Result<Lease, ResourceError>;`     |
| `trait-scope-exit-requirement-declaration`  | `lifecycle.md` | `async exit(pos lease: Lease);`                    |

## Implementation declarations

| Grammar nonterminal                        | Reference  | Example                                                                 |
|--------------------------------------------|------------|-------------------------------------------------------------------------|
| `implementation-declaration`               | `types.md` | `impl Sequence<T> with(T: Copyable) { type Cursor = SequenceCursor<T>;` |
| `inherent-implementation-declaration`      | `types.md` | `impl Sequence<T> with(T: Copyable) { type Cursor = SequenceCursor<T>;` |
| `unnamed-trait-implementation-declaration` | `types.md` | `impl Point(Equatable<Point>) { func equals(pos other: &Point) -> bool` |
| `named-trait-implementation-declaration`   | `types.md` | `impl BufferBytesReader = Buffer(Reader<Bytes>) { type Element = u8;`   |
| `implementation-constraints`               | `types.md` | `impl Sequence<T> with(T: Copyable) { type Cursor = SequenceCursor<T>;` |

## Implementation subjects

| Grammar nonterminal               | Reference  | Example                                                                 |
|-----------------------------------|------------|-------------------------------------------------------------------------|
| `inherent-implementation-subject` | `types.md` | `impl Sequence<T> with(T: Copyable) { type Cursor = SequenceCursor<T>;` |
| `implementation-subject`          | `types.md` | `Vec2`                                                                  |
| `implementation-named-subject`    | `types.md` | `Sequence<T>`                                                           |

## Implementation bodies

| Grammar nonterminal                  | Reference  | Example                                                               |
|--------------------------------------|------------|-----------------------------------------------------------------------|
| `implementation-body`                | `types.md` | `{ type Element = &T; mut func next() -> Element? { return none; } }` |
| `implementation-member-declaration`  | `types.md` | `mut func next() -> Element? { return none; }`                        |
| `implementation-type-member-binding` | `types.md` | `type Element = &T;`                                                  |

## Overload declarations

| Grammar nonterminal    | Reference      | Example                                           |
|------------------------|----------------|---------------------------------------------------|
| `overload-declaration` | `callables.md` | `overload parse = { parse_integer, parse_real, }` |

## Callable overload declarations

| Grammar nonterminal             | Reference      | Example                                           |
|---------------------------------|----------------|---------------------------------------------------|
| `callable-overload-declaration` | `callables.md` | `overload parse = { parse_integer, parse_real, }` |

## Implementation overload declarations

| Grammar nonterminal                              | Reference  | Example                                                   |
|--------------------------------------------------|------------|-----------------------------------------------------------|
| `implementation-overload-declaration`            | `types.md` | `internal overload Buffer(Reader) = { BufferBytesReader,` |
| `overload-modifiers`                             | `types.md` | `internal overload Buffer(Reader)`                        |
| `implementation-overload-subject`                | `types.md` | `overload Buffer(Reader)`                                 |
| `implementation-overload-named-subject`          | `types.md` | `overload Buffer(Reader)`                                 |

## Overload arms

| Grammar nonterminal     | Reference      | Example                          |
|-------------------------|----------------|----------------------------------|
| `overload-arm-list`     | `callables.md` | `{ parse_integer, parse_real, }` |
| `overload-arm-sequence` | `callables.md` | `{ parse_integer, parse_real, }` |
| `overload-arm`          | `callables.md` | `parse_real`                     |

## Callable and function directives

| Grammar nonterminal           | Reference                              | Example                                      |
|-------------------------------|----------------------------------------|----------------------------------------------|
| `callable-directives`         | `callables.md`                         | `@abi(c)`                                    |
| `callable-directive`          | `callables.md`                         | `@abi(c)`                                    |
| `abi-directive`               | `targets-layout-abi-and-raw-memory.md` | `@abi(c)`                                    |
| `function-directives`         | `callables.md`                         | `@abi(c)`                                    |
| `function-directive`          | `callables.md`                         | `@abi(c)`                                    |
| `link-directive`              | `targets-layout-abi-and-raw-memory.md` | `@link(name = "native_math", kind = static)` |
| `symbol-directive`            | `targets-layout-abi-and-raw-memory.md` | `@symbol(name = "native_printf")`            |
| `entrypoint-directive`        | `async-and-concurrency.md`             | `@entrypoint`                                |
| `directive-argument-list`     | `callables.md`                         | `(name = "native")`                          |
| `directive-argument-sequence` | `targets-layout-abi-and-raw-memory.md` | `(c, tag = u32)`                             |
| `directive-argument`          | `callables.md`                         | `name = "native"`                            |

## Function declarations

| Grammar nonterminal         | Reference      | Example                                                         |
|-----------------------------|----------------|-----------------------------------------------------------------|
| `function-declaration`      | `callables.md` | `func log(pos message: string) { print(message); }`             |
| `function-modifiers`        | `callables.md` | `async func fetch`                                              |
| `function-modifier`         | `callables.md` | `async func fetch`                                              |
| `function-declaration-tail` | `callables.md` | `extern trusted func native_clock() -> u64 uses(foreign_call);` |

## Lambda expressions

| Grammar nonterminal              | Reference      | Example                                               |
|----------------------------------|----------------|-------------------------------------------------------|
| `lambda-expression`              | `callables.md` | `lambda(pos value: i32) -> i32 { return value + 1; }` |
| `callable-modifiers`             | `callables.md` | `async lambda`                                        |
| `callable-modifier`              | `callables.md` | `async lambda`                                        |
| `callable-result-clause`         | `callables.md` | `-> U`                                                |
| `callable-body-block-expression` | `callables.md` | `{ return value; }`                                   |
