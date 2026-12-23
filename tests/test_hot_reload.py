import os

import oxapy


def test_reload_watches_absolute_directory(monkeypatch):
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

    oxapy.Oxapy(("127.0.0.1", 0))._run_supervisor(1, reload=True)

    assert scheduled["path"] == os.path.abspath(".")
    assert scheduled["recursive"] is True