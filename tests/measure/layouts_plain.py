"""The twin of `layouts.str` for `tools/measure.py`: the same loops in Python, on lists. Its rows do a
part of the turns, scaled, and give the results the others give: what a single particle comes to
after all its turns, and how many of the first spheres are seen, checked against the same loop."""
import struct
import time

ONE = struct.Struct("f")


def f32(v):
    return ONE.unpack(ONE.pack(v))[0]


DT = f32(0.016)


def row(name, size, t, turns, result):
    print(f"{name}_{size}|{(time.perf_counter_ns() - t) / turns:.4f}|{result:.4f}", flush=True)


def settled(p, v, reps):
    """A place after `reps` turns in 32-bit floats, as the others keep it."""
    for _ in range(reps):
        p = f32(p + f32(v * DT))
    return p


def step(ps, vs, k):
    dt = DT
    for i in range(len(ps)):
        p, v = ps[i], vs[i]
        for a in range(k):
            p[a] += v[a] * dt


def step_slice(p, v):
    dt = DT
    for i in range(len(p)):
        p[i] += v[i] * dt


def particles(size, n, reps):
    z = settled(2.0, 0.125, reps)
    some = min(n, 100_000)
    turns = max(1, 200_000 // some)
    for name, k in (("particle_3", 3), ("particle_4", 4)):
        ps, vs = [[0.0, 1.0, 2.0, 0.0][:k] for _ in range(some)], [[0.5, 0.25, 0.125, 0.0][:k] for _ in range(some)]
        t = time.perf_counter_ns()
        for _ in range(turns):
            step(ps, vs, k)
        row(name, size, t, some * turns, z)
    # Lists of eight are what a block is here, three to each.
    ps, vs = [[x] * 8 for _ in range(some // 8) for x in (0.0, 1.0, 2.0)], [[x] * 8 for _ in range(some // 8) for x in (0.5, 0.25, 0.125)]
    t = time.perf_counter_ns()
    for _ in range(turns):
        step(ps, vs, 8)
    row("particle_block8", size, t, some // 8 * 8 * turns, z)
    p, v = [x for x in (0.0, 1.0, 2.0) for _ in range(some)], [x for x in (0.5, 0.25, 0.125) for _ in range(some)]
    t = time.perf_counter_ns()
    for _ in range(turns):
        step_slice(p, v)
    row("particle_slices", size, t, some * turns, z)


def cull(ss, ps):
    seen = 0
    for x, y, z, r in ss:
        for a, b, c, d in ps:
            if a * x + b * y + c * z + d < -r:
                break
        else:
            seen += 1
    return seen


def cull_blocks(bs, ps):
    seen = 0
    for x, y, z, r in bs:
        least = [float("inf")] * 8
        for a, b, c, d in ps:
            for j in range(8):
                e = x[j] * a + y[j] * b + z[j] * c + d + r[j]
                if e < least[j]:
                    least[j] = e
        for e in least:
            if e >= 0.0:
                seen += 1
    return seen


def main():
    particles("in", 4096, 20000)
    particles("out", 4_000_000, 20)
    k = f32(0.70710677)
    ps = [(k, 0.0, -k, 0.0), (-k, 0.0, -k, 0.0), (0.0, k, -k, 0.0), (0.0, -k, -k, 0.0), (0.0, 0.0, -1.0, -1.0), (0.0, 0.0, 1.0, 150.0)]
    seed, mask, ss = 0x2545F4914F6CDD1D, (1 << 64) - 1, []

    def rnd():
        nonlocal seed
        seed ^= seed << 13 & mask
        seed ^= seed >> 7
        seed ^= seed << 17 & mask
        return (seed >> 40) / 16777216.0

    for _ in range(8192):
        x, y, z = (f32(rnd() * 200.0 - 100.0) for _ in range(3))
        ss.append((x, y, z, f32(rnd() * 4.0 + 1.0)))
    bs = [tuple([s[a] for s in ss[i:i + 8]] for a in range(4)) for i in range(0, 8192, 8)]
    # Only the smaller of the two sizes: a list's numbers lie apart in memory either way.
    t = time.perf_counter_ns()
    for _ in range(10):
        seen = cull(ss, ps)
    row("cull_one", "in", t, 81920, seen)
    t = time.perf_counter_ns()
    for _ in range(3):
        seen = cull_blocks(bs, ps)
    row("cull_block8", "in", t, 8192 * 3, seen)


main()
