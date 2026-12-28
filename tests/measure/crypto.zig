// What `crypto.str` times, by Zig's library.
const std = @import("std");
const a = std.crypto.aead;
extern "kernel32" fn QueryPerformanceCounter(*i64) callconv(.winapi) i32;
extern "kernel32" fn QueryPerformanceFrequency(*i64) callconv(.winapi) i32;

var D: [1048576]u8 = @splat(7);
const lengths = [_]usize{ 16, 1024, 16384, 1048576 };

fn now() i64 {
    var t: i64 = 0;
    var f: i64 = 1;
    _ = QueryPerformanceCounter(&t);
    _ = QueryPerformanceFrequency(&f);
    return @intCast(@divTrunc(@as(i128, t) * 1_000_000_000, f));
}

fn timed(name: []const u8, n: usize, comptime f: fn (usize) void) void {
    const first = now();
    f(n);
    const turns: usize = @intCast(@divTrunc(40000, now() - first + 1) + 1);
    var best: i64 = 1 << 60;
    const until = now() + 100_000_000;
    var round: usize = 0;
    while (round < 5 or now() < until) : (round += 1) {
        const t = now();
        for (0..turns) |_| f(n);
        best = @min(best, now() - t);
    }
    std.debug.print("{s} {d} {d:.1}\n", .{ name, n, @as(f64, @floatFromInt(best)) / @as(f64, @floatFromInt(turns)) });
}

fn aead(comptime A: type) fn (usize) void {
    return struct {
        fn f(n: usize) void {
            var key: [A.key_length]u8 = @splat(3);
            const nonce: [A.nonce_length]u8 = @splat(5);
            var tag: [A.tag_length]u8 = undefined;
            std.mem.doNotOptimizeAway(&key);
            A.encrypt(D[0..n], &tag, D[0..n], "", nonce, key);
            std.mem.doNotOptimizeAway(&tag);
        }
    }.f;
}

const Aes = std.crypto.core.aes.Aes256;
fn ctr(n: usize) void {
    const c = Aes.initEnc(@as([32]u8, @splat(3)));
    std.crypto.core.modes.ctr(@TypeOf(c), c, D[0..n], D[0..n], @splat(5), .big);
}

const Ed = std.crypto.sign.Ed25519;
var pair: Ed.KeyPair = undefined;
var signed: Ed.Signature = undefined;
var secret: [32]u8 = @splat(3);
fn exchange(_: usize) void {
    secret = std.crypto.dh.X25519.recoverPublicKey(secret);
}
fn signKey(_: usize) void {
    pair = Ed.KeyPair.generateDeterministic(@splat(3)) catch unreachable;
}
fn sign(n: usize) void {
    signed = pair.sign(D[0..n], null) catch unreachable;
}
fn right(n: usize) void {
    signed.verify(D[0..n], pair.public_key) catch unreachable;
}
const P256 = std.crypto.sign.ecdsa.EcdsaP256Sha256;
const P384 = std.crypto.sign.ecdsa.EcdsaP384Sha384;
var p256: P256.KeyPair = undefined;
var p256_signed: P256.Signature = undefined;
var p384: P384.KeyPair = undefined;
var p384_signed: P384.Signature = undefined;
fn p256Sign(n: usize) void {
    p256_signed = p256.sign(D[0..n], null) catch unreachable;
}
fn p256Right(n: usize) void {
    p256_signed.verify(D[0..n], p256.public_key) catch unreachable;
}
fn p384Sign(n: usize) void {
    p384_signed = p384.sign(D[0..n], null) catch unreachable;
}
fn p384Right(n: usize) void {
    p384_signed.verify(D[0..n], p384.public_key) catch unreachable;
}
fn Kem(comptime M: type) type {
    return struct {
        var both: M.KeyPair = undefined;
        var wrapped: M.EncapsulatedSecret = undefined;
        var seed: [64]u8 = @splat(7);
        fn key(_: usize) void {
            both = M.KeyPair.generateDeterministic(seed) catch unreachable;
            std.mem.doNotOptimizeAway(&both);
        }
        fn wrap(_: usize) void {
            wrapped = both.public_key.encapsDeterministic(seed[0..32]);
            std.mem.doNotOptimizeAway(&wrapped);
        }
        fn open(_: usize) void {
            var shared = both.secret_key.decaps(&wrapped.ciphertext) catch unreachable;
            std.mem.doNotOptimizeAway(&shared);
        }
    };
}
const Dsa = std.crypto.sign.mldsa.MLDSA65;
var dsa: Dsa.KeyPair = undefined;
var dsa_signed: Dsa.Signature = undefined;
fn dsaKey(_: usize) void {
    dsa = Dsa.KeyPair.generateDeterministic(@splat(5)) catch unreachable;
    std.mem.doNotOptimizeAway(&dsa);
}
fn dsa256(n: usize) void {
    for (0..256) |i| {
        D[0] = @intCast(i);
        dsa_signed = dsa.sign(D[0..n], null) catch unreachable;
    }
}
fn dsaRight(n: usize) void {
    dsa_signed.verify(D[0..n], dsa.public_key) catch unreachable;
}
fn poly1305(n: usize) void {
    var out: [16]u8 = undefined;
    std.crypto.onetimeauth.Poly1305.create(&out, D[0..n], &secret);
    std.mem.doNotOptimizeAway(&out);
}
fn password(_: usize) void {
    std.crypto.pwhash.argon2.kdf(std.heap.page_allocator, &secret, "correct horse battery staple", D[0..16], .{ .t = 2, .m = 19456, .p = 1 }, .argon2id, std.Io.failing) catch unreachable;
}
var sum: [64]u8 = undefined;
fn blake2b(n: usize) void {
    std.crypto.hash.blake2.Blake2b512.hash(D[0..n], &sum, .{});
    std.mem.doNotOptimizeAway(&sum);
}
fn hash(comptime H: type) fn (usize) void {
    return struct {
        fn f(n: usize) void {
            var out: [H.digest_length]u8 = undefined;
            H.hash(D[0..n], &out, .{});
            std.mem.doNotOptimizeAway(&out);
        }
    }.f;
}

pub fn main() void {
    timed("x25519", 32, exchange);
    timed("sign_key", 32, signKey);
    timed("sign", 100, sign);
    timed("right", 100, right);
    p256 = P256.KeyPair.generateDeterministic(@splat(5)) catch unreachable;
    timed("p256_sign", 100, p256Sign);
    timed("p256_right", 100, p256Right);
    p384 = P384.KeyPair.generateDeterministic(@splat(5)) catch unreachable;
    timed("p384_sign", 100, p384Sign);
    timed("p384_right", 100, p384Right);
    inline for (.{ std.crypto.kem.ml_kem.MLKem768, std.crypto.kem.ml_kem.MLKem1024 }, .{ 768, 1024 }) |M, n| {
        timed("mlkem_key", n, Kem(M).key);
        timed("mlkem_wrap", n, Kem(M).wrap);
        timed("mlkem_open", n, Kem(M).open);
    }
    timed("mldsa_key", 65, dsaKey);
    timed("mldsa_256", 100, dsa256);
    timed("mldsa_right", 100, dsaRight);
    timed("password", 19456, password);
    for (lengths) |n| {
        timed("aegis", n, aead(a.aegis.Aegis256_256));
        timed("gcm", n, aead(a.aes_gcm.Aes256Gcm));
        timed("ctr", n, ctr);
        timed("chacha", n, aead(a.chacha_poly.ChaCha20Poly1305));
        timed("xchacha", n, aead(a.chacha_poly.XChaCha20Poly1305));
        timed("poly1305", n, poly1305);
        timed("blake2b", n, blake2b);
        timed("blake3", n, hash(std.crypto.hash.Blake3));
        timed("sha3", n, hash(std.crypto.hash.sha3.Sha3_256));
        timed("sha1", n, hash(std.crypto.hash.Sha1));
    }
}
