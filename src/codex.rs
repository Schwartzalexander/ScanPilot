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
    collections::{BTreeMap, HashMap},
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
            client: client(timeout)?,
            app_dir: app_dir.to_owned(),
            models: OnceLock::new(),
        })
    }
    pub fn models(&self) -> Result<Vec<CodexModel>> {
        if let Some(models) = self.models.get() {
            return Ok(models.clone());
        }
        let tokens = credentials(&self.app_dir, &self.client)?;
        let response = authorized(
            &self.client,
            &format!("{BASE}/models?client_version={MODEL_PROTOCOL_VERSION}"),
            &tokens,
        )
        .send()
        .map_err(|_| anyhow::anyhow!("Cannot load ChatGPT models; check your connection"))?;
        let models = parse_models(json_response(response)?)?;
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
        let models = self.models()?;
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
            &self.client,
            &format!("{BASE}/responses"),
            &tokens,
            &body,
            cancelled,
        )
    }
}
fn send_response(
    http: &Client,
    endpoint: &str,
    tokens: &Tokens,
    body: &Value,
    cancelled: &AtomicBool,
) -> Result<QuestionResponse> {
    ensure!(
        !cancelled.load(Ordering::Acquire),
        "Model request cancelled"
    );
    // The Codex backend expects compression for larger requests (page images).
    let compressed = zstd::stream::encode_all(serde_json::to_vec(body)?.as_slice(), 3)
        .context("Compress ChatGPT request")?;
    let response = http
        .post(endpoint)
        .bearer_auth(&tokens.access_token)
        .header("ChatGPT-Account-Id", &tokens.account_id)
        .header("originator", "scanpilot")
        .header("Accept", "text/event-stream")
        .header("Content-Type", "application/json")
        .header("Content-Encoding", "zstd")
        .body(compressed)
        .send()
        .map_err(|_| anyhow::anyhow!("ChatGPT connection/timeout error"))?;
    let status = response.status();
    ensure!(
        status.is_success(),
        "ChatGPT request failed (HTTP {}). Check model/reasoning availability, plan limits and connection; reconnect on HTTP 401/403.",
        status.as_u16()
    );
    read_events(response, cancelled, body["tool_choice"] == "auto")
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
    body["include"] = json!(["web_search_call.action.sources"]);
}

fn read_events(
    reader: impl Read,
    cancelled: &AtomicBool,
    research: bool,
) -> Result<QuestionResponse> {
    let mut reader = BufReader::new(reader);
    let mut total = 0;
    let mut event = String::new();
    let mut completed_items = BTreeMap::new();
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
        let line = std::str::from_utf8(&bytes)
            .context("Invalid ChatGPT stream encoding")?
            .trim_end_matches(['\r', '\n']);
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
            let value: Value = serde_json::from_str(&event)
                .map_err(|_| anyhow::anyhow!("Invalid ChatGPT stream event"))?;
            event.clear();
            match value["type"].as_str() {
                Some("response.output_item.added") => {
                    ensure!(
                        matches!(
                            value["item"]["type"].as_str(),
                            Some("reasoning" | "message")
                        ) || (research && value["item"]["type"] == "web_search_call"),
                        "ChatGPT returned an unexpected tool/action; response rejected"
                    );
                }
                Some("response.output_item.done") => {
                    let index = value["output_index"]
                        .as_u64()
                        .context("ChatGPT output item has no valid index")?;
                    ensure!(index < 4096, "ChatGPT returned too many output items");
                    let item = &value["item"];
                    validate_output_item(item, research)?;
                    if let Some(previous) = completed_items.get(&index) {
                        ensure!(
                            previous == item,
                            "ChatGPT returned conflicting completed output items"
                        );
                    } else {
                        completed_items.insert(index, item.clone());
                    }
                }
                Some("response.completed") => {
                    return complete_stream(&value["response"], completed_items, research);
                }
                Some("response.failed" | "response.incomplete" | "error") => bail!(
                    "ChatGPT response failed or was incomplete; no partial output was accepted"
                ),
                _ => {}
            }
        }
    }
}

fn complete_stream(
    response: &Value,
    mut completed_items: BTreeMap<u64, Value>,
    research: bool,
) -> Result<QuestionResponse> {
    let mut response = response
        .as_object()
        .context("ChatGPT completion has no response object")?
        .clone();
    // Codex can send only completion metadata here. Completed item events are
    // authoritative output too, but never accept them before response.completed.
    response.entry("status").or_insert(json!("completed"));
    ensure!(
        response["status"] == "completed",
        "ChatGPT response is incomplete"
    );
    if let Some(output) = response.get("output") {
        let output = output
            .as_array()
            .context("Invalid ChatGPT completion output")?;
        ensure!(
            output.len() <= 4096,
            "ChatGPT returned too many output items"
        );
        for (index, item) in output.iter().enumerate() {
            validate_output_item(item, research)?;
            let index = index as u64;
            if let Some(previous) = completed_items.get(&index) {
                ensure!(
                    previous["type"] == item["type"]
                        && match (previous.get("id"), item.get("id")) {
                            (Some(before), Some(after)) => before == after,
                            _ => true,
                        },
                    "ChatGPT completion conflicts with streamed output items"
                );
            }
            // A full final snapshot may enrich annotations. Replace rather than
            // append its copy so answer text and source links are not duplicated.
            completed_items.insert(index, item.clone());
        }
    }
    response.insert(
        "output".into(),
        json!(completed_items.into_values().collect::<Vec<_>>()),
    );
    completed_text(&Value::Object(response), research)
}

fn validate_output_item(item: &Value, research: bool) -> Result<()> {
    ensure!(
        item.get("status")
            .is_none_or(|status| status == "completed"),
        "ChatGPT output item was incomplete; no partial output was accepted"
    );
    match item["type"].as_str() {
        Some("reasoning") => {}
        Some("web_search_call") if research => {
            ensure!(
                item["status"] == "completed",
                "ChatGPT web research was incomplete; no answer was accepted"
            );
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
                ensure!(content["text"].is_string(), "Missing ChatGPT output text");
            }
        }
        _ => bail!("ChatGPT returned an unexpected tool/action; response rejected"),
    }
    Ok(())
}

fn completed_text(response: &Value, research: bool) -> Result<QuestionResponse> {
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
        validate_output_item(item, research)?;
        match item["type"].as_str() {
            Some("reasoning") => {}
            Some("web_search_call") if research => {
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
    ensure!(!text.trim().is_empty(), "ChatGPT returned no text");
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
        let mut research_sse = String::new();
        for (index, item) in researched["response"]["output"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            research_sse.push_str(&format!(
                "data: {}\n\n",
                json!({
                    "type":"response.output_item.done","output_index":index,"item":item
                })
            ));
        }
        research_sse.push_str(&format!("data: {}\n\n", json!({
            "type":"response.completed","response":{"id":"resp_research","status":"completed","output":[]}
        })));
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
            &http,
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
            &http,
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
        assert_eq!(sent["include"], json!(["web_search_call.action.sources"]));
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
    fn stream_uses_completed_items_when_terminal_output_is_empty() {
        let search = json!({"id":"ws_1","type":"web_search_call","status":"completed",
            "action":{"type":"search","sources":[{"title":"Official city source","url":"https://www.muenchen.de/"}]}});
        let message = json!({"id":"msg_1","type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"{\"answer\":\"Synthetic researched answer\"}",
                "annotations":[{"type":"url_citation","title":"Official city source","url":"https://www.muenchen.de/"}]}]});
        let events = [
            json!({"type":"response.created","response":{"id":"resp_1","status":"in_progress","output":[]}}),
            json!({"type":"response.output_item.done","output_index":1,"item":search}),
            json!({"type":"response.output_text.delta","item_id":"msg_1","output_index":2,"content_index":0,"delta":"ignored partial text"}),
            json!({"type":"response.output_item.done","output_index":2,"item":message}),
            json!({"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[]}}),
        ];
        let stream = events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect::<String>();
        let answer = read_events(stream.as_bytes(), &AtomicBool::new(false), true).unwrap();
        assert_eq!(answer.text, "{\"answer\":\"Synthetic researched answer\"}");
        assert!(answer.searched);
        assert_eq!(
            answer.sources,
            vec![(
                "Official city source".into(),
                "https://www.muenchen.de/".into()
            )]
        );
    }

    #[test]
    fn streamed_items_preserve_order_and_are_not_duplicated_by_final_snapshots() {
        let first = json!({"id":"msg_0","type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"first "}]});
        let second = json!({"id":"msg_1","type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"second"}]});
        for terminal in [
            json!({"id":"resp_1"}),
            json!({"id":"resp_1","status":"completed","output":[]}),
            json!({"id":"resp_1","status":"completed","output":[first, second]}),
        ] {
            // Index order, not arrival order, defines the answer.
            let events = [
                json!({"type":"response.output_item.done","output_index":1,"item":second}),
                json!({"type":"response.output_item.done","output_index":0,"item":first}),
                json!({"type":"response.output_item.done","output_index":0,"item":first}),
                json!({"type":"response.completed","response":terminal}),
            ];
            let stream = events
                .iter()
                .map(|event| format!("data: {event}\r\n\r\n"))
                .collect::<String>();
            let answer = read_events(stream.as_bytes(), &AtomicBool::new(false), false).unwrap();
            assert_eq!(answer.text, "first second");
            assert!(!answer.searched && answer.sources.is_empty());
        }
    }

    #[test]
    fn streamed_research_sources_survive_a_final_snapshot_without_the_search_item() {
        let search = json!({"id":"ws_0","type":"web_search_call","status":"completed",
            "action":{"sources":[{"url":"https://www.muenchen.de/","title":"City"}]}});
        let message = json!({"id":"msg_1","type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"{\"answer\":\"Synthetic answer\"}"}]});
        // The metadata-only final event need not repeat any of the search data.
        let stream = [
            json!({"type":"response.output_item.done","output_index":0,"item":search}),
            json!({"type":"response.output_item.done","output_index":1,"item":message}),
            json!({"type":"response.completed","response":{"id":"resp_1","output":[]}}),
        ]
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>();
        let answer = read_events(stream.as_bytes(), &AtomicBool::new(false), true).unwrap();
        assert!(answer.searched);
        assert_eq!(
            answer.sources,
            vec![("City".into(), "https://www.muenchen.de/".into())]
        );
    }

    #[test]
    fn streamed_output_still_requires_successful_completion_and_never_uses_deltas_alone() {
        let done = json!({"type":"response.output_item.done","output_index":0,"item":{
            "id":"msg_0","type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"PRIVATE_PARTIAL_ANSWER"}]}});
        for ending in [
            "",
            "data: [DONE]\n\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":\"PRIVATE_SERVER_ERROR\"}}\n\n",
            "data: {\"type\":\"response.incomplete\",\"response\":{\"status\":\"incomplete\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"incomplete\",\"output\":[]}}\n\n",
        ] {
            let stream = format!("data: {done}\n\n{ending}");
            let error = read_events(stream.as_bytes(), &AtomicBool::new(false), true).unwrap_err();
            assert!(!format!("{error:#}").contains("PRIVATE"));
        }
        let stream = format!(
            "data: {}\n\ndata: {}\n\n",
            json!({"type":"response.output_text.delta","output_index":0,"delta":"PRIVATE_DELTA"}),
            json!({"type":"response.completed","response":{"status":"completed","output":[]}})
        );
        let error = read_events(stream.as_bytes(), &AtomicBool::new(false), true).unwrap_err();
        assert!(!format!("{error:#}").contains("PRIVATE"));
        let stream = format!(
            "data: {done}\n\ndata: {}\n\n",
            json!({"type":"response.completed","response":{"status":"completed","output":[]}})
        );
        assert!(read_events(stream.as_bytes(), &AtomicBool::new(true), true).is_err());
    }

    #[test]
    fn terminal_snapshots_cannot_hide_unsafe_incomplete_or_conflicting_streamed_items() {
        let message = json!({"id":"msg_0","type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"{\"answer\":\"Valid final answer\"}"}]});
        let terminal = json!({"type":"response.completed","response":{"status":"completed","output":[message]}});
        for item in [
            json!({"type":"function_call","arguments":"PRIVATE_ARGUMENTS"}),
            json!({"type":"local_shell_call","arguments":"PRIVATE_ARGUMENTS"}),
            json!({"type":"message","role":"assistant","status":"incomplete","content":[]}),
            json!({"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"PRIVATE_REFUSAL"}]}),
            json!({"type":"message","role":"user","content":[{"type":"output_text","text":"PRIVATE"}]}),
            json!({"type":"web_search_call","status":"failed"}),
        ] {
            let stream = format!(
                "data: {}\n\ndata: {terminal}\n\n",
                json!({"type":"response.output_item.done","output_index":1,"item":item})
            );
            let error = read_events(stream.as_bytes(), &AtomicBool::new(false), true).unwrap_err();
            assert!(!format!("{error:#}").contains("PRIVATE"));
        }
        for research in [false, true] {
            let stream = format!(
                "data: {}\n\ndata: {terminal}\n\n",
                json!({
                    "type":"response.output_item.added","output_index":1,
                    "item":{"type":"function_call","arguments":"PRIVATE"}
                })
            );
            assert!(read_events(stream.as_bytes(), &AtomicBool::new(false), research).is_err());
        }
        let stream = format!(
            "data: {}\n\ndata: {terminal}\n\n",
            json!({
                "type":"response.output_item.done","output_index":1,
                "item":{"type":"web_search_call","status":"completed"}
            })
        );
        assert!(read_events(stream.as_bytes(), &AtomicBool::new(false), false).is_err());
        let mut conflicting = message.clone();
        conflicting["id"] = json!("different_msg_0");
        let stream = format!(
            "data: {}\n\ndata: {terminal}\n\n",
            json!({"type":"response.output_item.done","output_index":0,"item":conflicting})
        );
        assert!(read_events(stream.as_bytes(), &AtomicBool::new(false), true).is_err());
        let stream = format!(
            "data: {}\n\ndata: {}\n\ndata: {terminal}\n\n",
            json!({"type":"response.output_item.done","output_index":0,"item":message}),
            json!({"type":"response.output_item.done","output_index":0,"item":conflicting})
        );
        assert!(read_events(stream.as_bytes(), &AtomicBool::new(false), true).is_err());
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
