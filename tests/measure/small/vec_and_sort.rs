// `examples/vec_and_sort.str` in Rust, for the sizes and build times of `tools/measure.py`.
fn print_slice(label: &str, s: &[i64]) {
    print!("{label}");
    for (i, v) in s.iter().enumerate() {
        if i > 0 { print!(", "); }
        print!("{v}");
    }
    println!();
}

fn main() {
    let mut nums: Vec<i64> = Vec::new();
    for v in [42, 7, 99, -5, 18, 7, 3] { nums.push(v); }
    nums.sort_unstable_by(|a, b| a.cmp(b));
    print_slice("asc : ", &nums);
    nums.sort_unstable_by(|a, b| b.cmp(a));
    print_slice("desc: ", &nums);
    let Some(popped) = nums.pop() else { std::process::exit(1) };
    println!("popped last: {popped}");
}
