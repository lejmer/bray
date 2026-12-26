# Target control and inline assembly

This chapter defines Bray operations whose meaning depends on selected-target instructions or on the ordering of memory
effects. They are built-in declarations. Every operation is checked statically, and its contract is preserved in
compiled package interfaces.

## Volatile access

`core.target.volatile_load` and `core.target.volatile_store` perform one host-address-space volatile access. Their
raw-memory predicates establish validity, alignment, and initialization. A volatile read of a copyable value preserves
initialization. A volatile read of a non-copyable value moves the value and consumes the source initialization state. A
volatile store establishes initialization only after the store completes.

`core.target.device_volatile_load` and `core.target.device_volatile_store` use `DevicePointer<T>`, which is not
interchangeable with host `DataPointer<T>`. The selected target assigns the device pointer's exact address-space
identity. They require both `raw_memory` and `device_memory`. A target without a device address space rejects them.

The device memory predicates are under `core.target`.

```bray
trusted predicate device_valid_read<T>(pointer: DevicePointer<T>, count: usize);

trusted predicate device_valid_write<T>(pointer: DevicePointer<T>, count: usize);

trusted predicate device_initialized_as<T>(pointer: DevicePointer<T>);

trusted predicate device_aligned_for<T>(pointer: DevicePointer<T>);
```

They mean for device storage what [`valid_read`, `valid_write`, `initialized_as` and
`aligned_for`](raw-memory-predicates-and-capabilities.md) mean for host storage. `device_volatile_load` requires
`device_valid_read` for one value, `device_aligned_for` and `device_initialized_as`. `device_volatile_store` requires
`device_valid_write` for one value and `device_aligned_for`, and it ensures `device_initialized_as`.

Volatile access is not atomic access. It creates no synchronization edge and supplies no inter-thread ordering
guarantee.

## Pointer addresses

`core.target.expose_address` converts a raw pointer to a target-width unsigned address and explicitly discards
provenance. `core.target.from_exposed_address` reconstructs a raw pointer from such an address. Reconstruction does not
establish validity, alignment, initialization, alias authority, allocation ownership, or a borrow dependency.

`core.target.address_equal` and `core.target.address_less` compare exposed target addresses. Equality and unsigned
ordering are therefore address comparisons rather than provenance or allocation-identity comparisons. The operations are
available only where target-width raw addresses are available.

## Barriers and termination

`core.target.single_thread_fence` with order `o` acts as a fence with order `o` for observations made on the current
thread, including code that interrupts the thread and runs on it. It creates no synchronization with any other thread.
`core.target.hardware_fence` performs a target synchronization fence. Both accept `MemoryOrder`. Fence ordering must be
`Acquire`, `Release`, `AcquireRelease`, or `SequentiallyConsistent`. `Relaxed` is rejected because it provides no
meaningful fence contract. A single-thread fence does not create a hardware synchronization edge.

`core.target.abort` performs catastrophic termination without source cleanup, panic propagation, or cancellation
propagation. `core.target.debugger_trap` traps and may continue when a debugger resumes execution.
Abort and diverging assembly have no normal continuation.

`core.target.unreachable` marks a point that execution never reaches. It has the requirement `false`, so a call is valid
only where that point is proven [unreachable](../expressions/expression-results.md#unreachable-points).

`core.target.spin_loop_hint` executes the selected architecture's non-synchronizing spin hint. It does not yield a Bray
task and does not observe cancellation.

## Target properties and feature gates

The selected target profile determines its instruction set, guaranteed instruction features, register classes, physical
registers, supported clobber ABIs, and inline-assembly availability. WebAssembly profiles reject inline assembly.

A target profile has one CPU. One CPU is newer than another CPU of the same target when it has all features of the other
one and at least one more. The program runs on the CPU of its profile and on every newer one. A product that selects no
CPU gets the oldest one of its target. These are the CPUs:

| CPU         | Targets               | Added features                                                                 |
|-------------|-----------------------|--------------------------------------------------------------------------------|
| `x86-64`    | 64-bit x86            | `cmov`, `cx8`, `fxsr`, `mmx`, `sse`, `sse2`, `x87`                             |
| `x86-64-v2` | 64-bit x86            | `crc32`, `cx16`, `popcnt`, `sahf`, `sse3`, `ssse3`, `sse4.1`, `sse4.2`         |
| `x86-64-v3` | 64-bit x86            | `avx`, `avx2`, `bmi`, `bmi2`, `f16c`, `fma`, `lzcnt`, `movbe`, `xsave`         |
| `x86-64-v4` | 64-bit x86            | `avx512bw`, `avx512cd`, `avx512dq`, `avx512f`, `avx512vl`                      |
| `generic`   | 64-bit Arm, not macOS | `fp-armv8`, `neon`                                                             |
| `apple-m1`  | 64-bit Arm macOS      | the features of `generic` and the ones listed below                            |

The features that `apple-m1` adds are `aes`, `altnzcv`, `ccdp`, `ccidx`, `ccpp`, `complxnum`, `crc`, `dit`, `dotprod`,
`flagm`, `fp16fml`, `fptoint`, `fullfp16`, `jsconv`, `lse`, `lse2`, `pauth`, `perfmon`, `predres`, `ras`, `rcpc`,
`rcpc-immo`, `rdm`, `sb`, `sha2`, `sha3`, `specrestrict` and `ssbs`.

Each x86 CPU also has the features of the rows above it. No other CPU can be selected, and a single feature can't be
selected. The same name therefore always selects the same program.

A package built for one CPU can be used by a product for a newer CPU. Using it in a product for an older CPU is an error.

`core.target.feature_enabled` accepts a string literal and returns whether that feature is guaranteed by the selected
profile. The answer is for the CPU that the package containing the call is built for. It stays the same when a product
for a newer CPU uses the package, also in instances of generic declarations that the product creates.

Some registers need a CPU feature. On x86, the `ymm` registers need `avx`. The `zmm` registers, `xmm16` to `xmm31`,
`ymm16` to `ymm31` and the mask registers `k0` to `k7` need `avx512f`. The named `ymm`, `zmm` and mask registers are
available only as clobbers. An assembly operation that uses a register without its feature is rejected.

Assembly feature lists are comma-separated literal feature names. Every named feature must be guaranteed by the selected
profile. Unsupported or dynamically computed feature requirements are rejected.

## Trusted inline assembly

`core.target.assembly<Inputs, Outputs>`, `core.target.diverging_assembly<Inputs>`, and
`core.target.branching_assembly<Inputs, Outputs, Labels>` are trusted built-in declarations. Their template, constraint,
clobber, feature, and option operands must be literals. Inputs and outputs are tuple types, including one-element
tuples. Register and memory inputs are evaluated and moved according to their ordinary typed argument contracts.
Immediate and callable-symbol inputs remain checked compile-time identities and do not become runtime tuple elements. A
continuing assembly operation initializes its output tuple. A diverging operation has no output and no normal successor.
Branching assembly also accepts a tuple of synchronous `func() -> never` label callables. It has one normal result
continuation in addition to its label transfers.

The declarations require `intrinsic`, `raw_memory`, `device_memory`, `unchecked_alias`, and `unchecked_init`. This
capability set makes potential register, memory, device, alias, and initialization effects visible in the containing
trusted declaration. Ordinary source cannot invoke the operations without declaring those capabilities.

The constraint literal is a comma-separated list. A late output begins with `=`. An early output begins with `=&`. An
input-output operand begins with `+`, with `+&` selecting an early input-output operand. Register classes, explicit
physical registers, immediate `i`, symbol `s`, memory `m`, and `label` constraints are checked against each
corresponding tuple element for the selected target. Register operands accept only target-compatible scalar or pointer
representations and widths. Immediates must be checked integer constants. Symbol operands must be direct callable names
whose fully closed instance is retained so the symbol can be resolved. Memory operands must be pointer values. Labels
must be synchronous `func() -> never` values.

Output-bearing constraints come first, followed by pure inputs and labels. Output tuple elements, input tuple elements,
and label tuple elements each follow their own descriptor order. An input-output descriptor contributes one output and
one tied input. Template positions follow constraint positions, so a `+reg,reg` contract uses `$0` for the
output, `$1` for its tied input, and `$2` for the pure input.

The clobber literal is a comma-separated list of target registers and the portable names `memory`, `cc`, `flags`,
`dirflag`, and `fpsr`. `abi:C` and `abi:system` request the selected target's exact caller-saved register set when that
ABI exists. The set includes the registers that the selected CPU adds. Unknown registers, clobbers, and ABIs are
rejected.

The option value is a literal bit set:

| Bit | Contract                                                    |
|-----|-------------------------------------------------------------|
| `1` | Pure assembly with no side effects outside its typed result |
| `2` | The assembly requires an aligned stack                      |
| `4` | Use the Intel assembly dialect on targets that support it   |
| `8` | Assembly may unwind                                         |

Unknown option bits are rejected. Pure assembly cannot declare a memory clobber. Assembly cannot unwind through Bray
frames, so a set unwind bit is rejected deterministically. Local assembler labels remain within the template. A `label`
operand is available only through `branching_assembly` and carries an alternate external transfer target.

The target profile owns inline-assembly availability, target features, register classes, physical registers, clobber
ABIs, and supported syntax dialects. The default dialect follows the selected architecture, with AT&T syntax on x86.
The Intel option is accepted only for an x86 profile that explicitly supports it.

## Related chapters

- [Targets, layout, ABI, and raw memory index](../targets-layout-abi-and-raw-memory.md)
- Previous: [ABI-oriented memory helpers](abi-oriented-memory-helpers.md)
- Next: [Summary](summary.md)
