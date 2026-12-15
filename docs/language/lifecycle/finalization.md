# Finalization

Finalizers complete required lifecycle obligations before ownership ends.

Finalization is used for fallible or asynchronous cleanup.

Fallible or asynchronous cleanup belongs to finalization, not destruction.

A value is **unfinished** when its finalizer can return an error and the [completion
proof](#completion-through-ordinary-operations) doesn't apply.

Trusted evidence `core.memory.finished(value = &value)` says that the end of the value can't return an error, because
nothing that it still holds can. Such a value isn't unfinished, and the end of its parts can't return an error either.

An exit is a **failing exit** when it is:

- a panic or a cancellation,
- the propagation of a `Result.Error`,
- a return whose result is known to be `Result.Error`.

Every other exit is a **successful exit**. That includes `break`, `continue`, the end of a block, and the propagation of
`none`.

An unfinished value can't end on a successful exit. The code has to finish it or move it to another owner.

The same rule applies when a value ends without an exit, for example when an assignment replaces it.

On a failing exit, an unfinished value ends by itself. Its finalizer runs. An error that it returns is
[reported](../async-and-concurrency/cancellation.md#cleanup-reports) at once. The value's destructor and the end of its
parts then run.

Generic code that ends a value of a type parameter `T` on a successful exit must state `with(disposable<T>())`. The end
of such a value on a failing exit needs no condition. [Type
conditions](../contracts-and-trust/static-constraints.md#type-conditions) define `disposable`.

A finalizer or a destructor ends the parts of the value that it ends. A value is such a part when the body moved it out
of a field of `self` or out of memory that a field of `self` owns, or when trusted evidence
`core.memory.part_of(value = &value, owner = &self)` says so. Ending a part isn't a successful exit. The exit where the
enclosing value ended decides, and an error that the part's end returns is reported at once. Every other end inside a
finalizer or a destructor follows the same rules as anywhere else.

When the elements of a value end and one of them returns an error, the remaining elements still end. Each error is
reported.

Finalizer bodies have a implicit `self` binding for the whole value being finalized.

That binding is an implicit mutable receiver. Finalization does not consume the receiver because a successful or failed
finalizer leaves the value fully initialized and owned until its lifecycle obligation is resolved.

The finalizer has exclusive lifecycle authority over `self` for the duration of the finalizer.

A finalizer can observe and mutate represented parts when its declaration contract permits those operations.

A finalizer cannot let `self`, a represented-part access path, a borrow from `self`, or a capability derived from `self`
escape unless the finalizer contract explicitly transfers the corresponding obligation.

A finalizer must return with the value fully initialized.

A finalizer can return `unit` or `Result<unit, E>`.

A finalizer can be synchronous or asynchronous.

A value with an asynchronous finalizer can end on a successful exit only in async code. On a failing exit in synchronous
code, the thread waits until the finalizer completes.

## Completion through ordinary operations

Resource-specific operations such as `flush()`, `close()`, `finish()`, or `join()` finish a value. Such an operation
should consume the value. The value then no longer exists, also when the operation returns an error.

```bray
consume mut func finish() -> Result<unit, WriteError>;
```

An operation that keeps the value establishes completion through its checked postconditions. An ordinary predicate can
describe the completion state.

When available conditions prove that the selected whole-value finalizer satisfies `executes(pure, total)` and returns
`unit` or the `Ok(unit)` case of its permitted `Result` type, its graceful step is discharged without invocation. This
rule always applies.

Note: These are the general [conditional execution guarantees](../contracts-and-trust/execution-guarantees.md),
not a second finalizer body.

This proof discharges only that whole-value step. Receiver acquisition, storage-policy projection, represented parts,
result disposition, destructors, release, child runs, and dependent owners retain their own obligations. No arbitrary
result or owner is synthesized from a postcondition. A discharged async finalizer creates no inactive frame, but an
existing `Future<T>` is never driven early or reinterpreted as synchronous execution.

Synchronous code can reach a successful exit only when all remaining cleanup is synchronous and admissible.

Moves transfer responsibility and value-dependent conditions that remain valid at the destination. Mutation invalidates
every affected completion condition. Branch joins preserve only common available conditions. Wrapping an owner in a
union or error transfers its obligation to the resulting owner. Condition validity follows the
[contract and borrow validity rules](../ownership-and-borrowing/contract-and-borrow-validity.md).

Successful finalizer execution can also resolve the current obligation. A later relevant mutation can make the
completion proof unavailable.

Statics, partial values, replacement, arrays, storage-policy values, and active union payloads obey the same recursive
ownership rules. Active, initialized represented parts participate in cleanup.

## Completion and ownership end example

Example: this type has a possibly fallible finalizer and an ordinary operation that establishes completion:

```bray
struct Session
{
    mut complete: bool;

    mut func finish()
        ensures(self.complete)
    {
        self.complete = true;
    }

    finalize() -> Result<unit, bool>
        when(self.complete)
        {
            executes(pure, total)
            ensures(result matches Ok(_))
        }
    {
        if self.complete
        {
            return Ok(unit);
        }

        return Error(false);
    }
}
```

This independent function is rejected. Its input is not known to be complete, and the end of the function is a
successful exit:

```bray
func unfinished(pos session: Session) {}
```

This function is accepted. The propagation of an error is a failing exit, so `session` ends by itself there. The other
exit finishes it:

```bray
func checked(pos mut session: Session, pos input: Result<unit, bool>) -> Result<unit, bool>
{
    try input;

    session.finish();

    return Ok(unit);
}
```

This function is accepted because `finish` establishes the condition for the finalizer's known successful, pure and
total domain:

```bray
func completed(pos mut session: Session)
{
    session.finish();
}
```

The completed whole-value finalizer step is discharged. The ordinary destruction of the initialized value still
occurs. [Completion through ordinary operations](#completion-through-ordinary-operations) defines that distinction.
Returning the unresolved `Session` to another owner would instead transfer its obligation.

## Navigation

- [Language index](../index.md)
- [Lifecycle index](../lifecycle.md)
- Previous: [Construction](construction.md)
- Next: [Destruction](destruction.md)
