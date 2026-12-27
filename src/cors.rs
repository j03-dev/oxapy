use pyo3::prelude::*;
use pyo3_stub_gen::derive::*;

use crate::response::Response;

/// Cross-Origin Resource Sharing (CORS) configuration.
///
/// This class allows you to configure CORS headers for your server to control
/// which domains can access your API and what methods they can use.
///
/// Args:
///     None
///
/// Returns:
///     Cors: A new CORS configuration with default settings.
///
/// Example:
/// ```python
/// from oxapy import HttpServer, Cors
///
/// app = HttpServer(("127.0.0.1", 8000))
///
/// # Set up CORS with custom configuration
/// cors = Cors()
/// cors.origins = ["https://example.com", "https://app.example.com"]
/// cors.methods = ["GET", "POST", "OPTIONS"]
/// cors.headers = ["Content-Type", "Authorization"]
///
/// app.cors(cors)
/// ```
#[gen_stub_pyclass]
#[pyclass(from_py_object)]
#[derive(Clone, Debug)]
pub struct Cors {
    /// List of allowed origins, default is ["*"] (all origins)
    #[pyo3(get, set)]
    pub origins: Vec<String>,

    /// List of allowed HTTP methods, default includes common methods
    #[pyo3(get, set)]
    pub methods: Vec<String>,

    /// List of allowed HTTP headers, default includes common headers
    #[pyo3(get, set)]
    pub headers: Vec<String>,

    /// Whether to allow credentials (cookies, authorization headers), default is true
    #[pyo3(get, set)]
    pub allow_credentials: bool,

    /// Maximum age of preflight requests in seconds, default is 86400 (1 day)
    #[pyo3(get, set)]
    pub max_age: u32,
}

impl Default for Cors {
    fn default() -> Self {
        let origins = vec!["*".to_string()];
        let methods = vec![
            "DELETE".to_string(),
            "GET".to_string(),
            "OPTIONS".to_string(),
            "PATCH".to_string(),
            "POST".to_string(),
            "PUT".to_string(),
        ];
        let headers = vec![
            "Accept".to_string(),
            "Authorization".to_string(),
            "Content-Type".to_string(),
            "X-Requested-With".to_string(),
        ];
        let max_age = 86400u32;
        Self {
            origins,
            methods,
            headers,
            allow_credentials: true,
            max_age,
        }
    }
}

#[gen_stub_pymethods]
#[pymethods]
impl Cors {
    /// Create a new CORS configuration with default settings.
    ///
    /// Returns:
    ///     Cors: A new CORS configuration with default values.
    ///
    /// Example:
    /// ```python
    /// # Create CORS with default configuration (allows all origins)
    /// cors = Cors()
    ///
    /// # Customize CORS settings
    /// cors.origins = ["https://example.com"]
    /// cors.allow_credentials = False
    /// ```
    #[new]
    #[gen_stub(override_return_type(type_repr = "typing_extensions.Self", imports = ("typing_extensions",)))]
    fn new() -> Self {
        Self::default()
    }

    fn __repr__(&self) -> String {
        format!("{:#?}", self)
    }
}

/// Immutable, precomputed CORS policy stored by the server.
#[derive(Clone, Debug)]
pub struct CorsConfig {
    origins: Vec<String>,
    methods: String,
    headers: String,
    allow_credentials: bool,
    max_age: String,
}

impl From<&Cors> for CorsConfig {
    fn from(cors: &Cors) -> Self {
        Self {
            origins: cors.origins.clone(),
            methods: cors.methods.join(", "),
            headers: cors.headers.join(", "),
            allow_credentials: cors.allow_credentials,
            max_age: cors.max_age.to_string(),
        }
    }
}

impl CorsConfig {
    pub fn apply_headers(
        &self,
        response: &mut Response,
        request_origin: Option<&str>,
    ) -> PyResult<()> {
        let wildcard = self.origins.iter().any(|o| o == "*");

        // `Access-Control-Allow-Origin` must contain a single origin (or `*`).
        // `*` is not valid together with credentials, so in that case we echo
        // the request origin instead.
        let allow_origin: Option<String> = if wildcard && !self.allow_credentials {
            Some("*".to_string())
        } else {
            match request_origin {
                Some(origin) if wildcard || self.origins.iter().any(|o| o == origin) => {
                    Some(origin.to_string())
                }
                None if wildcard => {
                    // Non-CORS request (no Origin header): keep a valid header
                    // for backwards compatibility.
                    Some("*".to_string())
                }
                _ => None,
            }
        };

        if let Some(origin) = allow_origin {
            response.insert_header("Access-Control-Allow-Origin", &origin)?;
            if origin != "*" {
                self.append_vary_origin(response)?;
            } else if !wildcard || self.origins.len() > 1 {
                self.append_vary_origin(response)?;
            }
        } else if !wildcard {
            // The response varies by Origin even when this origin is rejected,
            // so shared caches don't serve it to an allowed origin.
            self.append_vary_origin(response)?;
        }

        response.insert_header("Access-Control-Allow-Methods", &self.methods)?;
        response.insert_header("Access-Control-Allow-Headers", &self.headers)?;
        if self.allow_credentials {
            response.insert_header("Access-Control-Allow-Credentials", "true")?;
        }
        response.insert_header("Access-Control-Max-Age", &self.max_age)?;
        Ok(())
    }

    fn append_vary_origin(&self, response: &mut Response) -> PyResult<()> {
        use hyper::header::{HeaderValue, VARY};

        if let Some(existing) = response.headers.get(VARY) {
            if let Ok(value) = existing.to_str() {
                if value
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("origin"))
                {
                    return Ok(());
                }
                let combined = format!("{value}, Origin");
                response.headers.insert(
                    VARY,
                    HeaderValue::from_str(&combined)
                        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?,
                );
                return Ok(());
            }
        }
        response.insert_header("Vary", "Origin")?;
        Ok(())
    }

    pub fn preflight_response(&self, request_origin: Option<&str>) -> PyResult<Response> {
        let mut response = Response::from(crate::status::Status::NO_CONTENT);
        self.apply_headers(&mut response, request_origin)?;
        Ok(response)
    }
}
