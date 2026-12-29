use std::convert::Infallible;
use std::error::Error;
use std::fmt::Write;
use std::fs;
use std::str::{self, FromStr};
use std::sync::Arc;

use futures_util::{TryStreamExt, stream};
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::StatusCode;
use hyper::{
    HeaderMap,
    body::{Bytes, Frame},
    header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, LOCATION},
    http::HeaderValue,
};
use pyo3::exceptions::{PyIsADirectoryError, PyTypeError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyString};
use pyo3_stub_gen::derive::*;
use tokio_util::io::ReaderStream;

use crate::cors::CorsConfig;
use crate::{IntoPyException, Status, json};

pub type Body = BoxBody<Bytes, Box<dyn Error + Send + Sync>>;

#[derive(Clone)]
pub enum ResponseBody {
    Bytes(Bytes),
    Stream(Arc<dyn Fn() -> Body + Send + Sync>),
}

/// HTTP response object that is returned from request handlers.
///
/// Args:
///     body (any): The response body, can be a string, bytes, or JSON-serializable object.
///     status (Status, optional): The HTTP status code (defaults to Status.OK).
///     content_type (str, optional): The content type header (defaults to "application/json").
///
/// Returns:
///     Response: A new HTTP response.
///
/// Example:
/// ```python
/// # JSON response
/// response = Response({"message": "Success"})
///
/// # Plain text response
/// response = Response("Hello, World!", content_type="text/plain")
///
/// # HTML response with custom status
/// response = Response("<h1>Not Found</h1>", Status.NOT_FOUND, "text/html")
/// `
#[gen_stub_pyclass]
#[pyclass(from_py_object, subclass)]
#[derive(Clone)]
pub struct Response {
    #[pyo3(get, set)]
    pub status: Status,
    pub body: ResponseBody,
    pub headers: HeaderMap,
}

#[inline(always)]
fn with_ct(status: Status, content_type: HeaderValue, body: Bytes) -> Response {
    let mut headers = HeaderMap::with_capacity(1);
    headers.insert(CONTENT_TYPE, content_type);
    Response {
        status,
        headers,
        body: ResponseBody::Bytes(body),
    }
}

#[gen_stub_pymethods]
#[pymethods]
impl Response {
    /// Create a new Response instance.
    ///
    /// Args:
    ///     body (any): The response body content (string, bytes, or JSON-serializable object).
    ///     status (Status, optional): HTTP status code, defaults to Status.OK.
    ///     content_type (str, optional): Content-Type header, defaults to "application/json".
    ///
    /// Returns:
    ///     Response: A new response object.
    ///
    /// Example:
    /// ```python
    /// # Return JSON
    /// response = Response({"message": "Hello"})
    ///
    /// # Return plain text
    /// response = Response("Hello", content_type="text/plain")
    ///
    /// # Return error
    /// response = Response("Not authorized", status=Status.UNAUTHORIZED)
    /// ```
    #[inline]
    #[new]
    #[pyo3(signature=(body, status = Status::OK , content_type="application/json"))]
    #[gen_stub(override_return_type(type_repr = "typing_extensions.Self", imports = ("typing_extensions",)))]
    pub fn new(body: Bound<'_, PyAny>, status: Status, content_type: &str) -> PyResult<Self> {
        if let Ok(s) = body.cast::<PyString>() {
            let text = s.to_str().into_py_exception()?.to_owned();
            let ct = HeaderValue::from_str(content_type).into_py_exception()?;
            return Ok(with_ct(status, ct, Bytes::from(text)));
        }

        if let Ok(b) = body.cast::<PyBytes>() {
            let ct = HeaderValue::from_str(content_type).into_py_exception()?;
            return Ok(with_ct(status, ct, Bytes::copy_from_slice(b.as_bytes())));
        }

        let ct = HeaderValue::from_str(content_type).into_py_exception()?;
        Ok(with_ct(status, ct, json::dumps(&body)?.into()))
    }

    /// Get the response body as a string.
    ///
    /// Returns:
    ///     str: The response body as a UTF-8 string.
    ///
    /// Raises:
    ///     Exception: If the body cannot be converted to a valid UTF-8 string.
    #[getter]
    fn body(&self) -> PyResult<String> {
        match &self.body {
            ResponseBody::Bytes(b) => {
                let s = str::from_utf8(b).into_py_exception()?;
                Ok(s.to_string())
            }
            _ => Err(PyTypeError::new_err(
                "response body is streaming and cannot be extracted as a string",
            )),
        }
    }

    /// Get the response headers as a list of key-value tuples.
    ///
    /// Returns:
    ///     list[tuple[str, str]]: The list of headers in the response.
    ///
    /// Raises:
    ///     Exception: If a header value cannot be converted to a valid UTF-8 string.
    ///
    /// Example:
    /// ```python
    /// response = Response("Hello")
    /// headers = response.headers
    /// for name, value in headers:
    ///     print(f"{name}: {value}")
    /// ```
    #[getter]
    fn headers(&self) -> PyResult<Vec<(String, String)>> {
        self.headers
            .iter()
            .map(|(k, v)| {
                let value = v.to_str().into_py_exception()?.to_owned();
                Ok((k.as_str().to_owned(), value))
            })
            .collect()
    }

    /// Add or update a header in the response.
    ///
    /// Args:
    ///     key (str): The header name.
    ///     value (str): The header value.
    ///
    /// Returns:
    ///     Response: The response instance (for method chaining).
    ///
    /// Example:
    /// ```python
    /// response = Response("Hello")
    /// response.insert_header("Cache-Control", "no-cache")
    /// ```
    pub fn insert_header(&mut self, key: &str, value: &str) -> PyResult<()> {
        let header_name = HeaderName::from_str(key).into_py_exception()?;
        let header_value = HeaderValue::from_str(value).into_py_exception()?;
        self.headers.insert(header_name, header_value);
        Ok(())
    }

    /// Append a header to the response.
    ///
    /// This is useful for headers that can appear multiple times, such as `Set-Cookie`.
    ///
    /// Args:
    ///
    ///     key (str): The header name.
    ///     value (str): The header value.
    ///
    /// Returns:
    ///
    ///     None
    ///
    /// Example:
    /// ```python
    /// response = Response("Hello")
    /// response.insert_header("Set-Cookie", "sessionid=abc123")
    /// response.append_header("Set-Cookie", "theme=dark")
    /// ```
    pub fn append_header(&mut self, key: &str, value: &str) -> PyResult<()> {
        let header_name = HeaderName::from_str(key).into_py_exception()?;
        let header_value = HeaderValue::from_str(value).into_py_exception()?;
        self.headers.append(header_name, header_value);
        Ok(())
    }

    /// Add a cookie to the response via the ``Set-Cookie`` header.
    ///
    /// Builds a ``Set-Cookie`` header from the provided parameters and inserts
    /// it into the response. If a ``Set-Cookie`` header already exists the new
    /// cookie is appended (allowing multiple cookies).
    ///
    /// Args:
    ///     name (str): The cookie name.
    ///     value (str): The cookie value.
    ///     max_age (int, optional): Max-Age in seconds. Defaults to 3600.
    ///     path (str, optional): Path attribute. Defaults to ``"/"``.
    ///     domain (str, optional): Domain attribute. Empty string means omitted.
    ///     httponly (bool, optional): HttpOnly flag. Defaults to ``True``.
    ///     secure (bool, optional): Secure flag. Defaults to ``True``.
    ///     samesite (str, optional): SameSite attribute. Defaults to ``"Lax"``.
    ///
    /// Returns:
    ///     None
    ///
    /// Example:
    /// ```python
    /// response = Response("OK")
    /// response.set_cookie("session", "abc123", max_age=3600, httponly=True, secure=True)
    /// response.set_cookie("theme", "dark", max_age=86400)
    /// ```
    #[pyo3(signature=(name, value, max_age=3600, path="/", domain="", httponly=true, secure=true, samesite="Lax"))]
    pub fn set_cookie(
        &mut self,
        name: &str,
        value: &str,
        max_age: i64,
        path: &str,
        domain: &str,
        httponly: bool,
        secure: bool,
        samesite: &str,
    ) -> PyResult<()> {
        let mut cookie_header = String::with_capacity(128);
        write!(
            cookie_header,
            "{name}={value}; Path={path}; Max-Age={max_age}; SameSite={samesite}"
        )
        .map_err(|e| PyTypeError::new_err(e.to_string()))?;

        if !domain.is_empty() {
            cookie_header.push_str("; Domain=");
            cookie_header.push_str(domain);
        }
        if httponly {
            cookie_header.push_str("; HttpOnly");
        }
        if secure {
            cookie_header.push_str("; Secure");
        }

        if self.headers.contains_key("Set-Cookie") {
            self.append_header("Set-Cookie", &cookie_header)?;
        } else {
            self.insert_header("Set-Cookie", &cookie_header)?;
        }

        Ok(())
    }
}

impl Response {
    pub fn set_body(mut self, body: String) -> Self {
        self.body = ResponseBody::Bytes(Bytes::from(body));
        self
    }

    pub(crate) fn apply_cors(
        mut self,
        cors: &Option<Arc<CorsConfig>>,
        origin: Option<&str>,
    ) -> PyResult<Self> {
        if let Some(cors) = cors {
            cors.apply_headers(&mut self, origin)?;
        }
        Ok(self)
    }
}

/// HTTP redirect response.
///
/// A specialized response type that redirects the client to a different URL.
///
/// Args:
///     location (str): The URL to redirect to.
///
/// Returns:
///     Redirect: A redirect response.
///
/// Example:
/// ```python
/// # Redirect to the home page
/// return Redirect("/home")
///
/// # Redirect to an external site
/// return Redirect("https://example.com")
/// ```
#[gen_stub_pyclass]
#[pyclass(subclass, extends=Response)]
pub struct Redirect;

#[gen_stub_pymethods]
#[pymethods]
impl Redirect {
    /// Create a new HTTP redirect response.
    ///
    /// Args:
    ///     location (str): The URL to redirect to.
    ///
    /// Returns:
    ///     Redirect: A redirect response with status 301 (Moved Permanently).
    ///
    /// Example:
    /// ```python
    /// from oxapy import post, Redirect
    ///
    /// # Redirect user after form submission
    /// @post("/submit")
    /// def submit_form(request):
    ///     # Process form...
    ///     return Redirect("/thank-you")
    /// ```
    #[new]
    #[gen_stub(override_return_type(type_repr = "typing_extensions.Self", imports = ("typing_extensions",)))]
    fn new(location: String) -> PyResult<PyClassInitializer<Self>> {
        let mut headers = HeaderMap::with_capacity(2);
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/html"));
        headers.insert(LOCATION, location.parse().into_py_exception()?);
        Ok(PyClassInitializer::from(Response {
            status: Status::MOVED_PERMANENTLY,
            body: ResponseBody::Bytes(Bytes::new()),
            headers,
        })
        .add_subclass(Self))
    }
}

/// Build a streaming body that opens and reads the file asynchronously via
/// `tokio::fs`, so file I/O never blocks Tokio worker threads.
pub(crate) fn stream_file(
    path: Arc<String>,
    buf_size: usize,
) -> Arc<dyn Fn() -> Body + Send + Sync> {
    Arc::new(move || {
        let path = Arc::clone(&path);
        let buf_size = buf_size.max(1);
        let open_file = async move {
            let file = tokio::fs::File::open(&*path).await?;
            Ok::<_, std::io::Error>(ReaderStream::with_capacity(file, buf_size))
        };
        let chunk_stream = stream::once(open_file)
            .try_flatten()
            .map_ok(Frame::data)
            .map_err(|error| Box::new(error) as Box<dyn Error + Send + Sync>);
        BodyExt::boxed(StreamBody::new(Box::pin(chunk_stream)))
    })
}

/// HTTP file streaming response for efficiently serving large files.
///
/// FileStreaming provides an efficient way to serve files by streaming them in chunks
/// rather than loading the entire file into memory. This is particularly useful for
/// large files like videos, images, or documents.
///
/// The file is read in configurable buffer chunks and streamed to the client,
/// allowing for low memory usage regardless of file size.
///
/// Args:
///     path (str): The file system path to the file to be streamed.
///     buf_size (int, optional): The buffer size in bytes for reading chunks. Defaults to 8192.
///     status (Status, optional): HTTP status code. Defaults to Status.OK.
///     content_type (str, optional): MIME type of the file. Defaults to "application/octet-stream".
///
/// Returns:
///     tuple[FileStreaming, Response]: A tuple containing the FileStreaming instance and Response.
///
/// Raises:
///     OSError: If the file cannot be opened or read.
///     ValueError: If the path is invalid or inaccessible.
///
/// Example:
/// ```python
/// from oxapy import Router, FileStreaming, Status, get
///
/// router = Router()
///
/// # Stream a video file
/// @get("/videos/{*path}")
/// def serve_video(request, path):
///     return FileStreaming(
///         f"./media/videos/{path}",
///         buf_size=16384,  # 16KB chunks
///         content_type="video/mp4"
///     )
///
/// # Stream static files
/// @get("/static/{*path}")
/// def serve_static(request, path):
///     return FileStreaming(
///         f"./static/{path}",
///         buf_size=32768,  # 32KB chunks for better performance
///         content_type="application/octet-stream"
///     )
///
/// # Stream with custom status for partial content
/// @get("/downloads/{filename}")
/// def serve_download(request, filename):
///     return FileStreaming(
///         f"./downloads/{filename}",
///         status=Status.PARTIAL_CONTENT,
///         content_type="application/pdf"
///     )
/// ```
#[gen_stub_pyclass]
#[pyclass(subclass, extends=Response)]
pub struct FileStreaming;

#[gen_stub_pymethods]
#[pymethods]
impl FileStreaming {
    /// Create a new FileStreaming response.
    ///
    /// Opens the specified file and prepares it for streaming to the client.
    /// The file is read in chunks of the specified buffer size, which helps
    /// control memory usage and allows for efficient streaming of large files.
    ///
    /// Args:
    ///     path (str): Path to the file to stream. Must be accessible and readable.
    ///     buf_size (int, optional): Buffer size in bytes for reading file chunks.
    ///                              Larger values may improve performance for large files
    ///                              but use more memory. Defaults to 8192 bytes (8KB).
    ///     status (Status, optional): HTTP status code for the response. Defaults to Status.OK.
    ///     content_type (str, optional): MIME type of the file content.
    ///                                  Defaults to "application/octet-stream".
    ///
    /// Returns:
    ///     FileStreaming: A FileStreaming instance.
    ///
    /// Raises:
    ///     OSError: If the file at the specified path cannot be opened or read.
    ///     PermissionError: If the process lacks permission to read the file.
    ///
    /// Note:
    ///     The response automatically includes "Cache-Control: no-cache" header
    ///     to prevent caching of streamed content.
    ///
    /// Example:
    /// ```python
    /// # Basic file streaming
    /// streaming_response = FileStreaming("./files/document.pdf")
    ///
    /// # Custom buffer size for better performance
    /// streaming_response = FileStreaming(
    ///     "./media/large-video.mp4",
    ///     buf_size=65536,  # 64KB chunks
    ///     content_type="video/mp4"
    /// )
    /// ```
    #[new]
    #[pyo3(signature=(path, buf_size=8192, status=Status::OK, content_type="application/octet-stream"))]
    #[gen_stub(override_return_type(type_repr = "typing_extensions.Self", imports = ("typing_extensions",)))]
    fn new(
        path: &str,
        buf_size: usize,
        status: Status,
        content_type: &str,
    ) -> PyResult<PyClassInitializer<Self>> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() {
            let error_message = format!("{path} is not a regular file");
            let error = PyIsADirectoryError::new_err(error_message);
            return Err(error);
        }
        fs::File::open(path)?;

        let content_type: HeaderValue = content_type.parse().into_py_exception()?;

        let path = Arc::new(path.to_owned());
        let make = stream_file(path, buf_size);

        let mut headers = HeaderMap::with_capacity(3);
        headers.insert(CONTENT_TYPE, content_type);
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        let content_length = metadata.len().to_string();
        let content_length = HeaderValue::from_str(&content_length).into_py_exception()?;
        headers.insert(CONTENT_LENGTH, content_length);

        Ok(PyClassInitializer::from(Response {
            status,
            body: ResponseBody::Stream(make),
            headers,
        })
        .add_subclass(Self))
    }
}

impl TryFrom<Response> for hyper::Response<Body> {
    type Error = hyper::http::Error;

    #[inline]
    fn try_from(response: Response) -> Result<Self, Self::Error> {
        let Response {
            status,
            headers,
            body,
        } = response;

        let body: Body = match body {
            ResponseBody::Bytes(b) => {
                let full_body =
                    Full::new(b).map_err(|error: Infallible| -> Box<dyn Error + Send + Sync> {
                        match error {}
                    });
                BodyExt::boxed(full_body)
            }
            ResponseBody::Stream(make) => make(),
        };

        let mut res = hyper::Response::new(body);
        *res.status_mut() = StatusCode::from_u16(status as u16)?;
        *res.headers_mut() = headers; // move, no clone
        Ok(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[tokio::test]
    async fn stream_file_preserves_open_errors() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("oxapy-stream-{}-{timestamp}", std::process::id()));
        std::fs::write(&path, b"stream error test").unwrap();
        let make_stream = stream_file(Arc::new(path.to_string_lossy().into_owned()), 1024);
        std::fs::remove_file(path).unwrap();

        let mut body = make_stream();
        let frame = body.frame().await;
        assert!(matches!(frame, Some(Err(_))));
    }
}
