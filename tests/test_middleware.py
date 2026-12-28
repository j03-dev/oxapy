import threading
import time

import pytest
import requests

from oxapy import Oxapy, Router, get


@get("/before")
def before_handler(request):
    return {"trace": getattr(request, "trace", None)}


@get("/after-a")
def after_a_handler(request):
    return {"trace": request.trace}


@get("/after")
def after_handler(request):
    return {"trace": request.trace}


@get("/after/{name}")
def after_param_handler(request, name):
    return {"name": name, "trace": request.trace}


def mw_a(request, next, **kw):
    request.trace = ["a"]
    return next(request, **kw)


def mw_b(request, next, **kw):
    request.trace.append("b")
    return next(request, **kw)


def main():
    router = (
        Router()
        .route(before_handler)
        .middleware(mw_a)
        .route(after_a_handler)
        .middleware(mw_b)
        .routes([after_handler, after_param_handler])
    )
    app = Oxapy(("127.0.0.1", 9996))
    app.attach(router).run()


@pytest.fixture(scope="module")
def middleware_server():
    thread = threading.Thread(target=main, daemon=True)
    thread.start()
    base = "http://127.0.0.1:9996"
    deadline = time.time() + 5
    while time.time() < deadline:
        try:
            requests.get(f"{base}/before", timeout=0.2)
            break
        except requests.RequestException:
            time.sleep(0.05)
    yield base


def test_route_registered_before_middleware_has_no_middleware(middleware_server):
    res = requests.get(f"{middleware_server}/before")
    assert res.status_code == 200
    assert res.json()["trace"] is None


def test_route_between_middlewares_only_runs_preceding_middleware(middleware_server):
    res = requests.get(f"{middleware_server}/after-a")
    assert res.status_code == 200
    assert res.json()["trace"] == ["a"]


def test_middleware_runs_in_registration_order(middleware_server):
    res = requests.get(f"{middleware_server}/after")
    assert res.status_code == 200
    assert res.json()["trace"] == ["a", "b"]


def test_route_params_flow_through_middleware_chain(middleware_server):
    res = requests.get(f"{middleware_server}/after/Alice")
    assert res.status_code == 200
    assert res.json() == {"name": "Alice", "trace": ["a", "b"]}
