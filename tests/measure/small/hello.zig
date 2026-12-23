// `examples/hello.str` in Zig, for the sizes and build times of `tools/measure.py`.
const std = @import("std");

const Vec2 = struct {
    x: i64,
    y: i64,
    fn add(a: Vec2, b: Vec2) Vec2 {
        return .{ .x = a.x + b.x, .y = a.y + b.y };
    }
    fn dot(a: Vec2, b: Vec2) i64 {
        return a.x * b.x + a.y * b.y;
    }
};

pub fn main(init: std.process.Init) !void {
    var buffer: [512]u8 = undefined;
    var file = std.Io.File.stdout().writerStreaming(init.io, &buffer);
    const out = &file.interface;
    defer out.flush() catch {};
    defer out.writeAll("Goodbye from defer!\n") catch {};
    try out.writeAll("Hello from Strata on native Windows x86_64!\n");
    const a: Vec2 = .{ .x = 3, .y = 4 };
    const b: Vec2 = .{ .x = 10, .y = 20 };
    const c = a.add(b);
    try out.print("a.add(b) = ({d}, {d})\n", .{ c.x, c.y });
    try out.print("a.dot(b) = {d}\n", .{a.dot(b)});
}
