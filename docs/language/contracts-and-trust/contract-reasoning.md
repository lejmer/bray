# Contract reasoning

At a program point, a condition is available when the language rules guarantee that it holds on every control-flow path
reaching that point.

Available conditions can come from:

- parameter contracts,
- [type requirements](../types/type-declarations.md#type-requirements) and
  [trait requirements](../types/traits.md#trait-requirements),
- constructor contracts,
- function contracts,
- finalizer contracts,
- destructor contracts,
- scope enter and exit contracts,
- branch conditions,
- successful pattern matches,
- successful guard expressions,
- successful runtime assertions of ordinary conditions,
- witness values,
- trust boundary expressions,
- trusted declarations that establish guarantees.

An available condition satisfies a matching contract requirement. A condition that is not available under these rules
does not.

A condition remains available only while the values, storage identities, lifetimes, capabilities, and versions it
mentions remain valid and unchanged in every way that can affect the condition.

Changing, moving, consuming, destroying, reinitializing, or finalizing a referenced value or storage location makes the
condition unavailable when that operation can affect its truth.

Conditions over immutable copied scalar values can remain available independently.

A value that a condition names through `old` no longer changes. Such a condition becomes unavailable only through the
other values it mentions.

Conditions over mutable storage do not remain available across arbitrary mutation of that storage.

Conditions over a borrow cannot remain available beyond the borrow.

While a shared borrow is active, the storage it reaches doesn't change, unless it is
[open storage](../targets-layout-abi-and-raw-memory/memory-field-types.md#what-the-basic-types-contain). A condition
over that storage remains available across an operation that has no mutable access path to the storage, even when the
operation writes through raw pointers or calls foreign code. [Borrow rules](../ownership-and-borrowing/borrow-rules.md)
suspend mutation of borrowed storage, and
[raw memory access](../targets-layout-abi-and-raw-memory/raw-memory-access-and-copying.md) makes keeping it unchanged an
obligation of the trusted code that writes.

Conditions over raw memory cannot remain available beyond the allocation, lifetime, or epoch they refer to.

A call can change only the storage in its [write set](../callables/effects-and-capabilities.md#write-sets). A condition
that observes only other storage stays available across the call.

```bray
predicate can_index<T>(buffer: &Buffer<T>, index: usize) =
    index < buffer.length;
```

A guarantee of `can_index(buffer = buffer, index = index)` remains available only while the relevant buffer identity is
valid and the length state it depends on is unchanged.

If `buffer` is mutated in a way that can change `length`, the guarantee is no longer available.

Contract reasoning follows the ownership and borrowing validity rules.

Those rules are defined in [Contract and borrow validity](../ownership-and-borrowing/contract-and-borrow-validity.md).

## Observation dependencies

A condition observes its semantic arguments and the dependency subjects exposed by their contracts. Keeping a resource
alive and requiring its contents to remain unchanged are distinct dependencies.

For a predicate with a body, the selected observations determine which changes can affect the condition. For a built-in
predicate, its specified meaning determines the additional storage, allocation, capability and epoch dependencies. For
an opaque user-defined predicate, all state reachable through its semantic arguments that its contract permits it to
observe is conservatively relevant. Unknown raw-pointer reachability does not imply an empty observation set. An opaque
predicate cannot silently depend on unrelated mutable ambient state.

An immutable marker can identify a historical trusted introduction without observing mutable payload contents.
Its evidence remains attached to the complete witness that carries it. Marker equality or ordinary field copying
does not transfer evidence or permit pairing it with a different resource. A historical introduction alone does not
establish present access permission. That permission also requires the live carrier and its valid dependencies.

Mutation invalidates affected observations, not every lifetime dependency of the observing value. Legal whole-value
movement transports its evidence and dependency relationships while revoking the old owner path. It does not repair
pointers into physically relocated storage. A merge retains a guarantee only where every relevant incoming alternative
supplies a valid complete carrier and matching dependencies. An absent nullable alternative supplies no carrier.

## Guarantees at a merge

A [flow-state merge](../expressions/expression-results.md#flow-state-merge) keeps every condition that can be
established for every reaching alternative. A common consequence can survive even when the incoming facts have different
expressions, if the [rules below](#required-evidence-and-proof-limits) establish that consequence on each alternative.
A condition established on only some alternatives stays available under the condition that one of those alternatives
was taken, as the merge rule below describes. It can be established again once later conditions rule out the other
alternatives.

Retained witness carriers and dependency sets describe possible incoming values. Their presence alone does not prove a
condition. A witness-backed guarantee holds after the merge when every relevant alternative supplies a complete valid
carrier and matching dependencies. A carrier that only some alternatives supply establishes its guarantee under the
merge rule, once later conditions rule out the alternatives without it. Deferred computations retain only the completion
guarantees common to every possible producer, while preserving all possible dependencies and obligations.

## Required evidence and proof limits

A matching available condition with valid dependencies satisfies its contract requirement. A false result and an
inability to prove a result both fail to discharge the requirement. Failure to prove a condition does not establish its
negation.

A condition satisfies a requirement exactly when the rules below establish it.

1. **Known conditions.** An available condition satisfies an equal requirement.
2. **And, or, not.** `!a` holds when `a` does not hold, and does not hold when `a` holds. When `a && b` holds, both
   sides hold. When both sides hold, `a && b` holds. When one side does not hold, `a && b` does not hold. When `a && b`
   does not hold and one side holds, the other side does not hold. `a || b` means `!(!a && !b)`, so when `a || b` holds
   and one side does not, the other side holds. Between conditions, `a == b` means `(!a || b) && (a || !b)`.
3. **Equal values.** Equal integers, `bool`, `char` and string values can replace each other in any condition, and so
   can a value and its copy. A pure call or predicate gives equal results for arguments that can replace each other.
   Different literals of these types are different values. A union value has exactly one of its variants.

   Nullable values are equal when both are absent, or when both are present and their payloads are equal. Equal nullable
   values can replace each other when their payloads could.

   Real and complex numbers can't replace each other when they are equal, because `0.0 == -0.0` holds but `1.0 / 0.0`
   and `1.0 / -0.0` differ. Neither can values that are equal according to a type's own `==`, because it can ignore
   parts of them.
4. **Comparisons.** Comparisons of integers combine in chains, also with constants. `a < b` and `b + 2 <= c` give
   `a + 3 <= c`. When `a <= b` and `a != b` hold, `a < b` holds. Nothing else follows from `!=`.
   Comparisons of `char` values combine like those of integers, by their code points.

   For real numbers, `a == b` means `a <= b && b <= a`. Their comparisons combine in chains with values and literals,
   but nothing is added to them. `a < b` being false doesn't mean that `b <= a` is true, because both are false for NaN.
   For the same reason, `a <= a` isn't known.
5. **Arithmetic.** These rules are for integers.
   - **Sums.** Sums and differences are the same when they have the same terms in any order. `(a + b) + c` is the same
     as `c + (b + a)`, and `a + b - b` is the same as `a`.
   - **Products.** `1 * a` is the same as `a`. When `a`, `b` and `c` are not negative, `a * b <= c` means the same as
     `b == 0 || a <= c / b`. This is for comparisons that are written in a condition or the requirement, not for
     comparisons that follow from these rules.
   - **Quotients.** When `a >= 0` and `b >= 1`, `a / b <= a`. When also `a >= 1` and `b >= 2`, `a / b < a`. A shift
     `a >> k` divides by 2 to the power `k`, so `a >> k <= a` when `a >= 0` and `k >= 0`, and `a >> k < a` when also
     `a >= 1` and `k >= 1`. When `a >= 0` and `c` is a constant of at least 1, `(a + c) / c` is the same as
     `a / c + 1`. This is for the quotients and shifts inside a comparison that is written in a condition or the
     requirement.
   - **Levels.** Everything else goes level by level. A value without an operation has level 0. An operation is one
     level above its highest operand, so `a * b` has level 1 and `(a * b) * c` has level 2. A variable that was given
     the result of an operation counts as that operation. When different paths give it different results, for example
     the branches of an `if`, it counts as the one with the highest level. At the start of a loop, a variable that the
     loop changes counts as a value without an operation. Adding or subtracting a constant isn't an operation. Each
     level has four steps:
     1. **Chains.** The known comparisons and the ranges combine in chains, as in rule 4.
     2. **Both sides.** The same sum or value can be added to both sides of a comparison from step 1, or subtracted from
        both. This includes comparisons that came from a chain. The two results must appear as a side of a comparison,
        as an operand or as a term of a sum. Constants don't count for this.
     3. **Chains again.** The new comparisons combine in chains with those from step 1. Nothing is added to them.
     4. **Ranges.** Each operation of the next level gets the smallest range that contains its results, for all operands
        in the ranges known after step 3. The next level starts with these ranges and the known comparisons.
        When a remainder's divisor can have several values, its range depends only on the sizes of the operands, without
        their signs. For dividends of 0 or more, it goes from 0 to the smaller of the largest dividend and the largest
        divisor minus 1. For negative dividends, it is the same range below 0.

     When a rule establishes another condition, the levels are calculated again with that condition.

   Conditions in contracts use exact integers. In a function body, an integer operation that completes has the exact
   result, because its [asserted requirement](../expressions/unary-and-binary-expressions.md#integer-arithmetic) holds.
6. **Lengths.** For a fixed-size array `x` of type `[T; N]`, `x.length()` is `N`. A slice projection `x[a..b]` has the
   length `b - a`. An omitted start is `0` and an omitted end is `x.length()`, so `x[..].length()` is `x.length()`.
7. **Sizes.** The length of a slice or array is at most the largest `isize` value of the target. When trusted evidence
   shows `valid_read`, `valid_write` or `initialized_range_as` for a count of `T` values, the count and the count times
   `stride_of<T>()` are at most that value. When it shows `owned_allocation`, its `bytes` is at most that value. The
   [size limit](../targets-layout-abi-and-raw-memory/layout-contracts.md#size-limit) is the reason.
8. **Pattern tests.** `x matches p` means the same as all the conditions that `p` states about the parts of `x`. A union
   variant or nullable pattern states which variant `x` has, or whether it is present, and its inner pattern states the
   rest about the payload. A literal or constant pattern states that the part `==` that value, so rules 3 and 4 apply to
   it. A box, product, tuple or array pattern states what its inner patterns state about the matching parts. `_`, `..`
   and the fields that a product pattern leaves out state nothing. `p | q` means that `x matches p || x matches q`. For
   example, `result matches none | ?{ initialized = 1, .. }` means that `result` is absent, or that it is present and
   the `initialized` field of its payload is `1`. A part can be a payload that no expression can name. The other rules
   apply to it like to any other value.
9. **Predicates.** A call to a predicate with a visible body means the same as that body. A predicate or contract can't
   depend on itself, neither directly nor through other predicates and functions.
10. **Merges.** A merge gives each of its alternatives a path condition that no expression can name. A path condition
    holds where its alternative was taken, and at least one of them holds. When conditions `c` hold on some alternatives
    and not on the others, `!(p1 || ... || pk) || c` is available after the merge, where `p1` to `pk` stand for the path
    conditions of the alternatives on which `c` holds. A value that the merge combines, such as a variable assigned on
    only some alternatives, equals the value it had on each alternative under the same conditions. The path conditions
    are otherwise unknown. Reasoning uses these conditions only through rule 2, and never considers the alternatives
    separately. The order of the alternatives doesn't change what can be established. A condition about a variable
    describes the value it holds at the merge. After a later assignment, the condition no longer describes the variable.
    Conditions about storage that can change without an assignment to the variable don't take part. Trusted evidence
    takes part only through a witness carrier. The start of a loop is not such a merge. It keeps only the conditions
    that hold on entry and on every path back to the start, and no path condition of a merge inside the loop is
    available there.

    For example, after `if flag { assert(limit < 10); }`, the conditions `!p1 || (flag && limit < 10)`, `!p2 || !flag`
    and `p1 || p2` are available. Inside a later `if flag`, `!flag` doesn't hold, so `!p2` holds by rule 2. Then `p1`
    holds, so `flag && limit < 10` holds.

    With `picked` set to `0` before `if flag { picked = limit; }`, the conditions `!p1 || picked == limit`,
    `!p2 || picked == 0` and `p1 || p2` are available after the merge. They describe the value `picked` holds there. A
    later `limit < 10` establishes `picked < 10` by rule 14. If `picked >= 10` held, the chains of rule 4 would show
    that neither `picked == limit` nor `picked == 0` holds. By rule 2, the first two conditions would then give `!p1`
    and `!p2`, which contradicts `p1 || p2`.
11. **Calls.** After a call, the postconditions of the selected declaration are available, together with those of
    each `when(...)` group whose guard is available at the call. Nothing about the callee's body is available, with
    one exception. A `const` function's body is part of its declaration, so after a call to one, every condition that
    these rules establish at each normal completion of its body with the call's arguments is available too. This
    includes which storage its result reaches. A returned reference reaches an initialized, valid value of its referent
    type for as long as the reference is active. These limits apply to recursive calls and to calls through callable
    values, even when the callee is statically known.
12. **Storage relations.** `same(a, b)` holds when `a` and `b` name the same storage. Both operands have the same type.
    It holds for two uses of the same access path while nothing changes which storage the path names. Like equality, it
    can be applied in either direction and in chains. `isolated(storage = x, from = y)` holds when nothing
    [reachable](../ownership-and-borrowing/storage-and-access-paths.md#reachable-storage) from `y` holds an indirection
    whose target lies in the storage that `x` names or in storage that `x` owns through boxes. It holds for storage that
    is created after `y`'s value was formed and not yet stored where `y` can reach it. Both stop being available when an
    operation in the [write set](../callables/effects-and-capabilities.md#write-sets) of a call, or in the body itself,
    can change the storage that the paths in them name or reach.
13. **Every element.** This rule is for conditions `all({ each x in s { yield c; } })`, where `s` is an array, a slice, a
    borrow of one of them, or a range of integers. Such a condition says that `c` holds for each element of `s`. It
    speaks of the same elements as `c` for the positions from `0` up to, but not including, `s.length()`.
    - **Use.** When the condition is available, `c` holds for the element `s[i]` when `0 <= i` and `i < s.length()` hold.
      This is for elements that are written in an available condition or in the requirement. For a range `a..b`, it is
      for the integers written there as `i` with `a <= i` and `i < b`. An element that only this rule introduced doesn't
      count.
    - **Parts.** When the condition holds for `s`, it holds for each slice of `s`. When it holds for `s[a..b]` and for
      `s[b..c]`, it holds for `s[a..c]`. It holds for a sequence without elements. When `c` holds for `s[i]`, the
      condition holds for `s[i..i + 1]`.
    - **Loops.** A `for` loop over `s` or over the positions of `s` keeps, at the start of each round, a condition about
      the elements that earlier rounds visited, when the end of every round establishes it for the element of that round.
    - **Changes.** A write to `s[i]` ends the condition for `s`, and leaves it for `s[..i]` and `s[i + 1..]`.

    `any(values)` means `!all(...)` of the opposite conditions.
14. **Contradiction.** A requirement holds when it can't be false under rules 1 to 13 and the available conditions. For
    real numbers, `a < b` being false says no more than that, as in rule 4.
15. **Trusted conditions.** Only trusted evidence establishes a trusted condition. The opposite assumed in rule 14 is
    not evidence. Two owners with equal contents are still different owners, so evidence about one says nothing about
    the other.

A requirement that these rules do not establish needs an intermediate condition, for example from an assertion.

Execution-property certification follows the further limits in
[execution guarantees](execution-guarantees.md#checking-and-interfaces).

A path is not [unreachable](../expressions/expression-results.md#unreachable-points) merely because its condition is
unproved. A required static proof is not replaced by an implicit runtime check. Ordinary runtime assertions can
establish conditions after successful execution, while [trusted caller obligations](trusted-caller-obligations.md)
follow their separate evidence rules.
[Borrow rules](../ownership-and-borrowing/borrow-rules.md) treat access paths as conflicting unless their storage is
[disjoint](../ownership-and-borrowing/storage-and-access-paths.md#disjoint-storage).

## Isolation and identity

`same` and `isolated` are ambient built-in predicate declarations. They have no package path, require no `using`, and
can appear in any predicate expression. Rule 12 under [required evidence](#required-evidence-and-proof-limits) states
when they hold.

`same(a, b)` means that `a` and `b` name the same storage, and both have the same type. Its parameters are positional
because the predicate is symmetric. A declaration states with it that its result borrows a particular place:

```bray
func current_state(pos machine: &Machine) -> &State
    borrows(&machine.state)
    ensures(same(result.*, machine.state))
{
    return &machine.state;
}
```

`isolated(storage = x, from = y)` means that nothing reachable from `y` holds an indirection whose target lies in the
storage that `x` names or owns through boxes. The relation has a direction. A value can reach outside storage while no
outside storage reaches the value. By default a call can connect any input to any storage it can write. A declaration
states that it made no such connection with an `isolated` postcondition:

```bray
func lock(pos mutex: &Mutex) -> Guard
    requires(isolated(storage = mutex.*, from = external))
    borrows(mutex)
    ensures(isolated(storage = mutex.*, from = external))
{
    ...
}
```

After a call to `lock`, the caller knows that nothing outside the program holds an indirection into the `Mutex` that
`mutex` borrows.

A trusted declaration can vouch for an `isolated` postcondition that its body can't show. It writes `trusted` in front of
the condition:

```bray
trusted func wait(pos queue: &Queue, pos mutex: &Mutex)
    ensures(trusted isolated(storage = mutex.*, from = queue))
    uses(raw_memory)
{
    ...
}
```

The declaration's author is then responsible for the condition. Callers rely on it like on any other postcondition and
need no trust boundary. `trusted isolated(...)` is rejected in every other clause and in a declaration without the
`trusted` modifier. A body that itself connects the two places is rejected even when the declaration vouches for the
condition.

## Navigation

- [Language index](../index.md)
- [Contracts and trust index](../contracts-and-trust.md)
- Previous: [Contract arithmetic](contract-arithmetic.md)
- Next: [Trusted witness values](trusted-witness-values.md)
