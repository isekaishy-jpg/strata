// The twin of `library.str`: the same work by Rust's own library, with no crate. See there.
#![allow(clippy::all)]
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, VecDeque};
use std::fmt::Write;
use std::hint::black_box;
use std::io::BufRead;
use std::sync::{mpsc::sync_channel, Mutex};
use std::time::Instant;

#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Item { key: i64, a: i64, b: i64, c: i64 }

const N: usize = 200000;
const KEYS: usize = 4096;

fn next(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

fn row(name: &str, items: usize, turns: usize, mut f: impl FnMut() -> f64) {
    let (t, mut s) = (Instant::now(), 0.0);
    for _ in 0..turns { s += f(); }
    println!("{name}|{:.4}|{:.6}", t.elapsed().as_nanos() as f64 / (items * turns) as f64, s);
}

// Nanoseconds a KB of a text of so many bytes.
fn text(name: &str, bytes: usize, turns: usize, mut f: impl FnMut() -> f64) {
    let (t, mut s) = (Instant::now(), 0.0);
    for _ in 0..turns { s += f(); }
    println!("{name}|{:.4}|{:.6}", t.elapsed().as_nanos() as f64 / (bytes * turns / 1024) as f64, s);
}

// The result is one turn's, not the sum of all.
fn once(name: &str, items: usize, turns: usize, mut f: impl FnMut() -> f64) {
    let t = Instant::now();
    for _ in 0..turns { f(); }
    let took = t.elapsed().as_nanos() as f64 / (items * turns) as f64;
    println!("{name}|{took:.4}|{:.6}", f());
}

fn main() {
    let mut seed = 88172645463325252u64;
    let (mut xs, mut fs, mut rs) = (vec![], vec![], vec![]);
    for i in 0..N {
        let x = next(&mut seed);
        xs.push((x >> 24) as i64 - (1 << 39));
        fs.push(xs[i] as f64 * 0.001);
        rs.push(Item { key: (x >> 50) as i64, a: i as i64, b: 1, c: 2 });
    }
    let (mut ys, mut gs, mut qs) = (xs.clone(), fs.clone(), rs.clone());
    let names: Vec<String> = (0..KEYS).map(|i| format!("name {}", xs[i] & 0xFFFFFFFF)).collect();
    let ts: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let mut us = ts.clone();
    let ns: Vec<String> = (0..KEYS).map(|i| xs[i].to_string()).collect();
    let ps: Vec<String> = (0..KEYS).map(|i| fs[i].to_string()).collect();

    once("sort_i64", N, 10, || { ys.copy_from_slice(black_box(&xs)); ys.sort_unstable(); ys[N / 2] as f64 });
    let mut zs = ys.clone();
    once("sort_ordered", N, 100, || { zs.copy_from_slice(black_box(&ys)); zs.sort_unstable(); zs[N / 2] as f64 });
    once("sort_f64", N, 5, || { gs.copy_from_slice(black_box(&fs)); gs.sort_unstable_by(|a, b| a.total_cmp(b)); gs[N / 2] });
    once("sort_record", N, 5, || { qs.copy_from_slice(black_box(&rs)); qs.sort_unstable_by(|a, b| a.key.cmp(&b.key)); qs[N / 2].key as f64 });
    once("stable_record", N, 5, || { qs.copy_from_slice(black_box(&rs)); qs.sort_by(|a, b| a.key.cmp(&b.key)); qs[N / 2].a as f64 });
    once("sort_text", KEYS, 50, || { us.copy_from_slice(black_box(&ts)); us.sort_unstable(); us[KEYS / 2].as_bytes()[7] as f64 });
    once("select_nth", N, 50, || { ys.copy_from_slice(black_box(&xs)); ys.select_nth_unstable(N / 2); ys[N / 2] as f64 });

    let mut v: Vec<i64> = vec![];
    let mut d: VecDeque<i64> = VecDeque::new();
    let mut h: BinaryHeap<Reverse<i64>> = BinaryHeap::new();
    row("vec_push", KEYS, 2000, || { v.clear(); for i in 0..KEYS as i64 { v.push(i ^ 5); } black_box(&v).len() as f64 });
    row("vec_grow", KEYS, 2000, || { let mut v = vec![]; for i in 0..KEYS as i64 { v.push(i); } black_box(&v).len() as f64 });
    row("deque_run", KEYS, 2000, || {
        let mut s = 0;
        for i in 0..KEYS as i64 { d.push_back(i); if i > 8 { s += d.pop_front().unwrap_or(0); } }
        d.clear();
        s as f64
    });
    row("heap_run", KEYS, 200, || {
        let mut s = 0;
        for i in 0..KEYS as i64 { h.push(Reverse(i * 7919 & 1023)); if i > 500 { s += h.pop().map_or(0, |x| x.0); } }
        h.clear();
        s as f64
    });

    let m: HashMap<i64, i64> = (0..KEYS).map(|i| (xs[i], i as i64)).collect();
    let tm: HashMap<String, i64> = (0..KEYS).map(|i| (names[i].clone(), i as i64)).collect();
    let bm: BTreeMap<i64, i64> = (0..KEYS).map(|i| (xs[i], i as i64)).collect();
    row("map_insert", KEYS, 200, || { let mut m = HashMap::new(); for (i, &x) in xs[..KEYS].iter().enumerate() { m.insert(x, i as i64); } m.len() as f64 });
    row("map_get", KEYS * 2, 500, || xs[..KEYS * 2].iter().map(|x| m.get(x).copied().unwrap_or(0)).sum::<i64>() as f64);
    row("text_get", KEYS, 500, || ts.iter().map(|&x| tm.get(x).copied().unwrap_or(0)).sum::<i64>() as f64);
    row("tree_get", KEYS * 2, 200, || xs[..KEYS * 2].iter().map(|x| bm.get(x).copied().unwrap_or(0)).sum::<i64>() as f64);

    row("parse_int", KEYS, 500, || ns.iter().map(|t| t.parse::<i64>().unwrap_or(0)).sum::<i64>() as f64);
    row("parse_float", KEYS, 200, || ps.iter().map(|t| t.parse::<f64>().unwrap_or(0.0)).sum::<f64>());
    let mut out = String::new();
    row("format_int", KEYS, 500, || { let mut s = 0; for x in &xs[..KEYS] { out.clear(); let _ = write!(out, "{x}"); s += out.len(); } s as f64 });
    row("format_line", KEYS, 100, || { out.clear(); for x in &xs[..KEYS] { let _ = writeln!(out, "{} of {}: {}", x, KEYS, "done"); } out.len() as f64 });

    let long = "Größe über Straße, schöne Mädchen gähnen und läuten zwölf ".repeat(256);
    let lines: String = ts.iter().map(|t| format!("{t} is a line of about forty bytes\n")).collect();
    let g = long.as_str();
    text("utf8_check", g.len(), 5000, || std::str::from_utf8(black_box(g.as_bytes())).is_ok() as i64 as f64);
    text("utf8_walk", g.len(), 2000, || black_box(g).chars().map(|c| c as i64).sum::<i64>() as f64);
    text("utf8_to_utf16", g.len(), 2000, || black_box(black_box(g).encode_utf16().collect::<Vec<u16>>()).len() as f64);
    text("split", g.len(), 2000, || black_box(g).split(", ").map(|w| w.len() * 2).sum::<usize>() as f64);
    text("words", g.len(), 2000, || black_box(g).split_ascii_whitespace().map(|w| w.len() * 2).sum::<usize>() as f64);
    text("replace", g.len(), 2000, || black_box(black_box(g).replace("und", "oder")).len() as f64);
    text("find_text", g.len(), 5000, || black_box(g).find("nowhere").unwrap_or(0) as f64);
    let mut room = vec![0u8; KEYS + 64];
    row("copy_short", KEYS, 1000, || {
        let from = black_box(g.as_bytes());
        for i in 0..KEYS { let n = i & 63; room[i..i + n].copy_from_slice(&from[i..i + n]); }
        black_box(&room)[100] as f64
    });
    row("read_lines", KEYS, 200, || {
        let r = std::io::BufReader::with_capacity(4096, black_box(lines.as_bytes()));
        r.lines().map(|l| l.map_or(0, |l| black_box(l).len())).sum::<usize>() as f64
    });

    let mu = Mutex::new(());
    row("mutex", 1, 5000000, || { let _held = black_box(&mu).lock(); 1.0 });
    row("heap_block", 1, 2000000, || { let mut p = black_box(Vec::<u8>::with_capacity(48)); p.push(1); p[0] as f64 });
    let mut last = Instant::now();
    row("now", 1, 2000000, || { let t = Instant::now(); let back = t < last; last = t; back as i64 as f64 });
    let t = Instant::now();
    let (to, from) = sync_channel::<i64>(256);
    let other = std::thread::spawn(move || for i in 0..1000000 { let _ = to.send(i); });
    let s: i64 = from.iter().sum();
    let _ = other.join();
    println!("channel|{:.4}|{:.6}", t.elapsed().as_nanos() as f64 / 1e6, s as f64);
}
