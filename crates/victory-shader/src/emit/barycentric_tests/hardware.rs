//! Corner inputs on a real card (a host without `SV_Barycentrics`): one large
//! triangle drawn through the emulated mesh's pass-through vertex shader
//! (`vs_with_corners`) and through the geometry stage (`corner_gs`), read back
//! and compared with the interpolation the console's pixel shader computes.

use super::*;
use crate::emit::bitcode::{Attr, Term};
use crate::emit::host::{Draw, Host, Root};
use crate::emit::shader::Shader;
use windows::Win32::Graphics::Direct3D12::*;

const SIZE: u32 = 16;
/// NDC positions of the three vertices: one triangle over the whole target.
const NDC: [[f32; 2]; 3] = [[-1.0, 1.0], [-1.0, -3.0], [3.0, 1.0]];
/// Their clip-space w (different, so perspective and linear weights differ).
const W: [f32; 3] = [1.0, 2.0, 4.0];
/// The attribute's value at each vertex.
const ATTR: [f32; 3] = [2.0, 6.0, 10.0];

#[derive(Clone, Copy, Debug)]
enum Path {
    Mesh,
    Geometry,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Perspective,
    Linear,
    PerspectiveCentroid,
    PerspectiveSample,
    LinearCentroid,
    LinearSample,
}

impl Kind {
    fn perspective(self) -> bool {
        matches!(self, Kind::Perspective | Kind::PerspectiveCentroid | Kind::PerspectiveSample)
    }
}

const ALL_KINDS: [Kind; 6] = [
    Kind::Perspective,
    Kind::Linear,
    Kind::PerspectiveCentroid,
    Kind::PerspectiveSample,
    Kind::LinearCentroid,
    Kind::LinearSample,
];

#[derive(Clone, Copy, Debug)]
enum Program {
    /// P0 + i (P1 - P0) + j (P2 - P0) of the attribute, the console's formula.
    Interpolate,
    /// (i, j, i, j).
    Weights,
    /// The attribute's x and z (100 times the value), interpolated by the
    /// formula, from inputs that split one register (TEXCOORD0 xy, NORMAL0
    /// zw): the copies of two columns of one register.
    Packed,
}

/// The weights of vertices 0, 1, 2 at pixel (x, y)'s centre.
fn weights(x: u32, y: u32, kind: Kind) -> [f32; 3] {
    let s = NDC.map(|[x, y]| [(x + 1.0) / 2.0 * SIZE as f32, (1.0 - y) / 2.0 * SIZE as f32]);
    let p = [x as f32 + 0.5, y as f32 + 0.5];
    let area = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let total = area(s[0], s[1], s[2]);
    let b = [area(p, s[1], s[2]) / total, area(s[0], p, s[2]) / total, area(s[0], s[1], p) / total];
    if kind.perspective() {
        let q = [b[0] / W[0], b[1] / W[1], b[2] / W[2]];
        let sum: f32 = q.iter().sum();
        q.map(|v| v / sum)
    } else {
        b
    }
}

fn pixel_shader(program: Program, kind: Kind) -> HostShader {
    let input_addr = match kind {
        Kind::Perspective => PERSP_CENTER,
        Kind::Linear => LINEAR_CENTER,
        Kind::PerspectiveSample => 1,
        Kind::PerspectiveCentroid => 1 << 2,
        Kind::LinearSample => 1 << 4,
        Kind::LinearCentroid => 1 << 6,
    };
    let words: Vec<u32> = match program {
        Program::Interpolate => {
            let [e0, e1] = exp_mrt0(2);
            vec![
                0x1006_00F2, // v_mul_f32 v3, 1.0, v0 (a computed i: the vertices are read)
                0xC808_0003, // v_interp_p1_f32 v2, v3, attr0.x
                0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
                e0,
                e1,
                0xBF81_0000,
            ]
        }
        // exp mrt0 v0, v1, v0, v1
        Program::Weights => vec![0xF800_180F, 0x0100_0100, 0xBF81_0000],
        Program::Packed => {
            let [e0, e1] = exp_mrt0(2);
            vec![
                0x1006_00F2, // v_mul_f32 v3, 1.0, v0
                0xC808_0003, // v_interp_p1_f32 v2, v3, attr0.x
                0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
                0xC810_0203, // v_interp_p1_f32 v4, v3, attr0.z
                0xC811_0201, // v_interp_p2_f32 v4, v1, attr0.z
                v_add_f32(2, 2, 4),
                e0,
                e1,
                0xBF81_0000,
            ]
        }
    };
    let inputs = match program {
        Program::Packed => vec![
            container::SigElement { cols: 2, ..element("TEXCOORD", 0, 0) },
            container::SigElement { col: 2, cols: 2, ..element("NORMAL", 0, 0) },
        ],
        _ => vec![element("TEXCOORD", 0, 0)],
    };
    lower::TEST_NO_BARYCENTRICS.set(true);
    let shader = pixel_with_inputs(&words, input_addr, &inputs);
    lower::TEST_NO_BARYCENTRICS.set(false);
    shader.unwrap()
}

/// POSITION and TEXCOORD in, passed through: TEXCOORD0 in register 0,
/// SV_Position in register 1.
fn plain_vs(split: bool) -> HostShader {
    let mut s = Shader::new(false);
    s.inputs = vec![element("POSITION", 0, 0), element("TEXCOORD", 0, 1)];
    for e in &mut s.inputs {
        e.usage = 15;
    }
    // (With `split`, TEXCOORD0 is the output's x and y, NORMAL0 its z and w.)
    s.outputs = if split {
        vec![
            container::SigElement { cols: 2, ..element("TEXCOORD", 0, 0) },
            container::SigElement { col: 2, cols: 2, ..element("NORMAL", 0, 0) },
            element("SV_Position", 3, 1),
        ]
    } else {
        vec![element("TEXCOORD", 0, 0), element("SV_Position", 3, 1)]
    };
    let position = s.outputs.len() as u32 - 1;
    for (i, e) in s.outputs.iter_mut().enumerate() {
        e.usage = (1 << e.cols) - 1;
        e.interp = if i as u32 == position { 4 } else { 2 };
    }
    for col in 0..4 {
        let args = [s.m.i32(0), s.m.i32(0), s.m.i8(col), s.m.undef(s.t.i32)];
        let v = s.op(s.entry, "loadInput.f32", Attr::ReadNone, s.t.f32, 4, &args);
        let args = [s.m.i32(position), s.m.i32(0), s.m.i8(col), v];
        s.op(s.entry, "storeOutput.f32", Attr::NoUnwind, s.t.void, 5, &args);
    }
    for col in 0..4u8 {
        let args = [s.m.i32(1), s.m.i32(0), s.m.i8(col), s.m.undef(s.t.i32)];
        let v = s.op(s.entry, "loadInput.f32", Attr::ReadNone, s.t.f32, 4, &args);
        let (id, at) = if split { (u32::from(col / 2), col % 2) } else { (0, col) };
        let args = [s.m.i32(id), s.m.i32(0), s.m.i8(at), v];
        s.op(s.entry, "storeOutput.f32", Attr::NoUnwind, s.t.void, 5, &args);
    }
    s.m.terminate(s.entry, Term::Ret);
    HostShader {
        stage: HwStage::Vs,
        dxil: s.finish(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
    }
}

fn clip(v: usize) -> [f32; 4] {
    [NDC[v][0] * W[v], NDC[v][1] * W[v], 0.5 * W[v], W[v]]
}

fn root_view(kind: D3D12_ROOT_PARAMETER_TYPE, register: u32) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: register,
                RegisterSpace: MESH_SPACE,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_NONE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
    }
}

/// The pixels of the triangle, or `None` where there is no hardware.
fn render(path: Path, kind: Kind, program: Program) -> Option<Vec<[f32; 4]>> {
    let host = match Host::new(false) {
        Ok(host) => host,
        Err(e) => {
            eprintln!("no hardware: {e}; skipped");
            return None;
        }
    };
    eprintln!("{path:?} {kind:?} {program:?} on {:?}", host.adapter_name());
    let split = matches!(program, Program::Packed);
    let z = |v: usize| if split { 100.0 * ATTR[v] } else { 0.0 };
    let ps = pixel_shader(program, kind);
    let corners = corner::pixel_corner_inputs(&ps.dxil).unwrap();
    eprintln!("corner inputs: {corners:?}");
    let out = match path {
        Path::Mesh => {
            let outputs = if split {
                vec![
                    container::SigElement { cols: 2, ..element("TEXCOORD", 0, 0) },
                    container::SigElement { col: 2, cols: 2, ..element("NORMAL", 0, 0) },
                    container::SigElement { cols: 4, ..element("SV_Position", 3, 1) },
                ]
            } else {
                vec![
                    container::SigElement { cols: 4, ..element("TEXCOORD", 0, 0) },
                    container::SigElement { cols: 4, ..element("SV_Position", 3, 1) },
                ]
            };
            let layout = mesh::Layout::new(&outputs, &[], 3, 1);
            let emu = MeshEmulation {
                cs: host::stub_ps(),
                vs: Vec::new(),
                max_primitives: 1,
                group_bytes: layout.group_bytes(),
                layout,
                outputs,
                prims: Vec::new(),
            };
            let vs = emu.vs_with_corners(&ps.dxil).unwrap();
            // The scratch: the draw's table (the one group at the pool's
            // start), then the pool: three vertices (TEXCOORD, SV_Position),
            // then the primitive's three indices.
            const POOL: usize = 4;
            let mut scratch = vec![0u32; 64];
            for v in 0..3 {
                scratch[POOL + v * 8] = ATTR[v].to_bits();
                scratch[POOL + v * 8 + 2] = z(v).to_bits();
                for c in 0..4 {
                    scratch[POOL + v * 8 + 4 + c] = clip(v)[c].to_bits();
                }
                scratch[POOL + 24 + v] = v as u32;
            }
            let extra = [
                root_view(D3D12_ROOT_PARAMETER_TYPE_CBV, 0),
                root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
                root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
            ];
            let root = host
                .root_signature_with_extra(&[(&ps, D3D12_SHADER_VISIBILITY_PIXEL)], &extra)
                .unwrap();
            let pso = host.pipeline_with(&root, &vs, &ps.dxil).expect("mesh pipeline");
            host.draw(
                &root,
                &pso,
                &Draw {
                    roots: vec![
                        (0, Root::Constants(vec![0; ps.user_data_dwords().max(1) as usize])),
                        // (`b0.y`: where the pool is in the scratch, in bytes)
                        (1, Root::View { srv: false, data: vec![64, 4 * POOL as u32, 0, 0] }),
                        (2, Root::GraphicsUav(scratch)),
                        (3, Root::GraphicsUav(vec![0; 4])),
                    ],
                    textures: &[],
                    samplers: &[],
                    vertices: &[],
                    stride: 0,
                    size: (SIZE, SIZE),
                    mesh_groups: 0,
                },
            )
        }
        Path::Geometry => {
            let vs = plain_vs(split);
            let gs = corner::corner_gs(&vs.dxil, &ps.dxil).unwrap();
            let root = host.root_signature(&vs, &ps).unwrap();
            let pso = host.pipeline_with_gs(&root, &vs.dxil, Some(&gs), &ps.dxil).expect("geometry pipeline");
            let mut vertices = Vec::new();
            for v in 0..3 {
                vertices.extend(clip(v));
                vertices.extend([ATTR[v], 0.0, z(v), 0.0]);
            }
            host.draw(
                &root,
                &pso,
                &Draw {
                    roots: vec![
                        (0, Root::Constants(vec![0; vs.user_data_dwords().max(1) as usize])),
                        (1, Root::Constants(vec![0; ps.user_data_dwords().max(1) as usize])),
                    ],
                    textures: &[],
                    samplers: &[],
                    vertices: &vertices,
                    stride: 32,
                    size: (SIZE, SIZE),
                    mesh_groups: 0,
                },
            )
        }
    };
    Some(out.expect("draw"))
}

fn check(path: Path, kind: Kind, program: Program) {
    let _one = crate::emit::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(pixels) = render(path, kind, program) else { return };
    let at = |x: u32, y: u32| pixels[(y * SIZE + x) as usize];
    for (name, x, y) in [("corner 0", 0, 0), ("towards corner 1", 0, SIZE - 1), ("towards corner 2", SIZE - 1, 0), ("middle", SIZE / 2, SIZE / 2)] {
        eprintln!("{path:?} {kind:?} {program:?} {name} ({x}, {y}): {:?}, want weights {:?}", at(x, y), weights(x, y, kind));
    }
    let mut worst = 0f32;
    let mut lowest = f32::MAX;
    let mut highest = f32::MIN;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let w = weights(x, y, kind);
            let want = match program {
                Program::Interpolate => [(); 4].map(|_| w[0] * ATTR[0] + w[1] * ATTR[1] + w[2] * ATTR[2]),
                Program::Weights => [w[1], w[2], w[1], w[2]],
                Program::Packed => [(); 4].map(|_| 101.0 * (w[0] * ATTR[0] + w[1] * ATTR[1] + w[2] * ATTR[2])),
            };
            for c in 0..4 {
                worst = worst.max((at(x, y)[c] - want[c]).abs());
            }
            lowest = lowest.min(at(x, y)[0]);
            highest = highest.max(at(x, y)[0]);
        }
    }
    eprintln!("{path:?} {kind:?} {program:?}: worst error {worst}, values {lowest}..{highest}");
    assert!(highest - lowest > 0.1, "{path:?} {kind:?} {program:?}: constant over the triangle ({lowest}..{highest})");
    assert!(worst < 2e-3, "{path:?} {kind:?} {program:?}: worst error {worst}");
}

#[test]
fn the_emulated_mesh_interpolates_a_computed_attribute() {
    for kind in ALL_KINDS {
        check(Path::Mesh, kind, Program::Interpolate);
    }
}

#[test]
fn the_geometry_stage_interpolates_a_computed_attribute() {
    for kind in ALL_KINDS {
        check(Path::Geometry, kind, Program::Interpolate);
    }
}

#[test]
fn the_emulated_mesh_delivers_the_weights() {
    for kind in ALL_KINDS {
        check(Path::Mesh, kind, Program::Weights);
    }
}

#[test]
fn the_geometry_stage_delivers_the_weights() {
    for kind in ALL_KINDS {
        check(Path::Geometry, kind, Program::Weights);
    }
}

#[test]
fn the_emulated_mesh_copies_two_columns_of_one_register() {
    for kind in [Kind::Perspective, Kind::Linear] {
        check(Path::Mesh, kind, Program::Packed);
    }
}

#[test]
fn the_geometry_stage_copies_two_columns_of_one_register() {
    for kind in [Kind::Perspective, Kind::Linear] {
        check(Path::Geometry, kind, Program::Packed);
    }
}
