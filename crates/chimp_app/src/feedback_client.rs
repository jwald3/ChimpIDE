//! HTTP client for reading and updating in-app user feedback (e.g. Survey Intelligence
//! `GET/PUT /api/feedback`), supporting Windows Integrated Auth (Kerberos/NTLM Negotiate) via
//! Windows' built-in `curl.exe` with `CREATE_NO_WINDOW`.

use std::process::{Command, Stdio};

use chimp_core::config::FeedbackAuth;
use serde::Deserialize;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const STATUS_MARKER: &str = "\n__CHIMP_HTTP_STATUS__:";

/// Status bucket counts returned by `GET /api/feedback`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackCounts {
    /// Brand-new open items.
    #[serde(default)]
    pub open: usize,
    /// Items previously marked done that came back not fixed.
    #[serde(default)]
    pub not_fixed: usize,
    /// Resolved items.
    #[serde(default)]
    pub done: usize,
    /// Declined items.
    #[serde(default)]
    pub wont_do: usize,
}

/// One user feedback item returned by the application's feedback API.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackItem {
    /// Database primary key (`FeedbackId`).
    pub feedback_id: u64,
    /// Route/page key where the feedback was submitted (e.g. `"workspace"`, `"search"`).
    #[serde(default)]
    pub page: Option<String>,
    /// `data-feedback="<area>"` UI region name (e.g. `"assistant-suggestion"`, `"file"`).
    #[serde(default)]
    pub area: Option<String>,
    /// Quoted text from the UI element the user pointed at.
    #[serde(default)]
    pub pointed: Option<String>,
    /// Category: `broken`, `easier`, `unclear`, `missing`, `looks`, `other`.
    #[serde(default)]
    pub kind: String,
    /// The user's note describing the bug or improvement.
    #[serde(default)]
    pub note: String,
    /// Status: `open`, `notFixed`, `done`, `wontDo`.
    #[serde(default)]
    pub status: String,
    /// Optional domain document/entity id.
    #[serde(default)]
    pub document_id: Option<u64>,
    /// Optional document/file name shown on screen.
    #[serde(default)]
    pub document_name: Option<String>,
    /// Optional location inside the document (e.g. `Sheet1!B5`, `table 0, row 15`).
    #[serde(default)]
    pub file_place: Option<String>,
    /// Optional question text at that location.
    #[serde(default)]
    pub question: Option<String>,
    /// Optional answer id behind what was pointed at.
    #[serde(default)]
    pub answer_id: Option<u64>,
    /// Sensitivity class (e.g. `"None"`, `"PersonalContact"`).
    #[serde(default)]
    pub sensitivity: Option<String>,
    /// Windows account or username of the person who gave feedback.
    #[serde(default)]
    pub given_by: String,
    /// ISO-8601 submission timestamp.
    #[serde(default)]
    pub given_on: String,
    /// Account that closed/updated the item.
    #[serde(default)]
    pub closed_by: Option<String>,
    /// ISO-8601 closing timestamp.
    #[serde(default)]
    pub closed_on: Option<String>,
    /// What was done, why not, or why it came back `notFixed`.
    #[serde(default)]
    pub closing_note: Option<String>,
}

impl FeedbackItem {
    /// Compact `page / area` display location.
    #[must_use]
    pub fn location_label(&self) -> String {
        match (self.page.as_deref(), self.area.as_deref()) {
            (Some(p), Some(a)) if !p.is_empty() && !a.is_empty() => format!("{p} / {a}"),
            (Some(p), _) if !p.is_empty() => p.to_owned(),
            (_, Some(a)) if !a.is_empty() => a.to_owned(),
            _ => "general".into(),
        }
    }

    /// Formats a rich structured Markdown context block for Claude Code / AI Assistant.
    #[must_use]
    pub fn to_ai_context(&self, env_name: &str) -> String {
        let mut out = format!(
            "## User Feedback #{} [{}] (env: {}, status: {})\n",
            self.feedback_id, self.kind, env_name, self.status
        );
        if let Some(page) = &self.page {
            out.push_str(&format!("- **Page:** `{page}`\n"));
        }
        if let Some(area) = &self.area {
            out.push_str(&format!(
                "- **UI Area (`data-feedback`):** `{area}` (search codebase for `data-feedback=\"{area}\"`)\n"
            ));
        }
        if let Some(doc) = &self.document_name {
            let id_tag = self
                .document_id
                .map_or_else(String::new, |id| format!(" (documentId: {id})"));
            out.push_str(&format!("- **Document:** `{doc}`{id_tag}\n"));
        } else if let Some(id) = self.document_id {
            out.push_str(&format!("- **Document ID:** `{id}`\n"));
        }
        if let Some(place) = &self.file_place {
            out.push_str(&format!("- **File Place:** `{place}`\n"));
        }
        if let Some(q) = &self.question {
            out.push_str(&format!("- **Question:** {q}\n"));
        }
        if let Some(aid) = self.answer_id {
            out.push_str(&format!("- **Answer ID:** `{aid}`\n"));
        }
        out.push_str(&format!(
            "- **Reported By:** `{}` on {}\n",
            self.given_by, self.given_on
        ));
        if let Some(pointed) = &self.pointed
            && !pointed.trim().is_empty()
        {
            out.push_str(&format!("\n### Pointed At On Screen\n> {}\n", pointed.trim()));
        }
        out.push_str(&format!("\n### User's Feedback Note\n{}\n", self.note.trim()));
        if let Some(cn) = &self.closing_note
            && !cn.trim().is_empty()
        {
            out.push_str(&format!(
                "\n### Prior Closing / Reopen Note\n{}\n",
                cn.trim()
            ));
        }
        out
    }

    /// Suggested prompt to pre-fill in the AI Assistant for this feedback item.
    #[must_use]
    pub fn suggested_ai_prompt(&self, env_name: &str) -> String {
        let loc = self.location_label();
        format!(
            "Address User Feedback #{} ({}, {loc}, env: {env_name}): {}\n\n\
             Investigate the root cause in the codebase (and inspect the live document/data via MCP if relevant), \
             implement a clean fix, and run the relevant build/tests.\n\
             End with a 1-sentence closing note for #{} summarizing what was fixed.",
            self.feedback_id,
            self.kind,
            self.note.trim(),
            self.feedback_id
        )
    }
}

/// Builds a crisp single- or multi-item AI prompt for fixing 1, 2, N, or all feedback items together.
#[must_use]
pub fn suggested_batch_ai_prompt(items: &[FeedbackItem], env_name: &str) -> String {
    if items.len() == 1 {
        return items[0].suggested_ai_prompt(env_name);
    }
    let mut out = format!(
        "Address the following {} user feedback items (env: {env_name}) in one cohesive pass:\n\n",
        items.len()
    );
    for (idx, item) in items.iter().enumerate() {
        let doc_hint = item
            .document_name
            .as_deref()
            .map_or_else(String::new, |d| format!(" [doc: {d}]"));
        out.push_str(&format!(
            "{}. #{} [{}] ({}){doc_hint}: {}\n",
            idx + 1,
            item.feedback_id,
            item.kind,
            item.location_label(),
            item.note.trim()
        ));
    }
    out.push_str(
        "\nWork through every item systematically:\n\
         - Inspect the relevant frontend (`data-feedback` area) and backend code (and live data via MCP where helpful).\n\
         - Implement clean fixes for each item and run the build and test suite to verify.\n\
         - In your final summary, list each feedback `#ID` with a concise 1-sentence closing note of what was fixed (or why it could not be fixed) so they can be closed in the Feedback Inbox.",
    );
    out
}

/// Response payload from `GET /api/feedback`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackListResponse {
    /// False if the Feedback DB migration hasn't been applied on this environment yet.
    #[serde(default = "default_true")]
    pub available: bool,
    /// Open + NotFixed total count.
    #[serde(default)]
    pub open: usize,
    /// Per-status counts.
    #[serde(default)]
    pub counts: FeedbackCounts,
    /// Matching feedback items.
    #[serde(default)]
    pub feedback: Vec<FeedbackItem>,
}

const fn default_true() -> bool {
    true
}

/// Fetches feedback items from `{base_url}/{endpoint}`.
pub fn fetch_feedback(
    base_url: &str,
    endpoint: &str,
    auth: FeedbackAuth,
    status: &str,
    kind: Option<&str>,
    top: usize,
) -> Result<FeedbackListResponse, String> {
    let base = base_url.trim().trim_end_matches('/');
    let ep = endpoint.trim().trim_start_matches('/');
    let mut url = format!("{base}/{ep}?status={status}&top={top}");
    if let Some(k) = kind
        && !k.is_empty()
        && k != "all"
    {
        url.push_str("&kind=");
        url.push_str(k);
    }

    let (http_code, body) = run_curl("GET", &url, auth, None)?;
    if !(200..300).contains(&http_code) {
        return Err(describe_http_error(http_code, &body, &url));
    }
    serde_json::from_str::<FeedbackListResponse>(&body).map_err(|e| {
        let preview: String = body.chars().take(180).collect();
        format!("Invalid JSON from feedback API ({e}): {preview}")
    })
}

/// Updates a feedback item's status (`done`, `wontDo`, `notFixed`, `open`) and optional closing note.
pub fn update_feedback_status(
    base_url: &str,
    endpoint: &str,
    auth: FeedbackAuth,
    feedback_id: u64,
    status: &str,
    closing_note: Option<&str>,
) -> Result<(), String> {
    let base = base_url.trim().trim_end_matches('/');
    let ep = endpoint.trim().trim_start_matches('/');
    let url = format!("{base}/{ep}/{feedback_id}");
    let payload = serde_json::json!({
        "status": status,
        "note": closing_note.map(str::trim).filter(|s| !s.is_empty()),
    })
    .to_string();

    let (http_code, body) = run_curl("PUT", &url, auth, Some(&payload))?;
    if !(200..300).contains(&http_code) {
        return Err(describe_http_error(http_code, &body, &url));
    }
    Ok(())
}

fn run_curl(
    method: &str,
    url: &str,
    auth: FeedbackAuth,
    json_body: Option<&str>,
) -> Result<(u16, String), String> {
    let curl_exe = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut cmd = Command::new(curl_exe);
    cmd.args([
        "-sS",
        "--connect-timeout",
        "8",
        "--max-time",
        "25",
        "-X",
        method,
        "-H",
        "Accept: application/json",
    ]);
    if auth == FeedbackAuth::Negotiate {
        cmd.args(["--negotiate", "-u", ":"]);
    }
    if let Some(body) = json_body {
        cmd.args(["-H", "Content-Type: application/json", "--data-raw", body]);
    }
    cmd.args(["-w", "\n__CHIMP_HTTP_STATUS__:%{http_code}", url]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run `{curl_exe}`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("Request to {url} failed (check VPN/network)")
        } else {
            format!("Could not reach {url}: {stderr}")
        });
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let (body, status_str) = raw
        .rsplit_once(STATUS_MARKER)
        .ok_or_else(|| "Unexpected response format from curl".to_owned())?;
    let code = status_str
        .trim()
        .parse::<u16>()
        .map_err(|_| format!("Invalid HTTP status `{}`", status_str.trim()))?;
    Ok((code, body.to_owned()))
}

fn describe_http_error(code: u16, body: &str, url: &str) -> String {
    let api_err = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned));
    match code {
        401 => format!(
            "HTTP 401 Unauthorized from {url} — Windows Negotiate sign-in was rejected (check domain/VPN). {}",
            api_err.unwrap_or_default()
        ),
        403 => api_err.unwrap_or_else(|| {
            format!("HTTP 403 Forbidden from {url} — your account is not in the Feedback admin group.")
        }),
        404 => api_err.unwrap_or_else(|| format!("HTTP 404 Not Found: {url}")),
        503 => api_err.unwrap_or_else(|| format!("HTTP 503 Unavailable: {url}")),
        _ => api_err.unwrap_or_else(|| {
            let snippet: String = body.chars().take(160).collect();
            format!("HTTP {code} from {url}: {snippet}")
        }),
    }
}
