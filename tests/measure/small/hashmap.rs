// `examples/hashmap.str` in Rust, for the sizes and build times of `tools/measure.py`.
use std::collections::HashMap;

fn main() {
    let mut scores: HashMap<&str, i64> = HashMap::new();
    scores.insert("alice", 95);
    scores.insert("bob", 82);
    scores.insert("charlie", 77);
    scores.insert("bob", 91);
    let of = |name: &str| scores.get(name).copied().unwrap_or(-1);
    let (alice, bob, missing) = (of("alice"), of("bob"), of("nobody"));
    let label = if bob > 90 { "high" } else { "low" };
    println!("alice={alice} bob={bob} missing={missing} rank={label}");
    println!("len={}", scores.len());
}
