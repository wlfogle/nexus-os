//! Terminal's host adapter for the shared NexusOS AI routing policy.
//! Selection reads cached metadata; it never loads, probes, or downloads models.
pub use nexus_ai_routing::TaskKind;
use nexus_ai_routing::{ollama::OllamaRouter, Decision, RoutingError, RoutingRequest};
use std::sync::OnceLock;

static ROUTER: OnceLock<Result<OllamaRouter, RoutingError>> = OnceLock::new();

fn router() -> Result<&'static OllamaRouter, String> {
    ROUTER
        .get_or_init(OllamaRouter::new)
        .as_ref()
        .map_err(ToString::to_string)
}

fn model_budget() -> Result<u64, String> {
    match std::env::var("NEXUS_AI_MAX_MODEL_BYTES") {
        Ok(value) => value
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| "NEXUS_AI_MAX_MODEL_BYTES must be a positive byte count".into()),
        // Conservative weight budget for interactive use; not a VRAM guarantee.
        Err(std::env::VarError::NotPresent) => Ok(8 * 1024 * 1024 * 1024),
        Err(error) => Err(error.to_string()),
    }
}

fn override_for(kind: TaskKind, require_tools: bool) -> Option<String> {
    let key = match kind {
        TaskKind::ToolUse => "AGENT_TOOL_MODEL",
        TaskKind::CodeFix => "AGENT_CODE_MODEL",
        TaskKind::CodeAnalysis => "AGENT_ANALYSIS_MODEL",
        TaskKind::DeepReason => "AGENT_DEEP_MODEL",
        TaskKind::Vision => "VISION_MODEL",
        TaskKind::FastChat => "AGENT_FAST_MODEL",
        TaskKind::Embed => "EMBED_MODEL",
    };
    // Coding/analysis specialists may be text-only. They must not override the
    // tool coordinator: it needs native tool support for the entire agent loop.
    let key = if require_tools && matches!(kind, TaskKind::CodeFix | TaskKind::CodeAnalysis) {
        "AGENT_TOOL_MODEL"
    } else {
        key
    };
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            if require_tools {
                std::env::var("AGENT_MODEL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            } else if kind == TaskKind::FastChat {
                std::env::var("OLLAMA_MODEL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            } else {
                None
            }
        })
}

async fn route(kind: TaskKind, require_tools: bool, endpoint: &str) -> Result<Decision, String> {
    let preferred = override_for(kind, require_tools);
    let decision = router()?
        .route(
            endpoint,
            RoutingRequest {
                task: kind,
                require_tools,
                preferred_model: preferred.as_deref(),
                max_model_bytes: Some(model_budget()?),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    tracing::info!(task = kind.as_str(), model = %decision.model, reason = decision.reason, "NexusOS model selected");
    Ok(decision)
}

/// Select once at task submission; callers keep this decision across tool steps.
pub async fn select_agent(message: &str, endpoint: &str) -> Result<Decision, String> {
    route(nexus_ai_routing::task_for_request(message), true, endpoint).await
}

pub async fn select_model(kind: TaskKind, endpoint: &str) -> Result<String, String> {
    Ok(route(kind, kind == TaskKind::ToolUse, endpoint)
        .await?
        .model)
}

pub async fn select_model_by_name(task: &str, endpoint: &str) -> Result<String, String> {
    let kind =
        TaskKind::parse(task).ok_or_else(|| format!("Unknown NexusOS AI task role '{task}'"))?;
    select_model(kind, endpoint).await
}
