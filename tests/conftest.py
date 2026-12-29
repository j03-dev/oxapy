from oxapy import (
    Oxapy,
    Router,
    get,
    post,
    static_file,
    FileStreaming,
    Status,
    Response,
    Redirect,
    CsrfProtect,
    render,
    templating,
)
import threading
import pytest
from pathlib import Path


# App State
class AppState:
    def __init__(self):
        self.counter = 0


# Middleware
def auth_middleware(request, next, **kw):
    if "authorization" not in request.headers:
        return Status.UNAUTHORIZED
    request.user_name = "John Does"
    return next(request, **kw)


# Handlers
@get("/hello/{name}")
def hello(_request, name):
    return Response({"message": f"Hello, {name}!"})


@get("/count")
def count_handler(request):
    app_data = request.app_data
    app_data.counter += 1
    return {"count": app_data.counter}


@get("/query")
def query_handler(request):
    param = request.query.get("param", "default")
    return {"param": param}


@post("/form")
def form(request):
    input_form = request.form
    return {"username": input_form["username"], "email": input_form["email"]}


@get("/protected")
def protected_handler(request):
    return f"Hello, {request.user_name}!"


@get("/ping")
def ping(_request):
    return {"message": "pong"}


@post("/ping")
def ping_post(request):
    body = request.json()
    return {"message": "pong", "body": body}


@post("/echo")
def echo(request):
    return {"echo": request.json()}


@get("/redirect")
def redirect_handler(_request):
    return Redirect("/api/v1/ping")


@post("/upload")
def upload_handler(request):
    files_info = {}
    for name, file in request.files.items():
        files_info[name] = {
            "filename": file.name,
            "content_type": file.content_type,
            "size": len(file.content),
        }
    return {"files": files_info, "form": dict(request.form)}


@get("/error")
def error_handler(_request):
    return Status.INTERNAL_SERVER_ERROR


@post("/csrf-submit")
def csrf_submit(request):
    return {"ok": True}


@get("/cookie")
def cookie_handler(request):
    return {"value": request.get_cookie("target")}


@get("/items/{item_id:int}")
def item_handler(request, item_id):
    return {"id": item_id}


TRANSLATIONS = {"fr": {"hello": "Bonjour"}}


def translate(context, key: str = "") -> str:
    lang = context.get("lang", "fr")
    if not key:
        return ""
    if lang == "en":
        return key
    return TRANSLATIONS.get(lang, {}).get(key, key)


def badge() -> str:
    return "<b>ok</b>"


@get("/tpl/csrf-auto")
def tpl_csrf_auto(request):
    return render(request, "csrf.html")


@get("/tpl/csrf-context")
def tpl_csrf_context(request):
    return render(request, "csrf.html", {"csrf_token": "ctx-token"})


@get("/tpl/csrf-explicit")
def tpl_csrf_explicit(request):
    return render(request, "csrf_explicit.html", {"custom": "explicit-token"})


@get("/tpl/csrf-escape")
def tpl_csrf_escape(request):
    return render(request, "csrf.html", {"csrf_token": '"><script>'})


@get("/tpl/translate")
def tpl_translate(request):
    return render(request, "translate.html", {"lang_var": "fr"})


@get("/tpl/translate-en")
def tpl_translate_en(request):
    return render(request, "translate.html", {"lang_var": "en"})


@get("/tpl/safe")
def tpl_safe(request):
    return render(request, "safe.html")


def main(static_dir: Path):
    @get("/stream")
    def stream_handler(_request):
        return FileStreaming(str(static_dir / "index.html"), content_type="text/html")

    template = templating.Template()
    template.register_function("_t", translate, pass_context=True)
    template.register_function("badge", badge, safe=True)
    template.register_function("escaped", badge)
    template.load(str(static_dir / "templates" / "*.html"))

    csrf_router = (
        Router()
        .middleware(CsrfProtect(secret=b"test-secret"))
        .routes([tpl_csrf_auto, csrf_submit])
    )
    template_router = Router().routes(
        [
            tpl_csrf_context,
            tpl_csrf_explicit,
            tpl_csrf_escape,
            tpl_translate,
            tpl_translate_en,
            tpl_safe,
        ]
    )

    (
        Oxapy(("127.0.0.1", 9999))
        .app_data(AppState())
        .template(template)
        .attach(
            Router("/api/v1")
            .routes(
                [
                    ping,
                    ping_post,
                    echo,
                    upload_handler,
                    count_handler,
                    form,
                    hello,
                    query_handler,
                    redirect_handler,
                    error_handler,
                    cookie_handler,
                    item_handler,
                    static_file("/static", str(static_dir)),
                    stream_handler,
                ]
            )
            .middleware(auth_middleware)
            .route(protected_handler)
        )
        .attach(csrf_router)
        .attach(template_router)
        .run()
    )


@pytest.fixture(scope="session")
def static_files_dir(tmp_path_factory):
    static_dir = tmp_path_factory.mktemp("static_test")
    (static_dir / "index.html").write_text("<h1>Hello from static file</h1>")

    templates = static_dir / "templates"
    templates.mkdir()
    (templates / "csrf.html").write_text("{{ csrf_input() }}")
    (templates / "csrf_explicit.html").write_text(
        "{{ csrf_input(csrf_token=custom) }}"
    )
    (templates / "translate.html").write_text(
        '{% set lang = lang_var %}{{ _t(key="hello") }}'
    )
    (templates / "safe.html").write_text("{{ badge() }}|{{ escaped() }}")
    return static_dir


@pytest.fixture(scope="session")
def oxapy_server(static_files_dir):
    """Run a mock Oxapy HTTP server for integration tests."""
    import time

    import requests

    thread = threading.Thread(target=lambda: main(static_files_dir), daemon=True)
    thread.start()
    base = "http://127.0.0.1:9999"
    deadline = time.time() + 5
    while time.time() < deadline:
        try:
            requests.get(f"{base}/api/v1/ping", timeout=0.2)
            break
        except requests.RequestException:
            time.sleep(0.05)
    yield base
