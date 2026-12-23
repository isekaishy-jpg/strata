// The twin of `layouts.str` for `tools/measure.py`: the same loops in Rust (`layouts.rs` has them in
// the processor's wide instructions). Stable Rust has no arithmetic on whole arrays, so the `_arr`
// and `_mask` rows are not here. Not part of the Cargo project.
use std::hint::black_box;
use std::time::Instant;

#[derive(Clone)]
struct P3 { p: [f32; 3], v: [f32; 3] }
#[derive(Clone)]
struct P4 { p: [f32; 4], v: [f32; 4] }
#[derive(Clone)]
struct Block { px: [f32; 8], py: [f32; 8], pz: [f32; 8], vx: [f32; 8], vy: [f32; 8], vz: [f32; 8] }
#[derive(Clone)]
struct Sphere { c: [f32; 3], r: f32 }
struct Plane { n: [f32; 3], d: f32 }
#[derive(Clone)]
struct Spheres { x: [f32; 8], y: [f32; 8], z: [f32; 8], r: [f32; 8] }

fn row(name: &str, size: &str, t: Instant, turns: f64, result: f64) {
    println!("{name}_{size}|{:.4}|{result:.4}", t.elapsed().as_nanos() as f64 / turns);
}

#[inline(never)]
fn step3(ps: &mut [P3], dt: f32) {
    for q in ps { q.p[0] += q.v[0] * dt; q.p[1] += q.v[1] * dt; q.p[2] += q.v[2] * dt; }
}
#[inline(never)]
fn step4(ps: &mut [P4], dt: f32) {
    for q in ps { q.p[0] += q.v[0] * dt; q.p[1] += q.v[1] * dt; q.p[2] += q.v[2] * dt; q.p[3] += q.v[3] * dt; }
}
#[inline(never)]
fn step_blocks(bs: &mut [Block], dt: f32) {
    for b in bs {
        for k in 0..8 { b.px[k] += b.vx[k] * dt; b.py[k] += b.vy[k] * dt; b.pz[k] += b.vz[k] * dt; }
    }
}
#[inline(never)]
fn step_slice(p: &mut [f32], v: &[f32], dt: f32) {
    for (p, v) in p.iter_mut().zip(v) { *p += v * dt; }
}
#[inline(never)]
fn cull_leaving(ss: &[Sphere], ps: &[Plane; 6]) -> i64 {
    let mut seen = 0;
    for s in ss {
        let mut inside = true;
        for p in ps {
            if p.n[0] * s.c[0] + p.n[1] * s.c[1] + p.n[2] * s.c[2] + p.d < -s.r { inside = false; break; }
        }
        if inside { seen += 1; }
    }
    seen
}
#[inline(never)]
fn cull_blocks(bs: &[Spheres], ps: &[Plane; 6]) -> i64 {
    let mut seen = 0;
    for b in bs {
        let mut least = [f32::INFINITY; 8];
        for p in ps {
            for j in 0..8 {
                let d = b.x[j] * p.n[0] + b.y[j] * p.n[1] + b.z[j] * p.n[2] + p.d + b.r[j];
                if d < least[j] { least[j] = d; }
            }
        }
        for l in least { if l >= 0.0 { seen += 1; } }
    }
    seen
}

fn particles(size: &str, n: usize, reps: usize) {
    let dt = 0.016f32;
    let turns = (n * reps) as f64;
    let mut a = vec![P3 { p: [0.0, 1.0, 2.0], v: [0.5, 0.25, 0.125] }; n];
    let mut c = vec![P4 { p: [0.0, 1.0, 2.0, 0.0], v: [0.5, 0.25, 0.125, 0.0] }; n];
    let mut b = vec![Block { px: [0.0; 8], py: [1.0; 8], pz: [2.0; 8], vx: [0.5; 8], vy: [0.25; 8], vz: [0.125; 8] }; n / 8];
    let t = Instant::now();
    for _ in 0..reps { step3(black_box(&mut a), dt); }
    row("particle_3", size, t, turns, a[n - 1].p[2] as f64);
    let t = Instant::now();
    for _ in 0..reps { step4(black_box(&mut c), dt); }
    row("particle_4", size, t, turns, c[n - 1].p[2] as f64);
    let t = Instant::now();
    for _ in 0..reps { step_blocks(black_box(&mut b), dt); }
    row("particle_block8", size, t, turns, b[n / 8 - 1].pz[7] as f64);
    drop((a, b, c));
    let fill = |x: f32, y: f32, z: f32| [vec![x; n], vec![y; n], vec![z; n]].concat();
    let (mut p, v) = (fill(0.0, 1.0, 2.0), fill(0.5, 0.25, 0.125));
    let t = Instant::now();
    for _ in 0..reps {
        for k in 0..3 { step_slice(&mut black_box(&mut p)[k * n..(k + 1) * n], &v[k * n..(k + 1) * n], dt); }
    }
    row("particle_slices", size, t, turns, p[3 * n - 1] as f64);
}

fn culling(size: &str, n: usize, reps: usize) {
    let k = 0.70710677f32;
    let turns = (n * reps) as f64;
    let plane = |n: [f32; 3], d: f32| Plane { n, d };
    let ps = black_box([plane([k, 0.0, -k], 0.0), plane([-k, 0.0, -k], 0.0), plane([0.0, k, -k], 0.0), plane([0.0, -k, -k], 0.0), plane([0.0, 0.0, -1.0], -1.0), plane([0.0, 0.0, 1.0], 150.0)]);
    let mut seed = 0x2545F4914F6CDD1Du64;
    let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 40) as f32 / 16777216.0 };
    let mut ss = Vec::with_capacity(n);
    let mut bs = vec![Spheres { x: [0.0; 8], y: [0.0; 8], z: [0.0; 8], r: [0.0; 8] }; n / 8];
    for i in 0..n {
        let (x, y, z, r) = (rnd() * 200.0 - 100.0, rnd() * 200.0 - 100.0, rnd() * 200.0 - 100.0, rnd() * 4.0 + 1.0);
        ss.push(Sphere { c: [x, y, z], r });
        let b = &mut bs[i / 8];
        (b.x[i & 7], b.y[i & 7], b.z[i & 7], b.r[i & 7]) = (x, y, z, r);
    }
    let mut seen = 0;
    let t = Instant::now();
    for _ in 0..reps { seen = cull_leaving(black_box(&ss), &ps); }
    row("cull_one", size, t, turns, seen as f64);
    let t = Instant::now();
    for _ in 0..reps { seen = cull_blocks(black_box(&bs), &ps); }
    row("cull_block8", size, t, turns, seen as f64);
}

fn main() {
    particles("in", 4096, 20000);
    particles("out", 4000000, 20);
    culling("in", 8192, 2000);
    culling("out", 4000000, 4);
}
