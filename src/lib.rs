#![allow(unused_variables, non_snake_case)]

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use cors::{Cors, CorsConfig};
use exceptions::{BadRequestError, ForbiddenError, IntoPyException, NotFoundError};
use http_body_util::BodyExt;
use hyper_util::rt::{TokioExecutor, TokioTimer};
use hyper_util::server::conn::auto;
use into_response::convert_to_response;
use multipart::File;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBytes, PyDict, PyInt, PyString};
use pyo3_async_runtimes::TaskLocals;
use pyo3_async_runtimes::tokio::{future_into_py, get_current_locals, into_future, scope};
use pyo3_stub_gen::derive::*;
use regex::Regex;
use request::{Request, RequestBuilder};
use response::{FileStreaming, Redirect, Response, ResponseBody, stream_file};
use routing::*;
use status::Status;
use templating::Template;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{
    Semaphore,
    mpsc::{Receiver, Sender, channel},
    oneshot,
};
use tokio::task::JoinSet;
use unicode_normalization::UnicodeNormalization;

mod cors;
#[macro_use]
mod exceptions;
mod into_response;
mod json;
mod jwt;
mod middleware;
mod multipart;
mod request;
mod response;
mod routing;
mod serializer;
mod status;
mod templating;

pyo3_stub_gen::define_stub_info_gatherer!(stub_info);

const DEFAULT_MAX_CONNECTIONS: usize = 1024;
const DEFAULT_MAX_BODY_SIZE: usize = 10 * 1024 * 1024;
const DEFAULT_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

struct ProcessRequest {
    match_route: Option<OwnedMatchRoute>,
    request: Request,
    response_sender: oneshot::Sender<Response>,
    cors: Option<Arc<CorsConfig>>,
    wrapper: Option<Arc<Py<PyAny>>>,
}

#[derive(Clone)]
struct Context {
    app_data: Option<Arc<Py<PyAny>>>,
    request_sender: Sender<ProcessRequest>,
    routers: Vec<Arc<Router>>,
    template: Option<Arc<Template>>,
    wrapper: Option<Arc<Py<PyAny>>>,
    cors: Option<Arc<CorsConfig>>,
    max_body_size: usize,
    header_read_timeout: Duration,
}

struct ShutDownSignal {
    rx: tokio::sync::watch::Receiver<u64>,
    generation: u64,
}

impl ShutDownSignal {
    fn new() -> PyResult<Self> {
        // Install the Ctrl-C handler only once per process so that multiple
        // HttpServer instances can be created in the same process. The sender
        // stores an incrementing generation so every server sees each signal
        // once and a server started after a previous shutdown still runs.
        static INIT_LOCK: Mutex<()> = Mutex::new(());
        static SHUTDOWN: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();

        {
            let _guard = INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if SHUTDOWN.get().is_none() {
                let (tx, _rx) = tokio::sync::watch::channel(0u64);
                let signal_tx = tx.clone();
                ctrlc::set_handler(move || {
                    println!("\nShutting Down...");
                    signal_tx.send_modify(|generation| {
                        *generation = generation.wrapping_add(1);
                    });
                })
                .into_py_exception()?;
                let _ = SHUTDOWN.set(tx);
            }
        }

        let tx = SHUTDOWN.get().expect("shutdown sender initialized");
        let generation = *tx.borrow();
        let rx = tx.subscribe();
        Ok(Self { rx, generation })
    }

    async fn wait(&mut self) {
        if *self.rx.borrow_and_update() != self.generation {
            return;
        }
        loop {
            if self.rx.changed().await.is_err() {
                return;
            }
            if *self.rx.borrow_and_update() != self.generation {
                return;
            }
        }
    }
}

/// Tracks in-flight requests and the last activity time of a connection so an
/// idle HTTP/2 (or HTTP/1 keep-alive) connection releases its admission permit.
struct ConnectionActivity {
    last_activity: Mutex<Instant>,
    in_flight: AtomicUsize,
}

impl ConnectionActivity {
    fn new() -> Self {
        Self {
            last_activity: Mutex::new(Instant::now()),
            in_flight: AtomicUsize::new(0),
        }
    }

    fn touch(&self) {
        *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    fn enter(self: &Arc<Self>) -> ActivityGuard {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.touch();
        ActivityGuard(Arc::clone(self))
    }

    fn idle_for(&self) -> Duration {
        self.last_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    fn is_idle(&self) -> bool {
        self.in_flight.load(Ordering::SeqCst) == 0
    }
}

struct ActivityGuard(Arc<ConnectionActivity>);

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.0.touch();
    }
}

async fn idle_timeout(activity: Arc<ConnectionActivity>, timeout: Duration) {
    loop {
        let remaining = if activity.is_idle() {
            let elapsed = activity.idle_for();
            if elapsed >= timeout {
                return;
            }
            timeout.saturating_sub(elapsed)
        } else {
            timeout
        };
        tokio::time::sleep(remaining.max(Duration::from_millis(10))).await;
    }
}

/// HTTP Server for handling web requests.
///
/// The HttpServer is the main entry point for creating web applications with OxAPY.
/// It manages routers, middleware, templates, sessions, and other components.
///
/// Args:
///     addr (tuple): A tuple containing the IP address and port to bind to.
///
/// Returns:
///     HttpServer: A new server instance.
///
/// Example:
/// ```python
/// from oxapy import HttpServer, Router, get, post
///
/// # Create a server on localhost port 8000
/// app = HttpServer(("127.0.0.1", 8000))
///
/// # Create a router
/// router = Router()
///
/// # Define route handlers using decorators
/// @get("/")
/// def home(request):
///     return "Hello, World!"
///
/// @get("/users/{user_id}")
/// def get_user(request, user_id: int):
///     return {"user_id": user_id, "name": f"User {user_id}"}
///
/// @post("/api/data")
/// def create_data(request):
///     # Access JSON data from the request
///     data = request.json()
///     return {"status": "success", "received": data}
///
/// # Register the routes with the router
/// router.routes([home, get_user, create_data])
///
/// # Attach the router to the server
/// app.attach(router)
///
/// # Run the server
/// app.run()
///     ```
#[gen_stub_pyclass]
#[pyclass(from_py_object, subclass)]
#[derive(Clone)]
struct HttpServer {
    addr: SocketAddr,
    app_data: Option<Arc<Py<PyAny>>>,
    wrapper: Option<Arc<Py<PyAny>>>,
    channel_capacity: usize,
    cors: Option<Arc<CorsConfig>>,
    is_async: bool,
    routers: Vec<Arc<Router>>,
    max_connections: Arc<Semaphore>,
    max_body_size: usize,
    header_read_timeout: Duration,
    template: Option<Arc<Template>>,
    running: Arc<AtomicBool>,
}

#[gen_stub_pyclass]
#[pyclass(subclass, extends=HttpServer)]
struct Oxapy;

#[gen_stub_pymethods]
#[pymethods]
impl Oxapy {
    #[new]
    #[gen_stub(override_return_type(type_repr = "typing_extensions.Self", imports = ("typing_extensions",)))]
    fn new(addr: (String, u16)) -> PyClassInitializer<Self> {
        todo!("dummy init")
    }

    #[pyo3(signature=(reload = false, processes = None, workers = None))]
    fn run(&self, reload: bool, processes: Option<usize>, workers: Option<usize>) -> Py<PyAny> {
        todo!("dummy fonction")
    }

    fn set_patterns(&self, p: Vec<String>) -> PyRef<'_, Self> {
        todo!("dummy set_pattern method")
    }

    fn set_watch_dir(&self, dir: &str) -> PyRef<'_, Self> {
        todo!("dummy set_watch_dir fonction")
    }
}

#[gen_stub_pymethods]
#[pymethods]
impl HttpServer {
    /// Create a new instance of HttpServer.
    ///
    /// Args:
    ///     addr (tuple): A tuple containing (ip_address: str, port: int)
    ///
    /// Returns:
    ///     HttpServer: A new server instance ready to be configured.
    ///
    /// Example:
    /// ```python
    /// server = HttpServer(("127.0.0.1", 5555))
    /// ```
    #[new]
    #[gen_stub(override_return_type(type_repr = "typing_extensions.Self", imports = ("typing_extensions",)))]
    fn new(addr: (String, u16)) -> PyResult<Self> {
        let (ip, port) = addr;
        Ok(Self {
            addr: SocketAddr::new(ip.parse()?, port),
            app_data: None,
            wrapper: None,
            channel_capacity: 100,
            cors: None,
            is_async: false,
            routers: Vec::new(),
            max_connections: Arc::new(Semaphore::new(DEFAULT_MAX_CONNECTIONS)),
            max_body_size: DEFAULT_MAX_BODY_SIZE,
            header_read_timeout: DEFAULT_HEADER_READ_TIMEOUT,
            template: None,
            running: Arc::new(AtomicBool::new(true)),
        })
    }

    /// Set application-wide data that will be available to all request handlers.
    ///
    /// This is the perfect place to store shared resources like database connection pools,
    /// counters, or any other data that needs to be accessible across your application.
    ///
    /// Args:
    ///     app_data (any): Any Python object to be stored as application data.
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// from oxapy import get
    ///
    /// class AppState:
    ///     def __init__(self):
    ///         self.counter = 0
    ///         # You can store database connection pools here
    ///         self.db_pool = create_database_pool()
    ///
    /// app = HttpServer(("127.0.0.1", 5555))
    /// app.app_data(AppState())
    ///
    /// # Example of a handler that increments the counter
    /// @get("/counter")
    /// def increment_counter(request):
    ///     state = request.app_data
    ///     state.counter += 1
    ///     return {"count": state.counter}
    /// ```
    fn app_data(mut slf: PyRefMut<'_, Self>, app_data: Py<PyAny>) -> PyRefMut<'_, Self> {
        slf.app_data = Some(Arc::new(app_data));
        slf
    }

    /// Attach a router to the server.
    ///
    /// Multiple routers can be attached and are checked in order until a matching route is found.
    /// This is the recommended way to group routes with different middleware.
    ///
    /// Args:
    ///     router (Router): The router instance to attach.
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// from oxapy import Router, get, post
    ///
    /// @get("/")
    /// def hello(request):
    ///     return "Hello, World!"
    ///
    /// @get("/users/{user_id}")
    /// def get_user(request, user_id: int):
    ///     return f"User ID: {user_id}"
    ///
    /// @post("/api/data")
    /// def get_data(request):
    ///     return {"message": "Success", "data": [1, 2, 3]}
    ///
    /// router = Router()
    /// router.routes([hello, get_user, get_data])
    /// server.attach(router)
    /// ```
    fn attach(mut slf: PyRefMut<'_, Self>, router: Router) -> PyRefMut<'_, Self> {
        slf.routers.push(Arc::new(router));
        slf
    }

    /// Enable template rendering for the server.
    ///
    /// Args:
    ///     template (Template): An instance of Template for rendering HTML.
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// from oxapy import templating
    ///
    /// server.template(templating.Template())
    /// ```
    fn template(mut slf: PyRefMut<'_, Self>, template: Template) -> PyRefMut<'_, Self> {
        slf.template = Some(Arc::new(template));
        slf
    }

    /// Set up Cross-Origin Resource Sharing (CORS) for the server.
    ///
    /// Args:
    ///     cors (Cors): An instance of Cors with your desired CORS configuration.
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// cors = Cors()
    /// cors.origins = ["https://example.com"]
    /// server.cors(cors)
    /// ```
    fn cors(mut slf: PyRefMut<'_, Self>, cors: Cors) -> PyRefMut<'_, Self> {
        slf.cors = Some(Arc::new(CorsConfig::from(&cors)));
        slf
    }

    /// Set the maximum number of concurrent connections the server will handle.
    ///
    /// Args:
    ///     max_connections (int): Maximum number of concurrent connections.
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// server.max_connections(1000)
    /// ```
    fn max_connections(mut slf: PyRefMut<'_, Self>, max_connections: usize) -> PyRefMut<'_, Self> {
        slf.max_connections = Arc::new(Semaphore::new(max_connections));
        slf
    }

    /// Set the maximum allowed request body size in bytes.
    ///
    /// Requests whose body exceeds this limit are rejected with
    /// `413 Payload Too Large`. The limit is enforced while the body is
    /// streamed, so oversized chunked bodies are stopped as early as possible.
    ///
    /// Args:
    ///     max_body_size (int): Maximum body size in bytes. Default is 10 MB (10485760).
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// server.max_body_size(5 * 1024 * 1024)
    /// ```
    fn max_body_size(mut slf: PyRefMut<'_, Self>, max_body_size: usize) -> PyRefMut<'_, Self> {
        slf.max_body_size = max_body_size;
        slf
    }

    /// Set how long the server waits for a client to send request headers or
    /// the next frame of a request body.
    ///
    /// This also bounds idle keep-alive and HTTP/2 connections, which count
    /// toward `max_connections` while they remain open.
    ///
    /// Args:
    ///     seconds (int): Timeout in seconds. Default is 30.
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// server.header_read_timeout(15)
    /// ```
    fn header_read_timeout(mut slf: PyRefMut<'_, Self>, seconds: u64) -> PyRefMut<'_, Self> {
        slf.header_read_timeout = Duration::from_secs(seconds.max(1));
        slf
    }

    /// Set the internal channel capacity for handling requests.
    ///
    /// This is an advanced setting that controls how many pending requests
    /// can be buffered internally.
    ///
    /// Args:
    ///     channel_capacity (int): The channel capacity.
    ///
    /// Returns:
    ///     Self
    ///
    /// Example:
    /// ```python
    /// server.channel_capacity(200)
    /// ```
    fn channel_capacity(
        mut slf: PyRefMut<'_, Self>,
        channel_capacity: usize,
    ) -> PyRefMut<'_, Self> {
        slf.channel_capacity = channel_capacity;
        slf
    }

    /// Add a global wrapper (middleware) to the server.
    ///
    /// The wrapper is invoked with `(request, response)` after every handler.
    /// Its return value is converted like a handler's return value.
    ///
    /// Pipeline order: handler -> wrapper -> CORS.
    ///
    /// Args:
    ///     wrapper (callable): A function taking (request, response) as arguments.
    ///
    /// Returns:
    ///     Server: The server instance for method chaining.
    ///
    /// Example:
    /// ```python
    /// def global_middleware(request, response):
    ///     if response.status.code == 404:
    ///         return Response("<h1>Page Not Found</h1>", content_type="text/html")
    ///     return response
    ///
    /// server.wrap(global_middleware)
    /// ```
    fn wrap<'py>(
        mut slf: PyRefMut<'py, Self>,
        wrapper: Py<PyAny>,
        py: Python<'py>,
    ) -> PyRefMut<'py, Self> {
        slf.wrapper = Some(Arc::new(wrapper));
        slf
    }

    /// Enable asynchronous mode for the server.
    ///
    /// In asynchronous mode, request handlers can be asynchronous Python functions
    /// (i.e., defined with `async def`). This allows you to perform non-blocking
    /// I/O operations within your handlers.
    ///
    /// Returns:
    ///     HttpServer: A new HttpServer instance configured for asynchronous operation.
    ///
    /// Example:
    /// ```python
    /// import asyncio
    /// from oxapy import get, Router, HttpServer
    ///
    /// app = HttpServer(("127.0.0.1", 8000))
    /// router = Router()
    ///
    /// @get("/")
    /// async def home(request):
    ///     # Asynchronous operations are allowed here
    ///     data = await fetch_data_from_database()
    ///     return "Hello, World!"
    ///
    /// router.route(home)
    /// app.attach(router)
    ///
    /// async def main():
    ///     await app.async_mode().run()
    ///
    /// asyncio.run(main())
    /// ```
    fn async_mode(mut slf: PyRefMut<'_, Self>) -> PyRefMut<'_, Self> {
        slf.is_async = true;
        slf
    }

    /// Run the HTTP server.
    ///
    /// This starts the server and blocks until interrupted (e.g., with Ctrl+C).
    ///
    /// Args:
    ///     workers (int, optional): Number of worker threads to use. If not specified,
    ///                              the Tokio runtime will decide automatically.
    ///
    /// Returns:
    ///     None
    ///
    /// Example:
    /// ```python
    /// # Run with default number of workers
    /// server.run()
    ///
    /// # Or specify number of workers based on CPU count
    /// import multiprocessing
    /// workers = multiprocessing.cpu_count()
    /// server.run(workers)
    /// ```
    #[pyo3(signature=(workers=None))]
    fn run<'py>(&self, workers: Option<usize>, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let server = self.clone();
        if self.is_async {
            future_into_py(py, async move { server.run_server().await })
        } else {
            py.detach(move || block_on(server.run_server(), workers))?;
            Ok(py.None().into_bound(py))
        }
    }
}

fn create_listener(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = socket2::Socket::new(
        socket2::Domain::for_address(addr),
        socket2::Type::STREAM,
        None,
    )?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&addr.into())?;
    socket.listen(4096)?;
    socket.set_nonblocking(true)?;

    TcpListener::from_std(socket.into())
}

impl HttpServer {
    async fn run_server(&self) -> PyResult<()> {
        let listener = create_listener(self.addr)?;
        println!("Listening on {}", self.addr);
        let shutdown = ShutDownSignal::new()?;

        let (request_sender, request_receiver) = channel::<ProcessRequest>(self.channel_capacity);
        let ctx = Context {
            app_data: self.app_data.clone(),
            request_sender,
            routers: self.routers.clone(),
            template: self.template.clone(),
            wrapper: self.wrapper.clone(),
            cors: self.cors.clone(),
            max_body_size: self.max_body_size,
            header_read_timeout: self.header_read_timeout,
        };

        self.spawn_connection_handler(listener, Arc::new(ctx)).await;

        let locals = if self.is_async {
            Some(Python::attach(get_current_locals)?)
        } else {
            None
        };

        self.process_requests(locals, shutdown, request_receiver)
            .await
    }

    async fn spawn_connection_handler(&self, listener: TcpListener, ctx: Arc<Context>) {
        let running = self.running.clone();
        let max_connection = self.max_connections.clone();
        tokio::spawn(async move {
            while running.load(Ordering::SeqCst) {
                let permit = max_connection.clone().acquire_owned().await.unwrap();
                if let Ok((stream, _)) = listener.accept().await {
                    let _ = stream.set_nodelay(true);
                    let io = hyper_util::rt::TokioIo::new(stream);
                    Self::spawn_request_handler(io, ctx.clone(), permit);
                }
            }
        });
    }

    fn spawn_request_handler(
        io: hyper_util::rt::TokioIo<TcpStream>,
        ctx: Arc<Context>,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) {
        tokio::spawn(async move {
            // Keep the connection permit alive for the whole lifetime of the
            // connection, including keep-alive idle periods.
            let _permit = permit;
            let timeout = ctx.header_read_timeout;
            let activity = Arc::new(ConnectionActivity::new());
            let service_activity = Arc::clone(&activity);

            let mut builder = auto::Builder::new(TokioExecutor::new());
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(timeout);

            let service = hyper::service::service_fn(move |req| {
                let ctx = ctx.clone();
                let activity = Arc::clone(&service_activity);
                async move {
                    // Hold the activity guard while the request is processed and
                    // while its response body is being streamed, so an active
                    // request is never cut off by the idle-connection timeout.
                    let guard = activity.enter();
                    let origin = req
                        .headers()
                        .get(hyper::header::ORIGIN)
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned);
                    let result = match RequestBuilder::new(req)
                        .with_app_data(&ctx.app_data)
                        .with_template(&ctx.template)
                        .with_max_body_size(ctx.max_body_size)
                        .with_body_read_timeout(ctx.header_read_timeout)
                        .build()
                        .await
                    {
                        Ok(request) => request.process(ctx).await,
                        Err(err) => {
                            let mut response: Response = err.into();
                            if ctx.cors.is_some() {
                                response = response
                                    .apply_cors(&ctx.cors, origin.as_deref())
                                    .unwrap_or_else(Response::from);
                            }
                            response.try_into()
                        }
                    };
                    result.map(|response| {
                        let (parts, body) = response.into_parts();
                        let body = BodyExt::boxed(BodyExt::map_frame(body, move |frame| {
                            let _ = &guard;
                            frame
                        }));
                        hyper::Response::from_parts(parts, body)
                    })
                }
            });

            let connection = builder.serve_connection(io, service);
            tokio::select! {
                _ = connection => {}
                _ = idle_timeout(activity, timeout) => {}
            }
        });
    }

    async fn process_requests(
        &self,
        locals: Option<TaskLocals>,
        mut shutdown: ShutDownSignal,
        mut request_receiver: Receiver<ProcessRequest>,
    ) -> PyResult<()> {
        let mut batch = Vec::with_capacity(64);
        let mut tasks = JoinSet::new();
        loop {
            batch.clear();
            tokio::select! {
                n = request_receiver.recv_many(&mut batch, 64) => {
                    if n == 0 {
                        break;
                    }
                    for pr in batch.drain(..) {
                        if let Some(ref local) = locals {
                            let local = local.clone();
                            tasks.spawn(async move { scope(local, pr.respond(true)).await});
                        } else {
                            pr.respond(false).await;
                        }
                    }
                },
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
                _ = shutdown.wait() => break,
            }
        }

        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        Ok(())
    }
}

impl ProcessRequest {
    pub async fn respond(self, is_async: bool) {
        let Self {
            match_route,
            wrapper,
            request,
            response_sender,
            cors,
        } = self;

        let origin = request
            .headers
            .get(hyper::header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);

        let response = Self::dispatch(match_route, wrapper, request, is_async)
            .await
            .unwrap_or_else(Response::from)
            .apply_cors(&cors, origin.as_deref())
            .unwrap_or_else(Response::from);

        let _ = response_sender.send(response);
    }

    async fn dispatch(
        match_route: Option<OwnedMatchRoute>,
        wrapper: Option<Arc<Py<PyAny>>>,
        request: Request,
        is_async: bool,
    ) -> PyResult<Response> {
        let Some(match_route) = match_route else {
            return match wrapper.as_deref() {
                Some(wrapper) => Python::attach(|py| {
                    let request = Py::new(py, request)?;
                    Self::apply_wrapper(py, &request, Status::NOT_FOUND.into(), wrapper)
                }),
                None => Ok(Status::NOT_FOUND.into()),
            };
        };

        let (result, request) = Python::attach(|py| -> PyResult<_> {
            let request = Py::new(py, request)?;
            let route = &match_route.value;

            let kwargs = if match_route.params.is_empty() {
                None
            } else {
                Some(build_route_params(py, &match_route.params)?)
            };

            let res = match route.chain.as_deref() {
                Some(chain) => chain.call(py, (&request,), kwargs.as_ref()),
                None => route.handler.call(py, (&request,), kwargs.as_ref()),
            }?;

            Ok((res, request))
        })?;

        let result = if is_async {
            Python::attach(|py| into_future(result.into_bound(py)))?.await?
        } else {
            result
        };

        Python::attach(|py| {
            let response = into_response::convert_to_response(result, py)?;
            match wrapper.as_deref() {
                Some(wrapper) => Self::apply_wrapper(py, &request, response, wrapper),
                None => Ok(response),
            }
        })
    }

    #[inline]
    fn apply_wrapper(
        py: Python<'_>,
        py_request: &Py<Request>,
        response: Response,
        wrapper: &Py<PyAny>,
    ) -> PyResult<Response> {
        let wrapped = wrapper.call(py, (py_request, response), None)?;
        into_response::convert_to_response(wrapped, py)
    }
}

fn build_route_params<'py>(
    py: Python<'py>,
    params: &[(String, String)],
) -> PyResult<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    for (key, value) in params.iter() {
        match key.split_once(':') {
            Some((name, ty)) => {
                let parsed = parse_params_value(py, value, ty)?;
                kwargs.set_item(name, parsed)?;
            }
            _ => kwargs.set_item(key, value)?,
        }
    }
    Ok(kwargs)
}

fn parse_params_value<'py>(py: Python<'py>, value: &str, ty: &str) -> PyResult<Bound<'py, PyAny>> {
    match ty {
        "int" => value
            .parse::<i64>()
            .map(|parsed| PyInt::new(py, parsed).into_any())
            .map_err(|_| PyErr::new::<BadRequestError, _>("Invalid integer parameter")),
        "str" => Ok(PyString::new(py, value).into_any()),
        "slug" => {
            static RE: PyOnceLock<Regex> = PyOnceLock::new();
            let re = RE
                .get_or_try_init(py, || Regex::new(r"[^a-z0-9]+"))
                .into_py_exception()?;
            let normalized: String = value.nfkd().filter(|c| c.is_ascii()).collect();
            let lowered = normalized.trim().to_lowercase();
            let replace = re.replace_all(&lowered, "-");
            Ok(PyString::new(py, replace.trim_matches('-')).into_any())
        }
        other => Err(PyValueError::new_err(format!(
            "Unsupported type annotation {other} in parameter"
        ))),
    }
}

fn block_on<F: std::future::Future>(future: F, workers: Option<usize>) -> F::Output {
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    workers.map(|w| runtime.worker_threads(w));
    runtime.enable_all().build().unwrap().block_on(future)
}

#[gen_stub_pyfunction]
#[pyfunction]
#[pyo3(signature=(path="/static", directory="./static"))]
fn static_file(path: &str, directory: &str) -> Route {
    // the implementation of this function is in __init__.py
    todo!("dummy static_file function")
}

fn guess_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html",
        Some("css") => "text/css",
        Some("js" | "mjs") => "text/javascript",
        Some("json") => "application/json",
        Some("txt") => "text/plain",
        Some("xml") => "application/xml",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("pdf") => "application/pdf",
        Some("wasm") => "application/wasm",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("zip") => "application/zip",
        Some("gz") => "application/gzip",
        Some("tar") => "application/x-tar",
        Some("csv") => "text/csv",
        Some("md") => "text/markdown",
        Some("map") => "application/json",
        _ => "application/octet-stream",
    }
}

fn file_etag(metadata: &std::fs::Metadata) -> String {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("\"{:x}-{:x}\"", metadata.len(), modified)
}

fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    let header = if_none_match.trim();
    if header == "*" {
        return true;
    }
    header.split(',').any(|candidate| {
        let candidate = candidate.trim();
        let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
        candidate == etag
    })
}

#[gen_stub_pyfunction]
#[pyfunction]
#[pyo3(signature=(path, request=None))]
fn send_file(path: &str, request: Option<PyRef<'_, Request>>) -> PyResult<Response> {
    let file_path = Path::new(path);
    let metadata = std::fs::metadata(file_path)
        .map_err(|_| PyErr::new::<NotFoundError, _>("Requested file not found"))?;

    if !metadata.is_file() {
        return Err(PyErr::new::<ForbiddenError, _>("Not a file"));
    }

    let etag = file_etag(&metadata);
    let not_modified = request
        .as_ref()
        .and_then(|req| {
            req.headers
                .get(hyper::header::IF_NONE_MATCH)
                .and_then(|value| value.to_str().ok())
        })
        .is_some_and(|value| etag_matches(value, &etag));

    if not_modified {
        let mut response = Response::from(Status::NOT_MODIFIED);
        response.headers.remove(hyper::header::CONTENT_TYPE);
        response.insert_header("ETag", &etag)?;
        response.insert_header("Cache-Control", "no-cache")?;
        return Ok(response);
    }

    let mut headers = hyper::HeaderMap::with_capacity(4);
    let content_type = guess_content_type(file_path);
    headers.insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static(content_type),
    );
    headers.insert(
        hyper::header::CONTENT_LENGTH,
        hyper::header::HeaderValue::from_str(&metadata.len().to_string())
            .map_err(|e| PyErr::new::<PyValueError, _>(e.to_string()))?,
    );
    headers.insert(
        hyper::header::ETAG,
        hyper::header::HeaderValue::from_str(&etag)
            .map_err(|e| PyErr::new::<PyValueError, _>(e.to_string()))?,
    );
    headers.insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-cache"),
    );

    let body = ResponseBody::Stream(stream_file(Arc::new(path.to_owned()), 64 * 1024));
    Ok(Response {
        status: Status::OK,
        headers,
        body,
    })
}

#[gen_stub_pyfunction]
#[pyfunction]
#[pyo3(signature=(secret, max_age = 3600 * 24 * 7))]
fn Session(secret: Py<PyBytes>, max_age: i32) -> Py<PyAny> {
    // the implementation of this function is in __init__.py
    todo!("dummy session_middleware fonction")
}

#[gen_stub_pyfunction]
#[pyfunction]
#[pyo3(signature=(secret, cookie_name = "csrf_token", header_name = "x-csrf-token", field_name = "_csrf_token", cookie_max_age = 3600))]
fn CsrfProtect(
    secret: Py<PyBytes>,
    cookie_name: &str,
    header_name: &str,
    field_name: &str,
    cookie_max_age: i32,
) -> Py<PyAny> {
    // the implementation of this function is in __init__.py
    todo!("dummy CsrfProtect function")
}

#[pymodule]
fn oxapy(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Cors>()?;
    m.add_class::<File>()?;
    m.add_class::<FileStreaming>()?;
    m.add_class::<HttpServer>()?;
    m.add_class::<Oxapy>()?;
    m.add_class::<Redirect>()?;
    m.add_class::<Request>()?;
    m.add_class::<Response>()?;
    m.add_class::<Route>()?;
    m.add_class::<Router>()?;
    m.add_class::<Status>()?;
    m.add_function(wrap_pyfunction!(convert_to_response, m)?)?;
    m.add_function(wrap_pyfunction!(delete, m)?)?;
    m.add_function(wrap_pyfunction!(get, m)?)?;
    m.add_function(wrap_pyfunction!(head, m)?)?;
    m.add_function(wrap_pyfunction!(options, m)?)?;
    m.add_function(wrap_pyfunction!(patch, m)?)?;
    m.add_function(wrap_pyfunction!(post, m)?)?;
    m.add_function(wrap_pyfunction!(put, m)?)?;
    m.add_function(wrap_pyfunction!(send_file, m)?)?;
    m.add_function(wrap_pyfunction!(static_file, m)?)?;
    m.add_function(wrap_pyfunction!(Session, m)?)?;
    m.add_function(wrap_pyfunction!(CsrfProtect, m)?)?;

    exceptions::exceptions(m)?;
    jwt::jwt_submodule(m)?;
    serializer::serializer_submodule(m)?;
    templating::templating_submodule(m)?;

    Ok(())
}
