use hyper::{
    HeaderMap,
    body::Bytes,
    header::{CONTENT_TYPE, HeaderValue},
};
use pyo3::{Py, prelude::*, types::PyAny};

use crate::{
    Response, cors::Cors, exceptions::IntoPyException, exceptions::*, json, response::ResponseBody,
    status::Status,
};

type Error = Box<dyn std::error::Error>;
const TEXT_PLAIN: HeaderValue = HeaderValue::from_static("text/plain");
const APP_JSON: HeaderValue = HeaderValue::from_static("application/json");

impl TryFrom<String> for Response {
    type Error = Error;

    #[inline]
    fn try_from(val: String) -> Result<Self, Self::Error> {
        let mut headers = HeaderMap::with_capacity(1);
        headers.insert(CONTENT_TYPE, TEXT_PLAIN);
        Ok(Response {
            status: Status::OK,
            headers,
            body: ResponseBody::Bytes(val.into()),
        })
    }
}

impl TryFrom<Bound<'_, PyAny>> for Response {
    type Error = Error;

    #[inline]
    fn try_from(val: Bound<PyAny>) -> Result<Self, Self::Error> {
        let mut headers = HeaderMap::with_capacity(1);
        headers.insert(CONTENT_TYPE, APP_JSON);
        Ok(Response {
            status: Status::OK,
            headers,
            body: ResponseBody::Bytes(json::dumps(&val)?.into()),
        })
    }
}

impl TryFrom<(String, Status)> for Response {
    type Error = Error;

    #[inline]
    fn try_from(val: (String, Status)) -> Result<Self, Self::Error> {
        let mut headers = HeaderMap::with_capacity(1);
        headers.insert(CONTENT_TYPE, TEXT_PLAIN);
        Ok(Response {
            status: val.1,
            headers,
            body: ResponseBody::Bytes(val.0.into()),
        })
    }
}

impl TryFrom<(Bound<'_, PyAny>, Status)> for Response {
    type Error = Error;

    #[inline]
    fn try_from(val: (Bound<PyAny>, Status)) -> Result<Self, Self::Error> {
        let mut headers = HeaderMap::with_capacity(1);
        headers.insert(CONTENT_TYPE, APP_JSON);
        Ok(Response {
            status: val.1,
            headers,
            body: ResponseBody::Bytes(json::dumps(&val.0)?.into()),
        })
    }
}

impl From<Status> for Response {
    #[inline]
    fn from(val: Status) -> Self {
        let mut headers = HeaderMap::with_capacity(1);
        headers.insert(CONTENT_TYPE, APP_JSON);
        Response {
            status: val,
            headers,
            body: ResponseBody::Bytes(Bytes::new()),
        }
    }
}

impl From<PyErr> for Response {
    fn from(value: PyErr) -> Self {
        Python::attach(|py| {
            let detail = if value.is_instance_of::<ClientError>(py) {
                let status = match value.is_instance_of::<UnauthorizedError>(py) {
                    true => Status::UNAUTHORIZED,
                    false if value.is_instance_of::<ForbiddenError>(py) => Status::FORBIDDEN,
                    false if value.is_instance_of::<NotFoundError>(py) => Status::NOT_FOUND,
                    false if value.is_instance_of::<ConflictError>(py) => Status::CONFLICT,
                    false => Status::BAD_REQUEST,
                };
                let detail = value.value(py).to_string();
                return Response::from(status)
                    .set_body(serde_json::json!({ "detail": detail }).to_string());
            } else {
                // Log the full exception (including traceback) server-side
                // unless diagnostics are explicitly disabled with DEBUG=false,
                // but never leak internal details to the client.
                let debug = std::env::var("DEBUG")
                    .ok()
                    .and_then(|v| v.parse::<bool>().ok())
                    .unwrap_or(true);
                if debug {
                    value.display(py);
                }
                "Internal Server Error".to_string()
            };
            Response::from(Status::INTERNAL_SERVER_ERROR)
                .set_body(serde_json::json!({ "detail": detail }).to_string())
        })
    }
}

impl TryFrom<Cors> for Response {
    type Error = PyErr;

    #[inline]
    fn try_from(cors: Cors) -> Result<Self, Self::Error> {
        let mut response = Response::from(Status::NO_CONTENT);
        cors.apply_headers(&mut response)?;
        Ok(response)
    }
}

macro_rules! to_response {
    ($rslt:expr, $py:expr, $($type:ty),*) => {{
        $(
            if let Ok(value) = $rslt.extract::<$type>($py) {
                return value.try_into().into_py_exception();
            }
        )*

        return Err(pyo3::exceptions::PyException::new_err(
            "Failed to convert this type to response",
        ));
    }};
}

/// Convert a Python object into an OxAPY `Response`.
///
/// This function normalizes the output of Python route handlers into a `Response` object
/// that can be sent back to the client. It supports multiple return types such as strings,
/// dictionaries, tuples, or even existing `Response` objects.
///
/// If a handler returns an unsupported type, a `PyValueError` will be raised.
///
/// Args:
///     result (Any): The Python object returned by a route handler or middleware.
///
/// Returns:
///     Response: A valid OxAPY `Response` object.
///
/// Supported return types:
///     - `Response`: Returned directly without modification.
///     - `str`: Converted into a text/plain `Response`.
///     - `dict` / Python object: Serialized into JSON automatically.
///     - `(str, Status)`: Returns a text response with the given status code.
///     - `(Response, Status)`: Returns the provided `Response` but updates the status code.
///
/// Example:
/// ```python
/// from oxapy import Response, Status, convert_to_response
///
/// # From string
/// convert_to_response("Hello World")
///
/// # From dictionary (converted to JSON)
/// convert_to_response({"message": "success"})
///
/// # From tuple (content + status)
/// convert_to_response(("Not Found", Status.NOT_FOUND))
///
/// # From Response instance
/// response = Response("OK", status=Status.OK)
/// convert_to_response(response)
/// ```
///
/// Notes:
///     This function is mainly used internally by the framework to unify handler return types,
///     but it can also be used manually if you’re building custom middlewares or decorators.
#[pyo3_stub_gen::derive::gen_stub_pyfunction]
#[pyfunction]
#[inline]
pub fn convert_to_response(result: Py<PyAny>, py: Python<'_>) -> PyResult<Response> {
    to_response!(
        result,
        py,
        String,
        Status,
        Response,
        (String, Status),
        (Bound<PyAny>, Status),
        Bound<PyAny>
    )
}
