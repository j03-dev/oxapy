import requests


def test_csrf_ajax_accepts_signed_cookie_header(oxapy_server):
    session = requests.Session()
    base = oxapy_server
    get_res = session.get(f"{base}/tpl/csrf-auto")
    assert get_res.status_code == 200
    signed = session.cookies.get("csrf_token")
    assert signed and "." in signed

    res = session.post(
        f"{base}/csrf-submit",
        headers={"X-CSRF-Token": signed, "Cookie": f"csrf_token={signed}"},
    )
    assert res.status_code == 200
    assert res.json() == {"ok": True}


def test_csrf_accepts_unsigned_token_in_header_and_form(oxapy_server):
    session = requests.Session()
    base = oxapy_server
    get_res = session.get(f"{base}/tpl/csrf-auto")
    signed = session.cookies.get("csrf_token")
    token = signed.split(".", 1)[0]

    res = session.post(
        f"{base}/csrf-submit",
        headers={"X-CSRF-Token": token, "Cookie": f"csrf_token={signed}"},
    )
    assert res.status_code == 200

    res = session.post(
        f"{base}/csrf-submit",
        data={"_csrf_token": token},
        headers={"Cookie": f"csrf_token={signed}"},
    )
    assert res.status_code == 200


def test_csrf_rejects_missing_or_invalid_token(oxapy_server):
    base = oxapy_server
    session = requests.Session()
    session.get(f"{base}/tpl/csrf-auto")
    signed = session.cookies.get("csrf_token")

    res = session.post(
        f"{base}/csrf-submit",
        headers={"Cookie": f"csrf_token={signed}"},
    )
    assert res.status_code == 403

    res = session.post(
        f"{base}/csrf-submit",
        headers={
            "X-CSRF-Token": "invalid",
            "Cookie": f"csrf_token={signed}",
        },
    )
    assert res.status_code == 403

    res = session.post(
        f"{base}/csrf-submit",
        data={"_csrf_token": "invalid-é"},
        headers={"Cookie": f"csrf_token={signed}"},
    )
    assert res.status_code == 403


def test_get_cookie_skips_malformed_cookie_segments(oxapy_server):
    res = requests.get(
        f"{oxapy_server}/api/v1/cookie", headers={"Cookie": "broken; target=hello"}
    )
    assert res.status_code == 200
    assert res.json()["value"] == "hello"


def test_invalid_typed_path_param_returns_400(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/items/42")
    assert res.status_code == 200
    assert res.json()["id"] == 42

    res = requests.get(f"{oxapy_server}/api/v1/items/not-an-int")
    assert res.status_code == 400
