// The twin of `layouts.str` for `tools/measure.py`: the same loops in Zig, built with
// `-O ReleaseFast`; the `_arr` and `_mask` rows with `@Vector`. Not part of the Cargo project.
const std = @import("std");

extern "kernel32" fn QueryPerformanceCounter(count: *i64) callconv(.winapi) i32;
extern "kernel32" fn QueryPerformanceFrequency(freq: *i64) callconv(.winapi) i32;

const P3 = struct { p: [3]f32, v: [3]f32 };
const P4 = struct { p: [4]f32, v: [4]f32 };
const Block = struct { px: [8]f32, py: [8]f32, pz: [8]f32, vx: [8]f32, vy: [8]f32, vz: [8]f32 };
const Sphere = struct { c: [3]f32, r: f32 };
const Plane = struct { n: [3]f32, d: f32 };
const Spheres = struct { x: [8]f32, y: [8]f32, z: [8]f32, r: [8]f32 };
const F8 = @Vector(8, f32);
const gpa = std.heap.page_allocator;

fn nowNs() i64 {
    var c: i64 = 0;
    var f: i64 = 0;
    _ = QueryPerformanceCounter(&c);
    _ = QueryPerformanceFrequency(&f);
    return @divTrunc(c, f) * 1_000_000_000 + @divTrunc(@mod(c, f) * 1_000_000_000, f);
}
fn row(name: []const u8, size: []const u8, t: i64, turns: f64, result: f64) void {
    const took: f64 = @floatFromInt(nowNs() - t);
    std.debug.print("{s}_{s}|{d:.4}|{d:.4}\n", .{ name, size, took / turns, result });
}
fn keep(v: anytype) void {
    std.mem.doNotOptimizeAway(v);
}

noinline fn step3(ps: []P3, dt: f32) void {
    for (ps) |*q| {
        q.p[0] += q.v[0] * dt;
        q.p[1] += q.v[1] * dt;
        q.p[2] += q.v[2] * dt;
    }
}
noinline fn step4(ps: []P4, dt: f32) void {
    for (ps) |*q| {
        q.p[0] += q.v[0] * dt;
        q.p[1] += q.v[1] * dt;
        q.p[2] += q.v[2] * dt;
        q.p[3] += q.v[3] * dt;
    }
}
noinline fn stepBlocks(bs: []Block, dt: f32) void {
    for (bs) |*b| for (0..8) |k| {
        b.px[k] += b.vx[k] * dt;
        b.py[k] += b.vy[k] * dt;
        b.pz[k] += b.vz[k] * dt;
    };
}
noinline fn stepSlice(p: []f32, v: []const f32, dt: f32) void {
    for (p, v) |*x, y| x.* += y * dt;
}
fn moved(comptime n: usize, p: [n]f32, v: [n]f32, dt: f32) [n]f32 {
    const V = @Vector(n, f32);
    return @as(V, p) + @as(V, v) * @as(V, @splat(dt));
}
noinline fn step3Arrays(ps: []P3, dt: f32) void {
    for (ps) |*q| q.p = moved(3, q.p, q.v, dt);
}
noinline fn step4Arrays(ps: []P4, dt: f32) void {
    for (ps) |*q| q.p = moved(4, q.p, q.v, dt);
}
noinline fn stepBlocksArrays(bs: []Block, dt: f32) void {
    for (bs) |*b| {
        b.px = moved(8, b.px, b.vx, dt);
        b.py = moved(8, b.py, b.vy, dt);
        b.pz = moved(8, b.pz, b.vz, dt);
    }
}
noinline fn cullLeaving(ss: []const Sphere, ps: *const [6]Plane) i64 {
    var seen: i64 = 0;
    for (ss) |*s| {
        const inside = for (ps) |*p| {
            if (p.n[0] * s.c[0] + p.n[1] * s.c[1] + p.n[2] * s.c[2] + p.d < -s.r) break false;
        } else true;
        if (inside) seen += 1;
    }
    return seen;
}
noinline fn cullBlocks(bs: []const Spheres, ps: *const [6]Plane) i64 {
    var seen: i64 = 0;
    for (bs) |*b| {
        var least: [8]f32 = @splat(std.math.inf(f32));
        for (ps) |*p| for (0..8) |j| {
            const d = b.x[j] * p.n[0] + b.y[j] * p.n[1] + b.z[j] * p.n[2] + p.d + b.r[j];
            if (d < least[j]) least[j] = d;
        };
        for (least) |l| {
            if (l >= 0.0) seen += 1;
        }
    }
    return seen;
}
inline fn reach(b: *const Spheres, p: *const Plane) F8 {
    const all = struct {
        fn f(v: f32) F8 {
            return @splat(v);
        }
    }.f;
    return @as(F8, b.x) * all(p.n[0]) + @as(F8, b.y) * all(p.n[1]) + @as(F8, b.z) * all(p.n[2]) + all(p.d) + @as(F8, b.r);
}
noinline fn cullBlocksArrays(bs: []const Spheres, ps: *const [6]Plane) i64 {
    var seen: i64 = 0;
    for (bs) |*b| {
        var least: F8 = @splat(std.math.inf(f32));
        for (ps) |*p| least = @min(least, reach(b, p));
        const each: [8]f32 = least;
        for (each) |l| {
            if (l >= 0.0) seen += 1;
        }
    }
    return seen;
}
noinline fn cullBlocksMask(bs: []const Spheres, ps: *const [6]Plane) i64 {
    var seen: i64 = 0;
    for (bs) |*b| {
        var inside: u8 = 0xFF;
        for (ps) |*p| inside &= @bitCast(reach(b, p) >= @as(F8, @splat(0.0)));
        seen += @popCount(inside);
    }
    return seen;
}

fn particles(size: []const u8, n: usize, reps: usize) !void {
    var dt: f32 = 0.016;
    _ = &dt;
    const turns: f64 = @floatFromInt(n * reps);
    const a = try gpa.alloc(P3, n);
    const c = try gpa.alloc(P4, n);
    const b = try gpa.alloc(Block, n / 8);
    @memset(a, .{ .p = .{ 0, 1, 2 }, .v = .{ 0.5, 0.25, 0.125 } });
    @memset(c, .{ .p = .{ 0, 1, 2, 0 }, .v = .{ 0.5, 0.25, 0.125, 0 } });
    @memset(b, .{ .px = @splat(0), .py = @splat(1), .pz = @splat(2), .vx = @splat(0.5), .vy = @splat(0.25), .vz = @splat(0.125) });
    var t = nowNs();
    for (0..reps) |_| {
        keep(a);
        step3(a, dt);
    }
    row("particle_3", size, t, turns, a[n - 1].p[2]);
    t = nowNs();
    for (0..reps) |_| {
        keep(c);
        step4(c, dt);
    }
    row("particle_4", size, t, turns, c[n - 1].p[2]);
    t = nowNs();
    for (0..reps) |_| {
        keep(b);
        stepBlocks(b, dt);
    }
    row("particle_block8", size, t, turns, b[n / 8 - 1].pz[7]);
    t = nowNs();
    for (0..reps) |_| {
        keep(a);
        step3Arrays(a, dt);
    }
    row("particle_3_arr", size, t, turns, a[n - 1].p[2]);
    t = nowNs();
    for (0..reps) |_| {
        keep(c);
        step4Arrays(c, dt);
    }
    row("particle_4_arr", size, t, turns, c[n - 1].p[2]);
    t = nowNs();
    for (0..reps) |_| {
        keep(b);
        stepBlocksArrays(b, dt);
    }
    row("particle_block8_arr", size, t, turns, b[n / 8 - 1].pz[7]);
    gpa.free(a);
    gpa.free(c);
    gpa.free(b);
    const p = try gpa.alloc(f32, n * 3);
    const v = try gpa.alloc(f32, n * 3);
    @memset(p[0..n], 0);
    @memset(p[n .. 2 * n], 1);
    @memset(p[2 * n ..], 2);
    @memset(v[0..n], 0.5);
    @memset(v[n .. 2 * n], 0.25);
    @memset(v[2 * n ..], 0.125);
    t = nowNs();
    for (0..reps) |_| for (0..3) |k| {
        keep(p);
        stepSlice(p[k * n .. (k + 1) * n], v[k * n .. (k + 1) * n], dt);
    };
    row("particle_slices", size, t, turns, p[3 * n - 1]);
    gpa.free(p);
    gpa.free(v);
}

var seed: u64 = 0;
fn rnd() f32 {
    seed ^= seed << 13;
    seed ^= seed >> 7;
    seed ^= seed << 17;
    return @as(f32, @floatFromInt(seed >> 40)) / 16777216.0;
}

fn culling(size: []const u8, n: usize, reps: usize) !void {
    const k: f32 = 0.70710677;
    const turns: f64 = @floatFromInt(n * reps);
    var ps = [6]Plane{
        .{ .n = .{ k, 0, -k }, .d = 0 },  .{ .n = .{ -k, 0, -k }, .d = 0 },
        .{ .n = .{ 0, k, -k }, .d = 0 },  .{ .n = .{ 0, -k, -k }, .d = 0 },
        .{ .n = .{ 0, 0, -1 }, .d = -1 }, .{ .n = .{ 0, 0, 1 }, .d = 150 },
    };
    keep(&ps);
    seed = 0x2545F4914F6CDD1D;
    const ss = try gpa.alloc(Sphere, n);
    const bs = try gpa.alloc(Spheres, n / 8);
    for (0..n) |i| {
        const x = rnd() * 200.0 - 100.0;
        const y = rnd() * 200.0 - 100.0;
        const z = rnd() * 200.0 - 100.0;
        const r = rnd() * 4.0 + 1.0;
        ss[i] = .{ .c = .{ x, y, z }, .r = r };
        const b = &bs[i / 8];
        b.x[i & 7] = x;
        b.y[i & 7] = y;
        b.z[i & 7] = z;
        b.r[i & 7] = r;
    }
    var seen: i64 = 0;
    var t = nowNs();
    for (0..reps) |_| {
        keep(ss);
        seen = cullLeaving(ss, &ps);
    }
    row("cull_one", size, t, turns, @floatFromInt(seen));
    inline for (.{ .{ "cull_block8", cullBlocks }, .{ "cull_block8_arr", cullBlocksArrays }, .{ "cull_block8_mask", cullBlocksMask } }) |way| {
        t = nowNs();
        for (0..reps) |_| {
            keep(bs);
            seen = way[1](bs, &ps);
        }
        row(way[0], size, t, turns, @floatFromInt(seen));
    }
    gpa.free(ss);
    gpa.free(bs);
}

pub fn main() !void {
    try particles("in", 4096, 20000);
    try particles("out", 4000000, 20);
    try culling("in", 8192, 2000);
    try culling("out", 4000000, 4);
}
