//! Two ways to reach Claude, behind one `complete_json` function:
//!
//! - **Claude Code CLI**: runs `claude -p` locally, using whatever Claude plan the user is
//!   logged into. No API key needed, but Claude Code must be installed and signed in.
//! - **Anthropic API**: raw HTTP to the Messages API (Rust has no official SDK), billed to
//!   the user's API key.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use reqwest::{Client, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::error::{AppError, AppResult};

const API_BASE: &str = "https://api.anthropic.com/v1";
const API_VERSION: &str = "2026-10-21";
const API_MODEL: &str = "claude-opus-5-5";
/// Lets the API re-run a declined request on Anthropic's recommended fallback model.
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const CLI_TIMEOUT: Duration = Duration::from_secs(240);

/// Which Claude the user picked in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderChoice {
    Cli,
    Api,
    Off,
}

impl ProviderChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Api => "api",
            Self::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "cli" => Some(Self::Cli),
            "api" => Some(Self::Api),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

pub enum Backend<'a> {
    Cli { exe: &'a Path, workdir: &'a Path },
    Api { http: &'a Client, key: &'a str },
}

/// The chosen option with everything it needs to run, checked and ready.
pub enum Configured {
    Cli(PathBuf),
    Api(String),
}

impl Configured {
    pub fn backend<'a>(&'a self, http: &'a Client, workdir: &'a Path) -> Backend<'a> {
        match self {
            Self::Cli(exe) => Backend::Cli { exe, workdir },
            Self::Api(key) => Backend::Api { http, key },
        }
    }

    /// Shown to the user next to Claude's reasons.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Cli(_) => "Claude Code",
            Self::Api(_) => "the Claude API",
        }
    }
}

/// Gets the chosen option ready: finds and checks Claude Code, or reads the API key.
/// Returns None when Claude is turned off.
pub async fn configure(choice: ProviderChoice) -> AppResult<Option<Configured>> {
    match choice {
        ProviderChoice::Off => Ok(None),
        ProviderChoice::Cli => {
            let exe = find_cli().ok_or_else(|| {
                AppError::Invalid(
                    "Claude Code isn't installed, or Betterloxd can't find it.".into(),
                )
            })?;
            cli_status(&exe).await?;
            Ok(Some(Configured::Cli(exe)))
        }
        ProviderChoice::Api => {
            let key = tokio::task::spawn_blocking(|| {
                crate::secrets::require(crate::secrets::Provider::Anthropic)
            })
            .await
            .map_err(|e| AppError::Other(e.to_string()))??;
            Ok(Some(Configured::Api(key)))
        }
    }
}

/// Sends one prompt and returns JSON matching `schema`.
pub async fn complete_json(
    backend: Backend<'_>,
    system: &str,
    prompt: &str,
    schema: &Value,
) -> AppResult<Value> {
    match backend {
        Backend::Cli { exe, workdir } => cli_complete(exe, workdir, system, prompt, schema).await,
        Backend::Api { http, key } => api_complete(http, key, system, prompt, schema).await,
    }
}

// ---------- Claude Code CLI ----------

/// Finds the `claude` executable. Apps launched from a desktop menu often get a shorter
/// PATH than a terminal, so common install locations are checked too.
pub fn find_cli() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        for sub in [
            ".local/bin",
            ".claude/local",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
        ] {
            dirs.push(home.join(sub));
        }
    }
    dirs.extend(["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin"].map(PathBuf::from));
    dirs.iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

async fn cli_complete(
    exe: &Path,
    workdir: &Path,
    system: &str,
    prompt: &str,
    schema: &Value,
) -> AppResult<Value> {
    let mut child = tokio::process::Command::new(exe)
        .args(["-p", "--output-format", "json", "--json-schema"])
        .arg(schema.to_string())
        .arg("--system-prompt")
        .arg(system)
        // A plain question-and-answer call: no tools, MCP servers, skills or saved session.
        .args([
            "--tools",
            "",
            "--strict-mcp-config",
            "--disable-slash-commands",
        ])
        .arg("--no-session-persistence")
        // Run from the app's own folder so no project's CLAUDE.md gets loaded.
        .current_dir(workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::Other(format!("Couldn't start Claude Code: {e}")))?;

    // The prompt goes in on stdin, so it can be long without hitting argument limits.
    let mut stdin = child.stdin.take().expect("stdin is piped");
    stdin
        .write_all(prompt.as_bytes())
        .await
        .map_err(|e| AppError::Other(e.to_string()))?;
    drop(stdin);

    let output = tokio::time::timeout(CLI_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| AppError::Other("Claude Code took too long to answer.".into()))?
        .map_err(|e| AppError::Other(e.to_string()))?;

    parse_cli_output(&output.stdout, &output.stderr)
}

/// Reads the JSON that `claude -p --output-format json` prints.
fn parse_cli_output(stdout: &[u8], stderr: &[u8]) -> AppResult<Value> {
    let Ok(out) = serde_json::from_slice::<Value>(stdout) else {
        let msg = String::from_utf8_lossy(if stderr.is_empty() { stdout } else { stderr });
        return Err(AppError::Other(format!(
            "Claude Code failed: {}",
            msg.trim()
        )));
    };
    let ok = out["subtype"] == "success" && out["is_error"] != true;
    match out.get("structured_output") {
        Some(v) if ok && !v.is_null() => Ok(v.clone()),
        _ => Err(AppError::Other(format!(
            "Claude Code returned an error: {}",
            out["result"].as_str().unwrap_or("no structured answer")
        ))),
    }
}

/// Checks Claude Code is installed and signed in, without using any of the plan.
pub async fn cli_status(exe: &Path) -> AppResult<()> {
    let out = tokio::process::Command::new(exe)
        .args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| AppError::Other(format!("Couldn't start Claude Code: {e}")))?;
    let status: Value = serde_json::from_slice(&out.stdout).map_err(|_| {
        AppError::Other("Couldn't read Claude Code's login status. Is it up to date?".into())
    })?;
    if status["loggedIn"] == true {
        Ok(())
    } else {
        Err(AppError::Invalid(
            "Claude Code is installed but not signed in. Run `claude` in a terminal to sign in."
                .into(),
        ))
    }
}

// ---------- Anthropic API ----------

fn api_request(http: &Client, key: &str, method: reqwest::Method, path: &str) -> RequestBuilder {
    http.request(method, format!("{API_BASE}{path}"))
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
}

/// Checks the key by listing models, which costs no tokens.
pub async fn verify_key(http: &Client, key: &str) -> AppResult<()> {
    let res = api_request(http, key, reqwest::Method::GET, "/models")
        .query(&[("limit", "1")])
        .send()
        .await?;
    match res.status() {
        s if s.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED => Err(AppError::Invalid("Anthropic rejected this key.".into())),
        StatusCode::FORBIDDEN => Err(AppError::Invalid(
            "This Anthropic key doesn't have permission to use the API.".into(),
        )),
        s => Err(AppError::Other(format!(
            "The Anthropic API returned HTTP {s}."
        ))),
    }
}

async fn api_complete(
    http: &Client,
    key: &str,
    system: &str,
    prompt: &str,
    schema: &Value,
) -> AppResult<Value> {
    let body = json!({
        "model": API_MODEL,
        "max_tokens": 16000,
        "system": system,
        "messages": [{ "role": "user", "content": prompt }],
        "output_config": {
            "effort": "medium",
            "format": { "type": "json_schema", "schema": schema },
        },
        "fallbacks": "default",
    });
    let res = api_request(http, key, reqwest::Method::POST, "/messages")
        .header("anthropic-beta", FALLBACK_BETA)
        .json(&body)
        .send()
        .await?;
    let status = res.status();
    let msg: Value = res.json().await?;
    if !status.is_success() {
        let detail = msg["error"]["message"].as_str().unwrap_or("unknown error");
        return Err(AppError::Other(format!(
            "Anthropic API error ({status}): {detail}"
        )));
    }
    parse_api_message(&msg)
}

/// Pulls the JSON answer out of a Messages API response.
fn parse_api_message(msg: &Value) -> AppResult<Value> {
    match msg["stop_reason"].as_str() {
        Some("refusal") => return Err(AppError::Other("Claude declined this request.".into())),
        Some("max_tokens") => return Err(AppError::Other("Claude's answer was cut off.".into())),
        _ => {}
    }
    // Skip thinking and other non-text blocks; the structured answer is in the text.
    let text: String = msg["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    serde_json::from_str(&text)
        .map_err(|_| AppError::Other("Claude's answer wasn't valid JSON.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_success_returns_structured_output() {
        let out = br#"{"type":"result","subtype":"success","is_error":false,
            "result":"{\"ok\":true}","structured_output":{"ok":true}}"#;
        assert_eq!(parse_cli_output(out, b"").unwrap(), json!({"ok": true}));
    }

    #[test]
    fn cli_errors_are_reported() {
        let out = br#"{"type":"result","subtype":"error_during_execution","is_error":true,
            "result":"Usage limit reached"}"#;
        let err = parse_cli_output(out, b"").unwrap_err().to_string();
        assert!(err.contains("Usage limit reached"), "{err}");

        let err = parse_cli_output(b"", b"command not found")
            .unwrap_err()
            .to_string();
        assert!(err.contains("command not found"), "{err}");
    }

    #[test]
    fn api_text_blocks_are_joined_and_parsed() {
        let msg = json!({
            "stop_reason": "end_turn",
            "content": [
                { "type": "thinking", "thinking": "" },
                { "type": "text", "text": "{\"picks\":" },
                { "type": "text", "text": "[1,2]}" },
            ]
        });
        assert_eq!(parse_api_message(&msg).unwrap(), json!({"picks": [1, 2]}));
    }

    #[test]
    fn api_refusal_is_an_error() {
        let msg = json!({ "stop_reason": "refusal", "content": [] });
        assert!(parse_api_message(&msg).is_err());
    }

    /// Makes a real call through the local Claude Code install (uses a little of your plan).
    /// Run with: cargo test -- --ignored claude_code_live
    #[test]
    #[ignore]
    fn claude_code_live() {
        let exe = find_cli().expect("claude not found");
        let dir = std::env::temp_dir();
        let schema = json!({
            "type": "object",
            "properties": { "ok": { "type": "boolean" } },
            "required": ["ok"],
            "additionalProperties": false,
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            cli_status(&exe).await.unwrap();
            let backend = Backend::Cli {
                exe: &exe,
                workdir: &dir,
            };
            let v = complete_json(
                backend,
                "Answer only with JSON.",
                "Reply with ok=true.",
                &schema,
            )
            .await
            .unwrap();
            assert_eq!(v, json!({ "ok": true }));
        });
    }

    #[test]
    fn provider_choice_round_trips() {
        for p in [
            ProviderChoice::Cli,
            ProviderChoice::Api,
            ProviderChoice::Off,
        ] {
            assert_eq!(ProviderChoice::parse(p.as_str()), Some(p));
        }
        assert_eq!(ProviderChoice::parse("nope"), None);
    }
}
