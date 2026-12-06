use super::bitcode::{Attr, Bin, Cast, Term, V, pred};
use super::container::SigElement;
use super::corner::{self, Corner};
use super::shader::Shader;
use crate::ShaderError;

pub const INDEX_BYTES: u32 = 12;
/// A group's entry in its draw's table while it has no place in the pool.
pub(crate) const NO_PLACE: u32 = u32::MAX;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    pub vertex: Vec<u32>,
    pub vertex_bytes: u32,
    pub prim: Vec<u32>,
    pub prim_bytes: u32,
    pub max_vertices: u32,
    pub max_primitives: u32,
}

impl Layout {
    pub fn new(
        outputs: &[SigElement],
        prims: &[SigElement],
        max_vertices: u32,
        max_primitives: u32,
    ) -> Self {
        let offsets = |els: &[SigElement], start: u32| {
            let mut at = start;
            let list = els
                .iter()
                .map(|e| {
                    let o = at;
                    at += 4 * u32::from(e.cols);
                    o
                })
                .collect::<Vec<_>>();
            (list, at)
        };
        let (vertex, vertex_bytes) = offsets(outputs, 0);
        let (prim, prim_bytes) = offsets(prims, INDEX_BYTES);
        Layout {
            vertex,
            vertex_bytes,
            prim,
            prim_bytes,
            max_vertices,
            max_primitives,
        }
    }

    pub fn prims_at(&self) -> u32 {
        self.max_vertices * self.vertex_bytes
    }

    pub fn group_bytes(&self) -> u32 {
        self.prims_at() + self.max_primitives * self.prim_bytes
    }
}

fn unsupported(what: &'static str) -> ShaderError {
    ShaderError::Unsupported { offset: 0, what }
}

/// `extras` are the pixel shader's corner inputs (`corner`), if the host
/// has no barycentrics: each corner of a triangle gets its weights, and
/// the values the pixel shader reads per vertex.
pub(crate) fn passthrough_vs(
    layout: &Layout,
    outputs: &[SigElement],
    prims: &[SigElement],
    extras: &[SigElement],
) -> Result<Vec<u8>, ShaderError> {
    let rows = |els: &[SigElement]| -> Vec<u32> {
        els.iter()
            .filter_map(|e| e.row.map(|r| (r, e)))
            .flat_map(|(r, e)| (0..u32::from(e.cols)).map(move |c| r * 4 + u32::from(e.col) + c))
            .collect()
    };
    let taken = rows(outputs);
    if rows(prims).iter().any(|r| taken.contains(r)) {
        return Err(unsupported(
            "per-primitive outputs sharing rows with vertex outputs",
        ));
    }
    if outputs.iter().chain(prims).any(|e| e.comp == 1) {
        return Err(unsupported("a boolean mesh output"));
    }
    corner::check_rows(outputs, extras)?;
    corner::check_rows(prims, extras)?;
    Ok(build(layout, outputs, prims, extras)?.finish())
}

fn build(
    layout: &Layout,
    outputs: &[SigElement],
    prims: &[SigElement],
    extras: &[SigElement],
) -> Result<Shader, ShaderError> {
    let mut s = Shader::new(false);
    s.inputs = vec![SigElement {
        name: "SV_VertexID".into(),
        index: 0,
        kind: 1,
        comp: 5,
        interp: 0,
        row: Some(0),
        col: 0,
        cols: 1,
        usage: 1,
        half: false,
    }];
    let declared = |e: &SigElement, primitive: bool| SigElement {
        usage: (1 << e.cols) - 1,
        half: false,
        interp: match (primitive, e.kind, e.comp) {
            (true, ..) => 1,
            (_, 3, _) => 4,
            (_, 0 | 6 | 7, 9) => 2,
            (_, 0, _) => 1,
            _ => 0,
        },
        ..e.clone()
    };
    s.outputs = outputs
        .iter()
        .map(|e| declared(e, false))
        .chain(prims.iter().map(|e| declared(e, true)))
        .collect();
    // Where each corner input comes from: the weights, or a vertex's output.
    let mut plans = Vec::new();
    for e in extras {
        let plan = match corner::corner(e) {
            Some(Corner::Vertex(k)) => {
                let (p, offset) = corner::source(outputs, e)?;
                Some((k, layout.vertex[p] + 4 * u32::from(offset), outputs[p].comp))
            }
            _ => None,
        };
        s.outputs.push(SigElement {
            comp: plan.map_or(9, |p| p.2),
            interp: if plan.is_some() { 1 } else { e.index as u8 },
            usage: (1 << e.cols) - 1,
            half: false,
            ..e.clone()
        });
        plans.push(plan);
    }
    let b = s.entry;
    let (i32t, f32t, void) = (s.t.i32, s.t.f32, s.t.void);
    let args = [s.m.i32(0), s.m.i32(0), s.m.i8(0), s.m.undef(i32t)];
    let id = s.op(b, "loadInput.i32", Attr::ReadNone, i32t, 4, &args);
    let (out, _, _) = s.mesh_out_handles();
    let k = |s: &mut Shader, v: u32| s.m.i32(v);
    let three = k(&mut s, 3);
    let prim = s.m.bin(b, Bin::UDiv, id, three);
    let corner = s.m.bin(b, Bin::URem, id, three);
    let per_group = k(&mut s, layout.max_primitives);
    let group = s.m.bin(b, Bin::UDiv, prim, per_group);
    let p = s.m.bin(b, Bin::URem, prim, per_group);
    // The group's place in the pool, from its entry of the draw's table
    // (`lower::mesh_out`): `b0.y` is where the pool is from `u0` on. A
    // group without a place draws its three corners at one vertex.
    let (_, _, constants) = s.mesh_out_handles();
    let (row, cb) = (k(&mut s, 0), s.t.cbuf_ret);
    let r = s.op(
        b,
        "cbufferLoadLegacy.i32",
        Attr::ReadOnly,
        cb,
        59,
        &[constants, row],
    );
    let pool = s.m.extract(b, r, 1);
    let four = k(&mut s, 4);
    let entry = s.m.bin(b, Bin::Mul, group, four);
    let place = s.raw_load(b, out, entry, 1);
    let place = s.m.extract(b, place, 0);
    let none = k(&mut s, NO_PLACE);
    let placed = s.m.cmp(b, pred::NE, place, none);
    let zero = k(&mut s, 0);
    let place = s.m.select(b, placed, place, zero);
    let base = s.m.bin(b, Bin::Add, pool, place);
    let mul_add = |s: &mut Shader, x: V, n: u32, plus: V| {
        let n = s.m.i32(n);
        let m = s.m.bin(b, Bin::Mul, x, n);
        s.m.bin(b, Bin::Add, m, plus)
    };
    let prims_at = k(&mut s, layout.prims_at());
    let from = s.m.bin(b, Bin::Add, base, prims_at);
    let at = mul_add(&mut s, p, layout.prim_bytes, from);
    // The vertex of corner `c`: its index from the primitive's, kept inside
    // the vertices.
    let vertex_of = |s: &mut Shader, c: V| {
        let index_at = mul_add(s, c, 4, at);
        let r = s.raw_load(b, out, index_at, 1);
        let index = s.m.extract(b, r, 0);
        let last = s.m.i32(layout.max_vertices.saturating_sub(1));
        let inside = s.m.cmp(b, pred::IULE, index, last);
        let index = s.m.select(b, inside, index, last);
        let index = s.m.select(b, placed, index, zero);
        mul_add(s, index, layout.vertex_bytes, base)
    };
    let vertex_at = vertex_of(&mut s, corner);
    let sources = layout
        .vertex
        .iter()
        .map(|&o| (vertex_at, o))
        .chain(layout.prim.iter().map(|&o| (at, o)))
        .collect::<Vec<_>>();
    for (n, (start, offset)) in sources.into_iter().enumerate() {
        let e = s.outputs[n].clone();
        let off = k(&mut s, offset);
        let where_ = s.m.bin(b, Bin::Add, start, off);
        let r = s.raw_load(b, out, where_, (1 << e.cols) - 1);
        for col in 0..e.cols {
            let v = s.m.extract(b, r, u32::from(col));
            let (name, v) = if e.comp == 9 {
                ("storeOutput.f32", s.m.cast(b, Cast::Bitcast, v, f32t))
            } else {
                ("storeOutput.i32", v)
            };
            let args = [s.m.i32(n as u32), s.m.i32(0), s.m.i8(col), v];
            s.op(b, name, Attr::NoUnwind, void, 5, &args);
        }
    }
    // The corner inputs: the weights of this corner, or the value of vertex
    // 1 or 2 of the primitive (the same at its three corners).
    let first = outputs.len() + prims.len();
    for (n, plan) in plans.iter().enumerate() {
        let e = s.outputs[first + n].clone();
        let values: Vec<V> = match *plan {
            Some((vertex, offset, _)) => {
                let c = k(&mut s, u32::from(vertex));
                let start = vertex_of(&mut s, c);
                let off = k(&mut s, offset);
                let where_ = s.m.bin(b, Bin::Add, start, off);
                let r = s.raw_load(b, out, where_, (1 << e.cols) - 1);
                (0..u32::from(e.cols)).map(|col| s.m.extract(b, r, col)).collect()
            }
            // Corner 0: (0, 0), corner 1: (1, 0), corner 2: (0, 1).
            None => {
                let (zero, one) = (s.m.f32(0), s.m.f32(1f32.to_bits()));
                let mut weights = Vec::new();
                for corner_number in 1..3 {
                    let at_corner = k(&mut s, corner_number);
                    let is = s.m.cmp(b, pred::EQ, corner, at_corner);
                    weights.push(s.m.select(b, is, one, zero));
                }
                weights.resize(usize::from(e.cols), zero);
                weights
            }
        };
        for (col, v) in values.into_iter().enumerate() {
            let (name, v) = if e.comp == 9 && plan.is_some() {
                ("storeOutput.f32", s.m.cast(b, Cast::Bitcast, v, f32t))
            } else if e.comp == 9 {
                ("storeOutput.f32", v)
            } else {
                ("storeOutput.i32", v)
            };
            let args = [s.m.i32((first + n) as u32), s.m.i32(0), s.m.i8(col as u8), v];
            s.op(b, name, Attr::NoUnwind, void, 5, &args);
        }
    }
    s.m.terminate(b, Term::Ret);
    Ok(s)
}

#[cfg(all(test, windows))]
pub(crate) fn validate(container: &[u8]) -> Result<(), String> {
    use super::validator::Validator;
    match Validator::load(Validator::default_path().as_deref()) {
        Ok(mut v) => v.validate(&mut container.to_vec()),
        Err(e) => {
            eprintln!("no DXIL validator: {e}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, build, corner, passthrough_vs};
    use crate::dxbc::{Container, FourCC};
    use crate::dxil::{DxilProgram, ShaderKind};
    use crate::emit::bitcode::eval::Val;
    use crate::emit::container::SigElement;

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
            element("TEXCOORD", 0, 9, 1, 2),
        ]
    }

    fn prims() -> Vec<SigElement> {
        vec![element("MATERIAL", 0, 5, 2, 1)]
    }

    #[test]
    fn the_layout_packs_columns_and_puts_indices_first() {
        let l = Layout::new(&outputs(), &prims(), 4, 2);
        assert_eq!(l.vertex, [0, 16]);
        assert_eq!(l.vertex_bytes, 24);
        assert_eq!(l.prim, [12]);
        assert_eq!(l.prim_bytes, 16);
        assert_eq!(l.prims_at(), 96);
        assert_eq!(l.group_bytes(), 128);
    }

    #[test]
    fn the_passthrough_is_a_vertex_program_with_the_mesh_outputs() {
        let l = Layout::new(&outputs(), &prims(), 4, 2);
        let vs = passthrough_vs(&l, &outputs(), &prims(), &[]).unwrap();
        let c = Container::parse(&vs).unwrap();
        for part in [FourCC::ISG1, FourCC::OSG1, FourCC::PSV0] {
            assert!(c.part(part).is_some());
        }
        let program = DxilProgram::parse(c.part(FourCC::DXIL).unwrap().data).unwrap();
        assert_eq!(program.kind, ShaderKind::Vertex);
        let out = crate::emit::signature(c.part(FourCC::OSG1).unwrap().data).unwrap();
        let mut names: Vec<_> = out.iter().map(|e| (e.name.clone(), e.row)).collect();
        names.sort();
        assert_eq!(
            names,
            [
                ("MATERIAL".to_owned(), Some(2)),
                ("SV_Position".to_owned(), Some(0)),
                ("TEXCOORD".to_owned(), Some(1)),
            ]
        );
        #[cfg(windows)]
        super::validate(&vs).unwrap();
    }

    #[test]
    fn overlapping_primitive_rows_are_refused() {
        let l = Layout::new(&outputs(), &[element("X", 0, 9, 1, 1)], 4, 2);
        assert!(passthrough_vs(&l, &outputs(), &[element("X", 0, 9, 1, 1)], &[]).is_err());
    }

    fn run(
        l: &Layout,
        memory: &[u32],
        vertex_id: u32,
        extras: &[SigElement],
    ) -> Vec<(u32, u32, u32)> {
        let (_, module) = build(l, &outputs(), &prims(), extras).unwrap().finished();
        let mut stored = Vec::new();
        // The draw's table first (group `g` at `g` groups into the pool,
        // or as `memory` says past its groups), then the pool: `memory`.
        const TABLE: u32 = 16;
        let table = (0..TABLE).map(|g| g * l.group_bytes());
        let memory: Vec<u32> = table.chain(memory.iter().copied()).collect();
        let memory = &memory;
        module.run(&mut |name, args| {
            let name = name.strip_prefix("dx.op.").unwrap_or(name);
            match name {
                "loadInput.i32" => Val::Int(vertex_id),
                "createHandleFromBinding" => match &args[1] {
                    Val::Fields(bind) => bind[0].clone(),
                    v => panic!("{v:?}"),
                },
                "annotateHandle" => args[1].clone(),
                "cbufferLoadLegacy.i32" => {
                    Val::Fields([0, TABLE * 4, 0, 0].map(Val::Int).to_vec())
                }
                "rawBufferLoad.i32" => {
                    assert_eq!(args[1].int(), 0);
                    let at = args[2].int();
                    assert_eq!(at % 4, 0);
                    let w = (at / 4) as usize;
                    let v: Vec<Val> = (0..4)
                        .map(|i| Val::Int(memory.get(w + i).copied().unwrap_or(0xDEAD)))
                        .chain([Val::Int(0)])
                        .collect();
                    Val::Fields(v)
                }
                "storeOutput.f32" | "storeOutput.i32" => {
                    stored.push((args[1].int(), args[3].int(), args[4].int()));
                    Val::Other
                }
                other => panic!("{other}"),
            }
        });
        stored
    }

    #[test]
    fn each_corner_reads_its_vertex_and_its_primitive() {
        let l = Layout::new(&outputs(), &prims(), 4, 2);
        let mut memory = vec![0u32; (2 * l.group_bytes() / 4) as usize];
        for g in 0..2u32 {
            let base = g * l.group_bytes() / 4;
            for v in 0..4u32 {
                for d in 0..6 {
                    memory[(base + v * 6 + d) as usize] = 1000 * g + 10 * v + d;
                }
            }
            for p in 0..2u32 {
                let at = (base + l.prims_at() / 4 + p * 4) as usize;
                memory[at..at + 3].copy_from_slice(&[p, p + 1, p + 2]);
                memory[at + 3] = 500 + 10 * g + p;
            }
        }
        let got = run(&l, &memory, 3 * 3 + 2, &[]);
        let v = 1000 + 10 * 3;
        assert!(got.contains(&(0, 0, v)) && got.contains(&(0, 3, v + 3)));
        assert!(got.contains(&(1, 0, v + 4)) && got.contains(&(1, 1, v + 5)));
        assert!(got.contains(&(2, 0, 511)));
        assert_eq!(got.len(), 7);
    }

    /// What a pixel shader on a host without barycentrics reads: the
    /// weights of the corner (0, 0), (1, 0) and (0, 1), and the TEXCOORD of
    /// the primitive's vertices 1 and 2 at every corner.
    #[test]
    fn each_corner_gets_its_weights_and_the_other_vertices() {
        let extra = |name: &str, index: u32, row: u32| SigElement {
            index,
            ..element(name, 0, 9, row, 2)
        };
        let src = |row: u32| element("", 0, 9, row, 2);
        // (the TEXCOORD output is at register 1)
        let extras = [
            extra(corner::WEIGHTS, 2, 31),
            extra("PVTX1", corner::copy_index(&src(1)), 30),
            extra("PVTX2", corner::copy_index(&src(1)), 29),
        ];
        let l = Layout::new(&outputs(), &prims(), 4, 2);
        let mut memory = vec![0u32; (2 * l.group_bytes() / 4) as usize];
        for v in 0..4u32 {
            for d in 0..6 {
                memory[(v * 6 + d) as usize] = 10 * v + d;
            }
        }
        // Primitive 1 of group 0: vertices 1, 2, 3.
        let at = (l.prims_at() / 4 + 4) as usize;
        memory[at..at + 3].copy_from_slice(&[1, 2, 3]);
        for (corner, weights) in [(0u32, [0.0f32, 0.0]), (1, [1.0, 0.0]), (2, [0.0, 1.0])] {
            let got = run(&l, &memory, 3 + corner, &extras);
            let at = |id| {
                let mut v: Vec<_> = got.iter().filter(|g| g.0 == id).map(|g| (g.1, g.2)).collect();
                v.sort();
                v
            };
            // Outputs 0 and 1 are the vertices', 2 the primitive's.
            assert_eq!(at(3), [(0, weights[0].to_bits()), (1, weights[1].to_bits())], "corner {corner}");
            assert_eq!(at(4), [(0, 24), (1, 25)], "vertex 2's TEXCOORD");
            assert_eq!(at(5), [(0, 34), (1, 35)], "vertex 3's TEXCOORD");
            // The vertex's own TEXCOORD is that of the corner's vertex.
            assert_eq!(at(1)[0].1, 10 * (1 + corner) + 4);
        }
        // A register a vertex output has, and a copy of what is no output.
        let clash = [extra(corner::WEIGHTS, 2, 1)];
        assert!(passthrough_vs(&l, &outputs(), &prims(), &clash).is_err());
        let lost = [extra("PVTX1", corner::copy_index(&src(9)), 30)];
        assert!(passthrough_vs(&l, &outputs(), &prims(), &lost).is_err());
    }

    #[test]
    fn an_index_past_the_vertices_reads_the_last_one() {
        let l = Layout::new(&outputs(), &prims(), 4, 2);
        let mut memory = vec![0u32; (l.group_bytes() / 4) as usize];
        let at = (l.prims_at() / 4) as usize;
        memory[at..at + 3].copy_from_slice(&[900, 900, 900]);
        memory[3 * 6] = 77;
        let got = run(&l, &memory, 0, &[]);
        assert!(got.contains(&(0, 0, 77)));
    }

    #[test]
    fn building_a_passthrough_is_fast() {
        let l = Layout::new(&outputs(), &prims(), 81, 128);
        let start = std::time::Instant::now();
        for _ in 0..100 {
            passthrough_vs(&l, &outputs(), &prims(), &[]).unwrap();
        }
        assert!(
            start.elapsed() < std::time::Duration::from_millis(500),
            "{:?}",
            start.elapsed()
        );
    }

    /// Copies of different columns of one register, and of an output with
    /// only some columns, link to the pixel inputs under vkd3d's rule.
    #[test]
    fn partial_and_packed_copies_link() {
        let mut outs = outputs();
        outs[1].cols = 4;
        outs.push(SigElement { col: 2, ..element("TEXCOORD2", 0, 9, 3, 2) });
        let at = |name: &str, row: u32, col: u8, cols: u8, at_row: u32| SigElement {
            index: corner::copy_index(&SigElement { col, ..element("", 0, 9, row, cols) }),
            col,
            ..element(name, 0, 9, at_row, cols)
        };
        let extras = [
            at("PVTX1", 1, 0, 3, 30),
            at("PVTX1", 1, 3, 1, 29),
            at("PVTX2", 3, 2, 2, 28),
            at(corner::WEIGHTS, 0, 0, 2, 31),
        ];
        let l = Layout::new(&outs, &prims(), 4, 2);
        let vs = passthrough_vs(&l, &outs, &prims(), &extras).unwrap();
        let c = Container::parse(&vs).unwrap();
        let out = crate::emit::signature(c.part(FourCC::OSG1).unwrap().data).unwrap();
        corner::tests::assert_linked(&out, &extras);
    }
}
