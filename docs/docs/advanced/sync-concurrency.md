# Sync Handler Concurrency (Design)

By default, synchronous handlers run one at a time per server event loop. This
keeps the current programming model safe — shared state such as
`request.app_data.counter += 1` or module globals cannot race — but one slow
blocking call (for example a synchronous database driver) delays every other
request in that process.

## Proposed: opt-in handler thread pool

Add an explicit, opt-in configuration:

```python
server.sync_workers(4)   # default: 1 (current sequential behaviour)
```

- Synchronous handlers are dispatched onto a bounded pool instead of being
  awaited sequentially in `process_requests`.
- The pool is bounded by a semaphore together with the existing request
  channel capacity, so queued requests (and their buffered bodies) cannot grow
  without limit.
- Async handlers (`async def`) keep using the existing Tokio task model and are
  unaffected.

## Caveats that must be documented

- The Python GIL still serializes pure-Python bytecode; concurrency is gained
  while handlers block in C extensions that release the GIL (database drivers,
  socket/file I/O).
- Free-threaded Python builds (3.13+/3.14t) remove the GIL entirely, so shared
  Python state becomes genuinely parallel and needs explicit synchronization.
- Mutable shared state (`app_data`, module globals) can race once more than one
  handler executes concurrently. Users must opt in and protect shared state.
- Python `threading.local` and per-thread state behave differently from the
  main event-loop thread; blocking libraries that require the main thread may
  not be safe.
- Response ordering on a single HTTP/1.1 connection is preserved because
  hyper still calls the service sequentially per connection.

## Rollout

1. Land as a design document only (no behaviour change).
2. Implement the opt-in pool with tests for bounded concurrency, backpressure,
   and default single-worker compatibility.
