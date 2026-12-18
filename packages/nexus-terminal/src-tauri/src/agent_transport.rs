//! Independent inference transports; neither definitions nor credentials require Warp.
// SPDX-License-Identifier: AGPL-3.0-only
use crate::agent::{ChatMessage, ToolCallFunction, ToolCallResponse};
use reqwest::{
    header::{HeaderMap, HeaderValue, AUTHORIZATION},
    Url,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Ollama,
    OpenAiCompatible,
}

pub struct Endpoint {
    url: Url,
    model: String,
    headers: HeaderMap,
    protocol: Protocol,
    local_base: Option<String>,
    limit: usize,
    token_field: &'static str,
}

fn setting(name: &str) -> Result<String, String> {
    std::env::var(name)
        .map_err(|_| format!("Configure {name} explicitly"))
        .and_then(|value| {
            if value.trim().is_empty() {
                Err(format!("{name} must not be empty"))
            } else {
                Ok(value.trim().to_string())
            }
        })
}

pub fn cloud_model() -> Result<Option<String>, String> {
    let provider = match std::env::var("NEXUS_AI_PROVIDER") {
        Ok(provider) => Some(provider),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => return Err("NEXUS_AI_PROVIDER must be valid UTF-8".into()),
    };
    if cloud_selected(provider.as_deref())? {
        Ok(Some(setting("NEXUS_CLOUD_MODEL")?))
    } else {
        Ok(None)
    }
}

fn cloud_selected(provider: Option<&str>) -> Result<bool, String> {
    match provider {
        Some("openai_compatible") => Ok(true),
        Some("ollama" | "anthropic") | None => Ok(false),
        _ => Err(
            "NEXUS_AI_PROVIDER must be ollama, openai_compatible, or the legacy anthropic mode"
                .into(),
        ),
    }
}

impl Endpoint {
    pub fn ollama(base: &str, model: &str) -> Result<Self, String> {
        let url = Url::parse(&format!("{}/api/chat", base.trim_end_matches('/')))
            .map_err(|_| "Invalid local inference URL")?;
        Ok(Self {
            url,
            model: model.into(),
            headers: HeaderMap::new(),
            protocol: Protocol::Ollama,
            local_base: Some(base.into()),
            limit: 200,
            token_field: "max_tokens",
        })
    }

    pub fn cloud(base: &str, model: &str, key: Option<&str>, limit: usize) -> Result<Self, String> {
        let mut url = Url::parse(base).map_err(|_| "Invalid cloud base URL")?;
        let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
        let loopback = host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("Cloud endpoints require HTTPS (HTTP only for loopback), without URL credentials, query or fragment".into());
        }
        if model.trim().is_empty() || !(1..=200).contains(&limit) {
            return Err("A model and request limit between 1 and 200 are required".into());
        }
        if !url
            .path()
            .trim_end_matches('/')
            .ends_with("/chat/completions")
        {
            url.set_path(&format!(
                "{}/chat/completions",
                url.path().trim_end_matches('/')
            ));
        }
        let mut headers = HeaderMap::new();
        if let Some(key) = key.filter(|key| !key.is_empty()) {
            let mut value = HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| "Cloud API key cannot be used as an HTTP header")?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        Ok(Self {
            url,
            model: model.into(),
            headers,
            protocol: Protocol::OpenAiCompatible,
            local_base: None,
            limit,
            token_field: "max_tokens",
        })
    }

    pub fn configured(local: &str, model: &str) -> Result<Self, String> {
        if cloud_model()?.is_none() {
            return Self::ollama(local, model);
        }
        let limit = std::env::var("NEXUS_CLOUD_MAX_REQUESTS")
            .unwrap_or_else(|_| "8".into())
            .parse::<usize>()
            .map_err(|_| "NEXUS_CLOUD_MAX_REQUESTS must be an integer")?;
        let key = match std::env::var("NEXUS_CLOUD_API_KEY") {
            Ok(key) => Some(key),
            Err(std::env::VarError::NotPresent) => None,
            Err(_) => return Err("NEXUS_CLOUD_API_KEY must be valid UTF-8".into()),
        };
        let mut endpoint = Self::cloud(
            &setting("NEXUS_CLOUD_BASE_URL")?,
            model,
            key.as_deref(),
            limit,
        )?;
        endpoint.token_field = match std::env::var("NEXUS_CLOUD_TOKEN_FIELD").as_deref() {
            Ok("max_completion_tokens") => "max_completion_tokens",
            Ok("max_tokens") | Err(std::env::VarError::NotPresent) => "max_tokens",
            _ => {
                return Err(
                    "NEXUS_CLOUD_TOKEN_FIELD must be max_tokens or max_completion_tokens".into(),
                )
            }
        };
        Ok(endpoint)
    }

    pub fn model(&self) -> &str {
        &self.model
    }
    pub fn is_cloud(&self) -> bool {
        self.protocol == Protocol::OpenAiCompatible
    }
    pub fn local_inference(&self) -> Option<(&str, &str)> {
        self.local_base
            .as_deref()
            .map(|base| (base, self.model.as_str()))
    }
    pub fn request_limit(&self) -> usize {
        self.limit
    }
    pub fn request(&self, client: &reqwest::Client, body: &Value) -> reqwest::RequestBuilder {
        client
            .post(self.url.clone())
            .headers(self.headers.clone())
            .json(body)
    }

    pub fn body(
        &self,
        messages: &[ChatMessage],
        tools: Value,
        output: u32,
        context: u32,
        think: bool,
    ) -> Result<Value, String> {
        if !self.is_cloud() {
            return Ok(
                json!({ "model": self.model, "messages": messages, "tools": tools,
                "stream": true, "think": think,
                "options": { "temperature": 0.1, "num_predict": output, "num_ctx": context } }),
            );
        }
        let mut converted = Vec::new();
        for message in messages {
            let mut value = json!({ "role": message.role, "content": message.content });
            if message.role == "tool" {
                let id = message
                    .tool_call_id
                    .as_ref()
                    .ok_or("Tool result has no action ID")?;
                value["tool_call_id"] = id.clone().into();
            }
            if let Some(calls) = message
                .tool_calls
                .as_ref()
                .filter(|calls| !calls.is_empty())
            {
                let mut converted_calls = Vec::new();
                for call in calls {
                    let id = call
                        .id
                        .as_ref()
                        .ok_or("Assistant tool call has no action ID")?;
                    let arguments = match &call.function.arguments {
                        Value::String(arguments) => serde_json::from_str(arguments)
                            .map_err(|_| "Invalid retained tool arguments")?,
                        arguments => arguments.clone(),
                    };
                    if !arguments.is_object() {
                        return Err("Retained tool arguments must be an object".into());
                    }
                    converted_calls.push(json!({ "id": id, "type": "function", "function": {
                        "name": call.function.name,
                        "arguments": serde_json::to_string(&arguments).map_err(|_| "Cannot encode tool arguments")?
                    }}));
                }
                value["tool_calls"] = converted_calls.into();
            }
            converted.push(value);
        }
        let mut body = json!({ "model": self.model, "messages": converted, "stream": true });
        if tools.as_array().is_some_and(|tools| !tools.is_empty()) {
            body["tools"] = tools;
        }
        body[self.token_field] = output.into();
        if serde_json::to_vec(&body)
            .map_err(|_| "Cannot encode cloud request")?
            .len()
            > 512 * 1024
        {
            return Err("Cloud request exceeds 512 KiB; reduce supplied context or start a new conversation".into());
        }
        Ok(body)
    }
}

#[derive(Default)]
struct PendingCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub struct OpenAiStream {
    data: Vec<String>,
    calls: BTreeMap<usize, PendingCall>,
    complete: bool,
}

impl OpenAiStream {
    pub fn line(&mut self, line: &str) -> Result<Option<Value>, String> {
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some(data) = line.strip_prefix("data:") {
            self.data
                .push(data.strip_prefix(' ').unwrap_or(data).into());
            return Ok(None);
        }
        if !line.is_empty() || self.data.is_empty() {
            return Ok(None);
        }
        let data = std::mem::take(&mut self.data).join("\n");
        if data == "[DONE]" {
            return if self.complete {
                Ok(None)
            } else {
                Err("Provider ended before a completion reason".into())
            };
        }
        if self.complete {
            return Ok(None);
        }
        let value: Value =
            serde_json::from_str(&data).map_err(|_| "Malformed provider SSE data")?;
        if value.get("error").is_some() {
            return Err("Provider returned an error frame".into());
        }
        let Some(choice) = value["choices"]
            .as_array()
            .and_then(|choices| choices.first())
        else {
            return Ok(None);
        };
        if choice["index"].as_u64().unwrap_or(0) != 0 {
            return Err("Multiple response choices are not supported".into());
        }
        let delta = &choice["delta"];
        if let Some(calls) = delta["tool_calls"].as_array() {
            for fragment in calls {
                if fragment
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind != "function")
                {
                    return Err("Unsupported provider tool type".into());
                }
                let index = fragment["index"]
                    .as_u64()
                    .ok_or("Tool delta has no index")? as usize;
                if index >= 64 {
                    return Err("Too many provider tool calls".into());
                }
                let call = self.calls.entry(index).or_default();
                if let Some(id) = fragment["id"].as_str() {
                    if call.id.as_deref().is_some_and(|old| old != id) {
                        return Err("Provider changed an action ID during streaming".into());
                    }
                    call.id = Some(id.into());
                }
                if let Some(name) = fragment["function"]["name"].as_str() {
                    call.name.push_str(name);
                }
                if let Some(arguments) = fragment["function"]["arguments"].as_str() {
                    call.arguments.push_str(arguments);
                }
                if call.arguments.len() > 128 * 1024 || call.name.len() > 128 {
                    return Err("Provider tool delta exceeds limits".into());
                }
            }
        }
        let content = delta["content"].as_str().unwrap_or("");
        if let Some(reason) = choice["finish_reason"].as_str() {
            if !matches!(reason, "stop" | "tool_calls") {
                return Err("Provider response did not finish normally".into());
            }
            let mut calls = Vec::new();
            let mut ids = std::collections::HashSet::new();
            for (expected, (index, call)) in std::mem::take(&mut self.calls).into_iter().enumerate()
            {
                if index != expected || call.name.is_empty() || call.id.is_none() {
                    return Err("Incomplete provider tool call".into());
                }
                let id = call.id.as_deref().unwrap_or("");
                if id.is_empty() || id.len() > 512 || !ids.insert(id.to_string()) {
                    return Err("Invalid or duplicate provider action ID".into());
                }
                let arguments: Value = serde_json::from_str(&call.arguments)
                    .map_err(|_| "Incomplete provider tool arguments")?;
                if !arguments.is_object() {
                    return Err("Tool arguments must be an object".into());
                }
                calls.push(ToolCallResponse {
                    id: call.id,
                    function: ToolCallFunction {
                        name: call.name,
                        arguments,
                    },
                });
            }
            if reason == "tool_calls" && calls.is_empty() {
                return Err("Provider finished without its tool calls".into());
            }
            self.complete = true;
            return Ok(Some(
                json!({ "message": { "content": content, "tool_calls": calls }, "done": true }),
            ));
        }
        Ok(Some(
            json!({ "message": { "content": content }, "done": false }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_requires_the_explicit_provider_switch() {
        for provider in [None, Some("ollama"), Some("anthropic")] {
            assert!(!cloud_selected(provider).unwrap());
        }
        assert!(cloud_selected(Some("openai_compatible")).unwrap());
        assert!(cloud_selected(Some("automatic")).is_err());
    }

    #[test]
    fn oversized_cloud_input_is_rejected_before_network_io() {
        let endpoint = Endpoint::cloud("https://example.com/v1", "fixture", None, 8).unwrap();
        let messages: Vec<ChatMessage> = serde_json::from_value(json!([
            {"role":"user","content":"x".repeat(512 * 1024)}
        ]))
        .unwrap();
        assert!(endpoint
            .body(&messages, json!([]), 1024, 16384, false)
            .unwrap_err()
            .contains("512 KiB"));
    }

    fn event(delta: Value, reason: Value) -> String {
        format!(
            "data: {}\r\n\r\n",
            json!({"choices":[{"index":0,"delta":delta,"finish_reason":reason}]})
        )
    }

    fn decode(bytes: &[u8], split: usize) -> Result<Vec<Value>, String> {
        let mut lines = crate::agent_runtime::LineDecoder::default();
        let mut stream = OpenAiStream::default();
        let mut output = Vec::new();
        for chunk in [&bytes[..split], &bytes[split..]] {
            for line in lines.push_sse(chunk)? {
                if let Some(frame) = stream.line(&line)? {
                    output.push(frame);
                }
            }
        }
        Ok(output)
    }

    #[test]
    fn every_byte_split_preserves_sse_unicode_and_interleaved_calls() {
        let text = event(json!({"content":"héllo 世界"}), Value::Null)
            + &event(
                json!({"tool_calls":[
                    {"index":1,"id":"b","function":{"name":"read_","arguments":"{\"path\":"}},
                    {"index":0,"id":"a","function":{"name":"read_file","arguments":"{\"path\":\"a\"}"}}
                ]}),
                Value::Null,
            )
            + &event(
                json!({"tool_calls":[{"index":1,"function":{"name":"file","arguments":"\"世界\"}"}}]}),
                Value::Null,
            )
            + &event(json!({}), json!("tool_calls"))
            + "data: [DONE]\r\n\r\n";
        for split in 0..=text.len() {
            let frames = decode(text.as_bytes(), split).unwrap();
            assert_eq!(frames[0]["message"]["content"], "héllo 世界");
            let calls = &frames.last().unwrap()["message"]["tool_calls"];
            assert_eq!(calls[0]["id"], "a");
            assert_eq!(calls[1]["id"], "b");
            assert_eq!(calls[1]["function"]["name"], "read_file");
            assert_eq!(calls[1]["function"]["arguments"]["path"], "世界");
        }
    }

    #[test]
    fn malformed_truncated_and_reused_calls_never_complete() {
        let incomplete = event(
            json!({"tool_calls":[{"index":0,"id":"a",
            "function":{"name":"read_file","arguments":"{\"path\":"}}]}),
            Value::Null,
        );
        assert!(decode(
            (incomplete.clone() + &event(json!({}), json!("stop"))).as_bytes(),
            0
        )
        .is_err());
        let frames = decode(incomplete.as_bytes(), 0).unwrap();
        assert!(frames.iter().all(|frame| frame["done"] != true));
        for reason in ["length", "content_filter", "function_call"] {
            assert!(decode(event(json!({}), json!(reason)).as_bytes(), 0).is_err());
        }
        let changed =
            incomplete + &event(json!({"tool_calls":[{"index":0,"id":"b"}]}), Value::Null);
        assert!(decode(changed.as_bytes(), 0).is_err());
        assert!(decode(b"data: [DONE]\n\n", 0).is_err());
        assert!(decode(b"data: not-json\n\n", 0).is_err());
        assert!(
            !decode(b"data: {\"error\":{\"message\":\"private\"}}\n\n", 0)
                .unwrap_err()
                .contains("private")
        );
    }

    #[test]
    fn credentials_stay_in_sensitive_headers_and_urls_are_validated() {
        for base in [
            "http://example.com/v1",
            "https://user:pass@example.com/v1",
            "https://example.com/v1?key=not-a-secret",
            "https://example.com/v1#fragment",
        ] {
            assert!(Endpoint::cloud(base, "fixture", None, 8).is_err());
        }
        let endpoint =
            Endpoint::cloud("https://example.com/v1", "fixture", Some("fixture-key"), 8).unwrap();
        let request = endpoint
            .request(&reqwest::Client::new(), &json!({}))
            .build()
            .unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://example.com/v1/chat/completions"
        );
        assert!(request.headers()[AUTHORIZATION].is_sensitive());
        assert!(!format!("{request:?}").contains("fixture-key"));
        assert!(Endpoint::cloud("http://127.0.0.1:1/v1", "fixture", None, 0).is_err());
    }

    #[test]
    fn cloud_messages_encode_argument_strings_and_keep_result_ids() {
        let mut endpoint = Endpoint::cloud("https://example.com/v1", "fixture", None, 8).unwrap();
        let messages: Vec<ChatMessage> = serde_json::from_value(json!([
            {"role":"assistant","content":"","tool_calls":[{"id":"a",
                "function":{"name":"read_file","arguments":{"path":"世界"}}}]},
            {"role":"tool","tool_call_id":"a","tool_name":"read_file","content":"captured result"}
        ]))
        .unwrap();
        let body = endpoint
            .body(&messages, json!([]), 1024, 16384, false)
            .unwrap();
        assert_eq!(
            body["messages"][0]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"世界\"}"
        );
        assert_eq!(body["messages"][1]["tool_call_id"], "a");
        assert!(body["messages"][1].get("tool_name").is_none());
        assert!(body.get("tools").is_none());
        assert!(body.get("options").is_none());
        assert!(body.get("think").is_none());
        assert_eq!(body["max_tokens"], 1024);
        endpoint.token_field = "max_completion_tokens";
        let body = endpoint
            .body(&messages, json!([]), 1024, 16384, false)
            .unwrap();
        assert_eq!(body["max_completion_tokens"], 1024);
        assert!(body.get("max_tokens").is_none());
    }
}
