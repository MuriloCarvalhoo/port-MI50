# Mesh shader emulation

The Vega 20 (RADV) has no `VK_EXT_mesh_shader`. Without emulation every
pipeline with a mesh shader is refused and hundreds to thousands of draws a
frame are dropped. The emulation is only active when `Host::mesh_shaders()`
is false. With mesh shaders on the host nothing changes: the `ms_6_6`
translation, its pipelines and its draws are as before.

There is no switch for it. A mesh pipeline whose emulation cannot be made
or bound is refused as before, with a reason logged once.

## Parts

1. **Mesh as compute** (`victory-shader`, `emit::emulate_mesh`). The console
   program is translated again, with the thread-local
   `lower::with_mesh_emulation` on (so the retries of `translate` apply to
   it as to the plain translation). The result is a `cs_6_6` with the same
   group size and the same bindings (user data, root views, tables) as the
   `ms_6_6` translation; the host checks that (`HostShader` equal but for the
   code) before it uses the pair. Only the outputs change:
   - `storeVertexOutput` and `storePrimitiveOutput` become `rawBufferStore`
     to the scratch buffer `u0` in `MESH_SPACE` (space 6);
   - `emitIndices` stores the three local indices of the triangle;
   - the prologue stores zero indices (a degenerate triangle) for every
     primitive of the group, so a culled (bit 31) or unexported primitive
     draws nothing;
   - lane 0 of each group does `InterlockedMax` of `(group + 1) * maxP * 3`
     on the first word of the draw's arguments in `u1` and stores 1 in the
     second: the arguments of an indirect draw;
   - a group `>= b0.x` (the groups the draw's table holds) stores nothing;
   - a group's outputs go to its place in the pool, which lane 0 takes and
     the lanes read from the draw's table (the runs, below);
   - the 32 KiB output limit of `ms_6_6` does not apply (the maxima are not
     brought down to the lanes).
   The `ms_6_6` translation is byte-identical to what it was, so
   `TRANSLATOR_VERSION` did not change. The emulated translation is never
   written to the shader cache (`Shader::emulated` keeps it in memory for
   the run), and the pipelines made of it are named in the pipeline library
   as `mesh emulation compute` and `graphics mesh emulation`, over the
   emulated code, so no name of a plain pipeline can be one of them (`victory
   warm` recipes name pipelines by the same library names).
2. **Pass-through vertex shader** (`emit::mesh`). Built from the `OSG1` and
   `PSG1` signatures of the mesh program. Its outputs are the vertex
   elements followed by the per-primitive elements, with the same rows and
   semantics, so the original pixel shader links unchanged. By
   `SV_VertexID`: `prim = id / 3`, `corner = id % 3`; it reads the index,
   then the vertex attributes and the primitive's. Per-primitive attributes
   are the same at the three corners (constant, `nointerpolation`).
3. **Draw** (`victory-gpu`). An emulated pipeline has two PSOs, each with
   its own root signature (`pipeline/host.rs`, `HostPipeline::emulated`).
   The compute one has the mesh stage's parameters with visibility `ALL`.
   The graphics one (VS + PS) has the same with visibility `VERTEX`,
   because `ALL` would collide with the pixel shader's registers. Both add
   `u0`, `u1` and `b0` in `MESH_SPACE`. The title's graphics root arguments
   are bound on both sides (`State::emulated_mesh` swaps the graphics and
   compute argument vectors for the compute bind, then binds the draw as
   any mesh draw).
   - `DispatchMesh(x)`: bind the compute side, `Dispatch(min(x, capacity,
     65,535))`; queued: bind the graphics side, `DrawInstanced(groups * maxP
     * 3)`. Its pass raises the words beside the run's count in `u1`, which
     nothing reads.
   - `ExecuteIndirect` of mesh (one record, no count): the clamped record
     (`indirect::bound`, or a window or batch of clamped records: anything
     that gives a buffer and an offset in `INDIRECT_ARGUMENT`) runs as an
     indirect `Dispatch`; the compute pass raises the draw arguments in the
     list's `mesh_args` (16 bytes, zeroed on the CPU before every
     submission as a deferred step); queued: an `ExecuteIndirect` of
     `DrawInstanced` reads them. Their state goes `COMMON` -> unordered
     access -> `INDIRECT_ARGUMENT` -> `COMMON` around each run.

## Runs: the passes first, then the draws

A dispatch and a barrier end the host's render pass (vkd3d-proton ends it
in `Dispatch` and in `ResourceBarrier`; Vulkan takes no dispatch inside
one), so a pass, two barriers and a draw for each emulated draw were as
many render passes as draws: 6,000 a frame, about 200 of the frame's 250
ms on the Vega 20. Now the pass of each emulated draw is recorded at once
and its draw is queued in the list's state (`State::mesh_queue`) with what
the title had set for it: pipeline, heaps, graphics arguments, viewports,
scissors, blend factor, stencil reference and depth bounds. The queue is
recorded (`State::flush_mesh`: one UAV barrier, then the draws, each with
its state set) before anything else is recorded on the list: another draw
or dispatch of the title's, a copy, a clear, a barrier, other targets, the
list's close or its cut at a wait, an upscaler's recording. The frame lines
count the runs and what ended them (`emulated mesh runs ended per frame
by`).

The scratch has two parts: the draws' tables (its first 4 MiB) and the
pool (the rest). A draw's table has a word for each of its groups (`u0` is
bound at the table's address, `b0.x` is the groups it holds, `b0.y` where
the pool is from there, `b0.z` the pool's bytes); the groups' vertices and
primitives are in the pool, placed there by the passes themselves:

- lane 0 of a group adds the group's bytes to the run's count (`u1[0]`, an
  atomic add; the count is looked at first and nothing is added past the
  pool, so it never wraps) and writes what the count was, the group's place,
  to the group's word of the table, or `0xffffffff` if it does not fit;
- the lanes of the group meet (a barrier with a fence for unordered access)
  and each reads the place there: a group without one stores nothing;
- the vertex shader reads the same word, and draws the three corners of a
  group without a place at one vertex.

So a draw takes what its groups take, whatever it was thought to ask for. A
direct draw's table holds the groups it asks for. A draw from arguments asks
for a count only the card knows: its table holds 4,096 groups (16 KiB), and
groups past it draw nothing (the most a record asked for in the world is
about 600). `u1` is the list's mapped buffer of counts and arguments
(`HostList::mesh_place`: places of 16 bytes, zeroed at each submission): the
run's count first, and `b0.w` is where the draw's arguments are from there
(a direct draw's pass raises the words beside the count).

A run ends when the tables are full, or when its draws are taken to need
half the pool: a direct draw its groups, a draw from arguments the largest
count a draw of its pipeline ran with (`Emulated::groups_seen`, read back
from the arguments when their place is given out again), 64 groups while
the pipeline has run none. That only says when to end a run: what a draw
gets does not depend on it. The frame lines count the draws that filled
their table, the runs whose pool filled (groups past it draw nothing) and
the most a run took (about 30 MiB of the pool's 60 in the world).

A pass reads what its draw reads at the pass's place in the list, and a
draw's descriptors are read when the list runs, as on the console; a draw
that reads what an earlier draw of its run wrote through a UAV would read
it too early in its pass (none seen).

Measured on the Vega 20 (rounds of 60 s in the world, `tools/mesh-round.sh`):
frame 125 ms with the queue, 107 ms with the room by pipeline, 93 to 100 ms
with the state kept by draw; the card busy 99% before, about 80% after.
With the groups placed by the card: no draw fills its table and no run its
pool (about 2 draws a frame lost groups before), at the same time for a
draw (24 us of the card's against 25).

## One scratch for every list

The scratch is one 64 MiB device-local buffer for the whole host
(`host::mesh_scratch`), not one per list: lists run in order on the one
queue, and a scratch of 128 MiB per list took the local memory from 10 to
33 GB in the other fork (about 180 lists). It stays in the unordered access
state: the pass and the draw use it as a UAV (the vertex shader reads it
through a root UAV), so it never changes state and its hazards are UAV
barriers, recorded for every run of emulated draws, before its first pass
(the draws before, of this list or an earlier one, are done reading) and
after its last (the passes' writes are done before the draws read).

Per group `g`, with `V` bytes per vertex (the sum of the elements' columns
x 4 in `OSG1`) and `P = 12 + columns x 4` of `PSG1` per primitive:

```
group g:     base = the pool + the group's place (maxV * V + maxP * P bytes)
vertex v:    base + v * V
primitive p: base + maxV * V + p * P   (i0, i1, i2, attributes)
```

## Why `DrawInstanced` and not `DrawIndexedInstanced`

With an index, shared vertices cannot carry per-primitive attributes.
Without one, every corner reads its own vertex. That keeps per-primitive
attributes right and the order of primitives (group, then primitive). The
cost is running the pass-through VS three times a triangle, but it only
loads.

## Limits, and what drops (all counted as dropped draws, logged once)

- Only triangles. Limits as in the `ms` translation: 128 threads, 256
  vertices and primitives.
- `SV_RenderTargetArrayIndex` and `SV_ViewportArrayIndex` as a vertex
  output stay refused, as in the `ms` translation. As a primitive output
  they pass through the VS (the host needs
  `VPAndRTArrayIndexFromAnyShaderFeedingRasterizer`).
- Indirect with more than one record or with a count: dropped
  (`execute_indirect`, "an emulated mesh execution of more than one record
  or with a count").
- More groups than the draw's table holds, or than the run's pool has room
  for: the excess groups draw nothing (see the runs above). A group larger
  than the pool: dropped.
- More than 4,096 emulated indirect draws in one recording: the rest are
  dropped (`HostList::mesh_args`).
- Amplification (task) shaders are out of scope: a pipeline with them is
  already refused (`only vertex, mesh, pixel and compute stages`).
- The title's mesh state with `VICTORY_MESH_TEST` (skip, keep) applies to
  emulated draws too.

## Not ported from the other fork

- The two alternating halves of the scratch (one UAV barrier per draw
  instead of two): not needed, a run of draws records two UAV barriers.
- The memory accounting by kind (`memtally`, `track`, `copystat`).

## Barycentrics on a host without them

When `BarycentricsSupported` is false (Vega 20 on RADV) the pixel shader reads
barycentrics as ordinary inputs (`victory-shader`, `emit/corner.rs`): `BARYWEIGHTS`
(semantic index: the DXIL interpolation mode, two floats: the weights of
vertices 1 and 2 at each corner) and `PVTX1`/`PVTX2` (flat copies of the values
of vertices 1 and 2 of an output, for `GetAttributeAtVertex`). The pass-through
vertex shader writes them from `corner = id % 3` and the primitive's indices
(`MeshEmulation::vs_with_corners`); a plain vertex and pixel pipeline gets a
triangle-in, triangle-out geometry stage (`corner_gs`). Topologies other than
triangles, and a vertex output in a register the pixel shader's extra inputs
take (rows 31 downwards), stay refused with a logged reason.
