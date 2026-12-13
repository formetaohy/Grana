# Compute shader scan loops bounded by runtime uniform values are miscompiled into non-terminating loops on NVIDIA 595.71 / Vulkan (wgpu 30.x, naga SPIR-V backend), killing the device

## Environment

- **GPU**: NVIDIA GeForce RTX 2060
- **Driver**: 595.71 (Windows 64-bit, confirmed via `nvidia-smi`)
- **OS**: Windows (x86_64-pc-windows-msvc, rustc 1.100.0)
- **wgpu**: 30.0.2
- **naga**: 30.0.1 — shaders are compiled WGSL → naga → **SPIR-V**; no DXC/DXIL anywhere in the pipeline
- **Backend**: Vulkan (`wgpu::Backends::VULKAN`)
- **Device creation**: `required_limits` = full `adapter.limits()`; features include `TEXTURE_BINDING_ARRAY`, `SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING`, `TEXTURE_FORMAT_16BIT_NORM`, `MULTI_DRAW_INDIRECT_COUNT` in the production app. The crash reproduces identically with the same feature set in the standalone repro.

**Single-GPU limitation**: only this one machine/GPU/driver combination was available. No cross-vendor (AMD/Intel) control was performed, so this report cannot distinguish an NVIDIA driver miscompile from an naga SPIR-V emission that is merely mishandled by this driver. The miscompile victim is however *correct WGSL* with tiny runtime trip counts, so something in the compile chain is unambiguously wrong.

## Summary

In a volume-marching compute shader, a scan loop whose bounds are runtime values read from a uniform buffer —

```wgsl
for (var rank = ideal; rank < count; rank += 1u) { ... }   // scan up
for (var rank = ideal; rank > 0u;  rank -= 1u) { ... }     // scan down
```

where `count` comes from a uniform (`frame.window.x`, runtime value **4**) and `ideal = min(u32(floor(measure)), count - 1u)` is derived from a runtime `measure` (runtime `ideal` ∈ 0..3, each loop running **at most 4 iterations**) — is miscompiled into a **non-terminating loop**. The dispatch never finishes; Windows TDR fires (~2 s), the device is lost (`Device is lost` / `VK_ERROR_DEVICE_LOST`), and every subsequent Vulkan call fails. On this machine it is **100% deterministic**.

Replacing **only the loop trip counts with compile-time constants** — everything else byte-identical — makes the same dispatch complete in milliseconds, at identical or even larger trip counts.

## Evidence from the production shader

The production renderer (a 2178-line assembled compute shader) was bisected with two mutually exclusive probe branches inside one shader module, selected by a uniform tag (`frame.bounds.x`):

- **Probe 981** — constant-bounded scan loops, otherwise *byte-identical* to probe 982 (same outer strided pixel loop, same uniform-array dynamic indexing `frame.levels[rank]`, same accumulate-and-store): **always survives**.
- **Probe 982** — runtime-uniform-bounded two-way scan loops (`rank < count` up, `rank > 0u` down from `ideal`): **kills the device every time** (exit evidence below).

The pre-fix production scan (`volume_spot()`, git revision `5ed5ec87~1` in our repo) was the same shape with early `return` inside the loop body; the shipped fix rewrites the loop header to a compile-time constant bound with an in-body `break`, and the renderer is stable since.

Crucially, the enclosing ray-marching loop hard-caps at **48 iterations per ray** (`frame.bounds.y == 48` in the crashing runs), yet the crash persisted — an infinite loop *inside* one iteration cannot be bounded from outside. The deadlock lives in the scan loop itself, not in any outer iteration logic.

## Standalone reproduction (this repository)

`nv-scan-loop` is a standalone crate (depends only on `wgpu = "30"` and `pollster`). Key facts about it:

- `shaders/probe.wgsl` is the **verbatim 2178-line assembled production shader** including both probe branches.
- `probe-crash` drives tag **982** (runtime bounds), `probe-control` drives tag **981** (constant bounds), through a faithful host harness: same frame uniform layout (2496 bytes), same strided dispatch (64 workgroups × 64 lanes over 40960 pixels), same resource groups (textures are allocated but **never sampled** in the probe paths — see below).
- `watch` spawns isolated child processes (a TDR can take the process down) and prints a conclusion table.

### Measured results on RTX 2060 / driver 595.71

```
cargo run --release -- watch --rounds 3
```

```
CONCLUSION-TABLE
round | control (expected: finished) | crash (expected: device-lost/hang)
    1 | finished exit=0 in 0.9s | device-lost exit=2 in 3.6s
    2 | finished exit=0 in 1.4s | device-lost exit=2 in 4.9s
    3 | finished exit=0 in 1.1s | device-lost exit=2 in 4.5s
```

Exact repeated output of `probe-crash` (run 5+ times, identical every time):

```
FRAME 0/100 completed
RESULT=device-lost detail=Unknown: Device is lost (frame 1)
```

while `probe-control` runs 100/100 frames cleanly:

```
SUBMITTED frames=100 dispatch=64x1x1 each
RESULT=finished sink0=0 sink1=0 sink2=0 sink3=0
```

Notably the crash fires with **identical inputs every frame** (a `--nojitter` single-frame run is enough) — no data dependence, it is a compile-time miscompile of the loop.

## Bisection results (all performed on this machine, all ≥3× repeated where stated)

Starting from the crashing 2178-line shader and deleting code while the crash survives:

| Variant | Change vs. previous | Result |
|---|---|---|
| full `probe.wgsl` (2178 lines) | — | crash: **device-lost**; control: finished |
| r1: marching branch deleted from `cs_main` (probe branches only) | unreachable functions still in module | crash |
| r2: dead functions stripped (915 lines) | — | **crash** / control finished |
| r3: `level_measure` stubbed to constant | measure loop gone | **no crash** |
| r4: `level_measure` restored but reduced to `need` constant | scan-form loop only | **crash** |
| r5: measure loop trip count made compile-time constant `rank < 8u` | probe scan loops still runtime-bounded! | **no crash** |
| r6s: `resolve()` stubbed, camera machinery stripped (773 lines) | — | crash |
| r7s: lane machinery calls removed (662 lines) | — | crash |
| r8s: jitter/sobol chain removed (557 lines) | — | crash |
| r9: `level_violation` no longer indexes the uniform array | scan loops still index it | crash |
| r12: probe scan loops no longer read `level_field(rank)` (body = `touched += rank + count`) | — | **crash** |
| r13: ascending scan loop removed (descending remains) | — | **crash** |
| r14: descending scan loop removed (ascending remains) | — | **no crash** |
| r15: descending loop start changed from `ideal` to `count` | — | **no crash** |
| r16: `ideal` no longer derived from `measure` | — | **no crash** |
| r11/r17: `level_measure` reduced to a trivial loop `for (var rank = 0u; rank + 1u < count; rank += 1u) { measure = measure * 0.5; }` (no uniforms read inside) | — | **crash** |

Distilled trigger conditions (each row flipped individually):

1. A loop `for (var rank = 0u; rank + 1u < count; rank += 1u)` — even a **trivial body, loop-invariant output** — computing a `measure`, then
2. `ideal = min(u32(floor(measure)), count - 1u)` feeding as the **start** of
3. a **descending** scan `for (var rank = ideal; rank > 0u; rank -= 1u)`, with
4. `count` loaded from a uniform buffer (small runtime value 4).

The ascending scan, the dynamic uniform array indexing, the textures, the atomics, the lane/subgroup machinery are all **not required**. Surprisingly, *module context still matters*: an independently synthesized ~100-line shader carrying exactly this topology does **not** crash in a small standalone harness (negative matrix, see below), while the reduced-but-still-large module does. Whatever the driver/JIT does, it is sensitive to module-level state beyond the two loops.

## Negative matrix — what does NOT reproduce

The following honest negative results constrain the trigger and are part of this report:

- `shaders/crash.wgsl` / `shaders/control.wgsl` — a hand-written minimal pair (110 lines, byte-identical except loop headers: runtime uniform bounds vs compile-time constants) with the strided outer loop, two-way scan, conditional break/continue, uniform array indexed by rank: **control finishes; crash also finishes** (exit 0, correct values), repeated at 4096 and 65536 pixels, single and 200 repeated dispatches. *Not a reproduction.*
- `variants/v2..v6` — progressive escalations of the minimal pair: production-shaped marching nesting, chained uniform→storage indexing, per-thread hash decorrelation, atomics inside the loop, early `return` instead of `break` (verbatim production scan shape): **all finish**.
- `variants/v7/v8` — synthesis of the exact distilled topology above in the small harness: **finishes**.
- Scale independence of the positive repro: the crash fires at 40960 pixels and even a single strided iteration per lane.

All these artifacts ship in this repository under `variants/` so the experiment record is inspectable.

## What we ruled out

- **Not the outer loops**: a hard cap of 48 iterations on the enclosing marching loop does not prevent the crash; the probe harness crashes with the marching branch deleted entirely.
- **Not texture sampling**: the crashing reduced shader contains no texture reads on the probe path (the 3D atlas textures exist but are never statically used in the probe branches — group 2 binds a single view only because layout inference requires it).
- **Not atomics / storage writes**: probe 982 crashing path writes only through `lane_records` and a storage texture; reduction r12 crashes with only scalar accumulation.
- **Not a validation error**: pipeline creation and dispatch pass validation; the loss is asynchronous after submission.
- **Not input data**: `--nojitter` (bit-identical frames) crashes on the very first frame; inputs are tiny (trip counts ≤ 4).
- **Not naga rejecting the shader**: naga validates and emits SPIR-V without complaint.

## Suggested investigation directions

- Dump and diff the SPIR-V naga emits for the crash vs control variants (they differ only in loop headers). If the SPIR-V is semantically correct, this is an NVIDIA driver/NVVM miscompile; the interesting bit is then *which* transform of the runtime-bounded descending loop (start value depending on another runtime-bounded loop) goes wrong — loop rotation, exit-condition inversion, or induction-variable analysis confusing `rank`'s multiple uses.
- If a standalone `naga` CLI or a wgpu flag exists to dump the exact SPIR-V handed to the driver, we can attach both modules.
- Cross-vendor check on the same wgpu version would settle driver-vs-naga attribution; we only had the one NVIDIA card.

## Attachments (in this report directory)

- `shaders/probe.wgsl` — the full assembled production shader with both probe branches (positive reproduction).
- `variants/probe-r1…r19-*.wgsl` — the reduced crashing/surviving variant family from the bisection table (one file per row).
- `shaders/crash.wgsl`, `shaders/control.wgsl` — the hand-written minimal pair (negative result, useful as a control experiment).
- `probe-excerpt.wgsl` — verbatim excerpt of the probe branches and the uniform struct definitions.
- `march-assembled-backup.wgsl` — pristine copy of the original 2178-line assembled shader.
- `src/main.rs` — the harness (process isolation, device-loss detection, bisection strip tool).
