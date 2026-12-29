import socket
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest
import requests

from tests.utils import Multipart


def test_ping_endpoint(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/ping")
    assert res.status_code == 200
    assert res.json()["message"] == "pong"
    assert "application/json" in res.headers["Content-Type"]

    body = {"foo": "bar"}
    res = requests.post(f"{oxapy_server}/api/v1/ping", json=body)
    assert res.status_code == 200
    assert res.json()["message"] == "pong"
    assert res.json()["body"] == body
    assert "application/json" in res.headers["Content-Type"]


def test_echo_endpoint(oxapy_server):
    payload = {"msg": "hello"}
    res = requests.post(f"{oxapy_server}/api/v1/echo", json=payload)
    assert res.status_code == 200
    assert res.json()["echo"] == payload
    assert "application/json" in res.headers["Content-Type"]


def test_path_parameter_endpoint(oxapy_server):
    name = "World"
    res = requests.get(f"{oxapy_server}/api/v1/hello/{name}")
    assert res.status_code == 200
    assert res.json()["message"] == f"Hello, {name}!"
    assert "application/json" in res.headers["Content-Type"]


def test_app_state_endpoint(oxapy_server):
    res1 = requests.get(f"{oxapy_server}/api/v1/count")
    assert res1.status_code == 200
    count1 = res1.json()["count"]

    res2 = requests.get(f"{oxapy_server}/api/v1/count")
    assert res2.status_code == 200
    count2 = res2.json()["count"]
    assert count2 == count1 + 1
    assert "application/json" in res2.headers["Content-Type"]


def test_query_string_endpoint(oxapy_server):
    param = "test_param"
    res = requests.get(f"{oxapy_server}/api/v1/query?param={param}")
    assert res.status_code == 200
    assert res.json()["param"] == param
    assert "application/json" in res.headers["Content-Type"]

    res_default = requests.get(f"{oxapy_server}/api/v1/query")
    assert res_default.status_code == 200
    assert res_default.json()["param"] == "default"


def test_static_file_serving(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/static/index.html")
    assert res.status_code == 200
    assert res.text == "<h1>Hello from static file</h1>"
    assert "text/html" in res.headers["Content-Type"]


def test_static_file_not_found(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/static/nonexistent.html")
    assert res.status_code == 404


def test_form(oxapy_server):
    form_data = {"username": "John Does", "email": "johndoes@email.com"}
    multipart = Multipart(form_data)
    res = requests.post(
        f"{oxapy_server}/api/v1/form", data=multipart.data, headers=multipart.headers
    )
    assert res.status_code == 200
    assert res.json() == form_data


def test_urlencoded_form(oxapy_server):
    form_data = {"username": "John Does", "email": "johndoes@email.com"}
    res = requests.post(
        f"{oxapy_server}/api/v1/form",
        data=form_data,
        headers={"Content-Type": "application/x-www-form-urlencoded"},
    )
    assert res.status_code == 200
    assert res.json() == form_data


def test_multipart_file_upload(oxapy_server):
    res = requests.post(
        f"{oxapy_server}/api/v1/upload",
        files={"document": ("hello.txt", b"Hello, World!", "text/plain")},
        data={"description": "test file"},
    )
    assert res.status_code == 200
    data = res.json()
    assert data["files"]["document"]["filename"] == "hello.txt"
    assert data["files"]["document"]["content_type"] == "text/plain"
    assert data["files"]["document"]["size"] == 13
    assert data["form"]["description"] == "test file"


def test_protected_route_unauthorized(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/protected")
    assert res.status_code == 401


def test_protected_route_authorized(oxapy_server):
    headers = {"Authorization": "Bearer some_token"}
    res = requests.get(f"{oxapy_server}/api/v1/protected", headers=headers)
    assert res.status_code == 200
    assert res.text == "Hello, John Does!"


def test_not_found_endpoint(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/nonexistent")
    assert res.status_code == 404


def test_method_not_allowed_returns_404(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/echo")
    assert res.status_code == 404


def test_redirect_endpoint(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/redirect", allow_redirects=False)
    assert res.status_code == 301
    assert "location" in res.headers


def test_error_response(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/error")
    assert res.status_code == 500


@pytest.fixture(scope="module")
def async_server():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    proc = subprocess.Popen(
        [sys.executable, str(Path(__file__).with_name("async_app.py")), str(port)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    base_url = f"http://127.0.0.1:{port}"
    deadline = time.time() + 5
    try:
        while time.time() < deadline:
            if proc.poll() is not None:
                pytest.fail("async server exited during startup")
            try:
                if requests.get(f"{base_url}/health", timeout=0.2).status_code == 200:
                    break
            except requests.RequestException:
                pass
            time.sleep(0.05)
        else:
            pytest.fail("async server did not start")
        yield base_url
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def test_async_handlers_run_concurrently(async_server):
    def hit(_):
        return requests.get(f"{async_server}/slow", timeout=15)

    start = time.perf_counter()
    with ThreadPoolExecutor(max_workers=20) as pool:
        responses = list(pool.map(hit, range(20)))
    elapsed = time.perf_counter() - start

    assert all(response.status_code == 200 for response in responses)
    assert elapsed < 2.0, f"20 async handlers took {elapsed:.2f}s"


def test_async_session_middleware(async_server):
    first = requests.get(f"{async_server}/session")
    assert first.status_code == 200
    assert first.json() == {"visits": 1}
    signed = first.cookies.get("session")
    assert signed

    second = requests.get(
        f"{async_server}/session",
        headers={"Cookie": f"session={signed}"},
    )
    assert second.status_code == 200
    assert second.json() == {"visits": 2}
    assert second.cookies.get("session")


def test_async_csrf_middleware(async_server):
    get_res = requests.get(f"{async_server}/csrf")
    assert get_res.status_code == 200
    token = get_res.json()["token"]
    signed = get_res.cookies.get("csrf_token")
    assert signed

    accepted = requests.post(
        f"{async_server}/csrf",
        headers={"X-CSRF-Token": token, "Cookie": f"csrf_token={signed}"},
    )
    assert accepted.status_code == 200
    assert accepted.json() == {"ok": True}
    assert accepted.cookies.get("csrf_token")

    rejected = requests.post(f"{async_server}/csrf")
    assert rejected.status_code == 403


def test_async_chained_session_and_csrf_middleware(async_server):
    get_res = requests.get(f"{async_server}/both")
    assert get_res.status_code == 200
    token = get_res.json()["token"]
    csrf_signed = get_res.cookies.get("csrf_token")
    session_signed = get_res.cookies.get("session")
    assert csrf_signed
    assert session_signed

    accepted = requests.post(
        f"{async_server}/both",
        headers={
            "X-CSRF-Token": token,
            "Cookie": f"csrf_token={csrf_signed}; session={session_signed}",
        },
    )
    assert accepted.status_code == 200
    assert accepted.json() == {"ok": True, "both": True}
