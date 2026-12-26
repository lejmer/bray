# Composed async execution

Directly awaited frames and mandatory cleanup execute within their owning run. Independent starts retain a separate run
boundary. This design refines [async lowering](async-runtime.md#direct-await-lowering).

## Runs and activations

A run owns scheduling, cancellation, dispatch authority, and admitted wait resources. An activation owns callable frame
state, captures, its continuation, result storage, and lifecycle progress. Its directly awaited child belongs to the
same run. Parent state stays retained while that child executes.

The compiler supplies control flow, initialized-state operations, concrete layouts and immutable descriptors. Bray
owners implement activation, waits, dispatch and terminal publication over that metadata. Runtime activation does not
rebuild descriptor graphs or source cleanup plans.

The activation chain uses admitted frame storage rather than growing a separate runtime stack. Known layouts can use
enclosing storage, while recursive or erased frames use owned indirection. Only the run's exclusive dispatcher may
change the chain or invoke generated operations. Runtime locks are released before callbacks execute.

An iterative driver enters children and returns results at callback boundaries. Async depth therefore does not become
native call-stack depth. A child that can never suspend is an ordinary call without an activation, and one that can may
share the activation of its parent. Both add only a bounded depth, because a function that can await itself always keeps
its own activation. Results move once into admitted
destinations, and frames remain alive until their remaining cleanup and storage borrows end. Ordinary synchronous
foreign reentry retains its native nesting.

## Wakes and readiness

Notifications wake the run, not a particular frame address. The dispatcher consults its current activation and active
wait before advancing. The scheduler combines exclusive dispatch with a pending-wake handshake so a notification racing
with dispatch release cannot disappear or cause concurrent execution.

An event is signaled once and stays signaled. An event wait retains its event. A join wait observes persistent child
terminal state without consuming its result. A body that awaits a join waits in its own activation, which keeps the task
until it takes the result. Only a join that is stored or passed on has an activation of its own. Installed registrations
cover the interval between checking readiness and releasing dispatch. Delayed notifications may request another check but
cannot manufacture readiness or access retired frame memory.

Persistent I/O subscriptions belong to the operation that created them. An operation may combine several sources into
one readiness condition for the run. Enclosing direct awaits do not each allocate another subscription or task record.
Event and notification critical sections contain no allocation, user callback, or destruction that could break their
state halfway through an update.

## Cancellation and cleanup

Cancellation request state belongs to the run, while delivery follows checked cancellation points. Cleanup shields keep
the request observable without repeatedly delivering it or keeping an unready wait queued. The driver follows the
checked broadcast phase before lifecycle resolution and can reuse admitted wait resources while draining children.

Structural cleanup preserves the immediate parent's continuation and pending outcome. Lowering's shared cleanup owner
handles expansion and outcome collection, rather than each runtime adapter implementing its own cleanup scheduler.
Explicit application starts during finalization still require independent admission.

## Execution lanes and fairness

Composition inherits the run's execution context. Retained parent dependencies and active child requirements jointly
constrain placement. An erased child may restrict the admitted lane set but cannot grant an unadmitted capability.
Main-thread roots remain on that lane, and migration requires evidence for the whole live activation state.

Run admission reserves queue membership for the finite lane classes its checked contract permits. A finite transition
budget returns long chains of entry, completion, or cleanup transitions to the scheduler at valid callback boundaries.
This scheduling policy does not add source cancellation points or interrupt synchronous operations.

## Workers and blocking

Movable tasks run on a pool of worker threads. The pool forms its first worker when a movable task is published, and
it keeps one worker that isn't blocked for those tasks. A worker counts as blocked while it runs an announced blocking
operation. When every formed worker is blocked and another movable task exists, the pool starts another one. A program
whose only task blocks therefore needs one worker. Extra workers stay parked after the blocking ends and serve later
work. A thread without a worker attachment has no movable tasks to hand over, so its announcements change nothing.

A thread that finds no task looks for changes for a few microseconds before it sleeps, because waking a sleeping thread
takes longer than most short waits. A change wakes only the threads that can act on it. A movable task wakes the
workers. A task that is bound to the thread which made it ready wakes nobody, because that thread takes the task as soon
as its current one pauses. A worker takes its next task in the same scheduler step that ends its current turn. The end
of a task wakes other threads only if one of them waits for that task or for a free slot.

A failed start for a blocked worker rolls back and leaves the pool open, because the blocked worker continues when its
operation ends. A failed start for the first demand closes worker admission, because movable tasks would have no thread.

Async operations suspend their task rather than block its thread. A channel wait records a task event with its queued
waiter, and each change of the channel signals the recorded events so that every waiter checks again. Standard-library
operations that wait for the operating system or another thread announce the blocking call themselves, so calling code
needs no clause.

## Host roots and reentry

A host boundary that accepts ownership requiring async cleanup admits its driver resources before accepting the owner.
This applies to static domains, returned host-owned values, and foreign ownership transfers. Ordinary synchronous
functions retain their synchronous cleanup model.

Drivers may be shared only where the ownership domain proves cleanup cannot overlap. Nested cleanup that can overlap
needs separately admitted capacity. Reentry preserves the exact-thread attachment and restores the outer execution
context. A still-executing outer activation cannot be dispatched again while its callback is active.

Host-driving support is selected by reachable requirements. A synchronous-only product does not retain scheduler
machinery merely to report an incident. Admission and storage remain separate from independent runtime scheduling.

## Capacity and provider lifetime

Cleanup capacity follows the ownership obligation. Physical activation and result storage can outlive its discharge.
Current-value completion evidence may skip work, but the owner's uniform type-based allowance survives until ownership
ends. Represented children retain their own allowances, and ordinary movement transfers responsibility without hidden
capacity fields or fallible rebinding.

Providers exchange ownership through a validated shared admission domain. Frame and report storage retain their release
provider until the last user ends, independently of the run that activated them. Inactive frames can move between
compatible execution contexts without inheriting their original scheduler.

That dependency retains provider code and product statics together. A blocked host shutdown preserves the caller's
graceful owner and the resident host's admitted fallback instead of waiting for caller-held frames or reports. Internal
cleanup incidents drain before dependency release and cannot introduce waits on their own teardown domain.

[Cleanup storage and reports](cleanup-storage-and-reports.md) owns the admission, transfer, and provider design.
Compiler planning remains immutable and demand-driven through existing checking, lowering, specialization, and
target-layout queries. Composition adds no universal planning pass or separate capacity-prediction type walk.
