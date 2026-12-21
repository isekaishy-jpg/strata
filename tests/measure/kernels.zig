// The twin of `kernels.str` and `kernels.rs`, for `tools/measure.py`: the same work in Zig, built
// with `-O ReleaseFast`. Not part of the Cargo project.
const std = @import("std");

extern "kernel32" fn QueryPerformanceCounter(count: *i64) callconv(.winapi) i32;
extern "kernel32" fn QueryPerformanceFrequency(freq: *i64) callconv(.winapi) i32;

const P = struct { x: f32, y: f32, z: f32, vx: f32, vy: f32, vz: f32 };
const V3 = struct { x: f32, y: f32, z: f32 };

fn nowNs() i64 {
    var c: i64 = 0;
    var f: i64 = 0;
    _ = QueryPerformanceCounter(&c);
    _ = QueryPerformanceFrequency(&f);
    return @divTrunc(c, f) * 1_000_000_000 + @divTrunc(@mod(c, f) * 1_000_000_000, f);
}
fn row(name: []const u8, t: i64, unit: f64, result: f64) void {
    const took: f64 = @floatFromInt(nowNs() - t);
    std.debug.print("{s}|{d:.4}|{d:.6}\n", .{ name, took / unit, result });
}
// What `black_box` does: the compiler may not assume what the value, or the memory it points at, holds.
fn keep(v: anytype) void {
    std.mem.doNotOptimizeAway(v);
}
fn f64of(v: anytype) f64 {
    return @floatFromInt(v);
}

noinline fn fib(n: i64) i64 {
    return if (n < 2) n else fib(n - 1) + fib(n - 2);
}
noinline fn sumI64(a: []const i64) i64 {
    var t: i64 = 0;
    for (a) |v| t +%= v;
    return t;
}
noinline fn dot(a: []const f64, b: []const f64) f64 {
    var t: f64 = 0.0;
    for (a, b) |x, y| t += x * y;
    return t;
}
noinline fn sieve(flags: []u8) i64 {
    const n = flags.len;
    @memset(flags, 1);
    var count: i64 = 0;
    var i: usize = 2;
    while (i < n) : (i += 1) {
        if (flags[i] != 0) {
            count += 1;
            var j = i * i;
            while (j < n) : (j += i) flags[j] = 0;
        }
    }
    return count;
}
noinline fn matmul(a: []const f64, b: []const f64, c: []f64, n: usize) void {
    for (0..n) |i| for (0..n) |j| {
        var t: f64 = 0.0;
        for (0..n) |k| t += a[i * n + k] * b[k * n + j];
        c[i * n + j] = t;
    };
}
noinline fn countByte(p: []const u8, want: u8) i64 {
    var c: i64 = 0;
    for (p) |b| {
        if (b == want) c += 1;
    }
    return c;
}
noinline fn step(ps: []P, dt: f32) void {
    for (ps) |*p| {
        p.x += p.vx * dt;
        p.y += p.vy * dt;
        p.z += p.vz * dt;
    }
}
noinline fn collatz(limit: i64) i64 {
    var total: i64 = 0;
    var s: i64 = 1;
    while (s < limit) : (s += 1) {
        var x = s;
        while (x != 1) {
            if (x & 1 == 0) x >>= 1 else x = x * 3 + 1;
            total += 1;
        }
    }
    return total;
}
noinline fn bubble(a: []i64) void {
    const n = a.len;
    for (0..n) |i| for (0..n - 1 - i) |j| {
        if (a[j] > a[j + 1]) {
            const t = a[j];
            a[j] = a[j + 1];
            a[j + 1] = t;
        }
    };
}
noinline fn wantTwo(a: f64) f64 {
    var t = a * a;
    t = t + a;
    t = t * a;
    t = t + a;
    return t * a;
}
noinline fn wantThree(a: f64) f64 {
    const t1 = a * a;
    const t2 = a + a;
    const t3 = t1 * t2;
    const t4 = t1 + t2;
    return t3 * t4;
}
noinline fn sameRecords(a: []const V3) i64 {
    var c: i64 = 0;
    for (0..a.len - 1) |i| {
        if (std.meta.eql(a[i], a[i + 1])) c += 1;
    }
    return c;
}
noinline fn sameFields(a: []const V3) i64 {
    var c: i64 = 0;
    for (0..a.len - 1) |i| {
        if (a[i].x == a[i + 1].x and a[i].y == a[i + 1].y and a[i].z == a[i + 1].z) c += 1;
    }
    return c;
}
noinline fn find(a: []const i64, n: usize, key: i64) i64 {
    var lo: usize = 0;
    var len = n;
    while (len > 1) {
        const half = len >> 1;
        if (a[lo + half] <= key) lo += half;
        len -= half;
    }
    return @intCast(lo);
}
fn next(x: *u64) void {
    x.* ^= x.* << 13;
    x.* ^= x.* >> 7;
    x.* ^= x.* << 17;
}
// A word at a time (TEXT.md): eight bytes read as one number, at any address.
inline fn word(p: []const u8, i: usize) u64 {
    return std.mem.readInt(u64, p[i..][0..8], .little);
}
noinline fn findWord(p: []const u8, want: u8) i64 {
    const n = p.len;
    const pat = @as(u64, want) *% 0x0101010101010101;
    var i: usize = 0;
    while (i + 8 <= n) : (i += 8) {
        const x = word(p, i) ^ pat;
        const z = (x -% 0x0101010101010101) & ~x & 0x8080808080808080;
        if (z != 0) return @intCast(i + @ctz(z) / 8);
    }
    while (i < n) : (i += 1) {
        if (p[i] == want) return @intCast(i);
    }
    return -1;
}
noinline fn countWord(p: []const u8, want: u8) i64 {
    const n = p.len;
    const pat = @as(u64, want) *% 0x0101010101010101;
    var c: i64 = 0;
    var i: usize = 0;
    while (i + 8 <= n) : (i += 8) {
        const y = word(p, i) ^ pat;
        const t = ((y & 0x7F7F7F7F7F7F7F7F) +% 0x7F7F7F7F7F7F7F7F) | y;
        c += @popCount(~t & 0x8080808080808080);
    }
    while (i < n) : (i += 1) {
        if (p[i] == want) c += 1;
    }
    return c;
}
noinline fn sameWord(a: []const u8, b: []const u8) bool {
    const n = a.len;
    var i: usize = 0;
    while (i + 8 <= n) : (i += 8) {
        if (word(a, i) != word(b, i)) return false;
    }
    return word(a, n - 8) == word(b, n - 8);
}
noinline fn hashWord(p: []const u8) u64 {
    var h: u64 = 0x9E3779B97F4A7C15;
    var i: usize = 0;
    while (i + 8 <= p.len) : (i += 8) h = std.math.rotl(u64, h ^ word(p, i), 23) *% 0x517CC1B727220A95;
    return h;
}

pub fn main() !void {
    const gpa = std.heap.page_allocator;
    const MS = 1e6;
    const n: usize = 1_000_000;
    const a = try gpa.alloc(i64, n);
    const fa = try gpa.alloc(f64, n);
    const fb = try gpa.alloc(f64, n);
    for (0..n) |i| {
        a[i] = @as(i64, @intCast(i)) * 7 + 3;
        fa[i] = f64of(i) * 0.5;
        fb[i] = 1.0 / f64of(i + 1);
    }
    var t = nowNs();
    var s: i64 = 0;
    for (0..500) |_| {
        keep(a);
        s +%= sumI64(a);
    }
    row("sum_i64", t, MS, f64of(s));
    t = nowNs();
    var d: f64 = 0.0;
    for (0..300) |_| {
        keep(fa);
        keep(fb);
        d += dot(fa, fb);
    }
    row("dot_f64", t, MS, d);
    var fib_n: i64 = 38;
    keep(&fib_n);
    t = nowNs();
    const f = fib(fib_n);
    row("fib", t, MS, f64of(f));
    const flags = try gpa.alloc(u8, 10_000_000);
    t = nowNs();
    var primes: i64 = 0;
    for (0..5) |_| {
        keep(flags);
        primes = sieve(flags);
    }
    row("sieve", t, MS, f64of(primes));
    const m: usize = 256;
    const ma = try gpa.alloc(f64, m * m);
    const mb = try gpa.alloc(f64, m * m);
    const mc = try gpa.alloc(f64, m * m);
    for (0..m * m) |i| {
        ma[i] = f64of(i % 17);
        mb[i] = f64of(i % 13);
    }
    t = nowNs();
    for (0..5) |_| {
        keep(ma);
        keep(mb);
        matmul(ma, mb, mc, m);
    }
    row("matmul", t, MS, mc[m * m - 1]);
    const buf = try gpa.alloc(u8, 16_000_000);
    for (buf, 0..) |*b, i| b.* = @truncate((i * 31) & 0xFF);
    t = nowNs();
    var cnt: i64 = 0;
    for (0..20) |_| {
        keep(buf);
        cnt += countByte(buf, 77);
    }
    row("count", t, MS, f64of(cnt));
    var x: u64 = 88172645463325252;
    for (buf) |*b| {
        next(&x);
        b.* = @truncate((x & 1) * 77);
    }
    t = nowNs();
    cnt = 0;
    for (0..20) |_| {
        keep(buf);
        cnt += countByte(buf, 77);
    }
    row("count_random", t, MS, f64of(cnt));
    const ps = try gpa.alloc(P, 100_000);
    @memset(ps, P{ .x = 0.0, .y = 1.0, .z = 2.0, .vx = 0.5, .vy = 0.25, .vz = 0.125 });
    t = nowNs();
    for (0..500) |_| {
        keep(ps);
        step(ps, 0.016);
    }
    row("particles", t, MS, ps[99_999].x);
    var limit: i64 = 2_000_000;
    keep(&limit);
    t = nowNs();
    const c = collatz(limit);
    row("collatz", t, MS, f64of(c));
    const bs = try gpa.alloc(i64, 6000);
    t = nowNs();
    var chk: i64 = 0;
    for (0..3) |_| {
        for (bs, 0..) |*b, i| b.* = @rem(@as(i64, @intCast(i)) * 7919, 6007);
        keep(bs);
        bubble(bs);
        chk += bs[3000];
    }
    row("bubble", t, MS, f64of(chk));

    const turns: usize = 100_000_000;
    const xs = try gpa.alloc(f64, 4096);
    for (xs, 0..) |*v, i| v.* = f64of(i & 255) * 0.001;
    var two: *const fn (f64) f64 = &wantTwo;
    var three: *const fn (f64) f64 = &wantThree;
    keep(&two);
    keep(&three);
    t = nowNs();
    var g: f64 = 0.0;
    for (0..turns) |i| g += two(xs[i & 4095]);
    row("call_two_floats", t, f64of(turns), g);
    t = nowNs();
    g = 0.0;
    for (0..turns) |i| g += three(xs[i & 4095]);
    row("call_three_floats", t, f64of(turns), g);
    const vs = try gpa.alloc(V3, 4097);
    for (vs, 0..) |*v, i| v.* = V3{ .x = 1.0, .y = 2.0, .z = f64ToF32(f64of((i / 3) & 1)) };
    t = nowNs();
    var eq: i64 = 0;
    for (0..4000) |_| {
        keep(vs);
        eq += sameRecords(vs);
    }
    row("record_equal", t, 4000.0 * 4096.0, f64of(eq));
    t = nowNs();
    eq = 0;
    for (0..4000) |_| {
        keep(vs);
        eq += sameFields(vs);
    }
    row("fields_equal", t, 4000.0 * 4096.0, f64of(eq));
    t = nowNs();
    var at: i64 = 0;
    for (0..4_000_000) |_| {
        next(&x);
        at += find(a, 1024, @intCast(x % 7168));
    }
    row("find_1024", t, 4e6, f64of(at));
    t = nowNs();
    cnt = 0;
    for (0..20) |_| {
        keep(buf);
        cnt += countWord(buf, 77);
    }
    row("count_word", t, MS, f64of(cnt));
    t = nowNs();
    var hs: u64 = 0;
    for (0..20) |_| {
        keep(buf);
        hs +%= hashWord(buf);
    }
    row("hash_word", t, MS, f64of(hs >> 11));
    const ta = try gpa.alloc(u8, 4104);
    const tb = try gpa.alloc(u8, 4104);
    @memset(ta, 97);
    @memset(tb, 97);
    ta[4096] = 59;
    tb[4096] = 59;
    t = nowNs();
    at = 0;
    for (0..100_000) |_| {
        keep(ta);
        at += findWord(ta[1..4097], 59);
    }
    row("find_word", t, MS, f64of(at));
    t = nowNs();
    var alike: i64 = 0;
    for (0..300_000) |_| {
        keep(ta);
        keep(tb);
        if (sameWord(ta[1..4094], tb[1..4094])) alike += 1;
    }
    row("same_word", t, MS, f64of(alike));
}

fn f64ToF32(v: f64) f32 {
    return @floatCast(v);
}
