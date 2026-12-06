use std::time::{Duration, Instant};

use super::bitcode::Module;
use super::bitcode::eval::Val;
use super::lower::{Lowered, Parts, THREAD_MAX_WAVE, THREAD_MIN_WAVE, lower};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{io, ir, resource, structure};

const CASES: &[(&str, &[u32])] = &[
    (
        "readlane",
        &[
            0xBE830385, 0xD7600014, 0x02000700, 0x7E040214, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "readfirstlane",
        &[
            0xD7650001, 0x020100C1, 0x7E040500, 0x7E040202, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "swizzle",
        &[
            0xD8D400A0, 0x02000000, 0xBF8CC07F, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "swizzle_xor",
        &[
            0xD8D4041F, 0x02000000, 0xBF8CC07F, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "bpermute",
        &[
            0x4A060081, 0x34060682, 0xDACC0000, 0x02000003, 0xBF8CC07F, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "dpp_row",
        &[
            0x7E040280, 0x7E0402FA, 0xFF011100, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "dpp8",
        &[
            0x7E0402E9, 0x05397700, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "permlanex16",
        &[
            0xBE8403FF, 0x89ABCDEF, 0xBE8503FF, 0x01234567, 0xD7780002, 0x00140900, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "bcnt",
        &[
            0x7D8800A8, 0xBE820F6A, 0x7E040202, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "mbcnt",
        &[
            0x7D8800A8, 0xD7650002, 0x0201006A, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "ff1",
        &[
            0x7D8200A4, 0xBE82136A, 0x7E040202, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "writelane",
        &[
            0xBE8203FF, 0x00000063, 0x7E040300, 0xD7610002, 0x02010602, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
    (
        "sum",
        &[
            0xBE903DC1, 0x7E040280, 0xD5010002, 0x00420102, 0x7E0802E9, 0xDE54C102, 0x4A040504,
            0x7E0802E9, 0x93601202, 0x4A040504, 0x7E0802E9, 0x00092402, 0x4A040504, 0x7E0802FA,
            0xFF094002, 0x4A040504, 0xD7780004, 0x02010102, 0x4A040504, 0xD7600012, 0x02010102,
            0xBEFE0310, 0x7E040212, 0xE0700000, 0x80020200, 0xBF810000,
        ],
    ),
];

const LDS_ONLY: &[u32] = &[
    0x34020082, 0xD8340000, 0x00000001, 0xBF8CC07F, 0x3A060284, 0xD8D80000, 0x02000003, 0xBF8CC07F,
    0xE0700000, 0x80020200, 0xBF810000,
];

/// A program of `threads` threads (the thread index in v0), a raw UAV's descriptor loaded to
/// s[8:11] from a table (as `wave64_tests` does, with s0 the table), then `words`; `lds_blocks` of LDS.
fn program(words: &[u32], threads: u32, lds_blocks: u32) -> NativeProgram {
    let mut code = vec![
        0xBE81_0380, // s_mov_b32 s1, 0
        0x3D << 26 | 0x02 << 18 | 8 << 6,
        125 << 25, // s_load_dwordx4 s[8:11], s[0:1], 0
    ];
    code.extend_from_slice(words);
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 256,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 0,
            slot: 0,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: lds_blocks << 15 | 1 << 1,
            threads: [threads, 1, 1],
        }),
        code: code.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

fn lowered_on(host: (u32, u32), native: &NativeProgram) -> Lowered {
    THREAD_MIN_WAVE.set(Some(host.0));
    THREAD_MAX_WAVE.set(Some(host.1));
    let p = ir::build(&native.code, native.wave64, 256).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, native).unwrap();
    let l = lower(&Parts {
        native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![],
        outputs: vec![],
        prims: vec![],
        mesh_stride: 0,
    });
    THREAD_MIN_WAVE.set(None);
    THREAD_MAX_WAVE.set(None);
    l.unwrap()
}

fn timed_lowering(host: (u32, u32), native: &NativeProgram) -> (Lowered, Duration) {
    let t = Instant::now();
    let l = lowered_on(host, native);
    (l, t.elapsed())
}

fn reduce(code: u32, unsigned: bool, float: bool, xs: impl Iterator<Item = u32>) -> u32 {
    let xs: Vec<u32> = xs.collect();
    if float {
        let f = xs.iter().map(|&x| f32::from_bits(x));
        return match code {
            0 => f.sum::<f32>(),
            2 => f.fold(f32::INFINITY, f32::min),
            _ => f.fold(f32::NEG_INFINITY, f32::max),
        }
        .to_bits();
    }
    match (code, unsigned) {
        (0, _) => xs.iter().fold(0u32, |a, &x| a.wrapping_add(x)),
        (2, true) => xs.into_iter().min().unwrap_or(u32::MAX),
        (3, true) => xs.into_iter().max().unwrap_or(0),
        (2, false) => xs.iter().map(|&x| x as i32).min().unwrap_or(i32::MAX) as u32,
        _ => xs.iter().map(|&x| x as i32).max().unwrap_or(i32::MIN) as u32,
    }
}

fn run_wave(module: &Module, tids: &[u32]) -> Vec<Vec<u32>> {
    let n = tids.len();
    let mut seen: Vec<Vec<Vec<Val>>> = vec![vec![]; n];
    for _ in 0..64 {
        let mut next: Vec<Vec<Vec<Val>>> = vec![vec![]; n];
        let mut stores = vec![vec![]; n];
        for (pos, &tid) in tids.iter().enumerate() {
            let mut k = 0;
            let mut calls = vec![];
            module.run(&mut |name, args| {
                let arg = |l: usize| {
                    seen.get(l)
                        .and_then(|s| s.get(k))
                        .map_or(0, |a: &Vec<Val>| a[1].int())
                };
                let lanes = || (0..n).map(arg);
                let r = match name {
                    "dx.op.createHandleFromBinding"
                    | "dx.op.annotateHandle"
                    | "dx.op.createHandleFromHeap" => Val::Other,
                    "dx.op.cbufferLoadLegacy.i32" => {
                        Val::Fields([0x1000, 0, 0, 0].map(Val::Int).to_vec())
                    }
                    "dx.op.threadIdInGroup.i32" | "dx.op.threadId.i32" => {
                        Val::Int(if args[1].int() == 0 { tid } else { 0 })
                    }
                    "dx.op.groupId.i32" => Val::Int(0),
                    "dx.op.flattenedThreadIdInGroup.i32" => Val::Int(tid),
                    "dx.op.waveGetLaneIndex" => Val::Int(pos as u32),
                    "dx.op.waveReadLaneFirst.i32" => Val::Int(arg(0)),
                    "dx.op.waveReadLaneAt.i32" => Val::Int(arg(args[2].int() as usize)),
                    "dx.op.waveActiveBallot" => {
                        let bits = lanes()
                            .enumerate()
                            .fold(0u64, |m, (l, b)| m | u64::from(b != 0) << l);
                        Val::Fields(
                            [bits as u32, (bits >> 32) as u32, 0, 0]
                                .map(Val::Int)
                                .to_vec(),
                        )
                    }
                    "dx.op.waveActiveOp.i32" | "dx.op.waveActiveOp.f32" => Val::Int(reduce(
                        args[2].int(),
                        args[3].int() != 0,
                        name.ends_with("f32"),
                        lanes(),
                    )),
                    "dx.op.wavePrefixOp.i32" => Val::Int(reduce(0, true, false, lanes().take(pos))),
                    "dx.op.wavePrefixOp.f32" => Val::Int(reduce(0, false, true, lanes().take(pos))),
                    "dx.op.waveActiveBit.i32" => Val::Int(match args[2].int() {
                        0 => lanes().fold(u32::MAX, |a, x| a & x),
                        1 => lanes().fold(0, |a, x| a | x),
                        _ => lanes().fold(0, |a, x| a ^ x),
                    }),
                    "dx.op.unaryBits.i32" => {
                        let x = args[1].int();
                        Val::Int(match args[0].int() {
                            31 => x.count_ones(),
                            32 if x == 0 => u32::MAX,
                            32 => x.trailing_zeros(),
                            _ => panic!("unaryBits {}", args[0].int()),
                        })
                    }
                    "dx.op.rawBufferStore.i32" | "dx.op.bufferStore.i32" => {
                        stores[pos].push(args[4].int());
                        Val::Other
                    }
                    other => panic!("unexpected call {other}"),
                };
                calls.push(args.to_vec());
                k += 1;
                r
            });
            next[pos] = calls;
        }
        if next == seen {
            return stores;
        }
        seen = next;
    }
    panic!("the wave does not settle");
}

fn on_waves(l: &Lowered, threads: u32, wave: u32) -> Vec<Vec<u32>> {
    let tids: Vec<u32> = (0..threads).collect();
    tids.chunks(wave as usize)
        .flat_map(|w| run_wave(&l.module, w))
        .collect()
}

#[test]
fn each_cross_lane_operation_on_half_waves_matches_wave32() {
    let mut slowest = Duration::ZERO;
    for &(name, words) in CASES {
        let native = program(words, 64, 0);
        let (console, t0) = timed_lowering((32, 64), &native);
        let (halves, t1) = timed_lowering((64, 64), &native);
        slowest = slowest.max(t0).max(t1);
        assert_eq!(console.wave_size, Some(32), "{name}");
        assert_eq!(halves.wave_size, Some(64), "{name}");
        let want = on_waves(&console, 64, 32);
        let got = on_waves(&halves, 64, 64);
        assert!(want.iter().all(|s| s.len() == 1), "{name}: {want:?}");
        assert_eq!(got, want, "{name}");
    }
    assert!(
        slowest < Duration::from_millis(50),
        "slowest lowering {slowest:?}"
    );
}

#[test]
fn half_waves_give_the_console_values() {
    let at = |name: &str| {
        let words = CASES.iter().find(|c| c.0 == name).unwrap().1;
        on_waves(&lowered_on((64, 64), &program(words, 64, 0)), 64, 64)
            .into_iter()
            .map(|s| s[0])
            .collect::<Vec<u32>>()
    };
    let lanes = 0..64u32;
    assert_eq!(
        at("readlane"),
        lanes.clone().map(|l| (l & 32) + 5).collect::<Vec<_>>()
    );
    assert_eq!(
        at("readfirstlane"),
        lanes.clone().map(|l| l & 32).collect::<Vec<_>>()
    );
    assert_eq!(
        at("swizzle"),
        lanes.clone().map(|l| (l & 32) + 5).collect::<Vec<_>>()
    );
    assert_eq!(
        at("swizzle_xor"),
        lanes.clone().map(|l| l ^ 1).collect::<Vec<_>>()
    );
    assert_eq!(
        at("bpermute"),
        lanes
            .clone()
            .map(|l| l & 32 | (l + 1) & 31)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        at("dpp8"),
        lanes
            .clone()
            .map(|l| l & !7 | 7 - (l & 7))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        at("permlanex16"),
        lanes
            .clone()
            .map(|l| l & 32 | (l & 16 ^ 16) | (15 - (l & 15)))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        at("bcnt"),
        lanes
            .clone()
            .map(|l| if l < 32 { 32 } else { 8 })
            .collect::<Vec<_>>()
    );
    assert_eq!(
        at("mbcnt"),
        lanes
            .clone()
            .map(|l| (l & 31).min(if l < 32 { 32 } else { 8 }))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        at("ff1"),
        lanes
            .clone()
            .map(|l| if l < 32 { u32::MAX } else { 5 })
            .collect::<Vec<_>>()
    );
    assert_eq!(
        at("writelane"),
        lanes
            .clone()
            .map(|l| if l & 31 == 3 { 99 } else { l })
            .collect::<Vec<_>>()
    );
    assert_eq!(
        at("sum"),
        lanes
            .map(|l| if l < 32 { 496 } else { 1520 })
            .collect::<Vec<_>>()
    );
    let sum = lowered_on(
        (64, 64),
        &program(CASES.iter().find(|c| c.0 == "sum").unwrap().1, 64, 0),
    );
    assert!(sum.module.declares("dx.op.waveActiveOp.i32"));
}

#[test]
fn a_host_that_runs_wave32_translates_as_before() {
    for &(name, words) in CASES {
        let native = program(words, 64, 0);
        let before = lowered_on((0, 0), &native);
        let wide = lowered_on((32, 64), &native);
        let only32 = lowered_on((32, 32), &native);
        assert_eq!(before.dxil, wide.dxil, "{name}");
        assert_eq!(before.dxil, only32.dxil, "{name}");
    }
}

#[test]
fn a_group_of_one_wave32_sharing_lds_needs_no_wave_size_on_wave64() {
    for threads in [1, 8, 32] {
        let native = program(LDS_ONLY, threads, 1);
        let (wave64, t) = timed_lowering((64, 64), &native);
        assert!(t < Duration::from_millis(50), "{t:?}");
        assert_eq!(wave64.wave_size, None, "{threads}");
        assert!(!wave64.module.declares("dx.op.waveGetLaneIndex"));
        assert_eq!(
            lowered_on((32, 64), &native).wave_size,
            Some(32),
            "{threads}"
        );
        assert_eq!(lowered_on((0, 0), &native).wave_size, Some(32), "{threads}");
    }
}
