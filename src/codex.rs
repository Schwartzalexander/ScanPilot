//! ChatGPT-plan OAuth and Responses transport. No credentials enter portable config/backups.
//! Protocol references: OpenCode packages/core/src/plugin/provider/openai.ts and
//! openai/codex codex-rs/login/src/server.rs. Never read or change their auth stores.
use crate::config::ModelSelection;
use anyhow::{Context, Result, bail, ensure};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use rand::RngCore;
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const ISSUER: &str = "https://auth.openai.com";
const BASE: &str = "https://chatgpt.com/backend-api/codex";
// Inventory protocol baseline, verified against openai/codex rust-v0.180.0.
// This is not ScanPilot's application version or User-Agent.
const MODEL_PROTOCOL_VERSION: &str = "0.180.0";
const MAX_RESPONSE: usize = 16 * 1024 * 1024;
static AUTH: OnceLock<Mutex<HashMap<PathBuf, Tokens>>> = OnceLock::new();

fn auth() -> &'static Mutex<HashMap<PathBuf, Tokens>> {
    AUTH.get_or_init(|| Mutex::new(HashMap::new()))
}

// Deliberately no Debug: tokens must never appear in diagnostic output.
#[derive(Clone, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    #[serde(default)]
    id_token: String,
    #[serde(default = "default_expiry")]
    expires_in: u64,
    #[serde(skip)]
    expires_at: i64,
    #[serde(skip)]
    account_id: String,
}
fn default_expiry() -> u64 {
    3600
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodexModel {
    pub id: String,
    pub reasoning: Vec<String>,
    pub vision: bool,
}

fn profile(app_dir: &Path) -> Result<PathBuf> {
    app_dir
        .canonicalize()
        .context("Locate ScanPilot profile for account credentials")
}
fn entry(app_dir: &Path) -> Result<keyring::Entry> {
    let path = profile(app_dir)?;
    let key = format!(
        "{:x}",
        Sha256::digest(path.to_string_lossy().to_lowercase().as_bytes())
    );
    keyring::Entry::new("ScanPilot.ChatGPT", &key).context("Open Windows credential storage")
}
pub fn connected(app_dir: &Path) -> Result<bool> {
    match entry(app_dir)?.get_password() {
        Ok(value) => Ok(!value.is_empty()),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(_) => bail!("Cannot read ChatGPT connection from Windows credential storage"),
    }
}
pub fn disconnect(app_dir: &Path) -> Result<()> {
    let mut cache = auth()
        .lock()
        .map_err(|_| anyhow::anyhow!("Account storage is busy"))?;
    match entry(app_dir)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(_) => bail!("Cannot remove ChatGPT credentials from Windows credential storage"),
    }
    cache.remove(&profile(app_dir)?);
    Ok(())
}
fn client(timeout: u64) -> Result<Client> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout))
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("ScanPilot/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("Create OpenAI HTTPS client")
}
fn model_client(timeout: u64) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout))
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("ScanPilot/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("Create OpenAI model HTTPS client")
}
fn json_response(response: Response) -> Result<Value> {
    let status = response.status();
    ensure!(
        status.is_success(),
        "OpenAI request failed (HTTP {}). Check your account, plan and usage limits; reconnect if authorization expired.",
        status.as_u16()
    );
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE as u64 + 1)
        .read_to_end(&mut bytes)
        .context("Read OpenAI response")?;
    ensure!(
        bytes.len() <= MAX_RESPONSE,
        "OpenAI response exceeded 16 MiB"
    );
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid OpenAI JSON response"))
}
fn exchange(http: &Client, fields: &[(&str, &str)]) -> Result<Tokens> {
    exchange_at(http, &format!("{ISSUER}/oauth/token"), fields)
}
fn exchange_at(http: &Client, endpoint: &str, fields: &[(&str, &str)]) -> Result<Tokens> {
    let response = http
        .post(endpoint)
        .form(fields)
        .send()
        .map_err(|_| anyhow::anyhow!("OpenAI sign-in connection failed; try again"))?;
    let value = json_response(response)?;
    let mut tokens: Tokens = serde_json::from_value(value)
        .map_err(|_| anyhow::anyhow!("OpenAI returned incomplete sign-in credentials"))?;
    ensure!(
        !tokens.access_token.is_empty() && !tokens.refresh_token.is_empty(),
        "Missing OpenAI credentials"
    );
    tokens.account_id = account_id(&tokens.id_token)
        .or_else(|| account_id(&tokens.access_token))
        .context("OpenAI credentials do not identify a ChatGPT account")?;
    tokens.expires_at = chrono::Utc::now().timestamp() + tokens.expires_in.min(86400) as i64;
    Ok(tokens)
}
fn account_id(token: &str) -> Option<String> {
    // Metadata only, from the HTTPS token endpoint; this is not JWT signature verification.
    let bytes = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .or_else(|| claims["chatgpt_account_id"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}
fn save_tokens(app_dir: &Path, tokens: &Tokens) -> Result<()> {
    // Only the refresh token is persisted. Access/ID JWTs can exceed Windows'
    // credential blob limit and are unnecessary after the next refresh.
    entry(app_dir)?
        .set_password(&tokens.refresh_token)
        .map_err(|_| {
            anyhow::anyhow!("Cannot save ChatGPT refresh token in Windows credential storage")
        })
}
fn credentials(app_dir: &Path, http: &Client) -> Result<Tokens> {
    // Serialize refresh-token rotation and disconnect across all workers.
    let mut cache = auth()
        .lock()
        .map_err(|_| anyhow::anyhow!("Account storage is busy"))?;
    let path = profile(app_dir)?;
    if let Some(tokens) = cache.get(&path)
        && tokens.expires_at > chrono::Utc::now().timestamp() + 60
    {
        return Ok(tokens.clone());
    }
    let refresh = entry(app_dir)?
        .get_password()
        .map_err(|_| anyhow::anyhow!("Connect your OpenAI account in Settings → AI provider"))?;
    let tokens = exchange(
        http,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT_ID),
            ("refresh_token", &refresh),
        ],
    )?;
    save_tokens(app_dir, &tokens)?;
    cache.insert(path, tokens.clone());
    Ok(tokens)
}
#[cfg(test)]
fn authorized(http: &Client, url: &str, tokens: &Tokens) -> reqwest::blocking::RequestBuilder {
    http.get(url)
        .bearer_auth(&tokens.access_token)
        .header("ChatGPT-Account-Id", &tokens.account_id)
        .header("originator", "scanpilot")
}

fn random() -> String {
    let mut bytes = [0_u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
fn authorize_url(redirect: &str, verifier: &str, state: &str) -> Result<reqwest::Url> {
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = reqwest::Url::parse(&format!("{ISSUER}/oauth/authorize"))?;
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", CLIENT_ID),
        ("redirect_uri", redirect),
        ("scope", "openid profile email offline_access"),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("id_token_add_organizations", "true"),
        ("codex_cli_simplified_flow", "true"),
        ("originator", "scanpilot"),
    ]);
    Ok(url)
}
fn callback_code(target: &str, state: &str) -> Result<Option<String>> {
    let url = reqwest::Url::parse(&format!("http://localhost{target}"))
        .map_err(|_| anyhow::anyhow!("Invalid sign-in callback"))?;
    if url.path() != "/auth/callback" {
        return Ok(None);
    }
    let params: Vec<_> = url.query_pairs().collect();
    let value = |name| {
        params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_ref())
    };
    ensure!(
        params.iter().filter(|(key, _)| key == "state").count() == 1
            && value("state") == Some(state),
        "Sign-in callback state does not match"
    );
    ensure!(
        value("error").is_none(),
        "OpenAI sign-in was denied or cancelled"
    );
    let code = value("code")
        .filter(|s| !s.is_empty())
        .context("Missing sign-in authorization code")?;
    ensure!(
        params.iter().filter(|(key, _)| key == "code").count() == 1,
        "Duplicate sign-in authorization code"
    );
    Ok(Some(code.to_owned()))
}
fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// Short-lived loopback listener with PKCE, CSRF state, cancellation and five-minute expiry.
/// Never cancel another application's listener if its registered port is occupied.
pub fn login(app_dir: &Path, cancelled: &AtomicBool) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:1455")
        .or_else(|_| TcpListener::bind("127.0.0.1:1457"))
        .context("ChatGPT login needs local port 1455 or 1457; both are occupied")?;
    listener.set_nonblocking(true)?;
    let redirect = format!(
        "http://localhost:{}/auth/callback",
        listener.local_addr()?.port()
    );
    let verifier = random();
    let state = random();
    let url = authorize_url(&redirect, &verifier, &state)?;
    webbrowser::open(url.as_str()).context("Cannot open the browser for OpenAI sign-in")?;
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "OpenAI sign-in cancelled"
        );
        let (mut stream, _) = match listener.accept() {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(error) => return Err(error).context("Receive OpenAI sign-in callback"),
        };
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut line = String::new();
        if BufReader::new((&mut stream).take(8193))
            .read_line(&mut line)
            .is_err()
            || line.len() > 8192
        {
            respond(&mut stream, "400 Bad Request", "Invalid request");
            continue;
        }
        let parts: Vec<_> = line.split_whitespace().collect();
        if parts.len() != 3
            || parts[0] != "GET"
            || !parts[1].starts_with('/')
            || parts[1].starts_with("//")
        {
            respond(&mut stream, "400 Bad Request", "Invalid request");
            continue;
        }
        let code = match callback_code(parts[1], &state) {
            Ok(Some(code)) => code,
            Ok(None) => {
                respond(&mut stream, "404 Not Found", "Not found");
                continue;
            }
            Err(error) => {
                respond(
                    &mut stream,
                    "400 Bad Request",
                    "Sign-in not accepted. Return to ScanPilot and retry.",
                );
                if error.to_string() == "OpenAI sign-in was denied or cancelled" {
                    return Err(error);
                }
                continue;
            }
        };
        let result = (|| -> Result<()> {
            let tokens = exchange(
                &client(30)?,
                &[
                    ("grant_type", "authorization_code"),
                    ("client_id", CLIENT_ID),
                    ("code", &code),
                    ("redirect_uri", &redirect),
                    ("code_verifier", &verifier),
                ],
            )?;
            let mut cache = auth()
                .lock()
                .map_err(|_| anyhow::anyhow!("Account storage is busy"))?;
            ensure!(
                !cancelled.load(Ordering::Acquire),
                "OpenAI sign-in cancelled"
            );
            save_tokens(app_dir, &tokens)?;
            cache.insert(profile(app_dir)?, tokens);
            Ok(())
        })();
        respond(
            &mut stream,
            if result.is_ok() {
                "200 OK"
            } else {
                "400 Bad Request"
            },
            if result.is_ok() {
                "<h1>ScanPilot</h1><p>Mit ChatGPT verbunden. Dieses Fenster kann geschlossen werden.</p>"
            } else {
                "<h1>ScanPilot</h1><p>Anmeldung fehlgeschlagen. Bitte zu ScanPilot zurueckkehren.</p>"
            },
        );
        return result;
    }
    bail!("OpenAI sign-in timed out. Please try again.")
}

pub struct Codex {
    client: Client,
    model_client: reqwest::Client,
    app_dir: PathBuf,
    models: OnceLock<Vec<CodexModel>>,
}

#[derive(Debug)]
pub(crate) struct QuestionResponse {
    pub text: String,
    pub searched: bool,
    pub sources: Vec<(String, String)>,
}

impl Codex {
    pub fn new(app_dir: &Path, timeout: u64) -> Result<Self> {
        Ok(Self {
            // Finish any token rotation atomically, even when a model task is cancelled.
            client: client(timeout.min(30))?,
            model_client: model_client(timeout)?,
            app_dir: app_dir.to_owned(),
            models: OnceLock::new(),
        })
    }
    pub fn models(&self) -> Result<Vec<CodexModel>> {
        self.models_with_cancel(&AtomicBool::new(false))
    }
    pub(crate) fn models_with_cancel(&self, cancelled: &AtomicBool) -> Result<Vec<CodexModel>> {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "Model request cancelled"
        );
        if let Some(models) = self.models.get() {
            return Ok(models.clone());
        }
        let tokens = credentials(&self.app_dir, &self.client)?;
        let value = crate::http::cancellable(cancelled, async {
            let mut response = self
                .model_client
                .get(format!(
                    "{BASE}/models?client_version={MODEL_PROTOCOL_VERSION}"
                ))
                .bearer_auth(&tokens.access_token)
                .header("ChatGPT-Account-Id", &tokens.account_id)
                .header("originator", "scanpilot")
                .send()
                .await
                .map_err(|_| {
                    anyhow::anyhow!("Cannot load ChatGPT models; check your connection")
                })?;
            ensure!(
                response.status().is_success(),
                "OpenAI request failed (HTTP {}). Check your account, plan and usage limits; reconnect if authorization expired.",
                response.status().as_u16()
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.context("Read OpenAI response")? {
                ensure!(
                    chunk.len() <= MAX_RESPONSE.saturating_sub(bytes.len()),
                    "OpenAI response exceeded 16 MiB"
                );
                bytes.extend_from_slice(&chunk);
            }
            serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("Invalid OpenAI JSON response"))
        })?;
        let models = parse_models(value)?;
        let _ = self.models.set(models.clone());
        Ok(models)
    }
    pub fn structured(
        &self,
        selection: &ModelSelection,
        system: &str,
        user: &str,
        image: Option<&[u8]>,
        schema: &Value,
        cancelled: &AtomicBool,
    ) -> Result<String> {
        self.request(selection, system, (user, image), schema, cancelled, false)
            .map(|response| response.text)
    }

    pub(crate) fn answer_question(
        &self,
        selection: &ModelSelection,
        system: &str,
        user: &str,
        schema: &Value,
        cancelled: &AtomicBool,
    ) -> Result<QuestionResponse> {
        self.request(selection, system, (user, None), schema, cancelled, true)
    }

    fn request(
        &self,
        selection: &ModelSelection,
        system: &str,
        input: (&str, Option<&[u8]>),
        schema: &Value,
        cancelled: &AtomicBool,
        research: bool,
    ) -> Result<QuestionResponse> {
        let (user, image) = input;
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "Model request cancelled"
        );
        let models = self.models_with_cancel(cancelled)?;
        let model = models.iter().find(|model| model.id == selection.model)
            .context("Selected model is not available for this ChatGPT account; reload models in settings")?;
        ensure!(
            model.reasoning.is_empty() || model.reasoning.contains(&selection.reasoning),
            "Selected reasoning level is not supported by this ChatGPT model"
        );
        ensure!(
            image.is_none() || model.vision,
            "Selected ChatGPT model does not accept page images"
        );
        let tokens = credentials(&self.app_dir, &self.client)?;
        let mut body = request_body(selection, system, user, image, schema);
        if research {
            enable_question_research(&mut body);
        }
        if model.reasoning.is_empty() {
            body.as_object_mut().unwrap().remove("reasoning");
        }
        send_response(
            &self.model_client,
            &format!("{BASE}/responses"),
            &tokens,
            &body,
            cancelled,
        )
    }
}
fn send_response(
    http: &reqwest::Client,
    endpoint: &str,
    tokens: &Tokens,
    body: &Value,
    cancelled: &AtomicBool,
) -> Result<QuestionResponse> {
    let (mut answer, output) = send_response_turn(http, endpoint, tokens, body, cancelled)?;
    if answer.text.trim().is_empty() && body["tool_choice"] == "auto" {
        // A completed research turn can contain only reasoning/search items.
        // With store=false we must replay these items, not use previous_response_id.
        // One tool-free continuation guarantees a bounded number of requests.
        let mut continuation = body.clone();
        let input = continuation["input"]
            .as_array_mut()
            .context("Missing ChatGPT question input")?;
        input.extend(output);
        input.push(json!({"role":"user","content":[{"type":"input_text","text":
            "Now answer the original latest_question using the supplied document context and any completed research above. Do not perform further searches. Return the required JSON with a nonempty answer; distinguish evidence, general knowledge and researched facts."}]}));
        continuation["tools"] = json!([]);
        continuation["tool_choice"] = json!("none");
        continuation.as_object_mut().unwrap().remove("include");
        let (mut completed, _) =
            send_response_turn(http, endpoint, tokens, &continuation, cancelled)?;
        completed.searched |= answer.searched;
        for (title, url) in &completed.sources {
            collect_source(&json!({"title":title,"url":url}), &mut answer.sources);
        }
        completed.sources = answer.sources;
        answer = completed;
    }
    ensure!(!answer.text.trim().is_empty(), "ChatGPT returned no text");
    Ok(answer)
}

fn send_response_turn(
    http: &reqwest::Client,
    endpoint: &str,
    tokens: &Tokens,
    body: &Value,
    cancelled: &AtomicBool,
) -> Result<(QuestionResponse, Vec<Value>)> {
    ensure!(
        !cancelled.load(Ordering::Acquire),
        "Model request cancelled"
    );
    // The Codex backend expects compression for larger requests (page images).
    let compressed = zstd::stream::encode_all(serde_json::to_vec(body)?.as_slice(), 3)
        .context("Compress ChatGPT request")?;
    let request = http
        .post(endpoint)
        .bearer_auth(&tokens.access_token)
        .header("ChatGPT-Account-Id", &tokens.account_id)
        .header("originator", "scanpilot")
        .header("Accept", "text/event-stream")
        .header("Content-Type", "application/json")
        .header("Content-Encoding", "zstd")
        .body(compressed);
    crate::http::cancellable(cancelled, async {
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("ChatGPT connection/timeout error"))?;
        let status = response.status();
        ensure!(
            status.is_success(),
            "ChatGPT request failed (HTTP {}). Check model/reasoning availability, plan limits and connection; reconnect on HTTP 401/403.",
            status.as_u16()
        );
        let mut total = 0;
        let mut pending = Vec::new();
        let mut event = String::new();
        while let Some(chunk) = response.chunk().await.context("Read ChatGPT stream")? {
            ensure!(
                chunk.len() <= MAX_RESPONSE.saturating_sub(total),
                "ChatGPT response exceeded 16 MiB"
            );
            total += chunk.len();
            pending.extend_from_slice(&chunk);
            let mut consumed = 0;
            while let Some(end) = pending[consumed..].iter().position(|&b| b == b'\n') {
                let end = consumed + end + 1;
                let line = std::str::from_utf8(&pending[consumed..end])
                    .context("Invalid ChatGPT stream encoding")?;
                if let Some(result) = stream_event(&mut event, line, body["tool_choice"] == "auto")?
                {
                    return Ok(result);
                }
                consumed = end;
            }
            pending.drain(..consumed);
        }
        bail!("ChatGPT stream ended without a completed response")
    })
}
fn parse_models(value: Value) -> Result<Vec<CodexModel>> {
    let listed = value["models"]
        .as_array()
        .context("OpenAI returned no model list")?;
    ensure!(listed.len() <= 1024, "OpenAI model list is too large");
    let mut models = Vec::new();
    for model in listed {
        if model["supported_in_api"] == false
            || model["visibility"].as_str().is_some_and(|v| v != "list")
        {
            continue;
        }
        let id = model["slug"].as_str().context("Invalid ChatGPT model ID")?;
        ensure!(
            !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control),
            "Invalid ChatGPT model ID"
        );
        let reasoning = model["supported_reasoning_levels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|level| level["effort"].as_str())
            .filter(|level| crate::config::valid_reasoning(level))
            .map(str::to_owned)
            .collect();
        let vision = model["input_modalities"]
            .as_array()
            .is_some_and(|values| values.iter().any(|v| v == "image"));
        models.push(CodexModel {
            id: id.into(),
            reasoning,
            vision,
        });
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    ensure!(
        !models.is_empty(),
        "No Codex models available for this ChatGPT account"
    );
    Ok(models)
}
fn request_body(
    selection: &ModelSelection,
    system: &str,
    user: &str,
    image: Option<&[u8]>,
    schema: &Value,
) -> Value {
    let mut content = vec![json!({"type":"input_text","text":user})];
    if let Some(png) = image {
        content.push(json!({"type":"input_image","image_url":format!("data:image/png;base64,{}", STANDARD.encode(png))}));
    }
    json!({
        "model": selection.model, "instructions": system, "store": false, "stream": true,
        "input": [{"role":"user","content":content}],
        "reasoning": {"effort": selection.reasoning},
        "text": {"format":{"type":"json_schema","name":"scanpilot_result","strict":true,"schema":schema}},
        "tools": [], "tool_choice":"none"
    })
}

fn enable_question_research(body: &mut Value) {
    body["tools"] = json!([{"type":"web_search","external_web_access":true}]);
    body["tool_choice"] = json!("auto");
    body["include"] = json!([
        "web_search_call.action.sources",
        "reasoning.encrypted_content"
    ]);
}

#[cfg(test)]
fn read_events(
    reader: impl Read,
    cancelled: &AtomicBool,
    research: bool,
) -> Result<QuestionResponse> {
    let mut reader = BufReader::new(reader);
    let mut total = 0;
    let mut event = String::new();
    loop {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "Model request cancelled"
        );
        let mut bytes = Vec::new();
        let count = (&mut reader)
            .take((MAX_RESPONSE.saturating_sub(total) + 1) as u64)
            .read_until(b'\n', &mut bytes)
            .context("Read ChatGPT stream")?;
        total += count;
        ensure!(total <= MAX_RESPONSE, "ChatGPT response exceeded 16 MiB");
        ensure!(
            count > 0,
            "ChatGPT stream ended without a completed response"
        );
        let line = std::str::from_utf8(&bytes).context("Invalid ChatGPT stream encoding")?;
        if let Some(result) = stream_event(&mut event, line, research)? {
            return Ok(result.0);
        }
    }
}

fn stream_event(
    event: &mut String,
    line: &str,
    research: bool,
) -> Result<Option<(QuestionResponse, Vec<Value>)>> {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(data) = line.strip_prefix("data:") {
        if !event.is_empty() {
            event.push('\n');
        }
        event.push_str(data.strip_prefix(' ').unwrap_or(data));
    } else if line.is_empty() && !event.is_empty() {
        ensure!(
            event != "[DONE]",
            "ChatGPT stream ended without a completed response"
        );
        let value: Value = serde_json::from_str(event)
            .map_err(|_| anyhow::anyhow!("Invalid ChatGPT stream event"))?;
        event.clear();
        match value["type"].as_str() {
            Some("response.completed") => {
                let response = &value["response"];
                let answer = parse_completed_text(response, research, !research)?;
                let output = response["output"].as_array().unwrap().clone();
                return Ok(Some((answer, output)));
            }
            Some("response.failed" | "response.incomplete" | "error") => {
                bail!("ChatGPT response failed or was incomplete; no partial output was accepted")
            }
            _ => {}
        }
    }
    Ok(None)
}
#[cfg(test)]
fn completed_text(response: &Value, research: bool) -> Result<QuestionResponse> {
    parse_completed_text(response, research, true)
}

fn parse_completed_text(
    response: &Value,
    research: bool,
    require_text: bool,
) -> Result<QuestionResponse> {
    ensure!(
        response["status"] == "completed",
        "ChatGPT response is incomplete"
    );
    let output = response["output"]
        .as_array()
        .context("ChatGPT returned no output")?;
    let mut text = String::new();
    let mut searched = false;
    let mut sources = Vec::new();
    for item in output {
        match item["type"].as_str() {
            Some("reasoning") => {}
            Some("web_search_call") if research => {
                ensure!(
                    item["status"] == "completed",
                    "ChatGPT web research was incomplete; no answer was accepted"
                );
                searched = true;
                for source in item["action"]["sources"].as_array().into_iter().flatten() {
                    collect_source(source, &mut sources);
                }
            }
            Some("message") => {
                ensure!(
                    item["role"] == "assistant",
                    "Unexpected ChatGPT message role"
                );
                for content in item["content"]
                    .as_array()
                    .context("Missing ChatGPT content")?
                {
                    ensure!(
                        content["type"] == "output_text",
                        "ChatGPT refused the request or returned unsupported content"
                    );
                    text.push_str(
                        content["text"]
                            .as_str()
                            .context("Missing ChatGPT output text")?,
                    );
                    if research {
                        for annotation in content["annotations"].as_array().into_iter().flatten() {
                            if annotation["type"] == "url_citation" {
                                collect_source(annotation, &mut sources);
                            }
                        }
                    }
                }
            }
            _ => bail!("ChatGPT returned an unexpected tool/action; response rejected"),
        }
    }
    ensure!(
        !require_text || !text.trim().is_empty(),
        "ChatGPT returned no text"
    );
    Ok(QuestionResponse {
        text,
        searched,
        sources,
    })
}

/// Source links are displayed, never fetched by ScanPilot. Accept only bounded
/// public HTTP(S) links without credentials; no file/command/custom protocols.
pub(crate) fn public_source_url(value: &str) -> bool {
    if value.len() > 2048 || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    match host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && !ip.is_broadcast()
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            !ip.is_loopback()
                && !ip.is_unspecified()
                && (ip.segments()[0] & 0xfe00) != 0xfc00
                && (ip.segments()[0] & 0xffc0) != 0xfe80
                && ip.to_ipv4_mapped().is_none()
        }
        Err(_) => host.contains('.') && !host.ends_with(".localhost") && !host.ends_with(".local"),
    }
}

fn collect_source(value: &Value, sources: &mut Vec<(String, String)>) {
    let Some(url) = value["url"].as_str().filter(|url| public_source_url(url)) else {
        return;
    };
    if sources.len() >= 16 || sources.iter().any(|(_, existing)| existing == url) {
        return;
    }
    let title: String = value["title"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    sources.push((title, url.to_owned()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question_fixture(outputs: Vec<Value>) -> (Result<QuestionResponse>, Vec<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for response in outputs {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "Missing fixture request");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("{error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    headers.extend_from_slice(&byte);
                    assert!(headers.len() < 16384);
                }
                let length: usize = String::from_utf8_lossy(&headers)
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .map(|value| value.trim().parse().unwrap())
                    })
                    .unwrap();
                let mut bytes = vec![0; length];
                stream.read_exact(&mut bytes).unwrap();
                let bytes = zstd::stream::decode_all(bytes.as_slice()).unwrap();
                requests.push(serde_json::from_slice::<Value>(&bytes).unwrap());
                let event = json!({"type":"response.completed","response":response});
                let body = format!("data: {event}\n\n");
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });
        let tokens = Tokens {
            access_token: "synthetic-access".into(),
            refresh_token: "synthetic-refresh".into(),
            id_token: String::new(),
            expires_in: 3600,
            expires_at: 0,
            account_id: "synthetic-account".into(),
        };
        let mut body = request_body(
            &ModelSelection {
                model: "fixture".into(),
                reasoning: "high".into(),
            },
            "trusted instructions",
            "{\"latest_question\":\"Kann man auch bei LIDL laden?\",\"pages\":[]}",
            None,
            &json!({"type":"object","properties":{"answer":{"type":"string"}}}),
        );
        enable_question_research(&mut body);
        let result = send_response(
            &model_client(5).unwrap(),
            &endpoint,
            &tokens,
            &body,
            &AtomicBool::new(false),
        );
        (result, server.join().unwrap())
    }

    #[test]
    fn research_only_turn_is_continued_with_context_and_sources_without_more_tools() {
        let output = json!([
            {"type":"reasoning","id":"r1","summary":[],"encrypted_content":"synthetic"},
            {"type":"web_search_call","id":"s1","status":"completed","action":{
                "type":"search","query":"public EV charging","sources":[
                    {"url":"https://example.org/charging","title":"Charging"}]}}
        ]);
        let (answer, requests) = question_fixture(vec![
            json!({"status":"completed","output":output}),
            json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[
                {"type":"output_text","text":"{\"answer\":\"Synthetic charging explanation\"}"}]}]}),
        ]);
        let answer = answer.unwrap();
        assert!(answer.text.contains("Synthetic charging explanation"));
        assert!(answer.searched);
        assert_eq!(
            answer.sources,
            vec![("Charging".into(), "https://example.org/charging".into())]
        );
        assert_eq!(requests.len(), 2);
        let next = &requests[1];
        assert_eq!(next["input"][0], requests[0]["input"][0]);
        assert_eq!(next["input"][1], output[0]);
        assert_eq!(next["input"][2], output[1]);
        for key in ["model", "instructions", "reasoning", "text", "store"] {
            assert_eq!(next[key], requests[0][key]);
        }
        assert_eq!(next["tools"], json!([]));
        assert_eq!(next["tool_choice"], "none");
        assert!(next.get("previous_response_id").is_none());
        assert!(next.get("include").is_none());
    }

    #[test]
    fn empty_research_turn_gets_at_most_one_continuation_and_never_accepts_partial_or_tools() {
        for output in [json!([]), json!([{"type":"reasoning","summary":[]}])] {
            for final_response in [
                json!({"status":"completed","output":[]}),
                json!({"status":"incomplete","output":[{"type":"message","role":"assistant","content":[
                    {"type":"output_text","text":"PRIVATE partial"}]}]}),
                json!({"status":"completed","output":[{"type":"function_call","arguments":"PRIVATE"}]}),
                json!({"status":"completed","output":[{"type":"web_search_call","status":"completed"}]}),
            ] {
                let (answer, requests) = question_fixture(vec![
                    json!({"status":"completed","output":output}),
                    final_response,
                ]);
                let error = answer.unwrap_err().to_string();
                assert!(!error.contains("PRIVATE"));
                assert_eq!(requests.len(), 2);
            }
        }
        for item in [
            json!({"type":"web_search_call","status":"failed"}),
            json!({"type":"function_call","arguments":"PRIVATE"}),
            json!({"type":"message","role":"assistant","content":[{"type":"refusal"}]}),
        ] {
            let (answer, requests) =
                question_fixture(vec![json!({"status":"completed","output":[item]})]);
            assert!(answer.is_err());
            assert_eq!(requests.len(), 1);
        }
    }

    #[test]
    fn empty_research_turn_can_answer_without_claiming_a_search() {
        let (answer, requests) = question_fixture(vec![
            json!({"status":"completed","output":[{"type":"reasoning","summary":[]}]}),
            json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[
                {"type":"output_text","text":"{\"answer\":\"General knowledge only\"}"}]}]}),
        ]);
        let answer = answer.unwrap();
        assert!(!answer.searched);
        assert!(answer.sources.is_empty());
        assert_eq!(requests.len(), 2);
    }

    #[test]
    fn completed_stream_returns_without_waiting_for_the_connection_to_close() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let endpoint = format!("http://{}/responses", listener.local_addr()?);
        let (release, released) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                headers.extend_from_slice(&byte);
            }
            let length: usize = String::from_utf8_lossy(&headers)
                .lines()
                .find_map(|line| {
                    line.to_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap())
                })
                .unwrap();
            stream.read_exact(&mut vec![0; length]).unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n").unwrap();
            let completed = json!({"type":"response.completed","response":{"status":"completed","output":[
                {"type":"message","role":"assistant","content":[{"type":"output_text","text":"Grüße"}]}]}});
            // Deliberately split every UTF-8 character and event delimiter across HTTP chunks.
            for byte in format!("data: {completed}\r\n\r\n").as_bytes() {
                write!(stream, "1\r\n").unwrap();
                stream.write_all(&[*byte]).unwrap();
                stream.write_all(b"\r\n").unwrap();
            }
            let _ = released.recv_timeout(Duration::from_secs(5));
        });
        let tokens = Tokens {
            access_token: "synthetic-access".into(),
            refresh_token: "synthetic-refresh".into(),
            id_token: String::new(),
            expires_in: 3600,
            expires_at: 0,
            account_id: "synthetic-account".into(),
        };
        let result = send_response(
            &model_client(2)?,
            &endpoint,
            &tokens,
            &json!({"tool_choice":"none"}),
            &AtomicBool::new(false),
        );
        let _ = release.send(());
        server.join().unwrap();
        assert_eq!(result?.text, "Grüße");
        Ok(())
    }

    #[test]
    #[ignore = "Uses Windows Credential Manager with synthetic credentials and temporary profiles only"]
    fn windows_credentials_are_profile_scoped_refresh_only_and_disconnect_clears_cache() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = disconnect(&self.0);
            }
        }
        let _cleanup_first = Cleanup(first.path().to_owned());
        let _cleanup_second = Cleanup(second.path().to_owned());
        let tokens = Tokens {
            access_token: "synthetic-access-must-not-be-persisted".into(),
            refresh_token: "synthetic-refresh-first".into(),
            id_token: "synthetic-id-must-not-be-persisted".into(),
            expires_in: 3600,
            expires_at: chrono::Utc::now().timestamp() + 3600,
            account_id: "synthetic-test-account".into(),
        };
        assert!(!connected(first.path()).unwrap());
        assert!(!connected(second.path()).unwrap());
        save_tokens(first.path(), &tokens).unwrap();
        let mut other = tokens.clone();
        other.refresh_token = "synthetic-refresh-second".into();
        save_tokens(second.path(), &other).unwrap();
        assert_eq!(
            entry(first.path()).unwrap().get_password().unwrap(),
            tokens.refresh_token
        );
        assert_eq!(
            entry(second.path()).unwrap().get_password().unwrap(),
            other.refresh_token
        );
        auth()
            .lock()
            .unwrap()
            .insert(profile(first.path()).unwrap(), tokens);
        assert!(connected(first.path()).unwrap());
        disconnect(first.path()).unwrap();
        assert!(!connected(first.path()).unwrap());
        assert!(connected(second.path()).unwrap());
        assert!(
            !auth()
                .lock()
                .unwrap()
                .contains_key(&profile(first.path()).unwrap())
        );
        disconnect(first.path()).unwrap();
        disconnect(second.path()).unwrap();
        assert!(!connected(second.path()).unwrap());
    }

    #[test]
    fn https_protocol_pipeline_with_synthetic_tokens_and_local_http_fixture() {
        // The same exchange/model/Responses code runs against a local fixture.
        // Never signs into, reads or changes a real account.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let jwt = format!(
            "header.{}.signature",
            URL_SAFE_NO_PAD.encode(
                json!({"https://api.openai.com/auth":{"chatgpt_account_id":"synthetic-account"}})
                    .to_string()
            )
        );
        let tokens_response = json!({"access_token":jwt,"refresh_token":"rotated-test-refresh","id_token":jwt,"expires_in":3600}).to_string();
        let models_response = json!({"models":[{"slug":"fixture-model","visibility":"list",
            "supported_in_api":true,"input_modalities":["text","image"],
            "supported_reasoning_levels":[{"effort":"high"},{"effort":"max"}]}]})
        .to_string();
        let completed = json!({"type":"response.completed","response":{"status":"completed","output":[
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"{\"answer\":\"synthetic\"}"}]}]}});
        let sse = format!("data: {completed}\n\n");
        let researched = json!({"type":"response.completed","response":{"status":"completed","output":[
            {"type":"web_search_call","status":"completed","action":{"type":"search","sources":[
                {"url":"https://www.gesetze-im-internet.de/","title":"Official legislation"}]}},
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"{\"answer\":\"Researched explanation\"}"}]}]}});
        let research_sse = format!("data: {researched}\n\n");
        let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let server = std::thread::spawn(move || {
            for body in [tokens_response, models_response, sse, research_sse] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    header.extend_from_slice(&byte);
                    assert!(header.len() < 16384);
                }
                let headers = String::from_utf8(header).unwrap().to_lowercase();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .map(|value| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                let mut bytes = vec![0; length];
                stream.read_exact(&mut bytes).unwrap();
                if headers.contains("content-encoding: zstd") {
                    bytes = zstd::stream::decode_all(bytes.as_slice()).unwrap();
                }
                recorded
                    .lock()
                    .unwrap()
                    .push((headers, String::from_utf8(bytes).unwrap()));
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let http = client(5).unwrap();
        let tokens = exchange_at(
            &http,
            &format!("{base}/oauth/token"),
            &[
                ("grant_type", "refresh_token"),
                ("client_id", CLIENT_ID),
                ("refresh_token", "previous-test-refresh"),
            ],
        )
        .unwrap();
        assert_eq!(tokens.refresh_token, "rotated-test-refresh");
        assert_eq!(tokens.account_id, "synthetic-account");
        assert!(tokens.expires_at > chrono::Utc::now().timestamp());
        let response = authorized(&http, &format!("{base}/models"), &tokens)
            .send()
            .unwrap();
        let models = parse_models(json_response(response).unwrap()).unwrap();
        assert_eq!(models[0].reasoning, vec!["high", "max"]);
        let body = request_body(
            &ModelSelection {
                model: models[0].id.clone(),
                reasoning: "max".into(),
            },
            "trusted task",
            "{\"document\":\"synthetic\"}",
            Some(b"synthetic-image"),
            &json!({"type":"object"}),
        );
        let answer = send_response(
            &model_client(5).unwrap(),
            &format!("{base}/responses"),
            &tokens,
            &body,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(answer.text, "{\"answer\":\"synthetic\"}");
        assert!(!answer.searched && answer.sources.is_empty());
        let mut research_body = request_body(
            &ModelSelection {
                model: models[0].id.clone(),
                reasoning: "high".into(),
            },
            "Research public legal concepts only",
            "{\"latest_question\":\"Explain possible legal next steps\"}",
            None,
            &json!({"type":"object"}),
        );
        enable_question_research(&mut research_body);
        let answer = send_response(
            &model_client(5).unwrap(),
            &format!("{base}/responses"),
            &tokens,
            &research_body,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(answer.searched);
        assert_eq!(answer.text, "{\"answer\":\"Researched explanation\"}");
        assert_eq!(
            answer.sources,
            vec![(
                "Official legislation".into(),
                "https://www.gesetze-im-internet.de/".into()
            )]
        );
        server.join().unwrap();
        let requests = requests.lock().unwrap();
        assert!(requests[0].0.starts_with("post /oauth/token "));
        assert!(
            requests[0].1.contains("grant_type=refresh_token")
                && requests[0].1.contains("previous-test-refresh")
        );
        for request in &requests[1..] {
            assert!(request.0.contains("authorization: bearer header."));
            assert!(request.0.contains("chatgpt-account-id: synthetic-account"));
            assert!(!request.1.contains("refresh_token"));
        }
        let sent: Value = serde_json::from_str(&requests[2].1).unwrap();
        assert_eq!(sent["reasoning"]["effort"], "max");
        assert_eq!(sent["text"]["format"]["strict"], true);
        assert_eq!(sent["tools"], json!([]));
        let sent: Value = serde_json::from_str(&requests[3].1).unwrap();
        assert_eq!(
            sent["tools"],
            json!([{"type":"web_search","external_web_access":true}])
        );
        assert_eq!(sent["tool_choice"], "auto");
        assert_eq!(
            sent["include"],
            json!([
                "web_search_call.action.sources",
                "reasoning.encrypted_content"
            ])
        );
        assert_eq!(sent["text"]["format"]["strict"], true);
    }

    #[test]
    fn research_accepts_only_completed_searches_and_preserves_safe_source_links() {
        let response = json!({"status":"completed","output":[
            {"type":"web_search_call","status":"completed","action":{"type":"search","sources":[
                {"url":"https://www.muenchen.de/rathaus","title":"City\nsource"},
                {"url":"file:///C:/private","title":"Private file"},
                {"url":"https://user:password@example.org/","title":"Credentials"}]}},
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"{\"answer\":\"General explanation\"}",
                "annotations":[{"type":"url_citation","url":"https://www.muenchen.de/rathaus","title":"Duplicate"},
                    {"type":"url_citation","url":"https://www.gesetze-im-internet.de/","title":"Law"}]}]}]});
        let stream = format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":response})
        );
        let answer = read_events(stream.as_bytes(), &AtomicBool::new(false), true).unwrap();
        assert!(answer.searched);
        assert_eq!(answer.sources.len(), 2);
        assert_eq!(answer.sources[0].0, "Citysource");
        assert_eq!(answer.text, "{\"answer\":\"General explanation\"}");
        assert!(completed_text(&response, false).is_err());
        for item in [
            json!({"type":"function_call","arguments":"PRIVATE"}),
            json!({"type":"local_shell_call"}),
            json!({"type":"web_search_call","status":"failed"}),
            json!({"type":"web_search_call","status":"in_progress"}),
        ] {
            let mut invalid = response.clone();
            invalid["output"].as_array_mut().unwrap().push(item);
            let error = completed_text(&invalid, true).unwrap_err();
            assert!(!format!("{error:#}").contains("PRIVATE"));
        }
        let no_search = completed_text(&json!({"status":"completed","output":[
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"{\"answer\":\"Knowledge only\"}"}]}]}), true).unwrap();
        assert!(!no_search.searched && no_search.sources.is_empty());
    }

    #[test]
    fn source_links_reject_unsafe_protocols_credentials_and_local_addresses() {
        for url in [
            "file:///C:/secret",
            "javascript:alert(1)",
            "https://user:pass@example.com/",
            "http://localhost/",
            "http://127.0.0.1/",
            "http://192.168.1.1/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[fd00::1]/",
            "http://host.local/",
            "https://example.com/\nprivate",
            "",
        ] {
            assert!(!public_source_url(url), "{url}");
        }
        assert!(public_source_url("https://www.muenchen.de/"));
        let mut sources = Vec::new();
        for number in 0..100 {
            collect_source(
                &json!({"url":format!("https://example.org/{number}"),"title":"x".repeat(300)}),
                &mut sources,
            );
        }
        assert_eq!(sources.len(), 16);
        assert_eq!(sources[0].0.chars().count(), 200);
    }

    #[test]
    fn untrusted_errors_and_invalid_token_metadata_do_not_leak_secrets() {
        assert!(account_id("not-a-jwt").is_none());
        assert!(account_id("x.invalid!.y").is_none());
        assert!(parse_models(json!({"models":[]})).is_err());
        let response = json!({"status":"completed","output":[{"type":"function_call","arguments":"SECRET_DOCUMENT"}]});
        assert!(
            !completed_text(&response, false)
                .unwrap_err()
                .to_string()
                .contains("SECRET_DOCUMENT")
        );
        assert!(
            !read_events(
                b"data: {\"type\":\"error\",\"message\":\"SECRET_DOCUMENT\"}\n\n".as_slice(),
                &AtomicBool::new(false),
                false,
            )
            .unwrap_err()
            .to_string()
            .contains("SECRET_DOCUMENT")
        );
    }

    #[test]
    fn oauth_has_pkce_and_state_and_callback_checks_them() {
        let url =
            authorize_url("http://localhost:1455/auth/callback", "verifier", "state").unwrap();
        let params: HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params["code_challenge_method"], "S256");
        assert_ne!(params["code_challenge"], "verifier");
        assert_eq!(params["state"], "state");
        assert_eq!(
            callback_code("/auth/callback?state=state&code=ok", "state").unwrap(),
            Some("ok".into())
        );
        for target in [
            "/auth/callback?state=wrong&code=secret",
            "/auth/callback?error=denied&state=state",
            "/auth/callback?state=state",
            "/auth/callback?state=state&state=state&code=x",
        ] {
            let error = callback_code(target, "state").unwrap_err().to_string();
            assert!(!error.contains("secret"));
        }
        assert_eq!(callback_code("/favicon.ico", "state").unwrap(), None);
    }
    #[test]
    fn models_preserve_actual_reasoning_and_image_capabilities() {
        let models = parse_models(json!({"models":[
            {"slug":"test","visibility":"list","supported_in_api":true,
             "supported_reasoning_levels":[{"effort":"low"},{"effort":"xhigh"}],"input_modalities":["text","image"]},
            {"slug":"hidden","visibility":"hide"},{"slug":"no-api","supported_in_api":false}
        ]})).unwrap();
        assert_eq!(
            models,
            vec![CodexModel {
                id: "test".into(),
                reasoning: vec!["low".into(), "xhigh".into()],
                vision: true
            }]
        );
    }
    #[test]
    fn request_is_stateless_toolless_and_uses_task_reasoning() {
        let body = request_body(
            &ModelSelection {
                model: "test".into(),
                reasoning: "high".into(),
            },
            "system",
            "user",
            Some(b"png"),
            &json!({"type":"object"}),
        );
        assert_eq!(body["reasoning"]["effort"], "high");
        assert_eq!(body["store"], false);
        assert_eq!(body["tool_choice"], "none");
        assert!(body.get("max_output_tokens").is_none());
        assert!(body.get("temperature").is_none());
        assert_eq!(body["input"][0]["content"][1]["type"], "input_image");
    }
    #[test]
    fn stream_requires_completion_and_rejects_tools_refusals_and_partial_output() {
        let cancelled = AtomicBool::new(false);
        let response = json!({"status":"completed","output":[{"type":"reasoning"},
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"{\"ok\":true}"}]}]});
        let stream = format!(
            "data: {{\"type\":\"response.created\"}}\n\ndata: {}\n\n",
            json!({"type":"response.completed","response":response})
        );
        assert_eq!(
            read_events(stream.as_bytes(), &cancelled, false)
                .unwrap()
                .text,
            "{\"ok\":true}"
        );
        for stream in [
            "data: [DONE]\n\n",
            "data: {\"type\":\"response.incomplete\"}\n\n",
            "",
        ] {
            assert!(read_events(stream.as_bytes(), &cancelled, false).is_err());
        }
        assert!(
            completed_text(
                &json!({"status":"completed","output":[{"type":"function_call"}]}),
                false
            )
            .is_err()
        );
        assert!(completed_text(&json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"refusal"}]}]}), false).is_err());
        cancelled.store(true, Ordering::Release);
        assert!(read_events(stream.as_bytes(), &cancelled, false).is_err());
    }
}
