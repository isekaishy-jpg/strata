// `examples/hello.str` in Rust, for the sizes and build times of `tools/measure.py`.
#[derive(Clone, Copy)]
struct Vec2 { x: i64, y: i64 }

impl Vec2 {
    fn add(self, b: Vec2) -> Vec2 { Vec2 { x: self.x + b.x, y: self.y + b.y } }
    fn dot(self, b: Vec2) -> i64 { self.x * b.x + self.y * b.y }
}

struct Goodbye;
impl Drop for Goodbye {
    fn drop(&mut self) { println!("Goodbye from defer!"); }
}

fn main() {
    let _goodbye = Goodbye;
    println!("Hello from Strata on native Windows x86_64!");
    let (a, b) = (Vec2 { x: 3, y: 4 }, Vec2 { x: 10, y: 20 });
    let c = a.add(b);
    println!("a.add(b) = ({}, {})", c.x, c.y);
    println!("a.dot(b) = {}", a.dot(b));
}
