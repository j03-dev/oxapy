import os

import oxapy


def _scheduled_watch(monkeypatch, app):
    scheduled = {}

    class Worker:
        def __init__(self):
            self.poll_count = 0

        def poll(self):
            self.poll_count += 1
            if self.poll_count == 1:
                raise KeyboardInterrupt
            return None

        def terminate(self):
            pass

        def wait(self, timeout):
            pass

    class Observer:
        def schedule(self, handler, path, recursive):
            scheduled["path"] = path
            scheduled["recursive"] = recursive

        def start(self):
            pass

        def stop(self):
            pass

        def join(self):
            pass

    monkeypatch.setattr(oxapy.subprocess, "Popen", lambda *args, **kwargs: Worker())
    monkeypatch.setattr(oxapy, "Observer", Observer)

    app._run_supervisor(1, reload=True)
    return scheduled


def test_reload_watches_absolute_directory(monkeypatch, tmp_path):
    work_dir = tmp_path / "work"
    (work_dir / "app").mkdir(parents=True)
    monkeypatch.chdir(work_dir)

    scheduled = _scheduled_watch(
        monkeypatch, oxapy.Oxapy(("127.0.0.1", 0)).set_watch_dir("app")
    )

    assert scheduled["path"] == os.path.abspath("app")
    assert scheduled["recursive"] is True


def test_reload_resolves_symlink_before_parent(monkeypatch, tmp_path):
    work_dir = tmp_path / "work"
    target_dir = tmp_path / "external" / "app" / "sub"
    work_dir.mkdir()
    target_dir.mkdir(parents=True)
    (work_dir / "link").symlink_to(target_dir, target_is_directory=True)
    monkeypatch.chdir(work_dir)

    watch_dir = os.path.join("link", os.pardir)
    scheduled = _scheduled_watch(
        monkeypatch, oxapy.Oxapy(("127.0.0.1", 0)).set_watch_dir(watch_dir)
    )

    assert scheduled["path"] == os.path.realpath(watch_dir)
    assert scheduled["path"] == str(target_dir.parent)
    assert scheduled["recursive"] is True