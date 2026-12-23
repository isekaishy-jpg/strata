// `examples/http_server.str` in Zig, for the sizes and build times of `tools/measure.py`.
const std = @import("std");
const net = std.Io.net;

fn answer(io: std.Io, conn: net.Stream, status: []const u8, kind: []const u8, body: []const u8) !void {
    var buffer: [1024]u8 = undefined;
    var writer = conn.writer(io, &buffer);
    try writer.interface.print("HTTP/1.1 {s}\r\nContent-Type: {s}\r\nContent-Length: {d}\r\nConnection: close\r\n\r\n{s}", .{ status, kind, body.len, body });
    try writer.interface.flush();
}

fn receive(io: std.Io, conn: net.Stream, buffer: []u8) ![]u8 {
    var parts = [_][]u8{buffer};
    return buffer[0..try conn.read(io, &parts)];
}

fn serve(io: std.Io, listener: *net.Server) void {
    const conn = listener.accept(io) catch return;
    defer conn.close(io);
    var buffer: [2048]u8 = undefined;
    const req = receive(io, conn, &buffer) catch return;
    (if (std.mem.startsWith(u8, req, "GET /api/status "))
        answer(io, conn, "200 OK", "application/json", "{\"status\":\"ok\",\"engine\":\"Strata\"}")
    else if (std.mem.startsWith(u8, req, "GET / "))
        answer(io, conn, "200 OK", "text/plain", "Hello from Strata HTTP/1.1")
    else
        answer(io, conn, "404 Not Found", "text/plain", "not found")) catch {};
}

pub fn main(init: std.process.Init) !void {
    const io = init.io;
    const any: net.IpAddress = .{ .ip4 = .loopback(0) };
    var listener = try any.listen(io, .{});
    defer listener.deinit(io);
    const server = try std.Thread.spawn(.{}, serve, .{ io, &listener });
    const client = try listener.socket.address.connect(io, .{ .mode = .stream });
    defer client.close(io);
    var writer = client.writer(io, &.{});
    try writer.interface.writeAll("GET /api/status HTTP/1.1\r\nHost: localhost\r\n\r\n");
    var buffer: [2048]u8 = undefined;
    const resp = try receive(io, client, &buffer);
    server.join();
    const good = std.mem.startsWith(u8, resp, "HTTP/1.1 200 OK") and std.mem.find(u8, resp, "\"engine\":\"Strata\"") != null;
    const said = if (good) "HTTP 200 OK: {\"status\":\"ok\",\"engine\":\"Strata\"}\n" else "HTTP unexpected response\n";
    try std.Io.File.stdout().writeStreamingAll(io, said);
    if (!good) std.process.exit(1);
}
