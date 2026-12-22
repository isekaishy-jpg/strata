//! The hash tables the compiler uses. The standard library's hash is made to withstand someone who
//! chooses keys to collide, at several times the cost; the keys here are the compiler's own numbers
//! and names. The hash is FxHash, rustc's.
//!
//! The order a table is walked in is no order: nothing that reaches a program, a message or a file
//! may follow it. The standard hash gave another order each run, which showed such a mistake as a
//! program that differed. Here the order is the same until `STRATA_HASH_SEED` changes it, as
//! `tests/repeatable.rs` does.

pub use std::collections::{BTreeMap, BTreeSet, VecDeque, hash_map};
use std::hash::{BuildHasher, Hasher};
use std::sync::OnceLock;

pub type HashMap<K, V> = std::collections::HashMap<K, V, Quick>;
pub type HashSet<T> = std::collections::HashSet<T, Quick>;

#[derive(Clone, Copy)]
pub struct Quick(u64);

impl Default for Quick {
    fn default() -> Quick {
        static SEED: OnceLock<u64> = OnceLock::new();
        Quick(*SEED.get_or_init(|| std::env::var("STRATA_HASH_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0)))
    }
}

impl BuildHasher for Quick {
    type Hasher = Fx;
    fn build_hasher(&self) -> Fx {
        Fx(self.0)
    }
}

pub struct Fx(u64);

impl Fx {
    #[inline]
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for Fx {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.add(u64::from_le_bytes(*w));
        }
        if !rest.is_empty() {
            let mut last = [0; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(last));
        }
    }
    #[inline]
    fn write_u8(&mut self, n: u8) {
        self.add(n.into());
    }
    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.add(n.into());
    }
    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }
    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }
    /// A table takes its place from the low bits and a tag from the top seven; a product's low bits
    /// know little of the word's high ones.
    #[inline]
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}
