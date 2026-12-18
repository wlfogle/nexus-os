//! NexusOS model selection, independent of desktop UI, network, and native IPC.
//! The optional `ollama` feature supplies host-side inventory discovery only.
#![cfg_attr(not(feature = "ollama"), no_std)]

extern crate alloc;

use alloc::{format, string::String, vec::Vec};
use core::fmt;

#[cfg(feature = "ollama")]
pub mod ollama;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    ToolUse,
    CodeFix,
    CodeAnalysis,
    DeepReason,
    Vision,
    FastChat,
    Embed,
}

impl TaskKind {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "tool" => Self::ToolUse,
            "code" => Self::CodeFix,
            "analysis" => Self::CodeAnalysis,
            "deep" => Self::DeepReason,
            "vision" => Self::Vision,
            "fast" => Self::FastChat,
            "embed" => Self::Embed,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ToolUse => "tool",
            Self::CodeFix => "code",
            Self::CodeAnalysis => "analysis",
            Self::DeepReason => "deep",
            Self::Vision => "vision",
            Self::FastChat => "fast",
            Self::Embed => "embed",
        }
    }
}

/// A deterministic intent hint, not an extra model inference.
/// Capabilities are enforced independently of this heuristic.
pub fn task_for_request(message: &str) -> TaskKind {
    let text = message.trim().to_lowercase();
    if text.starts_with("**") {
        return TaskKind::DeepReason;
    }
    let first = text.split_whitespace().next().unwrap_or("");
    match first {
        "fix" | "debug" | "refactor" | "implement" | "repair" => TaskKind::CodeFix,
        "review" | "audit" | "analyze" | "analyse" => TaskKind::CodeAnalysis,
        "explain" | "what" | "why" | "how" if text.len() <= 160 => TaskKind::FastChat,
        _ => TaskKind::ToolUse,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Completion,
    Tools,
    Vision,
    Embedding,
    Thinking,
}

impl Capability {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "completion" => Self::Completion,
            "tools" => Self::Tools,
            "vision" => Self::Vision,
            "embedding" => Self::Embedding,
            "thinking" => Self::Thinking,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// Exact installed name including the tag. Never synthesize a missing tag.
    pub name: String,
    pub capabilities: Vec<Capability>,
    pub size_bytes: u64,
    pub loaded: bool,
}

impl Model {
    pub fn supports(&self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RoutingRequest<'a> {
    pub task: TaskKind,
    /// Agent requests require real native tools even for explanation/code roles.
    pub require_tools: bool,
    pub preferred_model: Option<&'a str>,
    /// Weight-file budget, NOT a promise about total VRAM/KV-cache consumption.
    pub max_model_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub model: String,
    pub task: TaskKind,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingError(pub String);

impl fmt::Display for RoutingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn eligible(model: &Model, request: RoutingRequest<'_>) -> bool {
    if request
        .max_model_bytes
        .is_some_and(|limit| model.size_bytes > limit)
    {
        return false;
    }
    if request.require_tools && !model.supports(Capability::Tools) {
        return false;
    }
    match request.task {
        TaskKind::Embed => model.supports(Capability::Embedding),
        TaskKind::Vision => {
            model.supports(Capability::Completion) && model.supports(Capability::Vision)
        }
        _ => model.supports(Capability::Completion),
    }
}

pub fn select(models: &[Model], request: RoutingRequest<'_>) -> Result<Decision, RoutingError> {
    if let Some(preferred) = request.preferred_model.filter(|name| !name.is_empty()) {
        let model = models
            .iter()
            .find(|m| {
                m.name == preferred
                    || (!preferred.contains(':') && m.name == format!("{preferred}:latest"))
            })
            .ok_or_else(|| {
                RoutingError(format!("Requested model '{preferred}' is not installed"))
            })?;
        if !eligible(model, request) {
            return Err(RoutingError(format!(
                "Requested model '{}' does not meet '{}' capabilities or the model-size budget",
                model.name,
                request.task.as_str()
            )));
        }
        return Ok(Decision {
            model: model.name.clone(),
            task: request.task,
            reason: "validated explicit model",
        });
    }

    let mut candidates: Vec<&Model> = models.iter().filter(|m| eligible(m, request)).collect();
    candidates.sort_by(|a, b| {
        // Simple tasks prefer an already resident suitable model, avoiding GPU reloads.
        let residency = b.loaded.cmp(&a.loaded);
        let capacity = b.size_bytes.cmp(&a.size_bytes);
        match request.task {
            TaskKind::FastChat | TaskKind::Embed => {
                residency.then_with(|| a.size_bytes.cmp(&b.size_bytes))
            }
            TaskKind::ToolUse => residency.then(capacity),
            TaskKind::DeepReason => b
                .supports(Capability::Thinking)
                .cmp(&a.supports(Capability::Thinking))
                .then(capacity)
                .then(residency),
            _ => capacity.then(residency),
        }
        .then_with(|| a.name.cmp(&b.name))
    });
    let model = candidates.first().ok_or_else(|| {
        RoutingError(format!(
            "No installed model satisfies '{}'{} within the model-size budget",
            request.task.as_str(),
            if request.require_tools {
                " with native tool support"
            } else {
                ""
            }
        ))
    })?;
    Ok(Decision {
        model: model.name.clone(),
        task: request.task,
        reason: if model.loaded {
            "capability match; model already resident"
        } else {
            "capability and task match within model-size budget"
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn model(name: &str, size: u64, capabilities: &[Capability], loaded: bool) -> Model {
        Model {
            name: name.into(),
            size_bytes: size,
            capabilities: capabilities.into(),
            loaded,
        }
    }

    fn request(task: TaskKind) -> RoutingRequest<'static> {
        RoutingRequest {
            task,
            require_tools: true,
            preferred_model: None,
            max_model_bytes: Some(10),
        }
    }

    fn inventory() -> Vec<Model> {
        use Capability::*;
        vec![
            model("embed:latest", 1, &[Embedding], false),
            model("text:16b", 9, &[Completion], false),
            model("agent:4b", 3, &[Completion, Tools], false),
            model("agent:9b", 7, &[Completion, Tools, Vision, Thinking], false),
            model("huge:70b", 42, &[Completion, Tools, Thinking], false),
        ]
    }

    #[test]
    fn agent_never_gets_text_or_embedding_only_model() {
        assert_eq!(
            select(&inventory(), request(TaskKind::CodeFix))
                .unwrap()
                .model,
            "agent:9b"
        );
        assert!(select(&inventory()[..2], request(TaskKind::ToolUse)).is_err());
    }

    #[test]
    fn simple_request_uses_smallest_capable_model() {
        assert_eq!(
            select(&inventory(), request(TaskKind::FastChat))
                .unwrap()
                .model,
            "agent:4b"
        );
    }

    #[test]
    fn routine_task_keeps_loaded_capable_model() {
        let mut models = inventory();
        models[2].loaded = true;
        assert_eq!(
            select(&models, request(TaskKind::ToolUse)).unwrap().model,
            "agent:4b"
        );
        assert_eq!(
            select(&models, request(TaskKind::CodeFix)).unwrap().model,
            "agent:9b"
        );
    }

    #[test]
    fn exact_tags_are_not_substituted() {
        let mut req = request(TaskKind::ToolUse);
        req.preferred_model = Some("agent:32b");
        assert!(select(&inventory(), req)
            .unwrap_err()
            .0
            .contains("not installed"));
        req.preferred_model = Some("agent:4b");
        assert_eq!(select(&inventory(), req).unwrap().model, "agent:4b");
    }

    #[test]
    fn override_cannot_bypass_capability_or_budget() {
        for name in ["text:16b", "embed:latest", "huge:70b"] {
            let mut req = request(TaskKind::ToolUse);
            req.preferred_model = Some(name);
            assert!(select(&inventory(), req).is_err());
        }
    }

    #[test]
    fn vision_and_embeddings_require_their_actual_capabilities() {
        assert_eq!(
            select(&inventory(), request(TaskKind::Vision))
                .unwrap()
                .model,
            "agent:9b"
        );
        let mut req = request(TaskKind::Embed);
        req.require_tools = false;
        assert_eq!(select(&inventory(), req).unwrap().model, "embed:latest");
    }

    #[test]
    fn empty_inventory_and_unknown_roles_are_errors() {
        assert!(select(&[], request(TaskKind::ToolUse)).is_err());
        assert_eq!(TaskKind::parse("typo"), None);
    }

    #[test]
    fn task_hints_do_not_require_model_calls() {
        assert_eq!(task_for_request("refactor the parser"), TaskKind::CodeFix);
        assert_eq!(
            task_for_request("** investigate a race"),
            TaskKind::DeepReason
        );
        assert_eq!(task_for_request("explain this error"), TaskKind::FastChat);
        assert_eq!(
            task_for_request("inspect this repository"),
            TaskKind::ToolUse
        );
    }
}
