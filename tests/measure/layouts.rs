// The twin of `layouts.str`, for `tools/measure.py`: each layout worked with the processor's wide
// instructions written by hand (x86-64-v3), the loops not regrouped by the compiler. The fused
// multiply-add is not used, operators never being fused in Strata. Not part of the Cargo project.
use std::arch::x86_64::*;
use std::hint::black_box;
use std::time::Instant;

#[repr(C)] #[derive(Clone, Copy)] struct P3 { p: [f32; 3], v: [f32; 3] }
#[repr(C)] #[derive(Clone, Copy)] struct P4 { p: [f32; 4], v: [f32; 4] }
#[repr(C)] #[derive(Clone, Copy)] struct Block { px: [f32; 8], py: [f32; 8], pz: [f32; 8], vx: [f32; 8], vy: [f32; 8], vz: [f32; 8] }
#[repr(C)] #[derive(Clone, Copy)] struct Sphere { c: [f32; 3], r: f32 }
#[repr(C)] #[derive(Clone, Copy)] struct Plane { n: [f32; 3], d: f32 }
#[repr(C)] #[derive(Clone, Copy)] struct Spheres { x: [f32; 8], y: [f32; 8], z: [f32; 8], r: [f32; 8] }

// 12 bytes in a 128-bit register: loaded 16 bytes at a time where the record has them, stored as
// 8 and 4, so that nothing beside `p` is written.
#[target_feature(enable = "avx2")]
unsafe fn step3(ps: &mut [P3], dt: f32) {
    let d = _mm_set1_ps(dt);
    for q in ps.iter_mut() {
        let base = q as *mut P3 as *mut f32;
        let p = _mm_loadu_ps(base);
        let v = _mm_castsi128_ps(_mm_srli_si128(_mm_castps_si128(_mm_loadu_ps(base.add(2))), 4));
        let r = _mm_add_ps(p, _mm_mul_ps(v, d));
        _mm_storel_pd(base as *mut f64, _mm_castps_pd(r));
        _mm_store_ss(base.add(2), _mm_movehl_ps(r, r));
    }
}
#[target_feature(enable = "avx2")]
unsafe fn step4(ps: &mut [P4], dt: f32) {
    let d = _mm_set1_ps(dt);
    for q in ps.iter_mut() {
        _mm_storeu_ps(q.p.as_mut_ptr(), _mm_add_ps(_mm_loadu_ps(q.p.as_ptr()), _mm_mul_ps(_mm_loadu_ps(q.v.as_ptr()), d)));
    }
}
#[target_feature(enable = "avx2")]
unsafe fn step_blocks(bs: &mut [Block], dt: f32) {
    let d = _mm256_set1_ps(dt);
    for b in bs.iter_mut() {
        _mm256_storeu_ps(b.px.as_mut_ptr(), _mm256_add_ps(_mm256_loadu_ps(b.px.as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(b.vx.as_ptr()), d)));
        _mm256_storeu_ps(b.py.as_mut_ptr(), _mm256_add_ps(_mm256_loadu_ps(b.py.as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(b.vy.as_ptr()), d)));
        _mm256_storeu_ps(b.pz.as_mut_ptr(), _mm256_add_ps(_mm256_loadu_ps(b.pz.as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(b.vz.as_ptr()), d)));
    }
}
#[target_feature(enable = "avx2")]
unsafe fn step_slice(p: &mut [f32], v: &[f32], dt: f32) {
    let d = _mm256_set1_ps(dt);
    let (n, pp, vp) = (p.len(), p.as_mut_ptr(), v.as_ptr());
    let mut i = 0;
    while i + 8 <= n { _mm256_storeu_ps(pp.add(i), _mm256_add_ps(_mm256_loadu_ps(pp.add(i)), _mm256_mul_ps(_mm256_loadu_ps(vp.add(i)), d))); i += 8; }
    while i < n { *pp.add(i) += *vp.add(i) * dt; i += 1; }
}
// One sphere as it is, the six planes filling a register with two that pass everything.
#[target_feature(enable = "avx2,popcnt")]
unsafe fn cull_one(ss: &[Sphere], ps: &[Plane; 6]) -> i64 {
    let (mut nx, mut ny, mut nz, mut d) = ([0.0f32; 8], [0.0f32; 8], [0.0f32; 8], [f32::INFINITY; 8]);
    for (i, p) in ps.iter().enumerate() { nx[i] = p.n[0]; ny[i] = p.n[1]; nz[i] = p.n[2]; d[i] = p.d; }
    let (nx, ny, nz, d) = (_mm256_loadu_ps(nx.as_ptr()), _mm256_loadu_ps(ny.as_ptr()), _mm256_loadu_ps(nz.as_ptr()), _mm256_loadu_ps(d.as_ptr()));
    let mut seen = 0;
    for s in ss {
        let t = _mm256_add_ps(_mm256_mul_ps(nx, _mm256_set1_ps(s.c[0])), _mm256_mul_ps(ny, _mm256_set1_ps(s.c[1])));
        let dist = _mm256_add_ps(_mm256_add_ps(t, _mm256_mul_ps(nz, _mm256_set1_ps(s.c[2]))), d);
        seen += (_mm256_movemask_ps(_mm256_cmp_ps::<_CMP_GE_OQ>(dist, _mm256_set1_ps(-s.r))) == 0xFF) as i64;
    }
    seen
}
#[target_feature(enable = "avx2,popcnt")]
unsafe fn cull_blocks(bs: &[Spheres], ps: &[Plane; 6]) -> i64 {
    let mut seen = 0;
    for b in bs {
        let (x, y, z) = (_mm256_loadu_ps(b.x.as_ptr()), _mm256_loadu_ps(b.y.as_ptr()), _mm256_loadu_ps(b.z.as_ptr()));
        let nr = _mm256_sub_ps(_mm256_setzero_ps(), _mm256_loadu_ps(b.r.as_ptr()));
        let mut m = 0xFF;
        for p in ps {
            let t = _mm256_add_ps(_mm256_mul_ps(x, _mm256_set1_ps(p.n[0])), _mm256_mul_ps(y, _mm256_set1_ps(p.n[1])));
            let dist = _mm256_add_ps(_mm256_add_ps(t, _mm256_mul_ps(z, _mm256_set1_ps(p.n[2]))), _mm256_set1_ps(p.d));
            m &= _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_GE_OQ>(dist, nr));
        }
        seen += (m as u32).count_ones() as i64;
    }
    seen
}
fn row(name: &str, size: &str, t: Instant, turns: usize, result: f64) { println!("{name}_{size}|{:.4}|{:.4}", t.elapsed().as_nanos() as f64 / turns as f64, result); }

unsafe fn particles(size: &str, n: usize, reps: usize) {
    let dt = 0.016f32;
    let mut a = vec![P3 { p: [0.0, 1.0, 2.0], v: [0.5, 0.25, 0.125] }; n];
    let mut c = vec![P4 { p: [0.0, 1.0, 2.0, 0.0], v: [0.5, 0.25, 0.125, 0.0] }; n];
    let mut b = vec![Block { px: [0.0; 8], py: [1.0; 8], pz: [2.0; 8], vx: [0.5; 8], vy: [0.25; 8], vz: [0.125; 8] }; n / 8];
    let t = Instant::now(); for _ in 0..reps { step3(black_box(&mut a), dt); } row("particle_3", size, t, n * reps, a[n - 1].p[2] as f64);
    let t = Instant::now(); for _ in 0..reps { step4(black_box(&mut c), dt); } row("particle_4", size, t, n * reps, c[n - 1].p[2] as f64);
    let t = Instant::now(); for _ in 0..reps { step_blocks(black_box(&mut b), dt); } row("particle_block8", size, t, n * reps, b[n / 8 - 1].pz[7] as f64);
    drop((a, b, c));
    let mut p = [vec![0.0f32; n], vec![1.0f32; n], vec![2.0f32; n]].concat();
    let v = [vec![0.5f32; n], vec![0.25f32; n], vec![0.125f32; n]].concat();
    let t = Instant::now();
    for _ in 0..reps { for k in 0..3 { step_slice(black_box(&mut p[k * n..(k + 1) * n]), &v[k * n..(k + 1) * n], dt); } }
    row("particle_slices", size, t, n * reps, p[3 * n - 1] as f64);
}
unsafe fn culling(size: &str, n: usize, reps: usize) {
    let k = 0.70710677f32;
    let ps = [Plane { n: [k, 0.0, -k], d: 0.0 }, Plane { n: [-k, 0.0, -k], d: 0.0 }, Plane { n: [0.0, k, -k], d: 0.0 }, Plane { n: [0.0, -k, -k], d: 0.0 },
              Plane { n: [0.0, 0.0, -1.0], d: -1.0 }, Plane { n: [0.0, 0.0, 1.0], d: 150.0 }];
    let mut s = 0x2545F4914F6CDD1Du64;
    let mut rnd = move || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; (s >> 40) as f32 / 16777216.0 };
    let ss: Vec<Sphere> = (0..n).map(|_| { let c = [rnd() * 200.0 - 100.0, rnd() * 200.0 - 100.0, rnd() * 200.0 - 100.0]; Sphere { c, r: rnd() * 4.0 + 1.0 } }).collect();
    let bs: Vec<Spheres> = ss.chunks(8).map(|c| { let mut b = Spheres { x: [0.0; 8], y: [0.0; 8], z: [0.0; 8], r: [0.0; 8] };
        for (i, q) in c.iter().enumerate() { b.x[i] = q.c[0]; b.y[i] = q.c[1]; b.z[i] = q.c[2]; b.r[i] = q.r; } b }).collect();
    let mut seen = 0;
    let t = Instant::now(); for _ in 0..reps { seen = cull_one(black_box(&ss), &ps); } row("cull_one", size, t, n * reps, seen as f64);
    let t = Instant::now(); for _ in 0..reps { seen = cull_blocks(black_box(&bs), &ps); } row("cull_block8", size, t, n * reps, seen as f64);
}
fn main() { unsafe {
    particles("in", 4096, 20000); particles("out", 4_000_000, 20);
    culling("in", 8192, 2000); culling("out", 4_000_000, 4);
} }
