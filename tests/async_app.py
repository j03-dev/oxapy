import asyncio
import sys

from oxapy import CsrfProtect, Oxapy, Router, Session, get, post


@get("/health")
async def health(_request):
    return {"message": "ok"}


@get("/slow")
async def slow(_request):
    await asyncio.sleep(0.5)
    return {"message": "slow"}


@get("/session")
async def session_view(request):
    visits = request.session.get("visits", 0) + 1
    request.session["visits"] = visits
    return {"visits": visits}


@get("/csrf")
async def csrf_view(request):
    return {"token": request.csrf_token}


@post("/csrf")
async def csrf_submit(_request):
    return {"ok": True}


@get("/both")
async def both_view(request):
    request.session["both"] = True
    return {"token": request.csrf_token}


@post("/both")
async def both_submit(request):
    return {"ok": True, "both": request.session.get("both")}


async def main(port):
    session_router = (
        Router().middleware(Session(b"async-session-secret")).route(session_view)
    )
    csrf_router = (
        Router()
        .middleware(CsrfProtect(secret=b"async-csrf-secret"))
        .routes([csrf_view, csrf_submit])
    )
    both_router = (
        Router()
        .middleware(Session(b"async-session-secret"))
        .middleware(CsrfProtect(secret=b"async-csrf-secret"))
        .routes([both_view, both_submit])
    )
    app = (
        Oxapy(("127.0.0.1", port))
        .attach(Router().routes([health, slow]))
        .attach(session_router)
        .attach(csrf_router)
        .attach(both_router)
    )
    await app.async_mode().run()


if __name__ == "__main__":
    asyncio.run(main(int(sys.argv[1])))
