// `examples/hashmap.str` in Zig, for the sizes and build times of `tools/measure.py`.
const std = @import("std");

pub fn main(init: std.process.Init) !void {
    var buffer: [512]u8 = undefined;
    var file = std.Io.File.stdout().writerStreaming(init.io, &buffer);
    const out = &file.interface;
    var scores = std.StringHashMap(i64).init(init.gpa);
    defer scores.deinit();
    try scores.put("alice", 95);
    try scores.put("bob", 82);
    try scores.put("charlie", 77);
    try scores.put("bob", 91);
    const alice = scores.get("alice") orelse -1;
    const bob = scores.get("bob") orelse -1;
    const missing = scores.get("nobody") orelse -1;
    const label = if (bob > 90) "high" else "low";
    try out.print("alice={d} bob={d} missing={d} rank={s}\n", .{ alice, bob, missing, label });
    try out.print("len={d}\n", .{scores.count()});
    try out.flush();
}
