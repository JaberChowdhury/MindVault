//! AI panel backend (Wave 13): bring-your-own-key chat over the vault.
//!
//! Shape of the feature, honestly:
//!
//! * **Off by default.** Nothing here runs — no network, no keychain
//!   read — until the user enables it in Settings → AI and supplies a
//!   key. Semantic search (`semantic.rs`) is separate and fully local.
//! * **BYO key, OpenAI-compatible endpoint.** Any
//!   `POST {endpoint}/chat/completions` service works (OpenAI, a local
//!   Ollama/LM Studio server, a gateway…). The endpoint and model are
//!   plain settings; the **key lives only in the OS keychain**
//!   (`secrets.rs`, username [`crate::secrets::ai_username`]) — never
//!   in the vault, the global state file, or argv (it reaches curl
//!   through a `0600` config file, like sync credentials).
//! * **Retrieval first.** A question is answered with the top semantic
//!   hits from the vault in the prompt, and the panel names the notes
//!   it sent, so "chat over your vault" never silently ships the whole
//!   vault to a third party.
//! * **Transport is a trait.** Production shells out to the system
//!   `curl` (the same choice as `sync.rs` / `web.rs`: no HTTP stack in
//!   the binary); tests use [`MockTransport`] and never touch a network.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// User-facing AI configuration. Persisted in the global state file —
/// which is exactly why the API key is *not* a field here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AiSettings {
    /// Master switch. Off until the user turns it on.
    pub(crate) enabled: bool,
    /// OpenAI-compatible base URL, e.g. `https://api.openai.com/v1`
    /// or `http://localhost:11434/v1` for a local model server.
    pub(crate) endpoint: String,
    /// Model name as the endpoint knows it.
    pub(crate) model: String,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
        }
    }
}

impl AiSettings {
    /// Trimmed, trailing-slash-free endpoint, or why it is unusable.
    pub(crate) fn normalized_endpoint(&self) -> Result<String, String> {
        let endpoint = self.endpoint.trim().trim_end_matches('/');
        if endpoint.is_empty() {
            return Err("Set an endpoint in Settings → AI.".to_string());
        }
        if endpoint.chars().any(char::is_whitespace) {
            return Err("The endpoint cannot contain spaces.".to_string());
        }
        if !(endpoint.starts_with("https://") || endpoint.starts_with("http://")) {
            return Err(
                "The endpoint must start with https:// (or http:// for a local server)."
                    .to_string(),
            );
        }
        Ok(endpoint.to_string())
    }

    pub(crate) fn chat_url(&self) -> Result<String, String> {
        Ok(format!("{}/chat/completions", self.normalized_endpoint()?))
    }
}

/// Why the panel can or cannot send, in the order the user fixes it.
/// The panel paints this verbatim instead of a dead input box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AiStatus {
    /// Master switch off.
    Disabled,
    /// Enabled but the endpoint/model settings are incomplete.
    Misconfigured(String),
    /// Enabled and configured, but no key in the OS keychain.
    NoKey,
    /// The OS keychain itself is unavailable (headless Linux, …).
    KeychainUnavailable(String),
    /// Ready to send.
    Ready,
}

impl AiStatus {
    pub(crate) fn message(&self) -> String {
        match self {
            AiStatus::Disabled => {
                "AI chat is off. Enable it in Settings → AI — semantic search above works fully offline either way."
                    .to_string()
            }
            AiStatus::Misconfigured(why) => why.clone(),
            AiStatus::NoKey => {
                "No API key saved. Add your own key in Settings → AI; it is stored in the OS keychain, never in the vault."
                    .to_string()
            }
            AiStatus::KeychainUnavailable(why) => {
                format!("OS keychain unavailable, so no key can be read: {why}")
            }
            AiStatus::Ready => "Ready.".to_string(),
        }
    }
}

/// Resolve the panel status. `key` is the keychain lookup result:
/// `Ok(true)` a key exists, `Ok(false)` none saved, `Err` the store
/// itself failed. Only consulted once enabled + configured, so a
/// disabled panel never touches the keychain.
pub(crate) fn status(settings: &AiSettings, key: &Result<bool, String>) -> AiStatus {
    if !settings.enabled {
        return AiStatus::Disabled;
    }
    if let Err(why) = settings.normalized_endpoint() {
        return AiStatus::Misconfigured(why);
    }
    if settings.model.trim().is_empty() {
        return AiStatus::Misconfigured("Set a model name in Settings → AI.".to_string());
    }
    match key {
        Ok(true) => AiStatus::Ready,
        Ok(false) => AiStatus::NoKey,
        Err(why) => AiStatus::KeychainUnavailable(why.clone()),
    }
}

/// One chat turn. `role` is `system` / `user` / `assistant`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatMessage {
    pub(crate) role: String,
    pub(crate) content: String,
}

impl ChatMessage {
    pub(crate) fn new(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.to_string(),
            content: content.into(),
        }
    }
}

/// One retrieved note excerpt sent as context. The panel lists these
/// by title so the user sees exactly what left the machine.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContextChunk {
    pub(crate) title: String,
    pub(crate) rel_path: String,
    pub(crate) text: String,
}

/// Cap per chunk so one huge note cannot crowd out the rest (or the
/// user's token budget).
pub(crate) const MAX_CHUNK_CHARS: usize = 2_400;
/// How many retrieved notes ride along with a question.
pub(crate) const MAX_CONTEXT_CHUNKS: usize = 5;

pub(crate) fn chunk(title: &str, rel_path: &str, body: &str) -> ContextChunk {
    let mut text: String = body.chars().take(MAX_CHUNK_CHARS).collect();
    if body.chars().count() > MAX_CHUNK_CHARS {
        text.push_str("\n…[truncated]");
    }
    ContextChunk {
        title: title.to_string(),
        rel_path: rel_path.to_string(),
        text,
    }
}

/// Build the message list for one question: system framing, prior
/// turns (text only — old context is not resent), then the question
/// with its retrieved excerpts attached.
pub(crate) fn build_messages(
    history: &[ChatMessage],
    question: &str,
    chunks: &[ContextChunk],
) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::new(
        "system",
        "You are answering questions about the user's personal notes in MindVault. \
         Use the note excerpts provided with the question when they are relevant, \
         name the notes you relied on, and say plainly when the excerpts do not \
         contain the answer instead of inventing one.",
    )];
    messages.extend(
        history
            .iter()
            .filter(|message| message.role == "user" || message.role == "assistant")
            .cloned(),
    );
    let mut content = String::new();
    if !chunks.is_empty() {
        content.push_str("Note excerpts from my vault:\n");
        for chunk in chunks {
            content.push_str(&format!(
                "\n--- {} ({}) ---\n{}\n",
                chunk.title, chunk.rel_path, chunk.text
            ));
        }
        content.push_str("\n--- end of excerpts ---\n\n");
    }
    content.push_str(question);
    messages.push(ChatMessage::new("user", content));
    messages
}

/// The JSON body for `POST {endpoint}/chat/completions`.
pub(crate) fn request_json(model: &str, messages: &[ChatMessage]) -> serde_json::Value {
    serde_json::json!({
        "model": model.trim(),
        "messages": messages.iter().map(|message| {
            serde_json::json!({ "role": message.role, "content": message.content })
        }).collect::<Vec<_>>(),
        "stream": false,
    })
}

/// Pull the assistant text out of an OpenAI-compatible response, or
/// surface the provider's own error message.
pub(crate) fn parse_response(body: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|error| format!("The endpoint returned non-JSON: {error}"))?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown provider error");
        return Err(format!("Provider error: {message}"));
    }
    value
        .pointer("/choices/0/message/content")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "The endpoint response had no assistant message.".to_string())
}

/// How a chat request reaches the endpoint. Production:
/// [`CurlTransport`]. Tests: [`MockTransport`] — no network in tests.
pub(crate) trait ChatTransport {
    fn complete(
        &self,
        settings: &AiSettings,
        api_key: &str,
        messages: &[ChatMessage],
    ) -> Result<String, String>;
}

/// Production transport: system `curl`, key via a `0600` config file
/// (never argv, where `ps` would show it), body via a temp file.
pub(crate) struct CurlTransport;

impl ChatTransport for CurlTransport {
    fn complete(
        &self,
        settings: &AiSettings,
        api_key: &str,
        messages: &[ChatMessage],
    ) -> Result<String, String> {
        let url = settings.chat_url()?;
        let body = request_json(&settings.model, messages).to_string();
        let body_file = TempFile::new("ai-body")?;
        body_file.write(body.as_bytes())?;
        let config = TempFile::new("ai-curlrc")?;
        let escaped = api_key.replace('\\', "\\\\").replace('"', "\\\"");
        config.write(
            format!(
                "header = \"Authorization: Bearer {escaped}\"\nheader = \"Content-Type: application/json\"\n"
            )
            .as_bytes(),
        )?;
        let output = Command::new("curl")
            .args([
                "-q",
                "-sS",
                "--proto",
                "=http,https",
                "--proto-redir",
                "=http,https",
                "--max-redirs",
                "3",
                "--connect-timeout",
                "10",
                "--max-time",
                "120",
                "-K",
            ])
            .arg(&config.path)
            .args(["-X", "POST", "--data-binary"])
            .arg(format!("@{}", body_file.path.display()))
            .args(["-w", "\n%{http_code}", "--", &url])
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    "curl is not installed; AI chat uses the system curl (like sync).".to_string()
                } else {
                    format!("Could not run curl: {error}")
                }
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let (response_body, status) = match stdout.rsplit_once('\n') {
            Some((body, code)) => (body.to_string(), code.trim().parse::<u32>().unwrap_or(0)),
            None => (stdout.into_owned(), 0),
        };
        if status == 0 {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.trim().lines().last().unwrap_or("network error");
            return Err(format!("Request to the AI endpoint failed: {detail}"));
        }
        if !(200..300).contains(&status) {
            // Provider errors parse into a readable message; anything
            // else falls back to status + a bounded snippet. The key
            // is never in either.
            return Err(parse_response(&response_body).unwrap_or_else(|_| {
                let snippet: String = response_body.chars().take(300).collect();
                format!("AI endpoint returned HTTP {status}: {}", snippet.trim())
            }));
        }
        parse_response(&response_body)
    }
}

/// Test transport: returns a canned reply (or error) and records what
/// it was asked, so tests assert on the request without a network.
#[cfg(test)]
pub(crate) struct MockTransport {
    pub(crate) reply: Result<String, String>,
    pub(crate) seen: std::cell::RefCell<Vec<(String, Vec<ChatMessage>)>>,
}

#[cfg(test)]
impl Default for MockTransport {
    fn default() -> Self {
        Self {
            reply: Ok(String::new()),
            seen: std::cell::RefCell::new(Vec::new()),
        }
    }
}

#[cfg(test)]
impl ChatTransport for MockTransport {
    fn complete(
        &self,
        settings: &AiSettings,
        _api_key: &str,
        messages: &[ChatMessage],
    ) -> Result<String, String> {
        self.seen
            .borrow_mut()
            .push((settings.model.clone(), messages.to_vec()));
        self.reply.clone()
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temp file deleted on drop, `0600` on Unix (the curl config
/// carries the Authorization header). Mirrors `sync.rs`.
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(tag: &str) -> Result<Self, String> {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "mindvault-ai-{}-{unique}-{tag}",
            std::process::id()
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options
            .open(&path)
            .map_err(|error| format!("Could not create temp file: {error}"))?;
        Ok(Self { path })
    }

    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut file = std::fs::File::create(&self.path)
            .map_err(|error| format!("Could not write temp file: {error}"))?;
        file.write_all(bytes)
            .map_err(|error| format!("Could not write temp file: {error}"))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).ok();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn enabled() -> AiSettings {
        AiSettings {
            enabled: true,
            ..AiSettings::default()
        }
    }

    #[test]
    fn status_is_honest_at_every_step() {
        // Disabled wins over everything and never needs the keychain.
        assert_eq!(
            status(&AiSettings::default(), &Err("boom".into())),
            AiStatus::Disabled
        );
        assert_eq!(status(&enabled(), &Ok(false)), AiStatus::NoKey);
        assert_eq!(status(&enabled(), &Ok(true)), AiStatus::Ready);
        assert!(matches!(
            status(&enabled(), &Err("no secret service".into())),
            AiStatus::KeychainUnavailable(_)
        ));
        let mut bad = enabled();
        bad.endpoint = "api.example.com".into();
        assert!(matches!(
            status(&bad, &Ok(true)),
            AiStatus::Misconfigured(_)
        ));
        bad.endpoint = "http://localhost:11434/v1/".into();
        assert_eq!(
            bad.chat_url().unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        bad.model = "  ".into();
        assert!(matches!(
            status(&bad, &Ok(true)),
            AiStatus::Misconfigured(_)
        ));
    }

    #[test]
    fn messages_carry_retrieved_context_and_history() {
        let history = vec![
            ChatMessage::new("user", "first question"),
            ChatMessage::new("assistant", "first answer"),
            ChatMessage::new("system", "stale system turn is dropped"),
        ];
        let chunks = vec![chunk("Plants", "plants.md", "Water weekly.")];
        let messages = build_messages(&history, "How often?", &chunks);
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].role, "system");
        let last = messages.last().unwrap();
        assert!(last.content.contains("Plants (plants.md)"));
        assert!(last.content.contains("Water weekly."));
        assert!(last.content.ends_with("How often?"));
        // No chunks: the bare question, nothing invented.
        let bare = build_messages(&[], "Hi", &[]);
        assert_eq!(bare.last().unwrap().content, "Hi");
        // Oversized notes are capped.
        let big = chunk("Big", "big.md", &"x".repeat(MAX_CHUNK_CHARS + 10));
        assert!(big.text.contains("[truncated]"));
    }

    #[test]
    fn request_and_response_shapes() {
        let messages = build_messages(&[], "Hi", &[]);
        let json = request_json(" some-model ", &messages);
        assert_eq!(json["model"], "some-model");
        assert_eq!(json["stream"], false);
        assert_eq!(
            parse_response(r#"{"choices":[{"message":{"content":"Hello"}}]}"#).unwrap(),
            "Hello"
        );
        assert!(
            parse_response(r#"{"error":{"message":"bad key"}}"#)
                .unwrap_err()
                .contains("bad key")
        );
        assert!(parse_response("not json").is_err());
        assert!(parse_response(r#"{"choices":[]}"#).is_err());
    }

    #[test]
    fn mock_transport_records_without_network() {
        let mock = MockTransport {
            reply: Ok("canned".into()),
            ..MockTransport::default()
        };
        let messages = build_messages(&[], "Hi", &[]);
        let reply = mock.complete(&enabled(), "sk-test", &messages).unwrap();
        assert_eq!(reply, "canned");
        assert_eq!(mock.seen.borrow().len(), 1);
        assert_eq!(mock.seen.borrow()[0].0, "gpt-4o-mini");
    }
}
