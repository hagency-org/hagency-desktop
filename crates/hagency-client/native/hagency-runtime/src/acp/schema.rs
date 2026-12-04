//! Typed ACP v1 JSON-RPC 2.0 schema definitions (`schema/v1/schema.json` +
//! unstable usage/fork/model extensions).
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// JSON-RPC 2.0 request ID (integer or string per spec).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    Number(i64),
    String(String),
}

impl JsonRpcId {
    pub fn as_key(&self) -> String {
        match self {
            Self::Number(n) => format!("n:{n}"),
            Self::String(s) => format!("s:{s}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImplementationInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSystemCapabilities {
    #[serde(default)]
    pub read_text_file: bool,
    #[serde(default)]
    pub write_text_file: bool,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<Map<String, Value>>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientAuthCapabilities {
    #[serde(default)]
    pub terminal: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<FileSystemCapabilities>,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elicitation: Option<ElicitationCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ClientAuthCapabilities>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptCapabilities {
    #[serde(default)]
    pub image: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub embedded_context: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCapabilities {
    #[serde(default)]
    pub http: bool,
    #[serde(default)]
    pub sse: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_directories: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logout: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    #[serde(default)]
    pub load_session: bool,
    #[serde(default)]
    pub prompt_capabilities: PromptCapabilities,
    #[serde(default)]
    pub mcp_capabilities: McpCapabilities,
    #[serde(default)]
    pub session_capabilities: SessionCapabilities,
    #[serde(default)]
    pub auth: AgentAuthCapabilities,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

impl<'de> Deserialize<'de> for AgentCapabilities {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Real ACP servers (including `agy acp` 1.5.x) emit BOTH camelCase and
        // snake_case aliases (`loadSession` + `load_session`, `sessionCapabilities`
        // + `session_capabilities`) in the same JSON object for compatibility.
        // Derived `#[serde(alias = "...")]` rejects duplicate fields, so parse via
        // a map and merge both spellings cleanly.
        let map = Map::<String, Value>::deserialize(deserializer)?;
        let load_session = map
            .get("loadSession")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || map
                .get("load_session")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let prompt_capabilities = map
            .get("promptCapabilities")
            .or_else(|| map.get("prompt_capabilities"))
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(serde::de::Error::custom)?
            .unwrap_or_default();
        let mcp_capabilities = map
            .get("mcpCapabilities")
            .or_else(|| map.get("mcp_capabilities"))
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(serde::de::Error::custom)?
            .unwrap_or_default();
        let mut session_capabilities: SessionCapabilities = map
            .get("sessionCapabilities")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(serde::de::Error::custom)?
            .unwrap_or_default();
        if let Some(snake) = map.get("session_capabilities").cloned() {
            let alt: SessionCapabilities =
                serde_json::from_value(snake).map_err(serde::de::Error::custom)?;
            if session_capabilities.list.is_none() {
                session_capabilities.list = alt.list;
            }
            if session_capabilities.load.is_none() {
                session_capabilities.load = alt.load;
            }
            if session_capabilities.resume.is_none() {
                session_capabilities.resume = alt.resume;
            }
            if session_capabilities.close.is_none() {
                session_capabilities.close = alt.close;
            }
            if session_capabilities.delete.is_none() {
                session_capabilities.delete = alt.delete;
            }
            if session_capabilities.fork.is_none() {
                session_capabilities.fork = alt.fork;
            }
            if session_capabilities.additional_directories.is_none() {
                session_capabilities.additional_directories = alt.additional_directories;
            }
        }
        let auth = map
            .get("auth")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(serde::de::Error::custom)?
            .unwrap_or_default();
        let meta = match map.get("_meta") {
            Some(Value::Object(m)) => Some(m.clone()),
            _ => None,
        };
        Ok(Self {
            load_session,
            prompt_capabilities,
            mcp_capabilities,
            session_capabilities,
            auth,
            meta,
        })
    }
}

impl AgentCapabilities {
    pub fn supports_load(&self) -> bool {
        self.load_session || self.session_capabilities.load.is_some()
    }
    pub fn supports_resume(&self) -> bool {
        self.session_capabilities.resume.is_some()
    }
    pub fn supports_list(&self) -> bool {
        self.session_capabilities.list.is_some()
    }
    pub fn supports_close(&self) -> bool {
        self.session_capabilities.close.is_some()
    }
    pub fn supports_delete(&self) -> bool {
        self.session_capabilities.delete.is_some()
    }
    pub fn supports_fork(&self) -> bool {
        self.session_capabilities.fork.is_some()
    }
    pub fn supports_logout(&self) -> bool {
        self.auth.logout.is_some()
    }
    pub fn supports_antigravity_system_prompt_append(&self) -> bool {
        self.meta
            .as_ref()
            .and_then(|m| m.get("antigravity"))
            .and_then(|a| a.get("systemPrompt"))
            .and_then(|s| s.get("append"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    pub protocol_version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_capabilities: Option<ClientCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_info: Option<ImplementationInfo>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    pub protocol_version: u16,
    #[serde(default)]
    pub agent_capabilities: AgentCapabilities,
    #[serde(default)]
    pub auth_methods: Vec<AuthMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_info: Option<ImplementationInfo>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateRequest {
    pub method_id: String,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateResponse {
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVariable {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpHeader {
    pub name: String,
    pub value: String,
}

/// Official ACP v1 `McpServer` union (stdio has NO `"type"` tag; http/sse do).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpServer {
    Http {
        #[serde(rename = "type")]
        transport: HttpTag,
        name: String,
        url: String,
        #[serde(default)]
        headers: Vec<HttpHeader>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
    Sse {
        #[serde(rename = "type")]
        transport: SseTag,
        name: String,
        url: String,
        #[serde(default)]
        headers: Vec<HttpHeader>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
    Stdio {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<EnvVariable>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HttpTag {
    #[serde(rename = "http")]
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SseTag {
    #[serde(rename = "sse")]
    Sse,
}

impl McpServer {
    pub fn stdio(
        name: impl Into<String>,
        command: impl Into<String>,
        args: Vec<String>,
        env: Vec<EnvVariable>,
    ) -> Self {
        Self::Stdio {
            name: name.into(),
            command: command.into(),
            args,
            env,
            meta: None,
        }
    }
    pub fn http(
        name: impl Into<String>,
        url: impl Into<String>,
        headers: Vec<HttpHeader>,
    ) -> Self {
        Self::Http {
            transport: HttpTag::Http,
            name: name.into(),
            url: url.into(),
            headers,
            meta: None,
        }
    }
    pub fn sse(
        name: impl Into<String>,
        url: impl Into<String>,
        headers: Vec<HttpHeader>,
    ) -> Self {
        Self::Sse {
            transport: SseTag::Sse,
            name: name.into(),
            url: url.into(),
            headers,
            meta: None,
        }
    }
    pub fn is_allowed_by(&self, caps: &McpCapabilities) -> bool {
        match self {
            Self::Stdio { .. } => true,
            Self::Http { .. } => caps.http,
            Self::Sse { .. } => caps.sse,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMode {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModeState {
    pub current_mode_id: String,
    #[serde(default)]
    pub available_modes: Vec<SessionMode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub model_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModelState {
    #[serde(default)]
    pub available_models: Vec<ModelInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_model_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigSelectOption {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigSelectGroup {
    pub group: String,
    pub name: String,
    #[serde(default)]
    pub options: Vec<SessionConfigSelectOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SessionConfigSelectOptions {
    Flat(Vec<SessionConfigSelectOption>),
    Grouped(Vec<SessionConfigSelectGroup>),
}

impl SessionConfigSelectOptions {
    pub fn iter_options(&self) -> Vec<&SessionConfigSelectOption> {
        match self {
            Self::Flat(opts) => opts.iter().collect(),
            Self::Grouped(groups) => groups.iter().flat_map(|g| g.options.iter()).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub current_value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<SessionConfigSelectOptions>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionRequest {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_directories: Vec<String>,
    pub mcp_servers: Vec<McpServer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<Value>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionResponse {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<SessionModeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<SessionModelState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_options: Vec<SessionConfigOption>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSessionRequest {
    pub session_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_directories: Vec<String>,
    pub mcp_servers: Vec<McpServer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<Value>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSessionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<SessionModeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<SessionModelState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_options: Vec<SessionConfigOption>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeSessionRequest {
    pub session_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_directories: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<McpServer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<Value>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeSessionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<SessionModeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<SessionModelState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_options: Vec<SessionConfigOption>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub session_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsResponse {
    #[serde(default)]
    pub sessions: Vec<SessionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkSessionRequest {
    pub session_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<McpServer>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionConfigOptionRequest {
    pub session_id: String,
    pub config_id: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub value_type: Option<String>,
    pub value: Value,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionConfigOptionResponse {
    #[serde(default)]
    pub config_options: Vec<SessionConfigOption>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

/// All 5 official ACP v1 `ContentBlock` variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        annotations: Option<Value>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        annotations: Option<Value>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
    Audio {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        annotations: Option<Value>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
    ResourceLink {
        uri: String,
        name: String,
        #[serde(default, rename = "mimeType", skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        annotations: Option<Value>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
    Resource {
        resource: EmbeddedResource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        annotations: Option<Value>,
        #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
        meta: Option<Map<String, Value>>,
    },
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            annotations: None,
            meta: None,
        }
    }
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedResource {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
}

/// Token usage reported on `session/prompt` result (`schema/v1/schema.unstable.json` + `agy acp`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    #[serde(default)]
    pub thought_tokens: Option<u64>,
    #[serde(default)]
    pub cached_read_tokens: Option<u64>,
    #[serde(default)]
    pub cached_write_tokens: Option<u64>,
}

/// Disjoint token buckets matching Hagency's metering model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NormalizedUsage {
    pub fresh_input: u64,
    pub output: u64,
    pub thought: Option<u64>,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
}

impl Usage {
    /// Normalize ACP `Usage` into disjoint `{fresh_input, output, cache_read, cache_write}`.
    ///
    /// Supports both disjoint ACP servers (such as `agy acp`, where
    /// `totalTokens == inputTokens + outputTokens + cachedReadTokens + cachedWriteTokens`)
    /// and inclusive ACP servers where `inputTokens` already includes cached tokens
    /// (`totalTokens == inputTokens + outputTokens`).
    pub fn normalize(self) -> Option<NormalizedUsage> {
        const MAX: u64 = 9_007_199_254_740_991;
        let cache_read = self.cached_read_tokens.unwrap_or(0);
        let cache_write = self.cached_write_tokens.unwrap_or(0);
        let thought = self.thought_tokens;
        if [
            self.input_tokens,
            self.output_tokens,
            self.total_tokens,
            cache_read,
            cache_write,
            thought.unwrap_or(0),
        ]
        .into_iter()
        .any(|n| n > MAX)
        {
            return None;
        }
        let cached_sum = cache_read.checked_add(cache_write)?;
        let disjoint_total = self
            .input_tokens
            .checked_add(self.output_tokens)?
            .checked_add(cached_sum)?;
        let inclusive_total = self.input_tokens.checked_add(self.output_tokens)?;
        let fresh_input = if self.total_tokens == disjoint_total || cached_sum == 0 {
            self.input_tokens
        } else if self.total_tokens == inclusive_total && self.input_tokens >= cached_sum {
            self.input_tokens - cached_sum
        } else {
            // Fall back to fresh_input = input_tokens if total doesn't match inclusive subtraction.
            self.input_tokens
        };
        let total = fresh_input
            .checked_add(self.output_tokens)?
            .checked_add(cached_sum)?;
        Some(NormalizedUsage {
            fresh_input,
            output: self.output_tokens,
            thought,
            cache_read,
            cache_write,
            total,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    pub session_id: String,
    pub prompt: Vec<ContentBlock>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResponse {
    pub stop_reason: StopReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallLocation {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallInfo {
    pub tool_call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<ToolCallLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<Value>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

impl ToolCallInfo {
    /// Best canonical tool name (`name`, else `title`, else kind label).
    pub fn effective_name(&self) -> &str {
        if let Some(name) = self.name.as_deref().filter(|s| !s.is_empty()) {
            return name;
        }
        if let Some(title) = self.title.as_deref().filter(|s| !s.is_empty()) {
            return title;
        }
        match self.kind {
            Some(ToolKind::Read) => "read",
            Some(ToolKind::Edit) => "edit",
            Some(ToolKind::Delete) => "delete",
            Some(ToolKind::Move) => "move",
            Some(ToolKind::Search) => "search",
            Some(ToolKind::Execute) => "execute",
            Some(ToolKind::Think) => "think",
            Some(ToolKind::Fetch) => "fetch",
            Some(ToolKind::SwitchMode) => "switch_mode",
            Some(ToolKind::Other) | None => "tool",
        }
    }

    /// Best raw tool arguments JSON (`rawInput`, else `args`, else `{}`).
    pub fn effective_input(&self) -> Value {
        self.raw_input
            .clone()
            .or_else(|| self.args.clone())
            .unwrap_or_else(|| Value::Object(Map::new()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: PermissionOptionKind,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionRequest {
    pub session_id: String,
    pub tool_call: ToolCallInfo,
    #[serde(default)]
    pub options: Vec<PermissionOption>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

impl RequestPermissionRequest {
    pub fn pick_allow_option(&self) -> Option<String> {
        self.options
            .iter()
            .find(|o| o.kind == PermissionOptionKind::AllowOnce)
            .or_else(|| {
                self.options
                    .iter()
                    .find(|o| o.kind == PermissionOptionKind::AllowAlways)
            })
            .map(|o| o.option_id.clone())
    }

    pub fn pick_reject_option(&self) -> Option<String> {
        self.options
            .iter()
            .find(|o| o.kind == PermissionOptionKind::RejectOnce)
            .or_else(|| {
                self.options
                    .iter()
                    .find(|o| o.kind == PermissionOptionKind::RejectAlways)
            })
            .map(|o| o.option_id.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RequestPermissionOutcome {
    Cancelled,
    Selected {
        #[serde(rename = "optionId")]
        option_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionResponse {
    pub outcome: RequestPermissionOutcome,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

/// All 19 official ACP v1 `SessionUpdate` kinds (+ forward-compatible `Unknown`).
#[derive(Debug, Clone, PartialEq)]
pub enum SessionUpdate {
    UserMessageChunk {
        content: ContentBlock,
        message_id: Option<String>,
    },
    AgentMessageChunk {
        content: ContentBlock,
        message_id: Option<String>,
    },
    AgentThoughtChunk {
        content: ContentBlock,
        message_id: Option<String>,
    },
    ToolCall(ToolCallInfo),
    ToolCallUpdate(ToolCallInfo),
    Plan {
        entries: Vec<Value>,
    },
    PlanUpdate {
        plan: Value,
    },
    PlanRemoved {
        plan_id: Option<String>,
    },
    AvailableCommandsUpdate {
        available_commands: Vec<Value>,
    },
    CurrentModeUpdate {
        current_mode_id: String,
    },
    ConfigOptionUpdate {
        config_options: Vec<SessionConfigOption>,
    },
    SessionInfoUpdate {
        title: Option<String>,
        updated_at: Option<String>,
    },
    UsageUpdate {
        used: u64,
        size: u64,
        cost: Option<Value>,
    },
    Notice {
        severity: Option<String>,
        title: Option<String>,
        description: Option<String>,
    },
    CompactionUpdate {
        compaction_id: Option<String>,
        status: Option<String>,
        summary: Option<String>,
        error: Option<String>,
    },
    CompactionSummaryChunk {
        compaction_id: Option<String>,
        content: Option<ContentBlock>,
    },
    SubagentUpdate {
        session_id: Option<String>,
        title: Option<String>,
        state: Option<String>,
    },
    SessionMessage {
        message_id: Option<String>,
        content: Option<Value>,
    },
    SessionMessageChunk {
        message_id: Option<String>,
        content: Option<ContentBlock>,
    },
    Unknown {
        kind: String,
        raw: Value,
    },
}

impl SessionUpdate {
    pub fn parse(value: Value) -> Result<Self, crate::acp::Error> {
        let kind = value
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .ok_or(crate::acp::Error::Envelope)?
            .to_owned();
        let message_id = value
            .get("messageId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match kind.as_str() {
            "user_message_chunk" => {
                let content = serde_json::from_value(
                    value.get("content").cloned().unwrap_or(Value::Null),
                )
                .map_err(|_| crate::acp::Error::Envelope)?;
                Ok(Self::UserMessageChunk {
                    content,
                    message_id,
                })
            }
            "agent_message_chunk" => {
                let content = serde_json::from_value(
                    value.get("content").cloned().unwrap_or(Value::Null),
                )
                .map_err(|_| crate::acp::Error::Envelope)?;
                Ok(Self::AgentMessageChunk {
                    content,
                    message_id,
                })
            }
            "agent_thought_chunk" => {
                let content = serde_json::from_value(
                    value.get("content").cloned().unwrap_or(Value::Null),
                )
                .map_err(|_| crate::acp::Error::Envelope)?;
                Ok(Self::AgentThoughtChunk {
                    content,
                    message_id,
                })
            }
            "tool_call" => {
                let info = serde_json::from_value(value).map_err(|_| crate::acp::Error::Envelope)?;
                Ok(Self::ToolCall(info))
            }
            "tool_call_update" => {
                let info = serde_json::from_value(value).map_err(|_| crate::acp::Error::Envelope)?;
                Ok(Self::ToolCallUpdate(info))
            }
            "plan" => Ok(Self::Plan {
                entries: value
                    .get("entries")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            }),
            "plan_update" => Ok(Self::PlanUpdate {
                plan: value.get("plan").cloned().unwrap_or(Value::Null),
            }),
            "plan_removed" => Ok(Self::PlanRemoved {
                plan_id: value.get("planId").and_then(Value::as_str).map(str::to_owned),
            }),
            "available_commands_update" => Ok(Self::AvailableCommandsUpdate {
                available_commands: value
                    .get("availableCommands")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            }),
            "current_mode_update" => Ok(Self::CurrentModeUpdate {
                current_mode_id: value
                    .get("currentModeId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            }),
            "config_option_update" => {
                let options = value
                    .get("configOptions")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|_| crate::acp::Error::Envelope)?
                    .unwrap_or_default();
                Ok(Self::ConfigOptionUpdate {
                    config_options: options,
                })
            }
            "session_info_update" => Ok(Self::SessionInfoUpdate {
                title: value.get("title").and_then(Value::as_str).map(str::to_owned),
                updated_at: value
                    .get("updatedAt")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }),
            "usage_update" => Ok(Self::UsageUpdate {
                used: value.get("used").and_then(Value::as_u64).unwrap_or(0),
                size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
                cost: value.get("cost").cloned(),
            }),
            "notice" => Ok(Self::Notice {
                severity: value
                    .get("severity")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                title: value.get("title").and_then(Value::as_str).map(str::to_owned),
                description: value
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }),
            "compaction_update" => Ok(Self::CompactionUpdate {
                compaction_id: value
                    .get("compactionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                status: value.get("status").and_then(Value::as_str).map(str::to_owned),
                summary: value
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                error: value.get("error").and_then(Value::as_str).map(str::to_owned),
            }),
            "compaction_summary_chunk" => Ok(Self::CompactionSummaryChunk {
                compaction_id: value
                    .get("compactionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                content: value
                    .get("content")
                    .cloned()
                    .and_then(|c| serde_json::from_value(c).ok()),
            }),
            "subagent_update" => Ok(Self::SubagentUpdate {
                session_id: value
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                title: value.get("title").and_then(Value::as_str).map(str::to_owned),
                state: value.get("state").and_then(Value::as_str).map(str::to_owned),
            }),
            "session_message" => Ok(Self::SessionMessage {
                message_id,
                content: value.get("content").cloned(),
            }),
            "session_message_chunk" => Ok(Self::SessionMessageChunk {
                message_id,
                content: value
                    .get("content")
                    .cloned()
                    .and_then(|c| serde_json::from_value(c).ok()),
            }),
            _ => Ok(Self::Unknown { kind, raw: value }),
        }
    }
}

// ---- Client Capability Schemas: FS, Terminal, Elicitation ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadTextFileRequest {
    pub session_id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadTextFileResponse {
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteTextFileRequest {
    pub session_id: String,
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTerminalRequest {
    pub session_id: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<EnvVariable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_byte_limit: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTerminalResponse {
    pub terminal_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalIdRequest {
    pub session_id: String,
    pub terminal_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalExitStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputResponse {
    pub output: String,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<TerminalExitStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateElicitationRequest {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elicitation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_schema: Option<Value>,
    #[serde(default, rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CreateElicitationResponse {
    Accept {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<BTreeMap<String, Value>>,
    },
    Decline,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompleteElicitationNotification {
    pub elicitation_id: String,
}
