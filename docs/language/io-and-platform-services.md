# I/O and platform services

Bray exposes portable external I/O, process, time, and entropy facilities through ordinary declarations in the `std`
package. These declarations obey normal visibility, ownership, checking, target-availability, and package-interface
rules.

No I/O declaration is ambient. A reference into another logical module requires a matching `using` declaration and
follows ordinary qualified-path lookup. `using` does not introduce unqualified names. References within the same logical
module need no self-import.

## Service modules

The portable public service modules specified by this chapter are:

| Module        | Public responsibility                                                          |
|---------------|--------------------------------------------------------------------------------|
| `std.io`      | Byte streams, standard input and output, buffering, flushing, and I/O failures |
| `std.path`    | Lossless target-native paths and explicit text conversion                      |
| `std.fs`      | Files, directories, metadata, traversal, and filesystem mutation               |
| `std.process` | Process context, child-process control, and typed Bray child-process protocols |
| `std.time`    | Durations, monotonic instants, wall-clock values, deadlines, and timers        |
| `std.net`     | Network addresses, name lookup, TCP connections and UDP datagrams              |
| `std.random`  | System entropy and deterministic pseudorandom generation                       |

Other public `std` modules remain outside this chapter. `std.atomic`, `std.run`, and `std.task` belong to
[standard-library concurrency and parallelism](async-and-concurrency/standard-library-concurrency.md). `std.memory`
belongs to [the standard-library memory surface](targets-layout-abi-and-raw-memory/standard-library-memory-surface.md).
`std.ffi`, `std.ffi.c`, `std.dynamic`, and the target-specific `std.os.*` modules belong to
[targets, layout, ABI, and raw memory](targets-layout-abi-and-raw-memory.md). Core data and testing modules are ordinary
standard-library surfaces rather than platform services specified here.

These modules can use internal trusted declarations to reach the selected target. Internal declarations are not public
`std` surface, require explicit internal-use acknowledgement from consuming packages, and do not change the
semantics specified here.

These modules are not recognized by spelling. Their declarations remain ordinary standard-library declarations unless
another language rule explicitly identifies a particular declaration as built-in or recognized.

## Byte streams

`std.io` readers and writers transfer bytes. Text I/O is built by explicitly encoding or decoding text through the
standard text contracts.

A read can produce fewer bytes than the supplied destination can hold. Reading zero bytes into a non-empty destination
means that the stream has reached its end. A write can accept fewer bytes than supplied, and callers or buffering
wrappers continue until the requested sequence is committed or a typed failure is returned.

The public I/O surface has three levels. `print` and `print_line` are the ordinary output operations. They take a value
of any type that has `std.format.Format<PrintSink>` and write its text with ordinary options. Numbers, texts and other
copyable values need no explicit borrow. A borrow prints like the value that it reaches, so `print_line(&path)` leaves
`path` with the caller. The text is complete before standard output is acquired, so a value can print something else
while it is formatted. Both return `unit` on success and panic if acquiring standard output, writing text or the line
ending, or flushing fails. Both flush before returning. `print_line` appends one `\n` byte. Callers that need to handle
output failures use a standard-output writer. `write_all`, `write_all_async`, `read_exact`, and `read_exact_async` expose
complete byte-transfer failures and exact progress. The `Reader`, `Writer`, `AsyncReader`, and `AsyncWriter` operations
expose individual partial transfers for buffering, streaming, and resource adapters.

```bray
using std.io;

std.io.print_line("ready");
std.io.print_line(5);
std.io.print_line(&path);
```

`Writer.write_all` and `AsyncWriter.write_all_async` are default trait methods that commit a complete borrowed byte
slice through the required partial-write operation. `Reader.read_exact` and `AsyncReader.read_exact_async` are default
trait methods that initialize a complete borrowed destination through the required partial-read operation. They retry
partial transfers and return an `IoError` whose `transferred` value is the
exact completed prefix when a transfer fails. Reaching the end of a stream before `read_exact` fills its destination is
a `BrokenStream` failure with that same exact progress. A stream result that claims more bytes than the offered range is
an invalid transfer failure.

`Reader.read_all` returns all bytes up to the end of the stream. `BufferedReader.read_line` returns the bytes of the next
line without its line ending, or `none` at the end of the stream. A line ends with `\n` or `\r\n`. A `\r` that no `\n`
follows belongs to the line. An empty line is an empty buffer. A last line without a line ending is returned like any
other. Both operations hold their result in memory, so a stream or a line without an end can use up all of it. When the
source fails, the bytes that were read for the result are lost, and `transferred` is their number.

`std.io.copy` moves all bytes up to the end of a reader to a writer and returns their number. It does not flush the
writer. When either side fails, `transferred` is the number of bytes that the writer accepted. These operations have
asynchronous forms with the same rules.

Buffered readers and writers use one owned fixed-capacity staging area. Small writes coalesce until the staging area
must be drained or the caller explicitly flushes. Draining staged bytes does not flush the underlying resource. A write
at least as large as the staging capacity bypasses an empty staging area and transfers directly from the caller's
borrowed slice. A read into a destination at least as large as the staging capacity bypasses an empty staging area and
transfers directly into the caller's borrowed slice. These rules apply equally to synchronous and asynchronous forms.
Bulk staging transfers use the standard memory copy operations, while direct transfers add no intermediate allocation
or full-payload copy.

`into_source` ends a buffered reader and returns its source. Bytes that the reader has staged are lost. `into_sink` and
`into_sink_async` flush a buffered writer, end it and return its sink. When the flush fails, they return the error, and
the staged bytes are lost. A program that wants to try again calls `flush` first. A failed flush keeps the staged bytes
that the sink did not accept, so the next flush continues after them.

When a buffered writer ends while it still holds staged bytes, its end returns an error and the bytes are lost. An
[unfinished](lifecycle/finalization.md) writer can't end on a successful exit. `finish` and `finish_async` consume the
writer, drain it, and return the error of the sink. A successful flush also finishes the writer until the next write.

Flush is an explicit operation. Successful flush means that bytes buffered by the Bray wrapper have been handed to the
underlying stream according to that stream's contract. It does not promise physical persistence unless the specific
resource operation also provides that guarantee.

Standard input, standard output, and standard error are process-root resources. Their handles are nonforgeable values.
Concurrent access follows the synchronization contract of the standard-library wrapper and does not permit an
unsynchronized data race.

Each standard-input, standard-output, and standard-error operation has one guard owned by the concrete standard stream.
Every `StandardInput.read` call holds the input guard for the complete read, so independently obtained input values
coordinate through the same process-root owner. A `print` or
`print_line` call holds that guard across every partial-write retry, the optional line ending, and the final flush. A
direct `Writer.write` or `Writer.flush` call on a standard stream is one operation with its own guard. Synchronous and
asynchronous forms use the same boundary.

The native write and flush leaves require an active guard and add no synchronization of their own. Generic writer,
formatting, and buffering code also add no stream guard. A buffered standard stream therefore acquires the concrete
stream guard only when it transfers or flushes bytes, and its flush and destruction paths do not recursively acquire a
guard already held by the buffer.

The guard ends on success, returned error, panic, cancellation, and ordinary destruction. Captured, discarded, and
inherited standard streams use the same operation boundary while owning independent destination mechanisms. Files and
process pipes are owned resources accessed through exclusive mutation, so their native leaves add no standard-stream
guard.

## Paths and filesystems

A `std.path` value preserves one target-native path losslessly. A path is not required to be valid UTF-8. Converting
text into a path validates the selected target's path restrictions, and converting a path into text is fallible when the
native value has no lossless UTF-8 representation. Printing a path replaces each part that has no UTF-8 representation
with the character U+FFFD.

Path value equality, ordering and hashing operate on the exact native representation, and the total ordering is
target-defined. They do not query the filesystem or claim that two differently represented paths identify the same
object. Lexical normalization is explicit and produces another path value.

Filesystem resources are non-copyable owned values. Opening a file or directory transfers one resource obligation into
the returned owner. `File.close` and `Directory.close`, including their asynchronous forms, consume their owner and
return the error of the platform. When an owner ends without `close`, its finalizer releases the resource and
[reports](async-and-concurrency/cancellation.md#cleanup-reports) an error from the platform.

An open file, a directory, a pipe of a child process and a dynamic library can be used in a
[`with` expression](expressions/with-expressions.md). It closes the owner on every path that leaves the body. The error
of the platform belongs to the `with` expression when the body completes normally. A buffered writer whose sink is a
`Writer` that [can end anywhere](contracts-and-trust/static-constraints.md) is finished in the same way.

```bray
func write_names(pos path: &std.path.Path, pos names: &[string]) -> Result<unit, std.io.IoError>
{
    let options: std.fs.OpenOptions = std.fs.OpenOptions(
        access = std.fs.FileAccess.Write,
        creation = std.fs.FileCreation.CreateOrTruncate,
    );

    return with mut file = try std.fs.File.open(path, options = options)
    {
        try with mut writer = std.io.BufferedWriter<&mut std.fs.File>(&mut file)
        {
            for name in names.*
            {
                try writer.write_all(name.as_bytes());
                try writer.write_all("\n".as_bytes());
            }
        };
    };
}
```

A mutable borrow of a reader or a writer is a reader or a writer as well. A buffered stream can therefore use a file that
the caller keeps.

Without options, `File.open` opens an existing file for reading.

`std.fs.read` returns the whole content of a file. `std.fs.write` creates a file with the given content or replaces the
content of a file that exists. It empties the file first and then writes from its start. Until it returns, others can
observe an empty file or only a first part of the content, and an error or the end of the process can leave the file
that way. A program that must not expose such a state writes another file, calls `File.sync` and renames it.

The result of closing a file does not show whether its data reached the disk. `File.sync` writes the data to the disk
and returns an error when that fails. Source that must know calls it before the file ends.

Relative filesystem paths resolve against the working directory in the
[process-context snapshot](#process-context) of the product instance. Bray does not provide an operation that mutates a
process-wide current directory. A child process can instead receive an explicit working directory in its construction
request.

`std.fs.entries` returns all entries of a directory in one list, ordered by the target path ordering of their names. The
whole list is in memory at once. `Directory` returns the entries one by one in an order that the target chooses, and is
meant for large directories. The name of an entry is relative to its directory. Its metadata describes the entry itself.
For a symbolic link, that is the link and not its target. `std.fs.metadata` describes what a path leads to. For a
symbolic link, that is its target, and a link without a target is an error.

## Process context

Each product instance has one immutable process-context snapshot containing:

- process identity,
- process arguments,
- environment entries,
- and the working directory.

The snapshot is formed when the product instance is activated, before any source of the product runs. An executable or
test product is activated when its process starts. A loaded library product is activated by the first foreign entry into
it, so its snapshot shows the process at that entry. Entries that arrive at the same time observe one snapshot.

A product instance is activated even when a part of its snapshot is unavailable. The first operation that needs the
missing part fails.

Standard input, standard output, and standard error are separate process-root resources obtained through `std.io`. They
are not encoded as interchangeable handles in the process-context snapshot.

Public `std.process` accessors observe this snapshot. Changes made to host-global process state after the snapshot was
formed are not visible through it.

Arguments and environment entries preserve target-native units losslessly. Their conversion to and from UTF-8 text is
explicit and fallible where the selected target cannot represent the requested value.

Environment lookup and duplicate-key validation use the selected target's environment-key comparison rules. When a key
appears more than once, only its first entry is part of the snapshot. A native entry that has no key is left out.
Iteration is ordered lexicographically by the unsigned target-native code units of each key and is deterministic. This
ordering does not replace the target's key-equality rule.

Bray does not expose mutation of the current process environment. A child-process request builds an explicit environment
from an empty set or the immutable snapshot and applies explicit additions and removals. Inheritance is
therefore a declared request policy rather than hidden ambient behavior.

`std.process.Id` and `Environment` are nonforgeable value types with no public primary construction.
`EnvironmentEntry` is an ordinary owned product. The public process-context declarations are:

```bray
using std.collection;
using std.path;

struct EnvironmentEntry
{
    key: std.path.NativeText;
    value: std.path.NativeText;
}

impl Environment
{
    func get(pos key: &std.path.NativeText) -> (&std.path.NativeText)?
        borrows(self);
    func get(pos key: &std.path.NativeText, default: &std.path.NativeText) -> &std.path.NativeText
        borrows(self, default);
    func entries() -> &[EnvironmentEntry]
        borrows(self);
}

func current_id() -> Id;
func arguments() -> &std.collection.List<std.path.NativeText>;
func environment() -> Environment;
func current_directory() -> std.path.Path;
```

`arguments()` excludes the executable path. `Environment.get` uses target environment-key equality.
`Environment.entries` orders the entries by the unsigned target-native code units of their keys, so the order doesn't
depend on the host. `current_directory()` returns the working directory in the snapshot and never observes later
host-global mutation. Two `Id` values are equal exactly when they identify the same process lifetime in the same host
observation domain.

## Child processes

`std.process` distinguishes raw child-process control from the typed Bray process protocol.

A raw child-process owner controls one operating-system child. Construction specifies the executable, arguments,
environment, working directory, and standard-stream policy. The owner remains responsible for the child until it has
terminated and been reaped.

Waiting, requesting cooperative termination, forcing termination where supported, and reaping are distinct operations. A
termination request does not itself resolve ownership. An error path cannot abandon a live or unreaped child.

Process creation, capacity, permission, transport, signalling, waiting, and reaping failures are typed operational
failures. A normal nonzero exit status or target termination status is process outcome data rather than a panic.

The higher-level `std.process.Process<T>` contract adds authenticated Bray protocol behavior and yields `RunResult<T>`
only for a conforming Bray child. Its encoding, decoding, panic-report, cancellation, and commit-ordering rules are
defined by [standard-library concurrency and parallelism](async-and-concurrency/standard-library-concurrency.md).
Arbitrary external programs use an explicit exit representation and are not treated as Bray runs.

`ChildCommand` is the mutable construction request. `ChildProcess`, `ChildInput`, and `ChildOutput` are nonforgeable
owners with no public primary construction. The public raw child-process declarations are:

```bray
using std.io;
using std.path;

union ChildStreamPolicy
{
    Inherit;
    Null;
    Piped;
}

union EnvironmentPolicy
{
    Empty;
    InheritSnapshot;
}

union ChildErrorKind
{
    Creation;
    Waiting;
    Termination;
    Reaping;
}

struct ChildError
{
    kind: ChildErrorKind;
    io: std.io.IoError;
}

union ExitStatus
{
    Code(pos code: i32);
    TargetTermination(pos code: i64);
}

impl ChildInput
{
    consume enter() -> Self;
    exit(pos pipe: Self) -> Result<unit, std.io.IoError>;
    consume mut func close() -> Result<unit, std.io.IoError>;
}

impl ChildOutput
{
    consume enter() -> Self;
    exit(pos pipe: Self) -> Result<unit, std.io.IoError>;
    consume mut func close() -> Result<unit, std.io.IoError>;
}

impl ChildCommand
{
    construct(pos executable: std.path.Path) -> Self;
    mut func add_argument(pos value: std.path.NativeText);
    mut func set_environment_policy(policy: EnvironmentPolicy);
    mut func set_environment(pos key: std.path.NativeText, pos value: std.path.NativeText);
    mut func remove_environment(pos key: &std.path.NativeText) -> unit;
    mut func set_working_directory(pos path: std.path.Path) -> unit;
    mut func set_standard_input(policy: ChildStreamPolicy) -> unit;
    mut func set_standard_output(policy: ChildStreamPolicy) -> unit;
    mut func set_standard_error(policy: ChildStreamPolicy) -> unit;

    consume func spawn() -> Result<ChildProcess, ChildError>;
}

impl ChildProcess
{
    func id() -> Id;

    mut func take_standard_input() -> ChildInput?;
    mut func take_standard_output() -> ChildOutput?;
    mut func take_standard_error() -> ChildOutput?;

    mut func request_termination() -> Result<unit, ChildError>;

    mut func wait() -> Result<ExitStatus, ChildError>;
    mut async func wait_async() -> Result<ExitStatus, ChildError>;

    mut func force_termination() -> Result<ExitStatus, ChildError>;
}
```

`ChildCommand` begins with no child arguments, `EnvironmentPolicy.InheritSnapshot`, no explicit working directory, and
`ChildStreamPolicy.Inherit` for every standard stream. Without an explicit working directory, the child starts in the
working directory of the [process-context snapshot](#process-context) of the product instance. A piped handle can be
taken at most once. Inherited and null policies produce no pipe owner.

`ChildInput` implements `std.io.Writer`. `ChildOutput` implements `std.io.Reader`. Their `close` operations consume the
pipe and return the error of the platform. When a pipe ends without `close`, its finalizer releases it and reports an
error from the platform.

`request_termination` requests termination while retaining the process owner. Successful `wait`, `wait_async` or
`force_termination` reaps the child, closes retained pipes, and establishes `ChildProcess.complete`. An error retains
unresolved resources in the borrowed owner, so the caller can retry or transfer that owner. `is_complete()` has checked
postconditions that establish whether the completion predicate holds. A process owner without a completion proof can't
end on a successful exit.
`ChildProcess.id()` is observational and grants no termination, waiting, raw-handle, or shared-memory authority
independently of the owner. It returns the same `Id` after the child has ended and has been reaped.

`wait` blocks its thread and `wait_async` suspends its task until the child has ended. Both first close the pipes that
nobody has taken, so a child that reads its input finds the end. No thread is held for each child that a task waits for.

Cancelling a wait doesn't end the child. A task that is suspended in `wait_async` observes the request at once, and the
child keeps running. The `ChildProcess` still owns it, so the program can wait again or end the child. When that owner
ends while the child still runs, it ends the child by force and reaps it.

`spawn` does not return an error while retaining an unowned live child. If failure occurs after operating-system
creation, it forces termination where necessary and reaps before returning.

## Time

`std.time` distinguishes exact durations, monotonic instants, absolute timestamps, local calendar values, UTC offsets,
and named time zones. These concepts do not convert implicitly.

A monotonic instant is meaningful only within the process and clock domain that produced it. Readings from that domain
do not precede earlier readings. Monotonic instants can measure elapsed time and establish deadlines, but they are not
calendar timestamps and are not portable serialized values.

A wall-clock reading produces an absolute timestamp. It can move forward or backward when the host clock is adjusted.
Algorithms requiring elapsed-time ordering use the monotonic clock instead.

A date and local date-time use the proleptic Gregorian calendar without identifying an instant. Invalid fields are
rejected rather than normalized. A UTC offset identifies one fixed displacement from UTC but is not a named timezone. A
named timezone uses the IANA timezone rules shipped with the selected standard library.

Converting an absolute timestamp through a timezone produces exactly one local date-time and offset when `Date` can
represent its year, and `none` otherwise. Converting a local date-time through a timezone explicitly reports whether it
is unique, occurs twice during a backward transition, or does not occur during a forward transition. The general
conversion never silently chooses an earlier or later interpretation.

Exact durations and calendar periods are different types. Exact duration arithmetic changes an instant by a fixed
elapsed amount. Calendar-period arithmetic changes calendar fields and can require an explicit invalid-date or
timezone-transition policy. Adding 24 hours is not assumed to be equivalent to adding one local calendar day.

Strict RFC 3339 and ISO 8601 interchange is locale-independent. Named-zone behavior and timezone aliases use the
selected standard library's pinned timezone database, so compilation and execution do not depend on the host's database
version or perform runtime downloads.

```bray
using std.time;

let day = std.time.Date(2026, 8, 30);
let time = std.time.TimeOfDay(14, 45, 0, nanosecond = 125000000);
let start = std.time.Timestamp(0);
let parsed = try std.time.Timestamp.parse(&"2026-08-30T14:45:00.125Z");
```

`Date`, `TimeOfDay`, `LocalDateTime`, and `Timestamp` use primary constructors for component values. Defaulted
nanosecond parameters remove redundant arity variants. Their `parse` functions keep strict ISO 8601 and RFC 3339 text
parsing visible at call sites.

Durations and timestamps have nanosecond precision. Timestamp identity is relative to the Unix epoch and independent of
its calendar or timezone interpretation. A timestamp before the epoch has negative seconds, and its nanoseconds still
count forward from them. Named zones expose their name and database version, not a process-local handle. Dates have the
years from -32767 through 32767, where year 0 precedes year 1.

Civil time-of-day seconds fields range from 0 through 59. Civil time constructors and text parsers reject leap-second
spellings such as `23:59:60` rather than normalizing them.

Example: these calls occur in an ordinary body whose module declares `using std.time`:

```bray
let ordinary = std.time.TimeOfDay(23, 59, 59);
let invalid = std.time.TimeOfDay(23, 59, 60);
```

Both calls are accepted source. `ordinary` holds a time, while `invalid` is `none` because its seconds field is outside
the civil-time range. An invalid field gives `none`. It does not panic, and it does not reject the program.

`Duration` has a named constructor for each other unit, from `hours` to `microseconds`. `Duration.milliseconds(1500)` is a
second and a half. A count of hours or minutes that no duration can hold is a violated precondition.

A duration or timestamp whose nanosecond argument is a whole second or more is a violated precondition instead, because
the seconds argument expresses every whole second.

Parsing consumes the complete input unless an explicitly named prefix parser is used. `ParseError` has the byte offset
where the text stops being valid. For a field with a value that is not allowed, that is the start of the field. RFC 3339
has only the years from 0 through 9999 and offsets of whole minutes, so writing any other timestamp in that form gives
`none`. Formatting patterns are validated Bray values, and localized names belong to separate locale services.

`+` and `-` add and subtract durations, and move a timestamp or an instant by a duration. The difference of two timestamps
or two instants is a duration, which is negative when the right one is later. An operator panics when its type cannot
hold the result. `checked_add` and `checked_subtract` give `none` instead.

```bray
let started = try std.time.Instant.now();
let deadline = started + std.time.Duration(30);
let left = deadline - try std.time.Instant.now();
```

Clock resolution is explicit target information. Reading either clock is an I/O effect and can return a typed failure when the selected service cannot
provide a valid reading.

A blocking wait blocks its thread. An async wait suspends its task. A wait for a negative duration ends at once.

## Network addresses

`std.net` has a type for each kind of address. All of them are plain values that can be copied, compared, ordered,
printed and used as keys.

| Type          | Value                                               | Example                             |
|---------------|-----------------------------------------------------|-------------------------------------|
| `Ipv4Address` | An address of version 4 of the Internet Protocol    | `192.0.2.1`                         |
| `Ipv6Address` | An address of version 6 of the Internet Protocol    | `2001:db8::1`                       |
| `IpAddress`   | An address of either version                        | `192.0.2.1`, `2001:db8::1`          |
| `Address`     | An IP address with a port and, if needed, its scope | `192.0.2.1:80`, `[2001:db8::1]:80`  |

```bray
using std.net;

let server = std.net.Address(
    std.net.IpAddress.V4(std.net.Ipv4Address(192, 0, 2, 1)),
    port = 80,
);

let parsed = try std.net.Address.parse(&"192.0.2.1:80");
```

A link-local IPv6 address can belong to several networks of one machine. The scope of an `Address` is the number of the
network that is meant, as in `[fe80::1%3]:80`. All other addresses have the scope 0, which is not printed. Another scope
for an IPv4 address is a violated precondition.

`parse` reads the whole text and accepts no spaces, no names of machines or networks and no leading zeros in decimal
numbers. `ParseError` has the byte offset where the text stops being valid. For a number that is too large or has a
leading zero, that is the start of the number.

An IPv6 address prints in the form of RFC 5952, so equal addresses have equal texts. It has lowercase letters, and `::`
stands for the first of its longest runs of zero groups if that run has at least two of them. An address that holds an
IPv4 address prints as `::ffff:192.0.2.1`, and `to_ipv4` returns the IPv4 address in it.

Addresses are ordered by version, then by number, port and scope. `from_bytes` and `to_bytes` use the order in which a
network sends the bytes.

## Name lookup

`std.net.lookup` returns the IP addresses of a machine with a name. The address that is probably the best to reach comes
first.

```bray
using std.collection;
using std.io;
using std.net;

func find_server() -> Result<std.collection.List<std.net.IpAddress>, std.io.IoError>
{
    return std.net.lookup(&"example.com");
}

func connect_to_server() -> Result<std.net.TcpStream, std.io.IoError>
{
    return std.net.TcpStream.connect(&"example.com", port = 80);
}
```

`connect` with a name and a port looks up the name and tries its addresses one after the other. Its error is that of the
last address. A time limit covers the lookup and all attempts together. Each attempt gets an equal share of the time that
is left, so an address that never answers leaves time for the others.

A lookup uses the settings of the operating system. These cover its file of known names, its name servers and the
endings that it adds to short names. The results aren't kept, so each call can return other addresses.

A name without an address is the error `NotFound`, and so is a text that can't be a name. A name has parts of 1 to 63
letters, digits, hyphens and underscores with dots between them, and at most 253 characters. A name with other letters
has to be in its ASCII form, which starts with `xn--`. The text can also be an IP address, which needs no lookup.

## TCP connections

A `TcpListener` accepts the connections of clients at an address. A `TcpStream` is one connection, and it implements the
reader and writer traits of `std.io`. What one end writes, the other end reads in the same order.

```bray
using std.io;
using std.net;
using std.time;

func answer(pos listener: &std.net.TcpListener) -> Result<unit, std.io.IoError>
{
    let (accepted, _) = try listener.accept();

    return with mut stream = accepted
    {
        stream.set_time_limit(std.time.Duration(30));

        let mut message: [u8; 4] = [0; 4];

        try stream.read_exact(&mut message[..]);
        try stream.write_all(&message[..]);
    };
}

func ask(pos server: std.net.Address) -> Result<[u8; 4], std.io.IoError>
{
    return with mut stream = try std.net.TcpStream.connect(server)
    {
        let mut reply: [u8; 4] = [0; 4];

        try stream.write_all(&b"ping"[..]);
        try stream.read_exact(&mut reply[..]);

        yield reply;
    };
}
```

A listener that is bound to the port 0 gets a free port, which `address()` returns. A listener at
`std.net.Address.any(port = 80)` serves all networks of the machine and takes clients of both versions of the Internet
Protocol, as far as the machine supports them. The address of a client that uses IPv4 is always an `Ipv4Address`.

A write returns when the system has taken the bytes, which can be before the other end has them. Small messages are sent
at once. `set_send_at_once(false)` lets the system collect them for a moment, which needs fewer packets.

`close_writing` tells the other end that no more bytes come, and reading goes on. A read returns zero after the other
end has done that. `split` lends one half for reading and one for writing, so two tasks can use both directions at the
same time.

A stream or listener closes at the end of its value. `close` and `with` do the same and also return an error. A write to
a connection that the other end has ended returns an error and has no other effect on the process.

## UDP datagrams

A `UdpSocket` exchanges separate messages, called datagrams, with any address. A datagram arrives whole or not at all. It
can also arrive twice, or after a later one.

```bray
using std.io;
using std.net;

func answer(pos socket: &std.net.UdpSocket) -> Result<unit, std.io.IoError>
{
    let mut buffer: [u8; 1500] = [0; 1500];
    let question = try socket.receive(&mut buffer[..]);

    if !question.is_truncated
    {
        try socket.send(&buffer[0..question.length], to = question.sender);
    }

    return Ok(unit);
}
```

`UdpSocket.bind` starts to receive at an address, with the same meaning of the port 0 and of `Address.any` as for a TCP
listener. `receive` returns a `Datagram` with the sender, the number of bytes in the buffer, and `is_truncated`. That is
true when the datagram was longer than the buffer, and the rest of it is then lost. A datagram can have no bytes.

`send` sends all bytes as one datagram. More bytes than one datagram can carry are the error `InvalidInput`, and nothing
is sent.

`connect` turns the socket into a `UdpConnection` with one partner. Its `send` needs no address, and its `receive` returns
only datagrams of the partner. Connecting sends nothing. When nobody receives at the address of the partner, a later
call can return the error `ConnectionRefused`. A `UdpSocket` never reports this.

Several tasks can send and receive on the same socket. It closes in the same ways as a TCP stream.

## Waiting for the network

Every call that can wait has a blocking form and an async one, such as `read` and `read_async`. The blocking form
[announces](async-and-concurrency/standard-library-concurrency.md) that it blocks. The async form suspends only its own
task. Both can be used on the same stream, listener or socket.

`set_time_limit` limits how long one call waits. The call then returns the error `TimedOut`, and the connection or
socket stays usable. A call without a limit waits as long as it takes. `TcpStream.connect` has a parameter `limit`
instead, because no stream exists yet. Without it, the operating system decides when an attempt fails. An async call can
also be cancelled, for example by `std.concurrent.within`:

| Cancelled call              | Effect                                                                       |
|-----------------------------|------------------------------------------------------------------------------|
| `accept_async`              | The next call accepts the client.                                            |
| `lookup_async`              | The lookup is given up.                                                      |
| `connect_async`             | The attempt is given up.                                                     |
| `read_async`                | No byte is lost. The next read returns it.                                   |
| `read_exact_async`          | The bytes that it has already read are lost to later reads.                  |
| `write_async`               | The system has taken no byte.                                                |
| `write_all_async`           | An unknown part was sent, so the program should close the connection.         |
| `receive_async`             | No datagram is lost. The next receive returns it.                            |
| `send_async`                | Nothing was sent.                                                            |

A time limit has the same effects as a cancellation.

## Entropy and random generation

System entropy is an external nondeterministic input. Requesting it is an I/O effect and can fail. Failure never causes
an implicit fallback to time, process identity, memory addresses, or another predictable seed.

Deterministic pseudorandom generators are ordinary owned Bray values. Equal generator algorithm identity and seed state
produce the same output sequence. Their methods do not read system entropy implicitly.

A convenience that creates a generator from system entropy is explicitly fallible and nondeterministic. APIs that need
reproducible results accept an explicit generator or seed rather than consulting ambient state.

`std.random.Generator` uses xoshiro256**. Its 32-byte seed is decoded as four little-endian `u64` words. An all-zero
seed uses `[11400714819323198485, 0, 0, 0]` instead. `fill` writes successive `next_u64` results in little-endian byte
order. Each call consumes enough complete words to fill its destination and discards unused bytes of the last word.
An empty destination consumes no words. Equal seeds and the same sequence of operations produce equal output on every
target.

## Effects and execution requirements

Files, terminals, processes, clocks, environment state, and entropy are external state under the language's I/O effect
rules. Effect-free contexts cannot access them.

Operations of the standard library that can block their thread [announce
it](async-and-concurrency/execution-requirements.md#blocking). An async operation must suspend its task or announce the
blocking part. Declaring a function `async` does not make a blocking platform operation nonblocking.

I/O owners and values carry ordinary ownership, borrowing, dependency, capability, lifecycle, and finalization
contracts. Passing a resource or dependent buffer across a task, native thread, process, callback, or suspension
boundary is valid only when the destination preserves those contracts.

## Failures

Expected external failures are typed Bray values returned through `Result`. Public failure values expose stable
categories and can retain target-specific numeric codes for inspection. Host-authored prose is not a stable semantic
value.

Using an unavailable target service or linking a product without a required platform service is rejected before the
product runs. Such a rejection is not a runtime failure value.

Malformed data, denied access, missing paths, exhausted process capacity, interrupted operations, unavailable clocks,
and entropy failure do not permit a panic from the standard library or from built-in operations. A panic is reserved for
a violated language or trusted-boundary invariant.

Private native service bindings with a fixed C result contain uncaught panic and cancellation at that boundary. After
local cleanup, they report the failure and terminate. They do not unwind through the native caller or return an ordinary
result after abnormal completion. Expected operational failures still use the declared status result. A service that
supports cancellation as an ordinary outcome must represent it in its declared protocol.

A native invocation carries only its explicit protocol outputs. Omitted argument defaults execute in the caller and
retain their own Bray completion and cleanup behavior.

## Target availability

The following built-in boolean target properties describe platform-service availability:

```bray
target.platform.process_context
target.platform.standard_streams
target.platform.filesystem
target.platform.child_processes
target.platform.monotonic_clock
target.platform.wall_clock
target.platform.entropy
target.platform.dynamic_loading
```

The corresponding service operations are target-conditional declarations. Using an unavailable operation is a
compile-time error. A target-disabled module contribution can exclude unavailable operations through the normal
target-gating rules.

A true condition promises the complete service semantics required by this specification. It does not reveal a native
symbol, artifact path, operating-system handle representation, or implementation language.

`target.platform.dynamic_loading` promises the dynamic-library operations defined by the
[foreign standard library](targets-layout-abi-and-raw-memory/foreign-standard-library.md#dynamic-libraries).
It does not permit ambient path search or make dynamically loaded code part of the package graph.

## Navigation

- [Language index](index.md)
- [Built-in declarations and standard library recognition](built-ins-and-standard-library.md)
- [Async and concurrency](async-and-concurrency.md)
- [Targets, layout, ABI, and raw memory](targets-layout-abi-and-raw-memory.md)
