//! Who may use the server: the Host and Origin checks.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, bail};
use axum::extract::{Request, State};
use axum::http::header::{HOST, ORIGIN};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// How the server may be reached. The default is the API alone, for this computer only.
#[derive(Clone, Default)]
pub struct Access {
    /// Host names the server answers to, besides `localhost` and any IP address.
    pub hosts: Vec<String>,
    /// Browser origins allowed to call the API, besides the server's own pages.
    pub origins: Vec<String>,
    /// Folder of the built web app (`app/dist`) to serve at `/`.
    pub web: Option<PathBuf>,
}

impl Access {
    /// Check the settings make sense before serving.
    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(web) = &self.web
            && !web.join("index.html").is_file()
        {
            bail!("{} has no index.html; build the web app first (`bun run build` in app/)", web.display());
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Guard(Arc<Inner>);

struct Inner {
    hosts: Vec<String>,
    origins: Vec<String>,
}

impl Guard {
    pub(crate) fn new(access: &Access) -> Self {
        Self(Arc::new(Inner { hosts: access.hosts.clone(), origins: access.origins.clone() }))
    }

    /// Why this request may not be answered at all. Checking the host name stops DNS
    /// rebinding (which needs a name, so IP addresses are fine); checking the origin stops
    /// other sites' pages.
    fn refuse(&self, headers: &HeaderMap) -> Option<&'static str> {
        let host = header(headers, &HOST).unwrap_or_default();
        let Ok(authority) = host.parse::<Authority>() else {
            return Some("bad Host header");
        };
        let name = authority.host().trim_start_matches('[').trim_end_matches(']');
        let known = name.parse::<std::net::IpAddr>().is_ok()
            || name.eq_ignore_ascii_case("localhost")
            || self.0.hosts.iter().any(|h| h.eq_ignore_ascii_case(name));
        if !known {
            return Some("this server doesn't answer to that host name");
        }
        let origin = header(headers, &ORIGIN)?;
        let own = origin.split_once("://").is_some_and(|(_, o)| o.eq_ignore_ascii_case(host));
        (!own && !self.0.origins.iter().any(|o| o == origin)).then_some("this origin may not call the testlung API")
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Middleware for every route: the Host and Origin checks.
pub(crate) async fn check_source(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    if let Some(refusal) = guard.refuse(request.headers()) {
        return (StatusCode::FORBIDDEN, refusal).into_response();
    }
    next.run(request).await
}
