# Flow checker design

The flow checker verifies one MIR body at a time. Lowering builds that MIR from the bound unit, its types and its
selections, without any checker decision about ownership or cleanup. The checker reads `bray-ir`. It does not depend on
`bray-lowering`, and no MIR transformation runs before checking.

A successful check produces checked MIR, a distinct type. Cleanup elaboration, async frame layout, realization rewrites
and code generation accept only checked MIR, so unchecked code can't reach a backend.

## Declarations are the boundary

A body sees its callees only through their declarations: the signature and its `requires`, `ensures`, `borrows`,
`writes`, `uses` and `executes` clauses. A `const` function's body is part of its declaration, so a caller can unfold a
call to it. Nothing else is inferred from a callee's body.

This makes each body's check independent. Bodies check in parallel, recursion needs no fixed point across functions, and
a change inside one body never changes how its callers check. The call graph matters only for termination, which
groups mutually recursive functions.

The same declarations are what each body is held to. The check certifies that a body changes only what its write set
allows, that its result borrows only from the sources its `borrows` clause names, that it uses only its declared
capabilities, and that it keeps its `ensures` and `executes` promises.

## Places and per-body facts

A place is a root and a path of projections, such as `request.headers` or `buffer[_]`. A root is a local, a parameter,
a static, `external`, or the storage a reference or raw pointer reaches. A path through a raw pointer reaches its
pointee as its own region, separate from the fields next to the pointer.

Each body computes its shared facts once: the places it mentions and which of them overlap, its move paths, block
predecessors and reverse postorder. Every analysis uses these instead of building its own model.

MIR keeps what checking needs. Operations retain source provenance. Compiler temporaries are marked apart from program
storage. Every scope exit carries its cleanup candidates, and trusted regions and capability uses are marked. A
reference's referent is valid and initialized because of its type, so the check needs no fact about it.

## One dataflow framework

The flow-sensitive analyses share one framework. It runs forward or backward, stores state at block boundaries and
replays it inside a block, and drives a worklist in reverse postorder. State uses bitsets or sparse sets over the body's
places, loans and capabilities.

These analyses run on it:

- initialization and moves, including partial moves out of aggregates
- liveness
- loans
- certification of `writes` and `borrows` against the declaration
- `uses` capabilities
- `pure` and `confined` certification

Each analysis owns its state, transfer and merge. Merges are monotone over finite domains, so every analysis converges
by height without widening.

## Loans

Loans are location-sensitive. A loan stays active until its last use on each path, as the [borrow
rules](../language/ownership-and-borrowing/borrow-rules.md) define, and an access conflicts only with loans active at
its location. Loans follow the places they borrow, and the overlap facts decide which loans an access can reach. Two
elements or ranges of one sequence are apart when the known conditions prove it where the access happens. The positions
of the borrowed elements keep the values that they had when the loan was made.

A field, a tuple element, the value of a nullable and an array element at a fixed position have their own loans, so code
that takes out one part keeps only what that part may hold. The parts of a value that the body never names share one
set, and so do the elements at positions that the body calculates. A loan that comes from a call may lie anywhere in the
call's result. The types in the callee's declaration say whether the references in the result can lead to a borrow that
the call got, or only to what such a borrow reaches.

## Calls

A call's effects come from the callee's declaration. Its
[write set](../language/callables/effects-and-capabilities.md#write-sets) says what the call can change, its `borrows`
clause says what the result can borrow from, and the language's defaults fill in a missing clause. The caller learns
facts about the result only from `ensures`, or by unfolding a `const` body. Calls through callable values use the
contract of the callable type in the same way, and calls of a lambda that the body itself made use its declaration.

In generic code, a call of a trait member also has the promises of every trait refinement that the constraints state for
the type. They are added to the call once, before anything checks the body.

A clause in a `when(...)` group with a runtime guard limits the calls that prove the guard. The body is checked once
more for each such group, only along the paths that control can take when the guard holds.

A group whose guard is a [static condition](../language/contracts-and-trust/static-constraints.md) promises more for
some generic arguments. What the names in a guard refer to decides whether it is static, before the guard is checked, so
the decision never depends on what the guard calls. The body is checked once more for each such group too, with the
guard as one of its constraints. A call gets the promises of a group when its generic arguments, or what the calling
code states about its own generic parameters, prove the guard. A callable type keeps such promises together with their
conditions until a use of it proves them.

What a callee can store follows from its declaration too. Lowering records for each borrow that a call lends whether the
result can keep it and whether the callee can store it. The callee can store it when an input that the write set allows
reaches, through mutable borrows, a part whose type is a borrow of the same target, shared or of the same kind. Guarded
storage is changeable behind a borrow of either kind, so a part inside it counts behind a shared borrow too. The types
of the trait declaration decide this for a fulfillment. A type parameter is no such part, unless a constraint says which
type it is. The caller then adds the loan to what each changeable input leads to, and the callee's body may store the
borrow in storage of its caller.

A default value has a body of its own. The analysis of that body records which earlier inputs the value borrows, both
for the calls that leave the argument out and for the callee, which gets the borrowed input and the borrow together.

No body may store a borrow in storage outside it that the same borrow reaches, because the caller can't see that. The
check of a body gives each part of an owned input a loan of its own for this and asks the known conditions whether two
elements differ. A caller relies on it only for a borrow that lies in one place of what it hands over. When a callee may
have split a borrow into several parts, or the body put a shared one into several places, the caller records that the
storage may hold a borrow of itself.

Where owners end together, one that may hold a borrow of another that the body made ends first. The loans only say what
an owner may hold, so owners passed to one call can seem to depend on each other, and then the later declared one ends
first. Owners that may hold borrows of each other that the body made are an error when the end of either may run cleanup
code, since neither order is safe then. A body makes such a pair through a call that can store each borrow it lends in
the other owner, or through storage that changes behind a shared borrow.

## Raw moves

A raw read moves a value out of the place that its pointer addresses. When terms name that place, the initialization
analysis follows the move like any other. A pointer can also lead to a place that the body doesn't know exactly: behind
a reference that came from elsewhere, one of two places, an element chosen at run time, or storage of another type. A
call that needs an initialized value behind a pointer and doesn't promise to leave one there moves it in the same way.

For such a move, the loans that the pointer may come from say whose value may be gone. All of them need a value back,
because the body can't tell which one lost it. A forward analysis keeps these loans from the move on, until a raw write
or a call puts a value back through a pointer to the same place, or the storage ends without running cleanup. Until
then, an access that may overlap the borrowed place is an error, and so is any way back to the caller for a place that
the caller lent. A call that can fail is such a way. The proofs that keep elements apart for loans also let a body move
two elements at once. A pointer that no loan leads to is left to the contracts around it.

## Suspensions

A task can continue on another thread after an `await`, unless its declaration keeps it on one. What the frame keeps
across that `await` comes from the initialization state at the suspension, so a value that ended before it or exists
only after it is not kept. A value that the body moved into the call that it awaits is kept too, because the awaited
call runs on the thread that continues the task. The check finds that call through the frame that the `await` composes,
with an index of frame calls and stores that it builds once per body. A value that came in through a parameter, moved or
borrowed from it, is left out, because the declaration already shows its type. Each remaining value must be
transferable, as the type conditions that the enclosing declarations state let the check prove. The answer is cached per
type, so a body pays once for each type it keeps.

## Cleanup plans

Lowering marks where a value may end and says how control leaves there: it goes on, it completes the body with a
result, or it fails with a panic or a cancellation. The check decides which values end at each mark. A finalizer step
that the completion proof covers is skipped, so only the parts end. A value whose end can return an error that no code
receives may not end where control goes on. A completion with a result counts as failing only when the result is known
to be an error, which is one question to the same solver that decides obligations.

Whether an end can fail is a type question with the type conditions of the enclosing declarations as premises, asked
once for each type that ends. Its answer is a list of paths to the smallest parts whose end can fail: the fields of
structs and tuples, the payload members of union variants, or the value itself when its own finalizer can fail. The
check then asks the solver about each part where the value ends. A nullable known to be `none`, or a payload of a
variant that the union doesn't hold, holds nothing that ends. Terms model nullable queries such as `is_absent()` for
this, and a task cancellation step keeps the terms of the value it reaches, because cancelling tasks changes nothing
that a term names. A value behind a drop flag is there only on some ways to its end. The check asks about it at the
latest points before the end where it is there on every way through them, so a nullable payload that one branch of a
`match` moved out and the other branch knows to be absent ends nothing.

In a finalizer or a destructor, a part of the receiver ends with it, so its end is never a successful exit. A storage
holds a part when every value that the body stores into it comes out of the receiver, out of memory that a field of the
receiver owns, or out of another such storage. A move, a copy, a borrow, a read through an owning memory field's
pointer, a pop from a raw buffer and a move out of `Uninit` storage each count. The same derivation finds the values
that came in through a parameter for the suspension check. For any other value, the check asks the trusted proofs
whether a `part_of` condition about it and the receiver holds where it ends. It adds that condition as one more goal, so
evidence ends for it exactly as for a call's requirement, and only a body that ends such a value pays for the proof.

Anywhere else, a value whose end can fail may still end on a successful exit when a `finished` condition about it holds
where it ends. The check asks the trusted proofs the same way. The condition can be a part of evidence, such as a
promise that holds only after some result of a call, so a receiver that a loop drains until it reports `Closed` ends
after the loop. Evidence that trusted code gives about the values that end makes a body need proofs and the types of
trusted predicate parameters, even when nothing else does.

## Obligations

`requires`, `ensures`, `when` guards and the `isolated` and `same` predicates are obligations. They are solved on
demand, not by a dataflow over every program point. An obligation slices its path conditions from the MIR: branch
conditions, assertion edges, and the `ensures` of callees on the way. Contract clauses keep one normalized form, and
the solver decides them with the language's fixed proof rules.

What is known at one point mostly contains what is known at an earlier one. The solver therefore keeps its conclusions
from one question to the next, separately for each group of facts that share values. It adds the facts that are new at a
point and takes back the ones that no longer hold together with everything that followed from them, so the order in
which points are asked changes the cost of an answer but never the answer.

A condition names a slice by its sequence and its bounds, and the terms of a body name one the same way. A clause and a
body that take the same slice then speak of the same value, whatever wrote the bounds.

A condition names the `const` functions that it calls, and the default of an argument that it leaves out counts as such
a call. It never contains what they compute. The proofs look that up where they need it, so binding a clause depends on
no body and no other clause, and a default from another package works like one from the same package.

A condition that names a trait's predicate on a type keeps that name, with the type and the trait. Once the type tells
which implementation is selected, the body of that implementation's predicate is known as well. A generic proof has only
the name. What the predicate means is looked up where a proof needs it, so no clause waits for another clause, and a
predicate whose meaning leads back to itself is an error of its declaration.

`same` and `isolated` speak of storage and not of values, so the terms that say what a value contains can't decide them.
Terms of their own name the storage that each place lies in. A write changes what a place contains and not its name, so
what is known about two places stays known. Only a body that states or needs such a condition computes these terms.
What a value may reach comes from its loans. A loan proves that a value may lead somewhere, and a missing loan proves
nothing, because a function that borrows from no input can still return a borrow. `isolated` therefore holds only for
storage of the body itself, for the target of an exclusive borrow, or because something states it: the declaration
requires it, or a call before promises it. A value can take its parts from several places, so each part that can hold a
borrow needs its own evidence. Terms don't show what other code stores in guarded storage or behind a raw pointer, so
such a store ends what is stated about a value that leads there.

An `isolated` postcondition promises what holds after the call, also about what was stored before it. A caller can
therefore use it as proof, and the body has to prove it wherever it completes. It is about the inputs that the caller
passed, so both of its paths have to lead there where they led at the start. The check of the loans alone would only
show that the body itself stores no such borrow.

A type's requirements are both premises and obligations. A proof may assume them of any value that a condition mentions,
as long as the body didn't make that value or change a part of it. A value that the body makes or changes owes them
where the body next uses it whole or replaces it, and where the body is done with it while others can still reach it. A
value that stays in the body's own storage until a normal completion owes them there, so a value that is never used
again is still checked. The initialization state at that completion tells which storage still holds a whole value, so a
value that the body moved on is not checked twice. Only those points cost a proof, so a body that changes no such value
pays nothing for them. A move that lowering adds is no use: through a temporary, into the storage of the result, or into
a value that an operation builds from it. A new value that the body stores in a variable is made there, so its first use
is a later one.

Trusted requirements follow the same points. Their trusted parts speak of values by owner, so the check walks the terms
of contents and the terms that tell owners apart together. The ordinary parts of a condition read the first, and only
trusted evidence proves the trusted parts. A proof assumes a trusted requirement of a value only while the body still
has the value, because the requirement speaks of its owner, and a number read from a value that has ended proves
nothing. A requirement that someone owns memory belongs to each value. It is neither assumed nor evidence for another
goal, so copying a field out of a value never gives away what the value owns, and only moving the whole value does. An
input still owns that memory when the body changes it, so the goal of its own requirement may use what the input owned
on entry, as long as the parts that the ownership speaks of are the ones the input came with. A write through a borrow
that the check doesn't follow, such as a store into a slice of a buffer's elements, gives the buffer a new name.
Evidence that speaks only of raw memory follows the value to that name, or to the value that the body moved it into,
when the parts that it speaks of stay the same, because a change of the memory ends it on its own. What the type of a
value that the body gets requires of it, and what the types of the parts of it that the body uses require of those, is
evidence where the body gets the value: at the start for an input, and after a call for its result and for each input
that the call changes. A merge can then keep it through a loop that writes the value's elements. A call keeps it,
because code that can't replace a value keeps the requirements of every value that it reaches. A call that can replace
the input gives it a new name without those parts, and that ends the evidence. Where a trusted declaration completes,
what it vouches for in its trusted `ensures` counts as evidence, so it can return a value that it made.

The body itself can break a requirement without touching the value. It can move a value out through a pointer that the
value holds, write something else there, or free the memory. The requirement of every value that it may concern is
broken from there on. No proof may assume it, and the value needs a new proof wherever the body uses it whole, ends it
or returns it to the caller. Putting a value back proves it again. When a type also requires that its values own the
memory, neither the body's own storage nor what an input borrows can lie in there, so changes to those break nothing.
Values inside other values count too, whether or not the body names them. Two things tell the memory of a value that
owns it apart from other memory without a proof: a value never lies in the memory that its type describes, and two
values that exist at the same time never own the same memory. The check follows a pointer back through what the body
made it from, to see which value it came from and which memory it leads into. A pointer that came from elsewhere can
lead to the memory of any value. Only trusted statements speak of what a pointer addresses, also one that owns or shares
its memory, and of storage that may be empty, so a type says nothing about the values there.

A value that the body reads back from raw memory leads wherever the values led that it, or the code that it called, may
have stored there before. So storing a value in memory and reading it again doesn't separate it from other pointers to
the same memory.

Freeing memory needs evidence that no value in there still needs cleanup. New memory comes with it, and only storing a
value whose type may need cleanup ends it. The check never tracks which values a piece of raw memory holds, so moving
the value out again doesn't bring the evidence back, and trusted code states it.

What calls say later counts. When a call says that a trusted predicate is false, earlier evidence that it is true ends,
and the other way around, so a lock that a call released isn't held anymore. That applies wherever the two statements
may contradict each other: only values that the body owns separately, or numbers that are known to differ, keep them
apart. It applies to what types require as well. Only testing a predicate says nothing new. The result of a block or a
body leaves the value that it was a part of like any other move.

A condition in a list relies on the conditions before it, trusted ones included. A call of a trusted predicate in a
clause stands for the trusted condition, so where it holds, the counts that it speaks of and the bytes they cover are
within the size limit. A later condition can then multiply them without an overflow, as the requirement of a raw buffer
does for the bytes of its allocation.

A type's own finalizer and destructor may require only what follows from the type's requirements. The check of their
declaration proves that once, so code that ends a value proves nothing for it, and generic code can end a value whose
type it doesn't know.

What a finalizer or destructor promises holds after the value ended. A cleanup goes on after a call that panics, so
unless the call always completes, the promise holds only from the point where the cleanup is known to have had no
failure. A value that ended on every path that leads to a point doesn't have to satisfy its type's requirements there,
and nothing concludes anything from them.

An index, a slice range, integer arithmetic and an asserted requirement can fail while the program runs. Lowering gives
each of them a check that panics, and the flow checker then takes out the checks that it proves. A check that isn't
decided where it stands asks what the loops of the body keep, like an obligation does. A proven check can't fail, so the
panic behind it needs no value back after a raw move.

Which checks go only matters to code, and so does the elaborated cleanup. A compilation without a code generator, such as
a check or an editor session, reports the same errors and leaves this work out. One with a code generator lowers each body
once and checks it on the way.

The check solves first and builds diagnostics after. Proving an obligation never formats text, and a failed obligation
looks up the context its diagnostic needs only then.

## Termination

[Total execution](../language/contracts-and-trust/execution-guarantees.md#total-execution) needs a measure that
decreases on every cycle. Candidates for a measure come from values the body already has, so no source clause states
one.

Loops end within the check of their own body. Recursion needs a separate step once the bodies are checked. A cheap
pass over the call graph, which includes the calls that the ends of values make, finds the declarations that lead back
to themselves. Only their bodies are read again, to compare the inputs of each call with the inputs that the caller got.
The search for a measure then works on these comparisons alone.

A generic body doesn't know which implementations its constraints get, so it can't tell whether the calls that it makes
through them lead back to it. It only says how the inputs of those calls compare to its own, and its package exports
that. A caller that provides an implementation combines it with what the caller itself passes on.

A loop that takes elements from a cursor can use the number of elements that the cursor has left as its measure. The
cursor's implementation of `FiniteIterator` carries the proof that this number exists. A `for` loop over any other
source than a range or borrowed elements lowers to the same calls of `next` as a loop written by hand, so the check
treats the two alike.

When an implementation declares `remaining`, the check also proves at each return of `next` that the number is exact.
Other bodies can then rely on it. An array generator has one proof, that the number which its cursor's `remaining`
returns is the length of the array, and what `iterate` guarantees leads to it. Only a range is counted from its bounds,
because it can have more elements than `usize` can hold.

## Related documents

- [Checker](checker.md)
- [Type checker](type-checker.md)
- [Lowering](lowering.md)
- [Cleanup storage and panic reports](cleanup-storage-and-reports.md)
