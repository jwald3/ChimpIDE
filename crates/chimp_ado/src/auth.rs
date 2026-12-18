//! Azure DevOps authentication: Entra ID auth-code + PKCE loopback flow (default) and PAT
//! fallback (contracts/azure-devops.md, FR-016, FR-028).
//!
//! Secrets are stored ONLY in Windows Credential Manager via `chimp_core::secrets::SecretStore`.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;

use chimp_core::secrets::{SecretStore, SecretString, credential_ref};
use serde::{Deserialize, Serialize};

use crate::models::AuthKind;
use crate::{Error, Result};

/// Public Azure CLI / Azure DevOps resource scope for Entra ID sign-in.
const ADO_RESOURCE_SCOPE: &str = "499b84ac-1321-427f-aa17-267ca6975798/user_impersonation offline_access";
const DEFAULT_ENTRA_CLIENT_ID: &str = "04b07795-8ddb-461a-bbee-02f9e1bf7b46";
const DEFAULT_AUTHORIZE_BASE: &str = "https://login.microsoftonline.com/organizations/oauth2/v2.0";

/// Runtime credentials attached to an [`crate::client::AdoClient`].
#[derive(Clone, Debug)]
pub enum AdoAuth {
    /// Personal Access Token (Basic Auth with empty username).
    Pat(SecretString),
    /// Entra ID OAuth Bearer access token + optional refresh token.
    Entra {
        /// Current access token.
        access_token: SecretString,
        /// Refresh token for silent renewal.
        refresh_token: Option<SecretString>,
    },
}

impl AdoAuth {
    /// Auth kind enum for connection metadata.
    #[must_use]
    pub const fn kind(&self) -> AuthKind {
        match self {
            Self::Pat(_) => AuthKind::Pat,
            Self::Entra { .. } => AuthKind::Entra,
        }
    }
}

/// Stored JSON blob inside Windows Credential Manager for an organization.
#[derive(Serialize, Deserialize)]
struct StoredCredential {
    kind: AuthKind,
    secret: String,
    refresh_token: Option<String>,
}

/// Credential Manager key for an organization (`ado:<org>`).
#[must_use]
pub fn ado_credential_ref(organization: &str) -> String {
    credential_ref("ado", organization)
}

/// Saves a PAT or Entra token pair into Windows Credential Manager.
pub fn save_credentials(
    store: &SecretStore,
    organization: &str,
    auth: &AdoAuth,
) -> Result<String> {
    let key = ado_credential_ref(organization);
    let blob = match auth {
        AdoAuth::Pat(pat) => StoredCredential {
            kind: AuthKind::Pat,
            secret: pat.expose().to_owned(),
            refresh_token: None,
        },
        AdoAuth::Entra {
            access_token,
            refresh_token,
        } => StoredCredential {
            kind: AuthKind::Entra,
            secret: access_token.expose().to_owned(),
            refresh_token: refresh_token.as_ref().map(|r| r.expose().to_owned()),
        },
    };
    let json = serde_json::to_string(&blob).map_err(|e| Error::Protocol(e.to_string()))?;
    store.set(&key, &SecretString::new(json))?;
    Ok(key)
}

/// Loads saved credentials for `organization` from Windows Credential Manager (or `AZURE_DEVOPS_EXT_PAT`).
pub fn load_credentials(store: &SecretStore, organization: &str) -> Result<Option<AdoAuth>> {
    let key = ado_credential_ref(organization);
    if let Some(secret) = store.get(&key)? {
        if let Ok(blob) = serde_json::from_str::<StoredCredential>(secret.expose()) {
            return Ok(Some(match blob.kind {
                AuthKind::Pat => AdoAuth::Pat(SecretString::new(blob.secret)),
                AuthKind::Entra => AdoAuth::Entra {
                    access_token: SecretString::new(blob.secret),
                    refresh_token: blob.refresh_token.map(SecretString::new),
                },
            }));
        }
        return Ok(Some(AdoAuth::Pat(secret)));
    }
    if let Ok(pat) = std::env::var("AZURE_DEVOPS_EXT_PAT")
        && !pat.trim().is_empty()
    {
        return Ok(Some(AdoAuth::Pat(SecretString::new(pat.trim()))));
    }
    Ok(None)
}

/// Removes saved credentials for `organization`.
pub fn delete_credentials(store: &SecretStore, organization: &str) -> Result<()> {
    let key = ado_credential_ref(organization);
    store.delete(&key)?;
    Ok(())
}

/// Parameters for Entra ID OAuth PKCE token exchange / refresh.
#[derive(Debug, Clone)]
pub struct EntraConfig {
    /// OAuth 2.0 v2 base URL (overridable in wiremock tests).
    pub auth_base_url: String,
    /// Public client ID.
    pub client_id: String,
}

impl Default for EntraConfig {
    fn default() -> Self {
        Self {
            auth_base_url: DEFAULT_AUTHORIZE_BASE.into(),
            client_id: DEFAULT_ENTRA_CLIENT_ID.into(),
        }
    }
}

/// Runs the interactive Entra ID Authorization Code + PKCE flow in the system browser with a
/// local loopback listener on `127.0.0.1`.
pub async fn sign_in_entra_interactive(cfg: &EntraConfig) -> Result<AdoAuth> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| Error::Auth(format!("loopback bind failed: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| Error::Auth(e.to_string()))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let verifier = generate_pkce_verifier();
    let challenge = pkce_s256_challenge(&verifier);
    let authorize_url = format!(
        "{}/authorize?client_id={}&response_type=code&redirect_uri={}&response_mode=query&scope={}&code_challenge={}&code_challenge_method=S256",
        cfg.auth_base_url.trim_end_matches('/'),
        percent_encode(&cfg.client_id),
        percent_encode(&redirect_uri),
        percent_encode(ADO_RESOURCE_SCOPE),
        percent_encode(&challenge),
    );

    open_system_browser(&authorize_url)?;

    let code = tokio::task::spawn_blocking(move || receive_loopback_code(&listener))
        .await
        .map_err(|e| Error::Auth(e.to_string()))??;

    exchange_auth_code(cfg, &code, &redirect_uri, &verifier).await
}

/// Exchanges an authorization code + PKCE verifier for access and refresh tokens.
pub async fn exchange_auth_code(
    cfg: &EntraConfig,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<AdoAuth> {
    let url = format!("{}/token", cfg.auth_base_url.trim_end_matches('/'));
    let http = reqwest::Client::new();
    let resp = http
        .post(&url)
        .form(&[
            ("client_id", cfg.client_id.as_str()),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", code_verifier),
            ("scope", ADO_RESOURCE_SCOPE),
        ])
        .send()
        .await
        .map_err(|e| Error::Network(e.to_string()))?;

    parse_token_response(resp).await
}

/// Refreshes an expired Entra ID access token using its refresh token.
pub async fn refresh_entra_token(cfg: &EntraConfig, refresh_token: &SecretString) -> Result<AdoAuth> {
    let url = format!("{}/token", cfg.auth_base_url.trim_end_matches('/'));
    let http = reqwest::Client::new();
    let resp = http
        .post(&url)
        .form(&[
            ("client_id", cfg.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.expose()),
            ("scope", ADO_RESOURCE_SCOPE),
        ])
        .send()
        .await
        .map_err(|e| Error::Network(e.to_string()))?;

    parse_token_response(resp).await
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    refresh_token: Option<String>,
}

async fn parse_token_response(resp: reqwest::Response) -> Result<AdoAuth> {
    let status = resp.status();
    if status.as_u16() == 401 {
        return Err(Error::Unauthorized);
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(Error::Auth(format!("token endpoint HTTP {status}: {body}")));
    }
    let reply: TokenReply = resp
        .json()
        .await
        .map_err(|e| Error::Protocol(e.to_string()))?;
    Ok(AdoAuth::Entra {
        access_token: SecretString::new(reply.access_token),
        refresh_token: reply.refresh_token.map(SecretString::new),
    })
}

fn receive_loopback_code(listener: &TcpListener) -> Result<String> {
    let (mut stream, _) = listener
        .accept()
        .map_err(|e| Error::Auth(format!("loopback accept failed: {e}")))?;
    let mut buf = [0u8; 4096];
    let n = stream
        .read(&mut buf)
        .map_err(|e| Error::Auth(format!("loopback read failed: {e}")))?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("");
    let query = path.split_once('?').map_or("", |(_, q)| q);
    let mut code = None;
    let mut err_desc = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "code" {
                code = Some(v.to_owned());
            } else if k == "error_description" || k == "error" {
                err_desc = Some(v.to_owned());
            }
        }
    }
    let html = if code.is_some() {
        "<html><body><h3>Signed in to ChimpIDE</h3><p>You can close this browser tab.</p></body></html>"
    } else {
        "<html><body><h3>Sign-in failed</h3><p>Return to ChimpIDE for details.</p></body></html>"
    };
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = stream.write_all(reply.as_bytes());
    let _ = stream.flush();

    code.ok_or_else(|| {
        Error::Auth(err_desc.unwrap_or_else(|| "no authorization code in callback".into()))
    })
}

fn open_system_browser(url: &str) -> Result<()> {
    #[cfg(windows)]
    {
        Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| Error::Auth(format!("could not open browser: {e}")))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| Error::Auth(format!("could not open browser: {e}")))?;
        Ok(())
    }
}

/// Generates a URL-safe PKCE code verifier (64 chars).
#[must_use]
pub fn generate_pkce_verifier() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    let mut state = (seed as u64) ^ (u64::from(std::process::id()).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut bytes = [0u8; 48];
    for b in &mut bytes {
        // SplitMix64
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        *b = ((z ^ (z >> 31)) & 0xFF) as u8;
    }
    base64url_encode(&bytes)
}

/// Computes RFC 7636 S256 PKCE code challenge (`BASE64URL(SHA256(verifier))`).
#[must_use]
pub fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = sha256(verifier.as_bytes());
    base64url_encode(&digest)
}

fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

/// Pure-Rust FIPS 180-4 SHA-256 (used only for PKCE S256 challenge).
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
        0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
        0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
        0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
        0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
        0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
