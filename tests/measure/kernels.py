"""The twin of `kernels.str` and `kernels.rs`, for `tools/measure.py`: the same work in plain CPython
loops, as a point of reference rather than a peer (CPython interprets; it does not compile).

Done whole, these rows would take CPython most of an hour, so each does a part of its work, a part
that takes the same time each turn, and its time is scaled to the whole: `fib(30)` for `fib(38)` by
the number of calls, one pass of five for `sieve`, 1% of the calls for `call_two_floats`. The result
printed is still the whole's, worked out from the part where it is a multiple of it and otherwise
by a quicker way, so that `measure.py` can check that it is the same work.
"""

import struct
import time

MASK = (1 << 64) - 1
MS = 1e6


def row(name, t0, unit, result, scale=1.0):
    print(f"{name}|{(time.perf_counter_ns() - t0) * scale / unit:.4f}|{float(result):.6f}", flush=True)


def signed(v):
    v &= MASK
    return v - (1 << 64) if v >> 63 else v


def f32(v):
    return struct.unpack("<f", struct.pack("<f", v))[0]


def fib(n):
    return n if n < 2 else fib(n - 1) + fib(n - 2)


def sum_i64(a):
    t = 0
    for v in a:
        t += v
    return t


def dot(a, b):
    t = 0.0
    for i in range(len(a)):
        t += a[i] * b[i]
    return t


def sieve(flags):
    n = len(flags)
    for i in range(n):
        flags[i] = 1
    count, i = 0, 2
    while i < n:
        if flags[i]:
            count += 1
            j = i * i
            while j < n:
                flags[j] = 0
                j += i
        i += 1
    return count


def matmul(a, b, c, n):
    for i in range(n):
        for j in range(n):
            t = 0.0
            for k in range(n):
                t += a[i * n + k] * b[k * n + j]
            c[i * n + j] = t


def count_byte(p, want):
    c = 0
    for b in p:
        if b == want:
            c += 1
    return c


def step(ps, dt):
    for p in ps:
        p[0] += p[3] * dt
        p[1] += p[4] * dt
        p[2] += p[5] * dt


def collatz(limit):
    total = 0
    for s in range(1, limit):
        x = s
        while x != 1:
            if x & 1 == 0:
                x >>= 1
            else:
                x = x * 3 + 1
            total += 1
    return total


def bubble(a):
    n = len(a)
    for i in range(n):
        for j in range(n - 1 - i):
            if a[j] > a[j + 1]:
                a[j], a[j + 1] = a[j + 1], a[j]


def want_two(a):
    t = a * a
    t = t + a
    t = t * a
    t = t + a
    return t * a


def want_three(a):
    t1 = a * a
    t2 = a + a
    t3 = t1 * t2
    t4 = t1 + t2
    return t3 * t4


def same_records(a):
    c = 0
    for i in range(len(a) - 1):
        if a[i] == a[i + 1]:
            c += 1
    return c


def same_fields(a):
    c = 0
    for i in range(len(a) - 1):
        p, q = a[i], a[i + 1]
        if p[0] == q[0] and p[1] == q[1] and p[2] == q[2]:
            c += 1
    return c


def find(a, n, key):
    lo, length = 0, n
    while length > 1:
        half = length >> 1
        if a[lo + half] <= key:
            lo += half
        length -= half
    return lo


def next_x(x):
    x ^= (x << 13) & MASK
    x ^= x >> 7
    x ^= (x << 17) & MASK
    return x


def word(p, i):
    return int.from_bytes(p[i:i + 8], "little")


def find_word(p, want):
    n = len(p)
    pat = want * 0x0101010101010101
    i = 0
    while i + 8 <= n:
        x = word(p, i) ^ pat
        z = ((x - 0x0101010101010101) & MASK) & ~x & 0x8080808080808080
        if z:
            return i + ((z & -z).bit_length() - 1) // 8
        i += 8
    while i < n:
        if p[i] == want:
            return i
        i += 1
    return -1


def count_word(p, want):
    n = len(p)
    pat = want * 0x0101010101010101
    c, i = 0, 0
    while i + 8 <= n:
        y = word(p, i) ^ pat
        t = (((y & 0x7F7F7F7F7F7F7F7F) + 0x7F7F7F7F7F7F7F7F) & MASK) | y
        c += (~t & 0x8080808080808080).bit_count()
        i += 8
    while i < n:
        if p[i] == want:
            c += 1
        i += 1
    return c


def same_word(a, b):
    n, i = len(a), 0
    while i + 8 <= n:
        if word(a, i) != word(b, i):
            return False
        i += 8
    return word(a, n - 8) == word(b, n - 8)


def hash_word(p):
    h, i = 0x9E3779B97F4A7C15, 0
    while i + 8 <= len(p):
        h ^= word(p, i)
        h = (((h << 23) | (h >> 41)) & MASK) * 0x517CC1B727220A95 & MASK
        i += 8
    return h


def main():
    n = 1_000_000
    a = [i * 7 + 3 for i in range(n)]
    fa = [i * 0.5 for i in range(n)]
    fb = [1.0 / (i + 1) for i in range(n)]
    # One pass of 500, of 300.
    t = time.perf_counter_ns()
    s = sum_i64(a)
    row("sum_i64", t, MS, signed(s * 500), 500)
    t = time.perf_counter_ns()
    d = dot(fa, fb)
    row("dot_f64", t, MS, d * 300, 300)
    # fib(n) makes 2 fib(n + 1) - 1 calls: 126,491,971 for 38, 2,692,537 for 30.
    t = time.perf_counter_ns()
    fib(30)
    f, g = 0, 1
    for _ in range(38):
        f, g = g, f + g
    row("fib", t, MS, f, 126_491_971 / 2_692_537)
    flags = bytearray(10_000_000)
    t = time.perf_counter_ns()
    primes = sieve(flags)
    row("sieve", t, MS, primes, 5)
    m = 256
    ma = [float(i % 17) for i in range(m * m)]
    mb = [float(i % 13) for i in range(m * m)]
    mc = [0.0] * (m * m)
    t = time.perf_counter_ns()
    matmul(ma, mb, mc, m)
    row("matmul", t, MS, mc[m * m - 1], 5)
    buf = bytearray(bytes((i * 31) & 0xFF for i in range(256)) * 62_500)
    t = time.perf_counter_ns()
    cnt = count_byte(buf, 77)
    row("count", t, MS, cnt * 20, 20)
    x = 88172645463325252
    for i in range(len(buf)):
        x = next_x(x)
        buf[i] = (x & 1) * 77
    buf = bytes(buf)
    t = time.perf_counter_ns()
    cnt = count_byte(buf, 77)
    row("count_random", t, MS, cnt * 20, 20)
    # Five steps of 500; the result is one particle's 500 steps in f32, as the others take them.
    ps = [[0.0, 1.0, 2.0, 0.5, 0.25, 0.125] for _ in range(100_000)]
    t = time.perf_counter_ns()
    for _ in range(5):
        step(ps, 0.016)
    px, dt = 0.0, f32(0.016)
    for _ in range(500):
        px = f32(px + f32(0.5 * dt))
    row("particles", t, MS, px, 100)
    # 200,000 starts of 2,000,000, scaled by steps taken: the whole takes 277,182,070.
    t = time.perf_counter_ns()
    part = collatz(200_000)
    row("collatz", t, MS, 277_182_070, 277_182_070 / part)
    bs = [(i * 7919) % 6007 for i in range(6000)]
    t = time.perf_counter_ns()
    bubble(bs)
    row("bubble", t, MS, bs[3000] * 3, 3)

    # 1,000,000 calls of 100,000,000; the whole's sum from the sums over the 4,096 values.
    turns, part = 100_000_000, 1_000_000
    xs = [(i & 255) * 0.001 for i in range(4096)]
    for name, fn in (("call_two_floats", want_two), ("call_three_floats", want_three)):
        t = time.perf_counter_ns()
        g = 0.0
        for i in range(part):
            g += fn(xs[i & 4095])
        took = time.perf_counter_ns() - t
        whole = sum(fn(v) for v in xs) * (turns // 4096) + sum(fn(xs[i]) for i in range(turns % 4096))
        print(f"{name}|{took / part:.4f}|{whole:.6f}", flush=True)
    vs = [(1.0, 2.0, float((i // 3) & 1)) for i in range(4097)]
    for name, fn in (("record_equal", same_records), ("fields_equal", same_fields)):
        t = time.perf_counter_ns()
        eq = fn(vs)
        row(name, t, 4096.0, eq * 4000)
    # 100,000 searches of 4,000,000; the whole's sum by where each key falls (`a[i]` is 7i + 3).
    y = x
    t = time.perf_counter_ns()
    for _ in range(100_000):
        y = next_x(y)
        find(a, 1024, y % 7168)
    took = time.perf_counter_ns() - t
    at = 0
    for _ in range(4_000_000):
        x = next_x(x)
        at += min(1023, max(0, (x % 7168 - 3) // 7))
    print(f"find_1024|{took / 100_000:.4f}|{float(at):.6f}", flush=True)
    t = time.perf_counter_ns()
    cnt = count_word(buf, 77)
    row("count_word", t, MS, cnt * 20, 20)
    t = time.perf_counter_ns()
    h = hash_word(buf)
    row("hash_word", t, MS, (h * 20 & MASK) >> 11, 20)
    ta, tb = bytearray(b"a" * 4104), bytearray(b"a" * 4104)
    ta[4096] = tb[4096] = 59
    ta, tb = bytes(ta), bytes(tb)
    pa, pb, pw = ta[1:4094], tb[1:4094], ta[1:4097]
    t = time.perf_counter_ns()
    at = 0
    for _ in range(1000):
        at += find_word(pw, 59)
    row("find_word", t, MS, at * 100, 100)
    t = time.perf_counter_ns()
    alike = 0
    for _ in range(3000):
        if same_word(pa, pb):
            alike += 1
    row("same_word", t, MS, alike * 100, 100)


main()
