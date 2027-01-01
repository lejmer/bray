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

A child that can never suspend is an ordinary call without an activation, and one that can may share the activation of
its parent. Any other child starts on the native stack of its parent, because most children complete without suspending,
and an await then costs little more than a call. The parent continues as soon as the child has completed.

An iterative driver takes over when a child suspends, fails, needs another thread or observes cancellation. It enters
and resumes frames at callback boundaries, so all native calls of the run have returned before the run waits. It also
takes over when the native stack gets deep or the turn has used its transitions. Async depth therefore does not become
native call-stack depth. Results move once into admitted destinations, and frames remain alive until their remaining
cleanup and storage borrows end. Ordinary synchronous foreign reentry retains its native nesting.

## Wakes and readiness

Notifications wake the run, not a particular frame address. The dispatcher consults its current activation and active
wait before advancing. The scheduler combines exclusive dispatch with a pending-wake handshake so a notification racing
with dispatch release cannot disappear or cause concurrent execution.

An event stays signaled until something opens it again. Every event has a lock of its own, so operations on different
events don't wait for each other. Each thread keeps the memory of the events that it ended for the next ones, and takes
some of what another thread kept only when it has none. A task waits for one thing at a time, so it uses one event for
every wait on a channel or a thread, and keeps it until it ends. That needs an operation that can't signal anymore once
its wait is over. A deadline can, because it signals after it has left its queue, so a wait for the clock has an event
of its own. A signal that finds no waiter changes one word and takes no lock. A wait doesn't retain its event, because
the end of an event wakes the waiters too. A name never reaches a later event, so a late signal from another thread does
no harm. Each wait knows how many signals its event had when it started. A signal ends only the waits from before it,
even if the event opens again while it still wakes them. A join wait observes persistent child terminal state without
consuming its result. A body that awaits a join waits in its own activation, which keeps the task until it takes the
result. Only a join that is stored or passed on has an activation of its own. Installed registrations cover the interval
between checking readiness and releasing dispatch. Delayed notifications may request another check but cannot
manufacture readiness or access retired frame memory.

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
whose only task blocks therefore needs one worker. A thread without a worker attachment has no movable tasks to hand
over, so its announcements change nothing.

Tasks that wait for each other or for the same lock run fastest on one thread, and independent tasks run fastest on all
processors. The pool can't know in advance which kind it has, so it starts with one active worker and measures. As soon
as a movable task exists beside another task that a worker can run, a watcher thread looks at short intervals how many
turns the active workers started. If a movable task is ready, more workers take tasks, one for each ready task. There
are never more active workers than processors that the process may use, and blocked workers don't count. With one such
processor there is no watcher, and the pool works as described above. The same rule holds on every target.

Several workers can also slow each other down, because their tasks need the same lock. A thread that finds a lock taken
announces that like a blocking operation. If the workers often wait, the watcher compares how many turns they start
together with how many one worker started before. If that isn't clearly more, all active workers but one stop, and the
pool waits before it tries more of them again. The wait gets longer each time that more workers don't help. The number of
turns alone doesn't decide, because tasks can do more or less in each turn when they run side by side.

Every active worker has its own queue for movable tasks, so a turn needs no lock that other workers use all the time. A
task that a worker starts or wakes goes to the end of that worker's queue, and its turns follow in that order. A worker
with an empty queue takes half of the tasks from another one. One more set of queues is shared. It has the tasks that
are bound to a thread, and the movable tasks that a thread without a queue made ready, such as the main thread. A worker
that blocks leaves its queue to the others.

A task that is always ready can't keep others waiting. Workers look at the shared queues after a fixed number of turns,
even if their own queue has tasks. The same look covers the queue of a worker that blocks or is in a long turn. The
watcher points the other workers to it.

Whether a task waits is a single word that every thread changes atomically. A wake of a task that is ready or runs
leaves a note there, which the end of the turn finds. No wake is lost that way, and a wake takes no lock except for the
queue that gets the task.

A thread that finds no task looks for changes for a few microseconds before it sleeps, because waking a sleeping thread
takes longer than most short waits. With one processor it sleeps at once, because no other thread can change anything
while it looks. Only one idle worker looks. The others sleep until the watcher wants them or the first one leaves, and
the watcher sleeps while no worker is active. An idle pool therefore uses no processor time.

A change wakes only the threads that can act on it. A movable task wakes a worker only if none is active. The last
active worker that blocks wakes the idle one only for a ready task or for sockets that need a thread to watch them. A
task that is bound to the thread which made it ready wakes nobody, because that thread takes the task as soon as its
current one pauses. A worker takes its next task in the same scheduler step that ends its current turn. The end of a
task wakes other threads only if one of them waits for that task or for a free slot.

A failed start for a blocked worker rolls back and leaves the pool open, because the blocked worker continues when its
operation ends. A failed start for the first demand closes worker admission, because movable tasks would have no thread.

Async operations suspend their task rather than block its thread. Standard-library operations that wait for the
operating system or another thread announce the blocking call themselves, so calling code needs no clause.

A channel operation that can finish at once never enters a queue. Any other one records a task event with its queued
waiter. A waiting send leaves its message in the queue. The receive that frees a slot moves the first of these messages
into it, or takes the message itself when the channel has no slots, and then signals the sender. A sender thus needs no
turn before its message is sent, and the queue empties as fast as the receiver works. A waiting receive takes its
message itself. An arriving message signals only the first one, and a receive that leaves the queue signals the next.
The end of the receiver signals every waiting send, which takes its message back. The end of the last sender signals the
first waiting receive.

## Sockets and child processes

A task that can't read from a socket or write to it yet suspends, and a readiness queue of the operating system tells
when it is worth another try. The process has one queue. No thread exists only to wait for it, because handing a task to
another thread costs more than most requests do. A thread that finds no task waits for the queue instead of sleeping, so
it continues with the socket's task itself. A change that would wake a sleeping thread interrupts this wait. Only one
thread of the process waits like that, and the others sleep as before. With one processor, a thread that waits for
a certain task leaves the queue to the active worker. Otherwise every ready socket would interrupt that worker only to
wake the thread.

While tasks are ready no thread waits, so the workers look at the queue themselves after a few turns. The watcher looks
too, because a turn can take long. It rests while another thread waits for the queue. Several executions share the
queue, and the waiting thread can belong to any of them. When it leaves, it therefore wakes the watchers of all of them.

Each direction of a socket has a task event that belongs to the process rather than to one execution. Other threads can
signal it at any time, also while the task opens it again. The operating system reports a change only once, so a task
counts the signals before it tries the operation. The event opens again only if no other signal came since then. A task
thus never hides a change from another one.

Linux and macOS tell about every change by themselves. Windows can lose the notice about a change that comes while
a thread takes an earlier one. There a task asks for a notice right before it waits, and the answer also covers what was
ready before. A notice ends the requests of both directions, so each waiting task tries again and asks anew.

The same queue tells when a child process has ended, except on Windows. There the thread pool of the system waits,
because its completion ports can't watch a process. The end of a name lookup arrives there in the same way. In all cases
the runtime only signals an event. It never reaps a process, because the owner in the standard library does that once
its task continues. The watch ends before that, since the system can then give the number of the process to another one.

The service that drives the queue becomes part of a program only when the program can wait for a socket or, outside
Windows, for a child process. The scheduler reaches it through an address that is published when a task waits for one of
them for the first time. A program that only makes blocking calls therefore needs nothing of what the queue asks of the
operating system.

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
