import requests


def test_static_file_has_etag_and_content_length(oxapy_server, static_files_dir):
    (static_files_dir / "big.txt").write_bytes(b"x" * 200_000)

    res = requests.get(f"{oxapy_server}/api/v1/static/big.txt")
    assert res.status_code == 200
    assert res.content == b"x" * 200_000
    assert res.headers["Content-Length"] == "200000"
    assert "ETag" in res.headers
    assert "text/plain" in res.headers["Content-Type"]


def test_static_file_etag_returns_304(oxapy_server, static_files_dir):
    (static_files_dir / "cached.txt").write_text("cached")

    first = requests.get(f"{oxapy_server}/api/v1/static/cached.txt")
    assert first.status_code == 200
    etag = first.headers["ETag"]

    second = requests.get(
        f"{oxapy_server}/api/v1/static/cached.txt",
        headers={"If-None-Match": etag},
    )
    assert second.status_code == 304
    assert second.content == b""

    mismatch = requests.get(
        f"{oxapy_server}/api/v1/static/cached.txt",
        headers={"If-None-Match": '"does-not-match"'},
    )
    assert mismatch.status_code == 200
    assert mismatch.text == "cached"


def test_static_file_etag_changes_after_modification(oxapy_server, static_files_dir):
    path = static_files_dir / "changing.txt"
    path.write_text("version-1")
    first = requests.get(f"{oxapy_server}/api/v1/static/changing.txt")
    etag1 = first.headers["ETag"]

    path.write_text("version-2-longer")
    second = requests.get(f"{oxapy_server}/api/v1/static/changing.txt")
    etag2 = second.headers["ETag"]
    assert etag1 != etag2
    assert second.text == "version-2-longer"


def test_file_streaming_route(oxapy_server):
    res = requests.get(f"{oxapy_server}/api/v1/stream")
    assert res.status_code == 200
    assert res.text == "<h1>Hello from static file</h1>"
    assert res.headers["Content-Type"] == "text/html"
    assert int(res.headers["Content-Length"]) == len(res.content)
