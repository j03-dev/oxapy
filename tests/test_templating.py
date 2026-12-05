import re

import requests


def test_csrf_input_reads_context_variable(oxapy_server):
    res = requests.get(f"{oxapy_server}/tpl/csrf-context")
    assert res.status_code == 200
    assert '<input type="hidden" name="_csrf_token" value="ctx-token">' in res.text
    assert "&lt;input" not in res.text


def test_csrf_input_reads_injected_token(oxapy_server):
    res = requests.get(f"{oxapy_server}/tpl/csrf-auto")
    assert res.status_code == 200
    match = re.search(
        r'<input type="hidden" name="_csrf_token" value="([^"]+)">', res.text
    )
    assert match is not None
    assert match.group(1)
    assert "&lt;input" not in res.text


def test_csrf_input_explicit_argument(oxapy_server):
    res = requests.get(f"{oxapy_server}/tpl/csrf-explicit")
    assert res.status_code == 200
    assert (
        '<input type="hidden" name="_csrf_token" value="explicit-token">'
        in res.text
    )


def test_csrf_input_escapes_token(oxapy_server):
    res = requests.get(f"{oxapy_server}/tpl/csrf-escape")
    assert res.status_code == 200
    assert "<script>" not in res.text


def test_translate_reads_lang_from_context(oxapy_server):
    res = requests.get(f"{oxapy_server}/tpl/translate")
    assert res.status_code == 200
    assert "Bonjour" in res.text


def test_translate_reads_lang_from_set(oxapy_server):
    res = requests.get(f"{oxapy_server}/tpl/translate-en")
    assert res.status_code == 200
    assert "hello" in res.text


def test_safe_flag_disables_autoescape(oxapy_server):
    res = requests.get(f"{oxapy_server}/tpl/safe")
    assert res.status_code == 200
    assert "<b>ok</b>" in res.text
    assert "&lt;b&gt;ok&lt;/b&gt;" in res.text
