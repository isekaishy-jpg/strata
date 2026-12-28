# `kit.crypto`: keeping secrets, and knowing who said what

Reference for Strata `v1.11.0`: what the kit holds and what it expects of its caller. For signatures and edge cases, read the modules in [this folder](.), or run `strata doc` on one (`strata doc kit/crypto/seal.str`). Each opens with what it is for, what it promises and what it does not.

A module for each task, in which there is nothing to choose, and under `raw` the parts that protocols and formats are made of. It is written in Strata, but for P-256, P-384 and RSA, which Windows does. It needs no library and no other kit.

```strata
use std.fmt
use std.mem
use kit.crypto.password
use kit.crypto.seal
use kit.crypto.sign

fn shown(alloc: mem.Allocator) -> void ! seal.SealErr {
    // A text that only this key opens. The header goes with it, and is not hidden.
    var key = seal.Key.new()
    defer key.wipe()
    let sealed = seal.seal(&key, "the text", "letter 12", alloc)
    let text = try seal.open(&key, sealed, "letter 12", alloc)

    // A password: `stored` is what is kept.
    let stored = password.hash("correct horse", password.Cost {}, alloc)
    let good = password.check("correct horse", stored, password.Cost {}) == password.Answer.Right

    // A message that everybody can see is ours.
    var mine = sign.Key.new()
    defer mine.wipe()
    let signature = mine.sign("version 1.4")
    let ours = sign.right(&mine.public, "version 1.4", signature[..])
    fmt.println("{} {} {}", text as str, good, ours)
    return ok()
}
```

## Which one to use

| To | Use |
|---|---|
| Keep a text or a record secret with a key | `seal` |
| Encrypt a file, or anything that does not fit in memory | `seal.Writer`, `seal.Reader` |
| Store a user's password, and check it | `password.hash`, `password.check` |
| Make a key from a password | `password.key` |
| Prove that something comes from you: an update, a licence, a save | `sign` |
| Send to somebody whose public key you have | `box` |
| Let a user log in with a token | `token` |
| Have a second factor from an authenticator app | `otp` |
| Open and make archives with a password by `kit.compress` | `locks` |
| Name a file by what is in it, quickly | `raw.blake3` |
| Speak a protocol, or read a format, that says what it uses | `raw` |
| See whether your own code tells something of a secret by its time | `steady` |

From `std`: random bytes are `rand.fill_secure`, SHA-2 is `std.sha2`, HMAC and PBKDF2 are `std.hmac`, and two secrets are compared by `bytes.eq_constant_time`. TLS is `kit.net.https`, which is Windows'.

## What it promises

1. **What was altered is refused**, and nothing of it is given out. All that opens proves first and writes afterwards. (What only hides cannot tell, and says so: `raw.aes`'s CTR, CBC and blocks, and `raw.chacha.xor`.) A `seal.Reader` does so a piece at a time, and says at the end if the end is missing.
2. **Failing says one thing**, `Forged`, whatever was wrong, so that nobody learns from it.
3. **Time and places tell nothing of a secret.** No branch and no place in memory depends on one, and a test holds each function that takes one to it, in the machine code and in both builds. Where something does show, the module says what: Argon2id's second half, and how often ML-DSA begins again. For P-256, P-384 and RSA it is Windows' word.
4. **Nonces are made by the kit** in `seal` and `box`. Only in `raw` are they given by hand, and there each says how many times one may be used: once.
5. **A key has a type of its own**, and nothing that came from outside chooses the algorithm. What a program does not name is not in it, and that is measured.
6. **The standard's bytes.** All but the layout of `seal`, which its module writes down, is a published standard that others read.

What it cannot promise:

- **`wipe` puts zeros where a key was**, and is never left out. Copies that a program made, and what registers and the stack still hold, it does not reach.
- **None of it has been looked through by somebody from outside.** It was held against others' programs and the standards' examples, as [below](#working-on-the-kit).
- **Nothing here says that a message is new.** An old one, sent again, opens again. Put a number or a time in the header where that matters.

## What it asks of the processor

`seal`, `locks`, `raw.aes` and `raw.aegis` use the instructions for AES. A program that calls one does not start on a processor without them, and says why. There is no slow way round, for it would be in every program and hard to keep steady. All else, `box` and `raw.chacha` with it, runs wherever Strata does.

## Modules

| For a task | |
|---|---|
| `seal` | AEGIS-256 (RFC 10032) with random nonces, in pieces of 64 KB: one text at once, or a stream |
| `box` | HPKE (RFC 9180): X25519, HKDF-SHA256, ChaCha20-Poly1305. One text, or many in order |
| `sign` | Ed25519 (RFC 8032) |
| `password` | Argon2id (RFC 9106), in the texts that PHP, libsodium and Python write too |
| `token` | JSON Web Tokens: HS256, EdDSA, ES256, RS256, with `exp`, `nbf`, `iss` and `aud` looked at |
| `otp` | TOTP and HOTP (RFC 6238, 4226), and the `otpauth://` addresses of the QR codes |
| `locks` | What `kit.compress` asks for |
| `steady` | Whether a function's time and places are the same for each secret; for tests |

| For protocols and formats | |
|---|---|
| `raw.aegis` | AEGIS-256 with a nonce of one's own |
| `raw.aes` | GCM, CBC, CTR and bare blocks, with keys of 16, 24 and 32 bytes |
| `raw.chacha` | ChaCha20-Poly1305 (RFC 8439), XChaCha20-Poly1305, and either half alone |
| `raw.x25519`, `raw.hkdf` | An exchange (RFC 7748), and the keys made of it (RFC 5869) |
| `raw.mlkem` | ML-KEM-768 and 1024 (FIPS 203): an exchange that a quantum computer does not break |
| `raw.mldsa` | ML-DSA-65 (FIPS 204): signatures of that kind |
| `raw.nist` | P-256 and P-384: signatures and exchanges, and their files of keys |
| `raw.rsa` | RSA of 2,048 to 4,096 bits: PSS, PKCS#1 v1.5 signatures, OAEP, and its files of keys |
| `raw.blake3`, `raw.blake2`, `raw.sha3`, `raw.sha1` | Hashes; `sha3` with SHAKE, `sha1` for what old formats ask |
| `raw.field`, `raw.der`, `raw.cng`, `raw.wipe` | What the others stand on |

## Measured

i5-9600K, Windows 10, release, 2026-12-28, beside Zig 0.17.1's library and OpenSSL 3.5, whose inner loops are assembly.

| | here | Zig | OpenSSL |
|---|---|---|---|
| `seal`: 16 bytes, us, seal and open | 0.10, 0.13 | | |
| `seal`: long texts, MB/s, seal and open | 9,800, 4,300 | | |
| `box`: a short text, us, seal and open | 161, 87 | | |
| `sign`: 100 bytes, us, sign and look | 36, 105 | 45, 56 | 29, 97 |
| `password`, 19 MiB and two passes, ms | 20 to 23 | 18 to 23 | 37 |
| `token`, HS256, us, sign and check | 2.3, 2.8 | | |
| `raw.aegis`, 16 KB, us | 1.7 | 1.6 | |
| `raw.aes`, GCM with 32 bytes of key, 16 KB, us | 5.5 | 13.3 | 3.5 |
| `raw.chacha`, 16 KB, us | 14.9 | 21.5 | 6.9 |
| `raw.x25519`, an exchange, us | 74 | 36 | 29 |
| `raw.mlkem`, 768: key, wrap, open, us | 16, 5, 11 | 28, 20, 29 | 37, 22, 34 |
| `raw.mldsa`: key, sign, look, us | 67, 114, 13 | 121, 261, 35 | |
| `raw.nist`, P-256: sign, look, us | 147, 163 | 150, 158 | 21, 56 |
| `raw.rsa`, 2,048 bits: sign, look, us | 468, 14 | | 469, 15 |
| `raw.blake3`, `raw.blake2`, long data, MB/s | 2,400 to 2,600, 700 | 3,090, 1,060 | |
| `raw.sha3` (SHA3-256), `raw.sha1`, long data, MB/s | 310, 485 | 445, 820 | 425, 1,230 |

What one function brings to a program, in bytes: `seal` both ways 5,632, `raw.aegis` 2,048 to 3,584, `raw.aes`'s GCM 6,656, `raw.chacha` 7,168, `otp` 10,240, `password` 15,360, `token` 17,408 to check by HS256, `sign` 24,064 to sign and 24,576 to look, `box` 25,600, `raw.mlkem` 27,648, `raw.mldsa` 31,744 and to look alone 15,360.

BLAKE3 takes up to twice as long at one start of a program in ten, for where its rows then lie on the stack (`PERFORMANCE.md` 218).

## Not here

- **`box` against a quantum computer.** ML-KEM and X25519 together have no finished standard for HPKE: on 2026-12-28 it was a [draft](https://datatracker.ietf.org/doc/draft-ietf-hpke-pq/), the fifth. Until then `raw.mlkem` and `raw.x25519` are here for protocols that say how they are joined.
- **TLS and certificates.** Windows has both, with its store of roots.
- **bcrypt and scrypt**, for old tables of passwords; **XAES-256-GCM**, for whoever must have AES-GCM and random nonces. They can come when somebody needs them.
- **MD5, DES, RC4.** Broken, and nothing in our kits asks for them.
- **Many signatures looked at together, zero-knowledge, curves for coins.** Each is a library of its own.

## Working on the kit

Tests stand at the end of each module. Run them in both builds (`strata test --both`) and by `strata rails --memory`.

- **What is secret is multiplied with `*%`**, for `*` in a `--debug` build looks at its product and branches; a carry is `(x < y) as u64` and no `if`; nothing is divided but by a constant. Whatever takes a secret has a test by `steady`. Under rails a function is several times as many instructions, so a long one is watched in parts.
- **`if … { panic("…") }` and not `assert`** outside of tests: an `assert` brings 2 KB for what it prints.
- **An algorithm is chosen in brackets**, `right_pkcs1[rsa.SHA256]`. Given as a value it would bring all of them.
- [`tests/measure/crypto.py`](../../tests/measure/crypto.py): `sizes` holds what each function brings to a program to its mark, and says which modules are in it; `speed` measures beside Zig and OpenSSL.

**Held against others:** the examples of each standard; OpenSSL for AES, Ed25519, Argon2id, P-256, P-384, RSA, ML-KEM and ML-DSA; Zig for AEGIS, BLAKE3, ChaCha20-Poly1305 and a file by `seal.Writer`; Python for the other hashes; Node for tokens. Wycheproof's examples, which gather the mistakes that others made, for all that is in both (`box` with them), and NIST's for ML-KEM and ML-DSA: 13,293 checks in all.

What is otherwise than they say, and stays so:

- A few ECDSA signatures that are right, made so that a sum of points comes to nothing on the way, are refused. That is Windows' doing.
- `raw.rsa` does not lock an empty text and calls one `Forged`, for Windows says "empty" of some that are wrong, too.
- `token` takes no key with a note of what it is for, so it cannot refuse one for that. It refuses a stray character that a lenient reader would skip.
