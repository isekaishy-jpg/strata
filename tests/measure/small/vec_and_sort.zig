// `examples/vec_and_sort.str` in Zig, for the sizes and build times of `tools/measure.py`.
const std = @import("std");

fn printSlice(out: *std.Io.Writer, label: []const u8, s: []const i64) !void {
    try out.writeAll(label);
    for (s, 0..) |v, i| {
        if (i > 0) try out.writeAll(", ");
        try out.print("{d}", .{v});
    }
    try out.writeAll("\n");
}

pub fn main(init: std.process.Init) !void {
    var buffer: [512]u8 = undefined;
    var file = std.Io.File.stdout().writerStreaming(init.io, &buffer);
    const out = &file.interface;
    var nums: std.ArrayList(i64) = .empty;
    defer nums.deinit(init.gpa);
    for ([_]i64{ 42, 7, 99, -5, 18, 7, 3 }) |v| try nums.append(init.gpa, v);
    std.mem.sort(i64, nums.items, {}, std.sort.asc(i64));
    try printSlice(out, "asc : ", nums.items);
    std.mem.sort(i64, nums.items, {}, std.sort.desc(i64));
    try printSlice(out, "desc: ", nums.items);
    const popped = nums.pop() orelse return error.Empty;
    try out.print("popped last: {d}\n", .{popped});
    try out.flush();
}
