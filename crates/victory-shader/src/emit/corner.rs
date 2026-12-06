//! Barycentrics on a host without `SV_Barycentrics` or `GetAttributeAtVertex`
//! (D3D12 `BarycentricsSupported` false: vkd3d-proton refuses a pipeline whose
//! pixel shader uses either). The pixel shader reads ordinary inputs instead
//! (`lower::corner_weights`, `lower::vertex_copy`), and the stage before the
//! rasterizer fills them per corner of the triangle:
//!
//! * `BARYWEIGHTS` (semantic index: the DXIL interpolation mode asked for),
//!   two floats: the weights of vertices 1 and 2 at each corner, (0, 0),
//!   (1, 0) and (0, 1). The rasterizer interpolates them in the mode the pixel
//!   shader declares (perspective or not, center, centroid or sample), which
//!   is what `SV_Barycentrics` channels 1 and 2 are. Channel 0 (vertex 0's
//!   weight) is never read: the console's i and j are the weights of vertices
//!   1 and 2 (`lower::barycentric`).
//! * `PVTX1` and `PVTX2` (semantic index: [`copy_index`], the register, first
//!   column and column count of the output they copy), constant: the value of vertex 1 and 2 of that output, the same at
//!   every corner. Vertex 0's value is the output itself, constant, which a
//!   host takes from the provoking vertex, the first of the triangle.
//!
//! Corner k is vertex k of the primitive in the order the stage before the
//! rasterizer sees it, the first being the provoking vertex: the order
//! `SV_Barycentrics` and `GetAttributeAtVertex` count in (DirectX-Specs,
//! "Barycentrics": the weights follow the vertices in primitive order;
//! vertex 0 is the provoking vertex). The mesh emulation's vertex shader
//! (`mesh::passthrough_vs`) takes the corner from `SV_VertexID % 3`, the
//! geometry stage here from its input vertex.

use super::bitcode::{Attr, Term, V};
use super::container::SigElement;
use super::shader::{Geometry, Shader};
use crate::ShaderError;
use crate::dxbc::{Container, FourCC};

/// The name of the weights input.
pub(crate) const WEIGHTS: &str = "BARYWEIGHTS";
/// The name prefix of a vertex copy input (`PVTX1`, `PVTX2`).
pub(crate) const VERTEX: &str = "PVTX";

/// Vertices a geometry stage emits per triangle.
const VERTICES: u32 = 3;

/// The scalars a geometry shader may emit per invocation (vertices times
/// output components).
const MAX_SCALARS: u32 = 1024;

/// What a pixel input stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Corner {
    Weights,
    /// A copy of the output the semantic index names, for this vertex.
    Vertex(u8),
}

pub(crate) fn corner(e: &SigElement) -> Option<Corner> {
    if e.name == WEIGHTS {
        return Some(Corner::Weights);
    }
    match e.name.strip_prefix(VERTEX)? {
        "1" => Some(Corner::Vertex(1)),
        "2" => Some(Corner::Vertex(2)),
        _ => None,
    }
}

/// The inputs of the pixel shader `ps` (a [`super::HostShader::dxil`]) that
/// a stage before the rasterizer has to fill.
pub(crate) fn pixel_corner_inputs(ps: &[u8]) -> Result<Vec<SigElement>, ShaderError> {
    let mut all = pixel_inputs(ps)?;
    all.retain(|e| corner(e).is_some());
    Ok(all)
}

/// Whether the pixel shader `ps` reads corner inputs (the host without
/// barycentrics then needs a stage that writes them).
pub fn pixel_reads_corners(ps: &[u8]) -> bool {
    pixel_corner_inputs(ps).is_ok_and(|e| !e.is_empty())
}

fn pixel_inputs(ps: &[u8]) -> Result<Vec<SigElement>, ShaderError> {
    let c = Container::parse(ps)?;
    match c.part(FourCC::ISG1) {
        Some(part) => super::signature(part.data),
        None => Ok(Vec::new()),
    }
}

fn unsupported(what: &'static str) -> ShaderError {
    ShaderError::Unsupported { offset: 0, what }
}

/// The semantic index of the vertex copy of the columns of `e` (a pixel
/// input): the register, the first column and the column count. One index per
/// copy, since D3D12 links stages by semantic name and index, and copies of
/// different columns of one register sit in registers of their own.
pub(crate) fn copy_index(e: &SigElement) -> u32 {
    e.row.unwrap_or(0) | u32::from(e.col) << 8 | u32::from(e.cols) << 12
}

/// Where the corner input `e` (a vertex copy) copies from: the position of
/// the vertex output in `outputs` and the column offset in it.
pub(crate) fn source(outputs: &[SigElement], e: &SigElement) -> Result<(usize, u8), ShaderError> {
    outputs
        .iter()
        .position(|o| o.row == Some(e.index & 0xff) && o.col <= e.col && e.col + e.cols <= o.col + o.cols)
        .map(|p| (p, e.col - outputs[p].col))
        .ok_or(unsupported("a vertex copy of an output the vertex stage lacks"))
}

/// Refuses corner inputs whose registers a vertex output has: the pixel
/// shader took them for registers none of its other inputs uses, so the
/// output is not read, but the stage cannot declare both.
pub(crate) fn check_rows(outputs: &[SigElement], extras: &[SigElement]) -> Result<(), ShaderError> {
    if outputs.iter().any(|o| extras.iter().any(|e| o.row == e.row)) {
        return Err(unsupported(
            "barycentric inputs sharing a register with a vertex output",
        ));
    }
    Ok(())
}

/// The geometry stage (a DXIL container) for triangle lists and strips drawn
/// with the translated vertex shader `vs` and the pixel shader `ps` that
/// reads corner inputs (both as [`super::HostShader::dxil`]): each triangle
/// goes out as it came, with every vertex output and the corner inputs. Its
/// inputs and outputs are the vertex shader's, register for register, so it
/// links with both; a primitive id the pixel shader declares is the
/// triangle's number, which the host leaves to the geometry stage when there
/// is one.
pub fn corner_gs(vs: &[u8], ps: &[u8]) -> Result<Vec<u8>, ShaderError> {
    let c = Container::parse(vs)?;
    let outputs = match c.part(FourCC::OSG1) {
        Some(part) => super::signature(part.data)?,
        None => Vec::new(),
    };
    build(outputs, &pixel_inputs(ps)?).map(Shader::finish)
}

fn build(mut outputs: Vec<SigElement>, ps_inputs: &[SigElement]) -> Result<Shader, ShaderError> {
    if outputs.iter().any(|e| e.row.is_none()) {
        return Err(unsupported("a vertex output without a register"));
    }
    for e in &mut outputs {
        // Interpolation as `emit_program` declares a vertex shader's
        // outputs; a geometry shader's inputs carry the same modes.
        e.interp = match (e.kind, e.comp) {
            (3, _) => 4,
            (0 | 6 | 7, 9) => 2,
            (0, _) => 1,
            _ => 0,
        };
        e.usage = (1 << e.cols) - 1;
    }
    let extras: Vec<&SigElement> = ps_inputs.iter().filter(|e| corner(e).is_some()).collect();
    check_rows(&outputs, &extras.iter().map(|&e| e.clone()).collect::<Vec<_>>())?;
    let mut s = Shader::new(false);
    s.geometry = Some(Geometry {
        max_vertices: VERTICES,
    });
    s.inputs = outputs.clone();
    let primitive = super::rect::primitive_output(&mut outputs, ps_inputs)?;
    let copied = outputs.len();
    // What each corner input takes: weights, or a column of a vertex's input.
    let mut plans = Vec::new();
    for &e in &extras {
        let (comp, plan) = match corner(e) {
            Some(Corner::Vertex(k)) => {
                let (p, offset) = source(&s.inputs, e)?;
                (s.inputs[p].comp, Some((k, p, offset)))
            }
            _ => (9, None),
        };
        outputs.push(SigElement {
            comp,
            interp: if plan.is_some() { 1 } else { e.index as u8 },
            usage: (1 << e.cols) - 1,
            half: false,
            ..e.clone()
        });
        plans.push(plan);
    }
    let scalars: u32 = outputs.iter().map(|e| u32::from(e.cols)).sum();
    if scalars * VERTICES > MAX_SCALARS {
        return Err(unsupported(
            "a triangle with more output components than a geometry shader emits",
        ));
    }
    s.outputs = outputs;
    let b = s.entry;

    // Every input of the three vertices: [element][column][vertex].
    let mut corners: Vec<Vec<[V; 3]>> = Vec::new();
    for id in 0..s.inputs.len() {
        let mut columns = Vec::new();
        for col in 0..s.inputs[id].cols {
            columns.push([0, 1, 2].map(|vertex| super::rect::load(&mut s, id, col, vertex)));
        }
        corners.push(columns);
    }
    // The corner inputs: [element][column] of what each vertex carries.
    let (zero, one) = (s.m.f32(0), s.m.f32(1f32.to_bits()));
    let mut extra: Vec<Vec<[V; 3]>> = Vec::new();
    for (e, plan) in extras.iter().zip(&plans) {
        let mut columns = Vec::new();
        for col in 0..e.cols {
            columns.push(match *plan {
                Some((k, p, offset)) => [super::rect::load(&mut s, p, offset + col, u32::from(k)); 3],
                // Corner 0: (0, 0), corner 1: (1, 0), corner 2: (0, 1).
                None => match col {
                    0 => [zero, one, zero],
                    1 => [zero, zero, one],
                    _ => [zero; 3],
                },
            });
        }
        extra.push(columns);
    }
    let number = primitive.map(|id| {
        let n = s.op(b, "primitiveID.i32", Attr::ReadNone, s.t.i32, 108, &[]);
        (id, n)
    });
    let stream = s.m.i8(0);
    for vertex in 0..VERTICES as usize {
        let stores = corners.iter().chain(&extra).enumerate().map(|(n, columns)| {
            // (inputs first, then the primitive id, then the corner inputs)
            let at = if n < corners.len() { n } else { copied + n - corners.len() };
            (at, columns)
        });
        for (at, columns) in stores.collect::<Vec<_>>() {
            let name = if s.outputs[at].comp == 9 {
                "storeOutput.f32"
            } else {
                "storeOutput.i32"
            };
            for (col, values) in columns.iter().enumerate() {
                let args = [s.m.i32(at as u32), s.m.i32(0), s.m.i8(col as u8), values[vertex]];
                s.op(b, name, Attr::NoUnwind, s.t.void, 5, &args);
            }
        }
        if let Some((id, n)) = number {
            let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(0), n];
            s.op(b, "storeOutput.i32", Attr::NoUnwind, s.t.void, 5, &args);
        }
        s.op(b, "emitStream", Attr::NoUnwind, s.t.void, 97, &[stream]);
    }
    s.op(b, "cutStream", Attr::NoUnwind, s.t.void, 98, &[stream]);
    s.m.terminate(b, Term::Ret);
    Ok(s)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::emit::bitcode::eval::Val;

    fn element(name: &str, index: u32, kind: u8, comp: u8, row: u32, cols: u8) -> SigElement {
        SigElement {
            name: name.into(),
            index,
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

    /// The semantic index of a copy of columns `col`.. of register `row`.
    fn idx(row: u32, col: u8, cols: u8) -> u32 {
        copy_index(&SigElement { col, ..element("", 0, 0, 9, row, cols) })
    }

    /// vkd3d-proton's rule (`vkd3d_validate_shader_io_signatures`): a pixel
    /// corner input is matched to the previous stage's output of the same
    /// semantic name and index (the first one), which must sit in the same
    /// register, write every component the input reads, and be of the same
    /// component type.
    pub(crate) fn assert_linked(previous: &[SigElement], ps: &[SigElement]) {
        let mask = |e: &SigElement| ((1u8 << e.cols) - 1) << e.col;
        for i in ps.iter().filter(|e| corner(e).is_some()) {
            let o = previous
                .iter()
                .find(|o| o.name == i.name && o.index == i.index)
                .unwrap_or_else(|| panic!("no output for {}{}", i.name, i.index));
            let at = format!("{}{} in reg {:?} mask {:#x}, out reg {:?} mask {:#x}", i.name, i.index, i.row, mask(i), o.row, mask(o));
            assert_eq!(i.row, o.row, "{at}");
            assert_eq!(mask(i) & !mask(o), 0, "{at}");
            assert_eq!(i.comp, o.comp, "{at}");
        }
    }

    /// A position, a float interpolant and an integer one.
    fn outputs() -> Vec<SigElement> {
        vec![
            element("SV_Position", 0, 3, 9, 0, 4),
            element("TEXCOORD", 0, 0, 9, 1, 2),
            element("TEXCOORD", 1, 0, 5, 2, 1),
        ]
    }

    /// What the pixel shader reads: weights of a mode, vertex 1's copy of
    /// TEXCOORD0 (register 1), vertex 2's copy of the integer one (register
    /// 2), and its primitive id.
    fn pixel() -> Vec<SigElement> {
        vec![
            element(WEIGHTS, 4, 0, 9, 31, 2),
            element("PVTX1", idx(1, 0, 2), 0, 9, 30, 2),
            element("PVTX2", idx(2, 0, 1), 0, 5, 29, 1),
            element("SV_PrimitiveID", 0, 10, 5, 3, 1),
        ]
    }

    /// Runs the stage: the vertices it emits, each as (output, column) to
    /// the value stored. Input `id`, column `col` of vertex `v` reads
    /// 100 v + 10 id + col (as a float for float inputs).
    fn run(gs: Shader) -> Vec<Vec<((u32, u32), u32)>> {
        let (_, module) = gs.finished();
        let mut vertices = Vec::new();
        let mut pending = Vec::new();
        module.run(&mut |name, args| match name.strip_prefix("dx.op.").unwrap_or(name) {
            n @ ("loadInput.f32" | "loadInput.i32") => {
                let v = 100 * args[4].int() + 10 * args[1].int() + args[3].int();
                Val::Int(if n.ends_with("f32") { (v as f32).to_bits() } else { v })
            }
            "primitiveID.i32" => Val::Int(77),
            "storeOutput.f32" | "storeOutput.i32" => {
                pending.push(((args[1].int(), args[3].int()), args[4].int()));
                Val::Other
            }
            "emitStream" => {
                vertices.push(std::mem::take(&mut pending));
                Val::Other
            }
            "cutStream" => Val::Other,
            other => panic!("{other}"),
        });
        assert!(pending.is_empty());
        vertices
    }

    #[test]
    fn the_stage_copies_every_output_and_adds_the_corner_inputs() {
        let vertices = run(build(outputs(), &pixel()).unwrap());
        assert_eq!(vertices.len(), 3);
        let f = |x: u32| (x as f32).to_bits();
        for (v, vertex) in vertices.iter().enumerate() {
            let v = v as u32;
            let at = |id: u32, col: u32| {
                vertex.iter().find(|s| s.0 == (id, col)).unwrap_or_else(|| panic!("{id} {col}")).1
            };
            // Outputs 0-2 are the vertex's own, 3 the primitive id, 4-6 the
            // corner inputs.
            for col in 0..4 {
                assert_eq!(at(0, col), f(100 * v + col));
            }
            assert_eq!([at(1, 0), at(1, 1)], [f(100 * v + 10), f(100 * v + 11)]);
            assert_eq!(at(2, 0), 100 * v + 20);
            assert_eq!(at(3, 0), 77);
            // Weights of vertices 1 and 2: (0, 0), (1, 0), (0, 1).
            let w = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]][v as usize];
            assert_eq!([at(4, 0), at(4, 1)], [w[0].to_bits(), w[1].to_bits()]);
            // Vertex 1's TEXCOORD0, vertex 2's TEXCOORD1: the same for all.
            assert_eq!([at(5, 0), at(5, 1)], [f(100 + 10), f(100 + 11)]);
            assert_eq!(at(6, 0), 200 + 20);
            assert_eq!(vertex.len(), 4 + 2 + 1 + 1 + 2 + 2 + 1);
        }
    }

    #[test]
    fn a_stage_that_cannot_be_made_is_refused() {
        // A register a vertex output has.
        let mut taken = pixel();
        taken[0].row = Some(1);
        assert!(build(outputs(), &taken).is_err());
        // A vertex copy of no output.
        let mut lost = pixel();
        lost[1].index = idx(9, 0, 2);
        assert!(build(outputs(), &lost).is_err());
        // More components than a geometry shader emits.
        let mut many = outputs();
        many.extend((3..40).map(|row| element("TEXCOORD", row, 0, 9, row, 4)));
        assert!(build(many, &pixel()).is_err());
    }

    #[test]
    fn corner_inputs_are_told_by_name() {
        let all = pixel();
        let kinds: Vec<_> = all.iter().map(corner).collect();
        assert_eq!(
            kinds,
            [Some(Corner::Weights), Some(Corner::Vertex(1)), Some(Corner::Vertex(2)), None]
        );
        assert!(corner(&element("PVTX3", 0, 0, 9, 1, 1)).is_none());
        // The stage's container declares them where the pixel shader has them,
        // and the pixel shader's signature reads back as such.
        let gs = build(outputs(), &all).unwrap().finish();
        let c = Container::parse(&gs).unwrap();
        let out = super::super::signature(c.part(FourCC::OSG1).unwrap().data).unwrap();
        for e in all.iter().filter(|e| corner(e).is_some()) {
            let o = out.iter().find(|o| o.name == e.name).unwrap();
            assert_eq!((o.index, o.row, o.cols, o.comp), (e.index, e.row, e.cols, e.comp));
        }
        assert_linked(&out, &all);
        #[cfg(windows)]
        assert!(super::super::mesh::validate(&gs).is_ok());
    }

    /// The three mismatches the card reported: copies of different columns of
    /// one register (the same name and index once, now one each), and a copy
    /// of an output that has only some columns.
    #[test]
    fn partial_and_packed_copies_link() {
        let mut outs = outputs();
        outs[1].cols = 4;
        outs.push(SigElement { col: 2, ..element("TEXCOORD", 5, 0, 9, 7, 2) });
        let at = |name, index, row, col, cols| SigElement {
            col,
            ..element(name, index, 0, 9, row, cols)
        };
        let ps = vec![
            at("PVTX1", idx(1, 0, 3), 30, 0, 3),
            at("PVTX1", idx(1, 3, 1), 29, 3, 1),
            at("PVTX2", idx(1, 2, 2), 28, 2, 2),
            at("PVTX2", idx(7, 2, 2), 27, 2, 2),
            at("PVTX1", idx(7, 3, 1), 26, 3, 1),
        ];
        let gs = build(outs, &ps).unwrap().finish();
        let c = Container::parse(&gs).unwrap();
        let out = super::super::signature(c.part(FourCC::OSG1).unwrap().data).unwrap();
        assert_linked(&out, &ps);
    }
}
