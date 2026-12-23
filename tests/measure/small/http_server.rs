// `examples/http_server.str` in Rust, for the sizes and build times of `tools/measure.py`.
use std::io::{Read, Result, Write};
use std::net::{TcpListener, TcpStream};

fn answer(conn: &mut TcpStream, status: &str, kind: &str, body: &str) -> Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    conn.write_all(head.as_bytes())
}

fn serve(listener: &TcpListener) -> Result<()> {
    let (mut conn, _) = listener.accept()?;
    let mut buf = [0u8; 2048];
    let got = conn.read(&mut buf)?;
    let req = &buf[..got];
    if req.starts_with(b"GET /api/status ") {
        answer(&mut conn, "200 OK", "application/json", "{\"status\":\"ok\",\"engine\":\"Strata\"}")
    } else if req.starts_with(b"GET / ") {
        answer(&mut conn, "200 OK", "text/plain", "Hello from Strata HTTP/1.1")
    } else {
        answer(&mut conn, "404 Not Found", "text/plain", "not found")
    }
}

fn main() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let server = std::thread::spawn(move || serve(&listener));
    let mut client = TcpStream::connect(("127.0.0.1", port))?;
    client.write_all(b"GET /api/status HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
    let mut buf = [0u8; 2048];
    let got = client.read(&mut buf)?;
    let resp = String::from_utf8_lossy(&buf[..got]);
    let _ = server.join();
    if resp.starts_with("HTTP/1.1 200 OK") && resp.contains("\"engine\":\"Strata\"") {
        println!("HTTP 200 OK: {{\"status\":\"ok\",\"engine\":\"Strata\"}}");
        return Ok(());
    }
    println!("HTTP unexpected response");
    std::process::exit(1);
}
