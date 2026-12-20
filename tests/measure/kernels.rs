// The twin of `kernels.str`, for `tools/measure.py`: the same work, built by `rustc -C opt-level=3`.
// Not part of the Cargo project.
use std::hint::black_box;
use std::time::Instant;

#[derive(Clone, Copy)]
struct P { x: f32, y: f32, z: f32, vx: f32, vy: f32, vz: f32 }
#[inline(never)] fn fib(n: i64) -> i64 { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }
#[inline(never)] fn sum_i64(a: &[i64]) -> i64 { let mut t = 0i64; for &v in a { t = t.wrapping_add(v); } t }
#[inline(never)] fn dot(a: &[f64], b: &[f64]) -> f64 { let mut t = 0.0; for i in 0..a.len() { t += a[i] * b[i]; } t }
#[inline(never)] fn sieve(flags: &mut [u8]) -> i64 {
    let n = flags.len(); for f in flags.iter_mut() { *f = 1; }
    let mut count = 0; let mut i = 2;
    while i < n { if flags[i] != 0 { count += 1; let mut j = i * i; while j < n { flags[j] = 0; j += i; } } i += 1; }
    count
}
#[inline(never)] fn matmul(a: &[f64], b: &[f64], c: &mut [f64], n: usize) {
    for i in 0..n { for j in 0..n { let mut t = 0.0; for k in 0..n { t += a[i * n + k] * b[k * n + j]; } c[i * n + j] = t; } }
}
#[inline(never)] fn count_byte(p: &[u8], want: u8) -> i64 { let mut c = 0i64; for &b in p { if b == want { c += 1; } } c }
#[inline(never)] fn step(ps: &mut [P], dt: f32) { for p in ps.iter_mut() { p.x += p.vx * dt; p.y += p.vy * dt; p.z += p.vz * dt; } }
#[inline(never)] fn collatz(limit: i64) -> i64 {
    let mut total = 0i64;
    for s in 1..limit { let mut x = s; while x != 1 { if x & 1 == 0 { x >>= 1 } else { x = x * 3 + 1 } total += 1; } }
    total
}
#[inline(never)] fn bubble(a: &mut [i64]) {
    let n = a.len();
    for i in 0..n { for j in 0..(n - 1 - i) { if a[j] > a[j + 1] { a.swap(j, j + 1); } } }
}
#[derive(Clone, Copy, PartialEq)]
struct V3 { x: f32, y: f32, z: f32 }
#[inline(never)] fn want_two(a: f64) -> f64 { let mut t = a * a; t = t + a; t = t * a; t = t + a; t * a }
#[inline(never)] fn want_three(a: f64) -> f64 { let t1 = a * a; let t2 = a + a; let t3 = t1 * t2; let t4 = t1 + t2; t3 * t4 }
#[inline(never)] fn same_records(a: &[V3]) -> i64 { let mut c = 0; for i in 0..a.len() - 1 { if a[i] == a[i + 1] { c += 1; } } c }
#[inline(never)] fn same_fields(a: &[V3]) -> i64 { let mut c = 0; for i in 0..a.len() - 1 { if a[i].x == a[i + 1].x && a[i].y == a[i + 1].y && a[i].z == a[i + 1].z { c += 1; } } c }
#[inline(never)] fn find(a: &[i64], n: usize, key: i64) -> i64 {
    let (mut lo, mut len) = (0usize, n);
    while len > 1 { let half = len >> 1; if a[lo + half] <= key { lo += half; } len -= half; }
    lo as i64
}
fn next(x: &mut u64) { *x ^= *x << 13; *x ^= *x >> 7; *x ^= *x << 17; }
// A word at a time (TEXT.md): eight bytes read as one number, at any address.
#[inline(always)] unsafe fn word(p: *const u8) -> u64 { (p as *const u64).read_unaligned() }
#[inline(never)] fn find_word(p: &[u8], want: u8) -> i64 {
    let n = p.len(); let pat = (want as u64).wrapping_mul(0x0101010101010101); let mut i = 0;
    while i + 8 <= n {
        let x = unsafe { word(p.as_ptr().add(i)) } ^ pat;
        let z = x.wrapping_sub(0x0101010101010101) & !x & 0x8080808080808080;
        if z != 0 { return (i + (z.trailing_zeros() / 8) as usize) as i64; }
        i += 8;
    }
    while i < n { if p[i] == want { return i as i64; } i += 1; }
    -1
}
#[inline(never)] fn count_word(p: &[u8], want: u8) -> i64 {
    let n = p.len(); let pat = (want as u64).wrapping_mul(0x0101010101010101); let (mut c, mut i) = (0i64, 0);
    while i + 8 <= n {
        let y = unsafe { word(p.as_ptr().add(i)) } ^ pat;
        let t = ((y & 0x7F7F7F7F7F7F7F7F).wrapping_add(0x7F7F7F7F7F7F7F7F)) | y;
        c += (!t & 0x8080808080808080).count_ones() as i64;
        i += 8;
    }
    while i < n { if p[i] == want { c += 1; } i += 1; }
    c
}
#[inline(never)] fn same_word(a: &[u8], b: &[u8]) -> bool {
    let n = a.len(); let mut i = 0;
    while i + 8 <= n { if unsafe { word(a.as_ptr().add(i)) != word(b.as_ptr().add(i)) } { return false; } i += 8; }
    unsafe { word(a.as_ptr().add(n - 8)) == word(b.as_ptr().add(n - 8)) }
}
#[inline(never)] fn hash_word(p: &[u8]) -> u64 {
    let mut h = 0x9E3779B97F4A7C15u64; let mut i = 0;
    while i + 8 <= p.len() { h = (h ^ unsafe { word(p.as_ptr().add(i)) }).rotate_left(23).wrapping_mul(0x517CC1B727220A95); i += 8; }
    h
}

fn row(name: &str, t: Instant, unit: f64, result: f64) { println!("{name}|{:.4}|{:.6}", t.elapsed().as_nanos() as f64 / unit, result); }

fn main() {
    const MS: f64 = 1e6;
    let n = 1_000_000usize;
    let a: Vec<i64> = (0..n as i64).map(|i| i * 7 + 3).collect();
    let fa: Vec<f64> = (0..n).map(|i| i as f64 * 0.5).collect();
    let fb: Vec<f64> = (0..n).map(|i| 1.0 / (i + 1) as f64).collect();
    let t = Instant::now(); let mut s = 0i64; for _ in 0..500 { s = s.wrapping_add(sum_i64(black_box(&a))); } row("sum_i64", t, MS, s as f64);
    let t = Instant::now(); let mut d = 0.0; for _ in 0..300 { d += dot(black_box(&fa), black_box(&fb)); } row("dot_f64", t, MS, d);
    let t = Instant::now(); let f = fib(black_box(38)); row("fib", t, MS, f as f64);
    let mut flags = vec![0u8; 10_000_000];
    let t = Instant::now(); let mut primes = 0; for _ in 0..5 { primes = sieve(black_box(&mut flags)); } row("sieve", t, MS, primes as f64);
    let m = 256usize;
    let ma: Vec<f64> = (0..m * m).map(|i| (i % 17) as f64).collect();
    let mb: Vec<f64> = (0..m * m).map(|i| (i % 13) as f64).collect();
    let mut mc = vec![0.0f64; m * m];
    let t = Instant::now(); for _ in 0..5 { matmul(black_box(&ma), black_box(&mb), &mut mc, m); } row("matmul", t, MS, mc[m * m - 1]);
    let mut buf: Vec<u8> = (0..16_000_000usize).map(|i| ((i * 31) & 0xFF) as u8).collect();
    let t = Instant::now(); let mut cnt = 0; for _ in 0..20 { cnt += count_byte(black_box(&buf), 77); } row("count", t, MS, cnt as f64);
    let mut x = 88172645463325252u64;
    for b in buf.iter_mut() { next(&mut x); *b = ((x & 1) * 77) as u8; }
    let t = Instant::now(); let mut cnt = 0; for _ in 0..20 { cnt += count_byte(black_box(&buf), 77); } row("count_random", t, MS, cnt as f64);
    let mut ps = vec![P { x: 0.0, y: 1.0, z: 2.0, vx: 0.5, vy: 0.25, vz: 0.125 }; 100_000];
    let t = Instant::now(); for _ in 0..500 { step(black_box(&mut ps), 0.016); } row("particles", t, MS, ps[99_999].x as f64);
    let t = Instant::now(); let c = collatz(black_box(2_000_000)); row("collatz", t, MS, c as f64);
    let mut bs = vec![0i64; 6000];
    let t = Instant::now(); let mut chk = 0;
    for _ in 0..3 { for i in 0..6000 { bs[i] = (i as i64 * 7919) % 6007; } bubble(black_box(&mut bs)); chk += bs[3000]; }
    row("bubble", t, MS, chk as f64);

    let turns = 100_000_000usize;
    let xs: Vec<f64> = (0..4096).map(|i| (i & 255) as f64 * 0.001).collect();
    let two: fn(f64) -> f64 = black_box(want_two); let three: fn(f64) -> f64 = black_box(want_three);
    let t = Instant::now(); let mut g = 0.0; for i in 0..turns { g += two(xs[i & 4095]); } row("call_two_floats", t, turns as f64, g);
    let t = Instant::now(); let mut g = 0.0; for i in 0..turns { g += three(xs[i & 4095]); } row("call_three_floats", t, turns as f64, g);
    let vs: Vec<V3> = (0..4097).map(|i| V3 { x: 1.0, y: 2.0, z: ((i / 3) & 1) as f32 }).collect();
    let t = Instant::now(); let mut eq = 0; for _ in 0..4000 { eq += same_records(black_box(&vs)); } row("record_equal", t, 4000.0 * 4096.0, eq as f64);
    let t = Instant::now(); let mut eq = 0; for _ in 0..4000 { eq += same_fields(black_box(&vs)); } row("fields_equal", t, 4000.0 * 4096.0, eq as f64);
    let t = Instant::now(); let mut at = 0; for _ in 0..4_000_000 { next(&mut x); at += find(&a, 1024, (x % 7168) as i64); } row("find_1024", t, 4e6, at as f64);
    let t = Instant::now(); let mut cnt = 0; for _ in 0..20 { cnt += count_word(black_box(&buf), 77); } row("count_word", t, MS, cnt as f64);
    let t = Instant::now(); let mut hs = 0u64; for _ in 0..20 { hs = hs.wrapping_add(hash_word(black_box(&buf))); } row("hash_word", t, MS, (hs >> 11) as f64);
    let mut ta = vec![97u8; 4104]; let mut tb = vec![97u8; 4104]; ta[4096] = 59; tb[4096] = 59;
    let t = Instant::now(); let mut at = 0; for _ in 0..100_000 { at += find_word(black_box(&ta[1..4097]), 59); } row("find_word", t, MS, at as f64);
    let t = Instant::now(); let mut alike = 0; for _ in 0..300_000 { if same_word(black_box(&ta[1..4094]), black_box(&tb[1..4094])) { alike += 1; } } row("same_word", t, MS, alike as f64);
}
