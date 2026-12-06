use super::super::bitcode::{Attr, Bin, V, pred};
use super::super::mesh::{Layout, NO_PLACE};
use super::super::shader::Mesh;
use super::{Lower, Val, Why};

const ADD: u32 = 0;
const UMAX: u32 = 7;
/// A wait for the group with a fence for unordered access writes.
const PLACED_MODE: u32 = 1 | 2;

impl Lower<'_> {
    fn layout(&self, mesh: Mesh) -> Layout {
        Layout::new(
            &self.s.outputs,
            &self.s.prims,
            mesh.max_vertices,
            mesh.max_primitives,
        )
    }

    fn store_dwords(&mut self, buffer: V, at: V, values: &[V]) {
        let c = self.cur;
        let i32t = self.s.t.i32;
        let mut args = vec![buffer, at, self.s.m.undef(i32t)];
        args.extend(values);
        while args.len() < 7 {
            args.push(self.s.m.undef(i32t));
        }
        args.push(self.s.m.i8((1u8 << values.len()) - 1));
        args.push(self.s.m.i32(4));
        let void = self.s.t.void;
        self.s
            .op(c, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &args);
    }

    pub(super) fn emu_prologue(&mut self, mesh: Mesh, threads: u32) -> Result<(), Why> {
        let l = self.layout(mesh);
        let e = self.s.entry;
        let Val::I32(group) = self.compute_id("groupId.i32", 94, 0) else {
            return Err("a mesh group id");
        };
        let (out, args, constants) = self.s.mesh_out_handles();
        let row = self.s.m.i32(0);
        let cb = self.s.t.cbuf_ret;
        let r = self.s.op(
            e,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            cb,
            59,
            &[constants, row],
        );
        // `b0`: the groups the draw's table holds, where the run's pool is
        // from `u0` on, the pool's bytes, where the draw's arguments are in
        // `u1` (whose first word counts the pool's bytes taken).
        let capacity = self.s.m.extract(e, r, 0);
        let pool = self.s.m.extract(e, r, 1);
        let limit = self.s.m.extract(e, r, 2);
        let args_at = self.s.m.extract(e, r, 3);
        let ok = self.s.m.cmp(e, pred::IULT, group, capacity);
        let flat = self.mesh_thread();
        let z = self.s.m.i32(0);
        let i32t = self.s.t.i32;
        let iu = self.s.m.undef(i32t);
        // The group's place in the pool: lane 0 takes it (while the pool
        // has room: the count is looked at first, so it stays within a few
        // groups of the pool's bytes and never wraps) and writes it to the
        // group's entry of the draw's table; the lanes meet, and each reads
        // it there. A group that got none stores nothing.
        let four = self.s.m.i32(4);
        let entry = self.s.m.bin(self.cur, Bin::Mul, group, four);
        let first = self.s.m.cmp(self.cur, pred::EQ, flat, z);
        let taking = self.s.m.bin(self.cur, Bin::And, first, ok);
        let at = self.begin_guarded(Some(taking));
        let c = self.cur;
        let bytes = self.s.m.i32(l.group_bytes());
        let so_far = self.s.raw_load(c, args, z, 1);
        let so_far = self.s.m.extract(c, so_far, 0);
        let room = self.s.m.cmp(c, pred::IULE, so_far, limit);
        let asked = self.s.m.select(c, room, bytes, z);
        let code = self.s.m.i32(ADD);
        let taken = self.s.op(
            c,
            "atomicBinOp.i32",
            Attr::NoUnwind,
            i32t,
            78,
            &[args, code, z, iu, iu, asked],
        );
        let end = self.s.m.bin(c, Bin::Add, taken, bytes);
        let fits = self.s.m.cmp(c, pred::IULE, end, limit);
        let fits = self.s.m.bin(c, Bin::And, fits, room);
        let none = self.s.m.i32(NO_PLACE);
        let place = self.s.m.select(c, fits, taken, none);
        self.store_dwords(out, entry, &[place]);
        self.end_guarded(at, &[]);
        let c = self.cur;
        let mode = self.s.m.i32(PLACED_MODE);
        let void = self.s.t.void;
        self.s.op(c, "barrier", Attr::NoDuplicate, void, 80, &[mode]);
        let place = self.s.raw_load(c, out, entry, 1);
        let place = self.s.m.extract(c, place, 0);
        let none = self.s.m.i32(NO_PLACE);
        let placed = self.s.m.cmp(c, pred::NE, place, none);
        let ok = self.s.m.bin(c, Bin::And, ok, placed);
        let base = self.s.m.bin(c, Bin::Add, pool, place);
        self.emu = Some((ok, base));
        for j in 0..mesh.max_primitives.div_ceil(threads) {
            let first = self.s.m.i32(j * threads);
            let slot = self.s.m.bin(self.cur, Bin::Add, flat, first);
            let guard = if (j + 1) * threads > mesh.max_primitives {
                let most = self.s.m.i32(mesh.max_primitives);
                let inside = self.s.m.cmp(self.cur, pred::IULT, slot, most);
                Some(self.s.m.bin(self.cur, Bin::And, inside, ok))
            } else {
                Some(ok)
            };
            let at = self.begin_guarded(guard);
            let addr = self.prim_at(&l, slot, 0);
            self.store_dwords(out, addr, &[z, z, z]);
            self.end_guarded(at, &[]);
        }
        let first = self.s.m.cmp(self.cur, pred::EQ, flat, z);
        let g = self.s.m.bin(self.cur, Bin::And, first, ok);
        let at = self.begin_guarded(Some(g));
        let c = self.cur;
        let one = self.s.m.i32(1);
        let next = self.s.m.bin(c, Bin::Add, group, one);
        let per = self.s.m.i32(mesh.max_primitives * 3);
        let count = self.s.m.bin(c, Bin::Mul, next, per);
        let code = self.s.m.i32(UMAX);
        self.s.op(
            c,
            "atomicBinOp.i32",
            Attr::NoUnwind,
            i32t,
            78,
            &[args, code, args_at, iu, iu, count],
        );
        let instances = self.s.m.bin(c, Bin::Add, args_at, four);
        self.store_dwords(args, instances, &[one]);
        self.end_guarded(at, &[]);
        Ok(())
    }

    fn prim_at(&mut self, l: &Layout, slot: V, offset: u32) -> V {
        let c = self.cur;
        let base = self.emu.expect("emulated").1;
        let stride = self.s.m.i32(l.prim_bytes);
        let k = self.s.m.i32(l.prims_at() + offset);
        let m = self.s.m.bin(c, Bin::Mul, slot, stride);
        let m = self.s.m.bin(c, Bin::Add, m, k);
        self.s.m.bin(c, Bin::Add, m, base)
    }

    pub(super) fn emu_guard(&mut self, guard: Option<V>) -> Option<V> {
        let Some((ok, _)) = self.emu else {
            return guard;
        };
        Some(match guard {
            Some(g) => self.s.m.bin(self.cur, Bin::And, g, ok),
            None => ok,
        })
    }

    pub(super) fn emu_store(&mut self, primitive: bool, id: usize, col: u8, x: V) {
        let mesh = self.s.mesh.expect("mesh");
        let l = self.layout(mesh);
        let slot = self.mesh_thread();
        let at = if primitive {
            self.prim_at(&l, slot, l.prim[id] + 4 * u32::from(col))
        } else {
            let c = self.cur;
            let base = self.emu.expect("emulated").1;
            let stride = self.s.m.i32(l.vertex_bytes);
            let k = self.s.m.i32(l.vertex[id] + 4 * u32::from(col));
            let m = self.s.m.bin(c, Bin::Mul, slot, stride);
            let m = self.s.m.bin(c, Bin::Add, m, k);
            self.s.m.bin(c, Bin::Add, m, base)
        };
        let out = self.s.mesh_out_handles().0;
        self.store_dwords(out, at, &[x]);
    }

    pub(super) fn emu_indices(&mut self, indices: &[V]) {
        let mesh = self.s.mesh.expect("mesh");
        let l = self.layout(mesh);
        let slot = self.mesh_thread();
        let at = self.prim_at(&l, slot, 0);
        let out = self.s.mesh_out_handles().0;
        self.store_dwords(out, at, indices);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::bitcode::eval::Val;
    use super::super::with_mesh_emulation;
    use super::super::super::container::SigElement;
    use super::super::super::mesh::Layout;
    use super::super::{Lowered, Parts, lower};
    use crate::dxbc::{Container, FourCC};
    use crate::dxil::{DxilProgram, ShaderKind};
    use crate::native::{HwStage, MeshIo, NativeProgram, StageIo, Usage, VsOutput};
    use crate::{io, ir, resource, structure};

    const ONE: u32 = 0x3F80_0000;

    fn element(name: &str, kind: u8, comp: u8, row: u32, cols: u8) -> SigElement {
        SigElement {
            name: name.into(),
            index: 0,
            kind,
            comp,
            interp: 0,
            row: Some(row),
            col: 0,
            cols,
            usage: 0,
            half: false,
        }
    }

    fn outputs() -> Vec<SigElement> {
        vec![
            element("SV_Position", 3, 9, 0, 4),
            element("TEXCOORD", 0, 5, 1, 1),
        ]
    }

    fn program() -> Vec<u32> {
        vec![
            0x7E00_02F2,
            0x7E02_0285,
            0x7E04_0280,
            0x7E06_02F2,
            0x7E08_0287,
            0x7E12_02FF,
            0x0020_0401,
            0xF800_08CF,
            0x0302_0100,
            0xF800_0201,
            0x0000_0004,
            0xF800_0941,
            0x0000_0009,
            0xBF81_0000,
        ]
    }

    fn lowered(threads: u32, max_vertices: u32, max_primitives: u32, emulate: bool) -> Lowered {
        let code: Vec<u8> = program().iter().flat_map(|w| w.to_le_bytes()).collect();
        let native = NativeProgram {
            stage: HwStage::Ms,
            wave64: true,
            vgprs: 256,
            layout: vec![],
            used: vec![],
            io: StageIo::Ms(MeshIo {
                outputs: vec![VsOutput {
                    usage: Usage::Generic,
                    row: 1,
                    param: 0,
                    fp16: false,
                    pack2: false,
                }],
                clip_cntl: 0,
                threads,
                max_vertices,
                max_primitives,
                topology: 2,
                lds_bytes: 0,
            }),
            code,
        };
        let p = ir::build(&native.code, true, 256).unwrap();
        let st = structure::structure(&p).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let go = || lower(&Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: vec![],
            outputs: outputs(),
            prims: vec![],
            mesh_stride: threads,
        });
        if emulate { with_mesh_emulation(go) } else { go() }.unwrap()
    }

    #[derive(Debug, Default)]
    struct Ran {
        stores: Vec<(u32, u32, Vec<u32>)>,
        atomics: Vec<(u32, u32, u32, u32)>,
    }

    fn run(l: &Lowered, thread: u32, group: u32, capacity: u32) -> Ran {
        run_at(l, thread, group, capacity, 0, 0)
    }

    /// The pool's limit and where the draw's arguments are, as `run_at`
    /// gives them.
    const LIMIT: u32 = 1 << 20;
    const ARGS_AT: u32 = 32;

    /// One lane's run with `place` in its group's entry of the table and
    /// `taken` bytes of the pool taken so far; the pool starts at `u0`.
    fn run_at(l: &Lowered, thread: u32, group: u32, capacity: u32, place: u32, taken: u32) -> Ran {
        let mut ran = Ran::default();
        l.module.run(&mut |name, args| {
            let name = name.strip_prefix("dx.op.").unwrap_or(name);
            match name {
                "flattenedThreadIdInGroup.i32" => Val::Int(thread),
                "groupId.i32" => Val::Int(group),
                "createHandleFromBinding" => match &args[1] {
                    Val::Fields(bind) => bind[0].clone(),
                    v => panic!("{v:?}"),
                },
                "annotateHandle" => args[1].clone(),
                "cbufferLoadLegacy.i32" => {
                    Val::Fields([capacity, 0, LIMIT, ARGS_AT].map(Val::Int).to_vec())
                }
                "rawBufferLoad.i32" => {
                    let v = if args[1].int() == 0 { place } else { taken };
                    Val::Fields([v, 0, 0, 0, 0].map(Val::Int).to_vec())
                }
                "barrier" => Val::Other,
                "rawBufferStore.i32" => {
                    let mask = args[8].int();
                    let values = (0..4)
                        .filter(|i| mask >> i & 1 != 0)
                        .map(|i| args[4 + i].int())
                        .collect();
                    ran.stores.push((args[1].int(), args[2].int(), values));
                    Val::Other
                }
                "atomicBinOp.i32" => {
                    ran.atomics
                        .push((args[1].int(), args[2].int(), args[3].int(), args[6].int()));
                    Val::Int(taken)
                }
                other => panic!("{other}"),
            }
        });
        ran
    }

    #[test]
    fn the_emulation_is_a_compute_program_without_signatures() {
        let l = lowered(64, 64, 64, true);
        let c = Container::parse(&l.dxil).unwrap();
        let program = DxilProgram::parse(c.part(FourCC::DXIL).unwrap().data).unwrap();
        assert_eq!(program.kind, ShaderKind::Compute);
        assert!(c.part(FourCC::PSG1).is_none());
        let ms = lowered(64, 64, 64, false);
        let c = Container::parse(&ms.dxil).unwrap();
        let program = DxilProgram::parse(c.part(FourCC::DXIL).unwrap().data).unwrap();
        assert_eq!(program.kind, ShaderKind::Mesh);
        assert_eq!(l.user_data, ms.user_data);
        assert_eq!(l.root_uavs, ms.root_uavs);
        #[cfg(windows)]
        crate::emit::mesh::validate(&l.dxil).unwrap();
    }

    #[test]
    fn lanes_write_their_vertex_and_primitive_where_the_layout_says() {
        let l = lowered(64, 64, 64, true);
        let layout = Layout::new(&outputs(), &[], 64, 64);
        let (t, g) = (5, 3);
        let base = g * layout.group_bytes();
        let ran = run_at(&l, t, g, 10, base, 0);
        let prim = base + layout.prims_at() + t * layout.prim_bytes;
        let vertex = base + t * layout.vertex_bytes;
        let first_cull = ran
            .stores
            .iter()
            .position(|s| s == &(0, prim, vec![0, 0, 0]))
            .unwrap();
        let indices = ran
            .stores
            .iter()
            .position(|s| s == &(0, prim, vec![1, 1, 2]))
            .unwrap();
        assert!(first_cull < indices);
        for (at, v) in [(0, ONE), (4, 5), (8, 0), (12, ONE), (16, 7)] {
            assert!(
                ran.stores.contains(&(0, vertex + at, vec![v])),
                "{at} in {:?}",
                ran.stores
            );
        }
        assert!(ran.atomics.is_empty());
        assert_eq!(ran.stores.len(), 7);
    }

    #[test]
    fn the_first_lane_raises_the_draw_count() {
        let l = lowered(64, 64, 64, true);
        let ran = run(&l, 0, 3, 10);
        assert!(ran.atomics.contains(&(1, 7, ARGS_AT, 4 * 64 * 3)), "{ran:?}");
        assert!(ran.stores.contains(&(1, ARGS_AT + 4, vec![1])));
    }

    #[test]
    fn the_first_lane_takes_the_groups_place_in_the_pool() {
        let l = lowered(64, 64, 64, true);
        let bytes = Layout::new(&outputs(), &[], 64, 64).group_bytes();
        // 4,096 bytes taken so far: the group's place, in its entry.
        let ran = run_at(&l, 0, 3, 10, 0, 4096);
        assert!(ran.atomics.contains(&(1, 0, 0, bytes)), "{ran:?}");
        assert!(ran.stores.contains(&(0, 3 * 4, vec![4096])), "{ran:?}");
        // No room left: nothing is taken and the entry says so.
        let ran = run_at(&l, 0, 3, 10, 0, LIMIT - bytes + 4);
        assert!(ran.atomics.contains(&(1, 0, 0, bytes)), "{ran:?}");
        assert!(ran.stores.contains(&(0, 3 * 4, vec![u32::MAX])), "{ran:?}");
        let ran = run_at(&l, 0, 3, 10, 0, LIMIT + 4);
        assert!(ran.atomics.contains(&(1, 0, 0, 0)), "{ran:?}");
        assert!(ran.stores.contains(&(0, 3 * 4, vec![u32::MAX])), "{ran:?}");
    }

    #[test]
    fn a_group_without_a_place_stores_nothing() {
        let l = lowered(64, 64, 64, true);
        let ran = run_at(&l, 5, 3, 10, u32::MAX, 0);
        assert!(ran.stores.is_empty() && ran.atomics.is_empty(), "{ran:?}");
    }

    #[test]
    fn groups_past_the_capacity_write_nothing() {
        let l = lowered(64, 64, 64, true);
        let ran = run(&l, 0, 10, 10);
        assert!(ran.stores.is_empty() && ran.atomics.is_empty(), "{ran:?}");
    }

    #[test]
    fn fewer_lanes_than_primitives_cull_every_slot() {
        let l = lowered(64, 64, 128, true);
        let layout = Layout::new(&outputs(), &[], 64, 128);
        let ran = run(&l, 2, 0, 1);
        for slot in [2, 66] {
            let at = layout.prims_at() + slot * layout.prim_bytes;
            assert!(ran.stores.contains(&(0, at, vec![0, 0, 0])), "{slot}");
        }
        let l = lowered(128, 64, 100, true);
        let ran = run(&l, 120, 0, 1);
        let culls = ran.stores.iter().filter(|s| s.2 == [0, 0, 0]).count();
        assert_eq!(culls, 0);
    }

    #[test]
    fn emulating_a_mesh_program_is_fast() {
        let start = std::time::Instant::now();
        for _ in 0..50 {
            lowered(128, 128, 128, true);
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
    }
}
