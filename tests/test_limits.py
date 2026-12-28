import socket
import threading
import time

import pytest
import requests

from oxapy import Cors, Oxapy, Router, get, post

MAX_BODY_SIZE = 1024


def close_get(url, **kwargs):
    headers = dict(kwargs.pop("headers", {}) or {})
    headers["Connection"] = "close"
    return requests.get(url, headers=headers, **kwargs)


@post("/body")
def body_handler(request):
    return {"len": len(request.data or "")}


@get("/boom")
def boom_handler(_request):
    raise RuntimeError("secret internal detail /etc/passwd SELECT * FROM users")


@post("/upload")
def upload_handler(request):
    return {"files": list(request.files.keys()), "form": dict(request.form)}


def main():
    app = Oxapy(("127.0.0.1", 9998))
    app.max_connections(2)
    app.max_body_size(MAX_BODY_SIZE)
    app.header_read_timeout(1)
    app.cors(Cors())
    router = Router().routes([body_handler, boom_handler, upload_handler])
    app.attach(router).run()


@pytest.fixture(scope="module")
def limited_server():
    thread = threading.Thread(target=main, daemon=True)
    thread.start()
    base = "http://127.0.0.1:9998"
    deadline = time.time() + 5
    while time.time() < deadline:
        try:
            res = close_get(f"{base}/boom", timeout=0.2)
            if res.status_code == 500:
                break
        except requests.RequestException:
            pass
        time.sleep(0.05)
    yield base
    time.sleep(0.1)


def test_body_at_limit_is_accepted(limited_server):
    payload = "a" * MAX_BODY_SIZE
    res = requests.post(
        f"{limited_server}/body",
        data=payload,
        headers={"Content-Type": "application/json"},
    )
    assert res.status_code == 200
    assert res.json()["len"] == MAX_BODY_SIZE


def test_content_length_over_limit_returns_413(limited_server):
    payload = "a" * (MAX_BODY_SIZE + 1)
    res = requests.post(
        f"{limited_server}/body",
        data=payload,
        headers={"Content-Type": "application/json"},
    )
    assert res.status_code == 413
    assert res.json()["detail"] == "Payload Too Large"
    assert res.headers.get("connection", "").lower() == "close"
    assert res.headers.get("access-control-allow-origin") == "*"

    ok = close_get(f"{limited_server}/boom")
    assert ok.status_code == 500


def test_chunked_body_over_limit_returns_413(limited_server):
    def gen():
        yield b"a" * 600
        yield b"a" * 600

    res = requests.post(
        f"{limited_server}/body",
        data=gen(),
        headers={"Content-Type": "application/json"},
    )
    assert res.status_code == 413

    ok = close_get(f"{limited_server}/boom")
    assert ok.status_code == 500


def test_malformed_multipart_returns_400(limited_server):
    res = requests.post(
        f"{limited_server}/upload",
        data=b"not a real multipart body",
        headers={"Content-Type": "multipart/form-data; boundary=----boundary"},
    )
    assert res.status_code == 400

    res = requests.post(
        f"{limited_server}/upload",
        data=b"whatever",
        headers={"Content-Type": "multipart/form-data"},
    )
    assert res.status_code == 400

    ok = close_get(f"{limited_server}/boom")
    assert ok.status_code == 500


def test_internal_error_hides_details(limited_server):
    res = close_get(f"{limited_server}/boom")
    assert res.status_code == 500
    assert res.json()["detail"] == "Internal Server Error"
    assert "secret" not in res.text
    assert "passwd" not in res.text


def test_max_connections_is_enforced_and_header_timeout_frees_slots(limited_server):
    held_sockets = []
    try:
        for _ in range(2):
            sock = socket.create_connection(("127.0.0.1", 9998), timeout=2)
            held_sockets.append(sock)
        time.sleep(0.05)

        with pytest.raises(requests.exceptions.Timeout):
            close_get(f"{limited_server}/boom", timeout=0.3)

        time.sleep(1.5)
        res = close_get(f"{limited_server}/boom", timeout=2)
        assert res.status_code == 500
    finally:
        for sock in held_sockets:
            sock.close()


def test_stalled_request_body_times_out_and_frees_slots(limited_server):
    held_sockets = []
    try:
        for _ in range(2):
            sock = socket.create_connection(("127.0.0.1", 9998), timeout=3)
            sock.sendall(
                b"POST /body HTTP/1.1\r\n"
                b"Host: 127.0.0.1:9998\r\n"
                b"Content-Type: application/json\r\n"
                b"Content-Length: 10\r\n"
                b"\r\n"
            )
            held_sockets.append(sock)
        time.sleep(0.05)

        with pytest.raises(requests.exceptions.Timeout):
            close_get(f"{limited_server}/boom", timeout=0.3)

        for sock in held_sockets:
            sock.settimeout(3)
            data = b""
            while True:
                chunk = sock.recv(4096)
                if not chunk:
                    break
                data += chunk
            assert b"408" in data

        res = close_get(f"{limited_server}/boom", timeout=2)
        assert res.status_code == 500
    finally:
        for sock in held_sockets:
            sock.close()


def test_idle_http2_connection_times_out_and_frees_slots(limited_server):
    http2_preface = (
        b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"
        b"\x00\x00\x00\x04\x00\x00\x00\x00\x00"
    )
    settings_frame_type = b"\x04"
    held_sockets = []
    try:
        for _ in range(2):
            sock = socket.create_connection(("127.0.0.1", 9998), timeout=3)
            sock.sendall(http2_preface)
            sock.settimeout(2)
            settings = sock.recv(64)
            assert settings[3:4] == settings_frame_type
            held_sockets.append(sock)

        with pytest.raises(requests.exceptions.Timeout):
            close_get(f"{limited_server}/boom", timeout=0.25)

        time.sleep(1.5)
        res = close_get(f"{limited_server}/boom", timeout=2)
        assert res.status_code == 500
    finally:
        for sock in held_sockets:
            sock.close()


def test_debug_false_suppresses_internal_error_log(limited_server, monkeypatch, capfd):
    capfd.readouterr()
    monkeypatch.setenv("DEBUG", "false")
    res = close_get(f"{limited_server}/boom")
    assert res.status_code == 500
    assert res.json()["detail"] == "Internal Server Error"
    captured = capfd.readouterr()
    assert "secret internal detail" not in captured.out
    assert "secret internal detail" not in captured.err
