// `examples/http_server.str` in C, for the sizes and build times of `tools/measure.py`: one request
// answered on a thread of its own, over the loopback.
#include <winsock2.h>
#include <ws2tcpip.h>
#include <process.h>
#include <stdio.h>
#include <string.h>

#pragma comment(lib, "ws2_32")

static void answer(SOCKET conn, const char *status, const char *type, const char *body) {
    char out[1024];
    int n = snprintf(out, sizeof out, "HTTP/1.1 %s\r\nContent-Type: %s\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n%s", status, type, strlen(body), body);
    send(conn, out, n, 0);
}
static unsigned __stdcall serve(void *arg) {
    SOCKET conn = accept(*(SOCKET *)arg, NULL, NULL);
    if (conn == INVALID_SOCKET) return 0;
    char req[2049];
    int got = recv(conn, req, 2048, 0);
    req[got > 0 ? got : 0] = 0;
    if (strncmp(req, "GET /api/status ", 16) == 0) answer(conn, "200 OK", "application/json", "{\"status\":\"ok\",\"engine\":\"Strata\"}");
    else if (strncmp(req, "GET / ", 6) == 0) answer(conn, "200 OK", "text/plain", "Hello from Strata HTTP/1.1");
    else answer(conn, "404 Not Found", "text/plain", "not found");
    closesocket(conn);
    return 0;
}

int main(void) {
    WSADATA data;
    if (WSAStartup(MAKEWORD(2, 2), &data) != 0) return 1;
    SOCKET listener = socket(AF_INET, SOCK_STREAM, 0), client = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in at = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    int size = sizeof at;
    if (bind(listener, (struct sockaddr *)&at, size) != 0 || listen(listener, 1) != 0 || getsockname(listener, (struct sockaddr *)&at, &size) != 0) return 1;
    HANDLE thread = (HANDLE)_beginthreadex(NULL, 0, serve, &listener, 0, NULL);
    if (connect(client, (struct sockaddr *)&at, size) != 0) return 1;
    const char *ask = "GET /api/status HTTP/1.1\r\nHost: localhost\r\n\r\n";
    send(client, ask, (int)strlen(ask), 0);
    char resp[2049];
    int got = recv(client, resp, 2048, 0);
    resp[got > 0 ? got : 0] = 0;
    WaitForSingleObject(thread, INFINITE);
    int good = strncmp(resp, "HTTP/1.1 200 OK", 15) == 0 && strstr(resp, "\"engine\":\"Strata\"");
    puts(good ? "HTTP 200 OK: {\"status\":\"ok\",\"engine\":\"Strata\"}" : "HTTP unexpected response");
    closesocket(client);
    closesocket(listener);
    WSACleanup();
    return !good;
}
