//! Typed Azure DevOps REST HTTP client with retries, backoff, and contract error mapping
//! (contracts/azure-devops.md).

use std::time::Duration;

use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use serde_json::Value;

use crate::auth::AdoAuth;
use crate::{Error, Result};

const MAX_RETRIES: u32 = 2;

/// HTTP client bound to one Azure DevOps organization.
#[derive(Clone)]
pub struct AdoClient {
    http: reqwest::Client,
    organization: String,
    base_url: String,
    vssps_url: String,
    auth: AdoAuth,
}

impl AdoClient {
    /// Creates a client for `https://dev.azure.com/{organization}`.
    pub fn new(organization: impl Into<String>, auth: AdoAuth) -> Result<Self> {
        let org = organization.into();
        let base_url = format!("https://dev.azure.com/{org}");
        Self::with_urls(org, base_url, "https://app.vssps.visualstudio.com", auth)
    }

    /// Creates a client pointing at custom base URLs (e.g. wiremock in contract tests).
    pub fn with_urls(
        organization: impl Into<String>,
        base_url: impl Into<String>,
        vssps_url: impl Into<String>,
        auth: AdoAuth,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| Error::Network(e.to_string()))?;
        Ok(Self {
            http,
            organization: organization.into(),
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            vssps_url: vssps_url.into().trim_end_matches('/').to_owned(),
            auth,
        })
    }

    /// Organization slug.
    #[must_use]
    pub fn organization(&self) -> &str {
        &self.organization
    }

    /// Base URL (`https://dev.azure.com/{org}`).
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub(crate) fn vssps_url(&self) -> &str {
        &self.vssps_url
    }

    /// Sends a JSON request with retry on network errors / 5xx and contract error mapping.
    pub(crate) async fn request_json(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
        content_type: Option<&str>,
    ) -> Result<Value> {
        let text = self
            .request_text(method, url, body, content_type)
            .await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| Error::Protocol(format!("invalid JSON: {e}")))
    }

    /// Sends a request and returns raw response text (used for logs and JSON).
    pub(crate) async fn request_text(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
        content_type: Option<&str>,
    ) -> Result<String> {
        let mut last_err = None;
        for attempt in 0..=MAX_RETRIES {
            let mut req = self.http.request(method.clone(), url);
            req = match &self.auth {
                AdoAuth::Pat(pat) => req.basic_auth("", Some(pat.expose())),
                AdoAuth::Entra { access_token, .. } => req.bearer_auth(access_token.expose()),
            };
            if let Some(ct) = content_type {
                req = req.header(CONTENT_TYPE, ct);
            }
            if let Some(json_body) = body {
                if content_type.is_some() {
                    let bytes = serde_json::to_vec(json_body)
                        .map_err(|e| Error::Protocol(e.to_string()))?;
                    req = req.body(bytes);
                } else {
                    req = req.json(json_body);
                }
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let code = status.as_u16();
                    let text = resp.text().await.unwrap_or_default();
                    if status.is_success() {
                        return Ok(text);
                    }
                    if code == 401 {
                        return Err(Error::Unauthorized);
                    }
                    if code == 409 {
                        return Err(Error::RevConflict(extract_ado_message(&text)));
                    }
                    if code == 403 || code == 400 || code == 404 {
                        return Err(Error::Api {
                            status: code,
                            message: extract_ado_message(&text),
                        });
                    }
                    if code >= 500 && attempt < MAX_RETRIES {
                        tokio::time::sleep(Duration::from_millis(300 * (1u64 << attempt))).await;
                        last_err = Some(Error::Api {
                            status: code,
                            message: extract_ado_message(&text),
                        });
                        continue;
                    }
                    return Err(Error::Api {
                        status: code,
                        message: extract_ado_message(&text),
                    });
                }
                Err(e) => {
                    if attempt < MAX_RETRIES {
                        tokio::time::sleep(Duration::from_millis(300 * (1u64 << attempt))).await;
                        last_err = Some(Error::Network(e.to_string()));
                        continue;
                    }
                    return Err(Error::Network(e.to_string()));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| Error::Network("request failed".into())))
    }
}

fn extract_ado_message(body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(body)
        && let Some(msg) = val.get("message").and_then(Value::as_str)
    {
        return msg.to_owned();
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "Azure DevOps returned an empty error response".into()
    } else {
        trimmed.chars().take(400).collect()
    }
}
