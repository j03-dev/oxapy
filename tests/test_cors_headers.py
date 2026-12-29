import threading
import time

import pytest
import requests

from oxapy import Cors, Oxapy, Router, get


@get("/ping")
def ping(_request):
    return {"message": "pong"}


def _serve(port, origins, allow_credentials):
    cors = Cors()
    cors.origins = origins
    cors.allow_credentials = allow_credentials
    app = Oxapy(("127.0.0.1", port))
    app.cors(cors)
    router = Router().route(ping)
    app.attach(router).run()


@pytest.fixture(scope="module")
def cors_servers():
    configs = {
        "multi": (9994, ["https://a.example", "https://b.example"], True),
        "wildcard_creds": (9993, ["*"], True),
        "wildcard_no_creds": (9992, ["*"], False),
    }
    for port, origins, creds in configs.values():
        threading.Thread(
            target=_serve, args=(port, origins, creds), daemon=True
        ).start()

    bases = {}
    for name, (port, _, _) in configs.items():
        base = f"http://127.0.0.1:{port}"
        deadline = time.time() + 5
        while time.time() < deadline:
            try:
                requests.get(f"{base}/ping", timeout=0.2)
                break
            except requests.RequestException:
                time.sleep(0.05)
        bases[name] = base
    return bases


def test_multi_origin_echoes_matching_origin(cors_servers):
    res = requests.get(
        f"{cors_servers['multi']}/ping",
        headers={"Origin": "https://b.example"},
    )
    assert res.status_code == 200
    assert res.headers["Access-Control-Allow-Origin"] == "https://b.example"
    assert "Origin" in res.headers.get("Vary", "")


def test_multi_origin_rejects_unknown_origin(cors_servers):
    res = requests.get(
        f"{cors_servers['multi']}/ping",
        headers={"Origin": "https://evil.example"},
    )
    assert res.status_code == 200
    assert "Access-Control-Allow-Origin" not in res.headers
    assert "Origin" in res.headers.get("Vary", "")


def test_preflight_echoes_matching_origin(cors_servers):
    res = requests.options(
        f"{cors_servers['multi']}/ping",
        headers={
            "Origin": "https://a.example",
            "Access-Control-Request-Method": "GET",
        },
    )
    assert res.status_code == 204
    assert res.headers["Access-Control-Allow-Origin"] == "https://a.example"
    assert "Origin" in res.headers.get("Vary", "")


def test_wildcard_with_credentials_echoes_origin(cors_servers):
    res = requests.get(
        f"{cors_servers['wildcard_creds']}/ping",
        headers={"Origin": "https://app.example"},
    )
    assert res.headers["Access-Control-Allow-Origin"] == "https://app.example"
    assert res.headers["Access-Control-Allow-Credentials"] == "true"
    assert "Origin" in res.headers.get("Vary", "")


def test_wildcard_without_credentials_uses_star(cors_servers):
    res = requests.get(
        f"{cors_servers['wildcard_no_creds']}/ping",
        headers={"Origin": "https://app.example"},
    )
    assert res.headers["Access-Control-Allow-Origin"] == "*"
    assert "Access-Control-Allow-Credentials" not in res.headers
    assert "Vary" not in res.headers
