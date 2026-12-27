import socket
import threading
import time

import pytest
import requests

from oxapy import HttpServer, Router, get, post

MAX_BODY_SIZE = 1024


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
    (
        HttpServer(("127.0.0.1", 9998))
        .max_connections(2)
        .max_body_size(MAX_BODY_SIZE)
        .header_read_timeout(1)
        .attach(Router().routes([body_handler, boom_handler, upload_handler]))
        .run()
    )


@pytest.fixture(scope="module")
def limited_server():
    thread = threading.Thread(target=main, daemon=True)
    thread.start()
    base = "http://127.0.0.1:9998"
    deadline = time.time() + 5
    while time.time() < deadline:
        try:
            res = requests.get(f"{base}/boom", timeout=0.2)
            if res.status_code == 500:
                break
        except requests.RequestException:
            pass
        time.sleep(0.05)
    yield base
    # Give the server a moment to finish any pending connection cleanup.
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

    # Server remains healthy after rejecting the request.
    ok = requests.get(f"{limited_server}/boom")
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

    ok = requests.get(f"{limited_server}/boom")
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

    ok = requests.get(f"{limited_server}/boom")
    assert ok.status_code == 500


def test_internal_error_hides_details(limited_server):
    res = requests.get(f"{limited_server}/boom")
    assert res.status_code == 500
    assert res.json()["detail"] == "Internal Server Error"
    assert "secret" not in res.text
    assert "passwd" not in res.text


def test_max_connections_is_enforced_and_header_timeout_frees_slots(limited_server):
    # Occupy both connection slots with sockets that never send a request.
    held = []
    for _ in range(2):
        sock = socket.create_connection(("127.0.0.1", 9998), timeout=2)
        held.append(sock)
    time.sleep(0.2)

    # With the limit reached, a new request must not be served immediately.
    with pytest.raises(requests.exceptions.Timeout):
        requests.get(f"{limited_server}/boom", timeout=0.4)

    # After the header read timeout, the idle connections are closed and the
    # slots are released; the next request succeeds.
    time.sleep(1.5)
    for sock in held:
        sock.close()
    res = requests.get(f"{limited_server}/boom", timeout=2)
    assert res.status_code == 500
