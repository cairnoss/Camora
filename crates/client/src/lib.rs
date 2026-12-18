use anyhow::{bail, ensure, Context, Result};
use camora_core::{AgentState, Capabilities, Change, Config, Device, Status};
use reqwest::{
    blocking::{Client as Http, RequestBuilder, Response},
    Method, Url,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{env, net::IpAddr, time::Duration};

pub fn local_url() -> Result<String> {
    let mut host: IpAddr = env::var("CAMORA_HOST")
        .unwrap_or_else(|_| "127.0.0.1".into())
        .parse()
        .context("CAMORA_HOST must be an IP address")?;
    if host.is_unspecified() {
        host = if host.is_ipv6() {
            IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
        } else {
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        };
    }
    let port = match env::var("CAMORA_PORT") {
        Ok(port) => port.parse().context("CAMORA_PORT must be a port number")?,
        Err(_) => camora_config::DEFAULT_PORT,
    };
    Ok(format!("http://{}", std::net::SocketAddr::new(host, port)))
}

pub struct Client {
    http: Http,
    base: Url,
    token: Option<String>,
}

impl Client {
    pub fn new(url: Option<String>) -> Result<Self> {
        let url = match url.or_else(|| env::var("CAMORA_SERVER_URL").ok()) {
            Some(url) => url,
            None => local_url()?,
        };
        let base = Url::parse(&url).context("invalid Camora server URL")?;
        ensure!(
            matches!(base.scheme(), "http" | "https")
                && base.host().is_some()
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            "use an HTTP or HTTPS Camora server URL without credentials, query or fragment"
        );
        let http = Http::builder()
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            base,
            token: env::var("CAMORA_API_TOKEN").ok().filter(|v| !v.is_empty()),
        })
    }

    pub fn url(&self) -> &str {
        self.base.as_str()
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut request = self.http.request(
            method,
            format!("{}/api/v1/{path}", self.url().trim_end_matches('/')),
        );
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        request
    }

    fn send(&self, request: RequestBuilder) -> Result<Response> {
        let response = request
            .send()
            .with_context(|| format!("contact Camora at {}", self.url()))?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().unwrap_or_default();
            if let Some(error) = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| value["error"].as_str().map(str::to_owned))
            {
                bail!("{error}");
            }
            bail!(
                "Camora returned HTTP {status}: {}",
                text.chars().take(240).collect::<String>()
            );
        }
        Ok(response)
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        Ok(self.send(self.request(Method::GET, path))?.json()?)
    }

    pub fn health(&self) -> Result<()> {
        let health: Value = self.get("health")?;
        Self::validate_health(health)
    }

    /// A locked dashboard can still be opened to enter a token in Settings.
    pub fn dashboard_requires_token(&self) -> Result<bool> {
        let response = self.request(Method::GET, "health").send()?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            let body: Value = response.json()?;
            ensure!(
                body["error"] == "A valid Camora API token is required",
                "Unexpected authentication response"
            );
            return Ok(true);
        }
        Self::validate_health(response.error_for_status()?.json()?)?;
        Ok(false)
    }

    fn validate_health(health: Value) -> Result<()> {
        ensure!(
            health["name"] == "Camora" && health["ready"] == true,
            "unexpected Camora health response"
        );
        Ok(())
    }

    pub fn status(&self) -> Result<Status> {
        self.get("status")
    }
    pub fn config(&self) -> Result<Config> {
        self.get("config")
    }
    pub fn capabilities(&self) -> Result<Capabilities> {
        self.get("capabilities")
    }
    pub fn devices(&self) -> Result<Vec<Device>> {
        self.get("devices")
    }
    pub fn agents(&self) -> Result<std::collections::BTreeMap<String, AgentState>> {
        self.get("agents")
    }

    pub fn heartbeat(&self, id: &str, state: AgentState) -> Result<()> {
        camora_core::validate_id(id)?;
        self.send(
            self.request(Method::POST, &format!("agents/{id}/heartbeat"))
                .json(&state),
        )?;
        Ok(())
    }

    pub fn logs(&self) -> Result<Vec<String>> {
        self.get("logs")
    }

    pub fn change(&self, change: Change) -> Result<()> {
        self.send(self.request(Method::POST, "changes").json(&change))?;
        Ok(())
    }

    pub fn replace(&self, config: &Config) -> Result<()> {
        self.send(self.request(Method::PUT, "config").json(config))?;
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        self.send(self.request(Method::POST, "shutdown"))?;
        Ok(())
    }
}
