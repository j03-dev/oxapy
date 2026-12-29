use std::sync::Arc;

use pyo3::{Py, PyAny, PyResult, Python, prelude::*, types::PyDict};

#[derive(Clone, Debug)]
pub struct Middleware {
    handler: Arc<Py<PyAny>>,
    sequence: usize,
}

impl Middleware {
    pub fn new(handler: Py<PyAny>, sequence: usize) -> Self {
        Self {
            handler: Arc::new(handler),
            sequence,
        }
    }
}

pub struct MiddlewareChain;

impl MiddlewareChain {
    /// Build the middleware chain once (at route registration time).
    ///
    /// Each layer is `functools.partial(middleware, next=inner)` so calling the
    /// chain with `(request, **route_params)` invokes
    /// `middleware(request, next=inner, **route_params)`.
    pub fn build(
        py: Python<'_>,
        middlewares: &[Middleware],
        route_sequence: usize,
        route_handler: &Py<PyAny>,
    ) -> PyResult<Py<PyAny>> {
        let partial = py.import("functools")?.getattr("partial")?;
        let mut current: Py<PyAny> = route_handler.clone_ref(py);

        for middleware in middlewares
            .iter()
            .rev()
            .filter(|m| m.sequence <= route_sequence)
        {
            let kwargs = PyDict::new(py);
            kwargs.set_item("next", &current)?;
            current = partial
                .call((middleware.handler.as_ref(),), Some(&kwargs))?
                .unbind();
        }

        Ok(current)
    }
}
