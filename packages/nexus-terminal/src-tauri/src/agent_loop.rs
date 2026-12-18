//! Adapts the public Warp client's action lifecycle to Nexus's independent transports.
//! Upstream reference: f8223cef2d167a5858bf233df8a1fb6f74537fa5.
//! This is a local implementation, not the unavailable server-side harness.
// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use crate::agent_runtime::{ActionJournal, LineDecoder, ProgressGuard, RecoveryBudget, requires_action};
use futures::StreamExt;
use crate::agent_transport::{Endpoint, OpenAiStream};

enum Event {
    Token(String),
    Call { id: String, tool: String, args: String },
    Result { id: String, tool: String, result: String, success: bool },
    Retry,
}

pub async fn run_agent_on(
    endpoint: &Endpoint, user_message: &str, history: Vec<ChatMessage>,
    cwd: &str, context: Option<&str>,
) -> Result<AgentResponse> {
    run_endpoint(endpoint, user_message, history, cwd, context, "", |_| {}).await
}

async fn retain_diagnostic(request: &serde_json::Value, response: &[u8]) {
    use tokio::io::AsyncWriteExt;
    let Some(directory) = std::env::var_os("NEXUS_AGENT_DIAGNOSTIC_DIR") else { return };
    let directory = std::path::PathBuf::from(directory);
    if tokio::fs::create_dir_all(&directory).await.is_err() { return; }
    let id = uuid::Uuid::new_v4().to_string();
    let Ok(request) = serde_json::to_vec_pretty(request) else { return };
    for (extension, bytes) in [("request.json", request), ("response.ndjson", response.to_vec())] {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        if let Ok(mut file) = options.open(directory.join(format!("{id}.{extension}"))).await {
            let _ = file.write_all(&bytes).await;
        }
    }


}

#[derive(Default)]
struct Turn {
    content: String,
    calls: Vec<ToolCallResponse>,
    done: bool,
    thinking_chars: usize,
    output_tokens: Option<u64>,
    raw_response: Vec<u8>,
}

impl Turn {
    fn consume(&mut self, line: &str, emit: &impl Fn(Event)) -> Result<()> {
        let value: serde_json::Value = serde_json::from_str(line)
            .map_err(|e| anyhow::anyhow!("Malformed model stream frame: {e}"))?;
        if let Some(error) = value.get("error").and_then(|v| v.as_str()) {
            anyhow::bail!("Model stream error: {error}");
        }
        if self.done {
            anyhow::bail!("Model emitted data after the completed response");
        }
        if let Some(message) = value.get("message") {
            if let Some(content) = message.get("content").and_then(|v| v.as_str()).filter(|text| !text.is_empty()) {
                self.content.push_str(content);
                emit(Event::Token(content.into()));
            }
            self.thinking_chars += message.get("thinking").and_then(|value| value.as_str())
                .map(|text| text.chars().count()).unwrap_or(0);
            if let Some(calls) = message.get("tool_calls").filter(|value| !value.is_null()) {
                self.calls.extend(serde_json::from_value::<Vec<ToolCallResponse>>(calls.clone())?);
            }
        }
        if self.content.len() > 512 * 1024 || self.calls.len() > 64 {
            anyhow::bail!("Model response exceeds the bounded turn size");
        }
        self.done = value.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
        self.output_tokens = value.get("eval_count").and_then(|value| value.as_u64()).or(self.output_tokens);
        if self.done && value.get("done_reason").and_then(|v| v.as_str()) == Some("length") {
            anyhow::bail!("Model reached its output limit before completing the response");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

    async fn server(replies: Vec<String>) -> (String, tokio::task::JoinHandle<Vec<serde_json::Value>>) {
        server_status(200, replies).await
    }

    async fn server_status(status: u16, replies: Vec<String>) -> (String, tokio::task::JoinHandle<Vec<serde_json::Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let location = format!("Location: {url}/redirect\r\n");
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
            for body in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                let (end, length) = loop {
                    let n = socket.read(&mut buffer).await.unwrap();
                    assert!(n > 0);
                    request.extend_from_slice(&buffer[..n]);
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]);
                        let length = headers.lines().find_map(|line| {
                            line.to_lowercase().strip_prefix("content-length:")
                                .and_then(|n| n.trim().parse::<usize>().ok())
                        }).unwrap_or(0);
                        if request.len() >= end + 4 + length { break (end + 4, length); }
                    }
                };
                requests.push(serde_json::from_slice(&request[end..end + length]).unwrap());
                let header = format!("HTTP/1.1 {status} Fixture\r\n{location}Content-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                socket.write_all(header.as_bytes()).await.unwrap();
                for byte in body.as_bytes() {
                    socket.write_all(&[*byte]).await.unwrap();
                }
            }
            requests
        });
        (url, task)
    }

    fn answer(text: &str) -> String {
        format!("{}\n", serde_json::json!({
            "message": { "content": text, "tool_calls": null }, "done": true
        }))
    }

    fn cloud_event(delta: serde_json::Value, reason: serde_json::Value) -> String {
        format!("data: {}\n\n", serde_json::json!({"choices":[{"index":0,"delta":delta,"finish_reason":reason}]}))
    }

    fn cloud_call(id: &str, name: &str, arguments: serde_json::Value) -> String {
        let arguments = arguments.to_string();
        let split = arguments.char_indices().nth(arguments.chars().count() / 2).unwrap().0;
        cloud_event(serde_json::json!({"tool_calls":[{"index":0,"id":id,
            "function":{"name":name,"arguments":&arguments[..split]}}]}), serde_json::Value::Null)
            + &cloud_event(serde_json::json!({"tool_calls":[{"index":0,
                "function":{"arguments":&arguments[split..]}}]}), serde_json::Value::Null)
            + &cloud_event(serde_json::json!({}), serde_json::json!("tool_calls"))
    }

    fn cloud_answer(text: &str) -> String {
        cloud_event(serde_json::json!({"content":text}), serde_json::json!("stop"))
    }

    #[tokio::test]
    async fn cloud_reuses_native_execution_and_follow_up_history() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.txt");
        std::fs::write(&path, "héllo 世界").unwrap();
        let (url, server) = server(vec![
            cloud_call("read-1", "read_file", serde_json::json!({"path":path})),
            cloud_call("read-2", "read_file", serde_json::json!({"path":path})),
            cloud_answer("Both reads returned héllo 世界."),
            cloud_answer("The earlier file contained héllo 世界."),
        ]).await;
        let endpoint = Endpoint::cloud(&url, "fixture-cloud", None, 8).unwrap();
        let conversation = uuid::Uuid::new_v4().to_string();
        run_endpoint(&endpoint, "Read the file twice", vec![], directory.path().to_str().unwrap(),
            None, &format!("{conversation}:first"), |_| {}).await.unwrap();
        run_endpoint(&endpoint, "What did it contain?", vec![], directory.path().to_str().unwrap(),
            None, &format!("{conversation}:followup"), |_| {}).await.unwrap();
        let requests = server.await.unwrap();
        let messages = requests[3]["messages"].as_array().unwrap();
        let results: Vec<_> = messages.iter().filter(|message| message["role"] == "tool").collect();
        assert_eq!(results.len(), 2);
        for (result, id) in results.iter().zip(["read-1", "read-2"]) {
            assert_eq!(result["tool_call_id"], id);
            let execution: crate::agent_tools::ToolExecution =
                serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
            assert!(execution.success);
            assert_eq!(execution.content, "héllo 世界");
            assert!(result.get("tool_name").is_none());
        }
        let call = messages.iter().find(|message| message["tool_calls"].is_array()).unwrap();
        assert!(call["tool_calls"][0]["function"]["arguments"].is_string());
        assert_eq!(requests[0]["model"], "fixture-cloud");
    }

    #[tokio::test]
    async fn cloud_mutations_still_require_interactive_approval() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("must-not-exist");
        let (url, server) = server(vec![cloud_call("write", "write_file",
            serde_json::json!({"path":target,"content":"denied"}))]).await;
        let endpoint = Endpoint::cloud(&url, "fixture", None, 8).unwrap();
        let error = run_agent_on(&endpoint, "Write the file", vec![],
            directory.path().to_str().unwrap(), None).await.unwrap_err();
        assert!(error.to_string().contains("denied"));
        assert!(!target.exists());
        assert_eq!(server.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn cloud_partial_stream_does_not_dispatch_tools() {
        let reply = cloud_event(serde_json::json!({"tool_calls":[{"index":0,"id":"partial",
            "function":{"name":"read_file","arguments":"{\"path\":\"/missing\"}"}}]}), serde_json::Value::Null);
        let (url, server) = server(vec![reply]).await;
        let endpoint = Endpoint::cloud(&url, "fixture", None, 8).unwrap();
        let calls = AtomicUsize::new(0);
        let error = run_endpoint(&endpoint, "Read a file", vec![], "/tmp", None, "", |event| {
            if matches!(event, Event::Call { .. }) { calls.fetch_add(1, Ordering::SeqCst); }
        }).await.unwrap_err();
        assert!(error.to_string().contains("completion marker"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn cloud_request_budget_stops_before_another_network_request() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture");
        std::fs::write(&path, "fixture").unwrap();
        let (url, server) = server(vec![cloud_call("read", "read_file", serde_json::json!({"path":path}))]).await;
        let endpoint = Endpoint::cloud(&url, "fixture", None, 1).unwrap();
        let error = run_agent_on(&endpoint, "Read a file", vec![],
            directory.path().to_str().unwrap(), None).await.unwrap_err();
        assert!(error.to_string().contains("request budget"));
        assert_eq!(server.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn cloud_status_errors_are_not_retried_followed_or_echoed() {
        for status in [401, 429, 500, 307] {
            let (url, server) = server_status(status, vec!["private-provider-error".into()]).await;
            let endpoint = Endpoint::cloud(&url, "fixture", None, 8).unwrap();
            let error = run_agent_on(&endpoint, "What is a lifetime?", vec![], "/tmp", None).await.unwrap_err().to_string();
            assert!(error.contains(&format!("HTTP {status}")));
            assert!(!error.contains("private-provider-error"));
            assert_eq!(server.await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn cancelling_a_cloud_wait_cannot_dispatch_partial_actions() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::cloud(&format!("http://{}", listener.local_addr().unwrap()), "fixture", None, 8).unwrap();
        let (sent, received) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0; 64 * 1024];
            let _ = socket.read(&mut buffer).await.unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 999999\r\n\r\n").await.unwrap();
            let partial = cloud_event(serde_json::json!({"tool_calls":[{"index":0,"id":"pending",
                "function":{"name":"write_file","arguments":"{\"path\":"}}]}), serde_json::Value::Null);
            socket.write_all(partial.as_bytes()).await.unwrap();
            let _ = sent.send(());
            std::future::pending::<()>().await;
        });
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let task = tokio::spawn(async move {
            run_endpoint(&endpoint, "Write a file", vec![], "/tmp", None, "", move |event| {
                if matches!(event, Event::Call { .. }) { observed.fetch_add(1, Ordering::SeqCst); }
            }).await
        });
        tokio::time::timeout(Duration::from_secs(2), received).await.unwrap().unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
    }

    fn read_call(id: &str, path: &str) -> String {
        format!("{}\n", serde_json::json!({
            "message": { "content": "", "tool_calls": [{
                "id": id, "function": { "name": "read_file", "arguments": { "path": path } }
            }] }, "done": true
        }))
    }

    #[tokio::test]
    async fn question_gets_one_answer_without_forced_tool_retry() {
        let (url, task) = server(vec![answer("A lifetime describes how long a reference is valid.")]).await;
        let response = run_agent(&url, "fixture-model", "What is a lifetime?", vec![], "/tmp", None).await.unwrap();
        assert!(response.answer.contains("reference"));
        assert_eq!(task.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn fragmented_native_call_executes_and_result_is_correlated() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.txt");
        std::fs::write(&path, "héllo 世界").unwrap();
        let (url, task) = server(vec![
            read_call("read-1", path.to_str().unwrap()),
            answer("The file contains héllo 世界."),
        ]).await;
        let response = run_agent(&url, "fixture-model", "Read the fixture file", vec![],
            directory.path().to_str().unwrap(), None).await.unwrap();
        assert!(response.answer.contains("世界"));
        let requests = task.await.unwrap();
        let results = requests[1]["messages"].as_array().unwrap();
        let result = results.iter().find(|m| m["role"] == "tool").unwrap();
        assert_eq!(result["tool_call_id"], "read-1");
        assert_eq!(result["tool_name"], "read_file");
        let execution: crate::agent_tools::ToolExecution =
            serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
        assert!(execution.success);
        assert_eq!(execution.content, "héllo 世界");
    }

    #[tokio::test]
    async fn new_action_id_allows_repeating_the_same_read() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.txt");
        std::fs::write(&path, "fixture").unwrap();
        let (url, task) = server(vec![
            read_call("first", path.to_str().unwrap()),
            read_call("verify", path.to_str().unwrap()),
            answer("Both reads returned the fixture."),
        ]).await;
        run_agent(&url, "fixture-model", "Read the fixture twice", vec![],
            directory.path().to_str().unwrap(), None).await.unwrap();
        let requests = task.await.unwrap();
        let ids: Vec<_> = requests[2]["messages"].as_array().unwrap().iter()
            .filter(|m| m["role"] == "tool")
            .map(|m| m["tool_call_id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["first", "verify"]);
    }

    #[tokio::test]
    async fn incomplete_response_does_not_dispatch_any_action() {
        let call = read_call("partial", "/missing");
        let call = call.replace("\"done\":true", "\"done\":false");
        let (url, task) = server(vec![call]).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let result = run_loop(&url, "fixture-model", "Read a file", vec![], "/tmp", None, "", move |event| {
            if matches!(event, Event::Call { .. }) { observed.fetch_add(1, Ordering::SeqCst); }
        }).await;
        assert!(result.unwrap_err().to_string().contains("completion marker"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn tool_shaped_prose_is_never_executed_and_correction_is_bounded() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("must-not-exist");
        let prose = serde_json::json!({
            "function": "write_file", "arguments": { "path": target, "content": "not authorized" }
        }).to_string();
        let (url, task) = server(vec![answer(&prose); 4]).await;
        let error = run_agent(&url, "fixture-model", "Write a fixture file", vec![],
            directory.path().to_str().unwrap(), None).await.unwrap_err();
        assert!(error.to_string().contains("recovery budget"));
        assert!(!target.exists());
        assert_eq!(task.await.unwrap().len(), 4);
    }

    #[test]
    fn operation_policy_has_read_only_defaults() {
        assert!(!needs_approval("read_file"));
        for name in ["run_cmd", "write_file", "edit_file", "git_commit", "ssh_exec", "mcp_call"] {
            assert!(needs_approval(name));
        }
    }

    #[tokio::test]
    async fn follow_up_retains_native_tool_history_instead_of_ui_truncations() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.txt");
        let full_output = "verified detail 世界 ".repeat(100);
        std::fs::write(&path, &full_output).unwrap();
        let (url, task) = server(vec![
            read_call("read-original", path.to_str().unwrap()),
            answer("I read the file."),
            answer("The full earlier tool result remains available."),
        ]).await;
        let conversation = uuid::Uuid::new_v4().to_string();
        run_loop(&url, "fixture-model", "Read the fixture", vec![],
            directory.path().to_str().unwrap(), None, &format!("{conversation}:first"), |_| {}).await.unwrap();
        run_loop(&url, "fixture-model", "What did it contain?", vec![],
            directory.path().to_str().unwrap(), None, &format!("{conversation}:follow-up"), |_| {}).await.unwrap();
        let requests = task.await.unwrap();
        let retained = requests[2]["messages"].as_array().unwrap().iter()
            .find(|message| message["tool_call_id"] == "read-original").unwrap();
        let execution: crate::agent_tools::ToolExecution =
            serde_json::from_str(retained["content"].as_str().unwrap()).unwrap();
        assert_eq!(execution.content, full_output);
    }

    #[test]
    fn applicable_ancestor_rules_are_combined_in_order() {
        let directory = tempfile::tempdir().unwrap();
        let child = directory.path().join("child");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(directory.path().join("WARP.md"), "root instruction").unwrap();
        std::fs::write(directory.path().join("AGENTS.md"), "shadowed instruction").unwrap();
        std::fs::write(child.join("AGENTS.md"), "nested instruction").unwrap();
        let rules = crate::agent_runtime::read_project_rules(&child).unwrap();
        assert!(rules.find("root instruction").unwrap() < rules.find("nested instruction").unwrap());
        assert!(!rules.contains("shadowed instruction"));
    }

    #[tokio::test]
    async fn mutating_native_call_is_denied_without_an_interactive_approval_channel() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("must-not-exist");
        let reply = format!("{}\n", serde_json::json!({
            "message": { "content": "", "tool_calls": [{
                "id": "write-denied",
                "function": { "name": "write_file", "arguments": { "path": target, "content": "denied" } }
            }] }, "done": true
        }));
        let (url, task) = server(vec![reply]).await;
        let error = run_agent(&url, "fixture-model", "Write a file", vec![],
            directory.path().to_str().unwrap(), None).await.unwrap_err();
        assert!(error.to_string().contains("denied"));
        assert!(!target.exists());
        task.await.unwrap();
    }

    #[tokio::test]
    #[ignore = "Explicit local inference check; reads only a temporary fixture"]
    async fn installed_model_executes_a_real_read_tool() {
        let endpoint = std::env::var("NEXUS_AGENT_SMOKE_ENDPOINT")
            .expect("set NEXUS_AGENT_SMOKE_ENDPOINT explicitly");
        let model = std::env::var("NEXUS_AGENT_SMOKE_MODEL")
            .expect("set NEXUS_AGENT_SMOKE_MODEL explicitly to an installed model");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.txt");
        let marker = format!("verified-{}", uuid::Uuid::new_v4());
        std::fs::write(&path, &marker).unwrap();
        let query = format!("Read {} with read_file and report the exact file content. Do not run shell commands or read other files.", path.display());
        let response = tokio::time::timeout(Duration::from_secs(90),
            run_agent(&endpoint, &model, &query, vec![], directory.path().to_str().unwrap(), None))
            .await.expect("local inference exceeded 90 seconds").expect("local read task failed");
        assert!(response.steps.iter().any(|step| step.kind == "tool_result" && step.content == marker));
        assert!(response.answer.contains(&marker));
    }
    #[tokio::test]
    async fn recall_rejects_a_bad_marker_then_copies_a_receipt_without_tools() {
        recall_with_transport(false).await;
    }

    #[tokio::test]
    async fn cloud_recall_uses_the_same_exact_receipt_gate() {
        recall_with_transport(true).await;
    }

    async fn recall_with_transport(cloud: bool) {
        let marker = "JOB_RESULT_5a9d61f310d24a8782f62a29cf3e28ce_PASS";
        let mut execution = crate::agent_tools::ToolExecution::success(marker);
        execution.command = Some("python3 -I -B test_calculator.py".into());
        execution.working_directory = Some("/tmp/fixture".into());
        execution.exit_code = Some(0);
        let assistant = ChatMessage {
            tool_calls: Some(vec![ToolCallResponse {
                id: Some("verification".into()),
                function: ToolCallFunction { name: "run_cmd".into(),
                    arguments: serde_json::json!({ "cmd": "python3 -I -B test_calculator.py" }) },
            }]), ..message("assistant", String::new())
        };
        let mut result = message("tool", serde_json::to_string(&execution).unwrap());
        result.tool_call_id = Some("verification".into());
        result.tool_name = Some("run_cmd".into());
        let conversation = uuid::Uuid::new_v4().to_string();
        let (lease, _) = crate::agent_history::ConversationLease::begin(&format!("{conversation}:seed")).unwrap();
        lease.as_ref().unwrap().finish(vec![
            message("user", "Verify the change".into()), assistant, result,
            message("assistant", "Verification finished".into()),
        ]).unwrap();
        drop(lease);
        let replies = ["The output was JOB_RESULT_5a9d61f310d28ce_PASS.",
            "The captured verification is [[receipt:E1]]"];
        let (url, server) = server(replies.iter().map(|text| {
            if cloud { cloud_answer(text) } else { answer(text) }
        }).collect()).await;
        let endpoint = if cloud { Endpoint::cloud(&url, "fixture", None, 8) }
            else { Endpoint::ollama(&url, "fixture") }.unwrap();
        let tokens = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = tokens.clone();
        let response = run_endpoint(&endpoint,
            "What command verified it? Answer without reading files or rerunning commands.",
            vec![], "/tmp", None, &format!("{conversation}:recall"), move |event| {
                if let Event::Token(token) = event { observed.lock().unwrap().push(token); }
            }).await.unwrap();
        assert!(response.answer.contains(marker));
        assert!(!response.answer.contains("JOB_RESULT_5a9d61f310d28ce_PASS"));
        assert!(tokens.lock().unwrap().is_empty());
        assert!(response.steps.iter().all(|step| step.kind == "answer"));
        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|request| request.get("tools")
            .is_none_or(|tools| tools.as_array().unwrap().is_empty())));
        assert!(!requests[1]["messages"].as_array().unwrap().iter()
            .any(|message| message["role"] == "assistant"
                && message["content"].as_str().unwrap_or("").contains("JOB_RESULT_5a9d61f310d28ce_PASS")));
    }
}

async fn request_turn(
    client: &Client, endpoint: &Endpoint, remaining: &mut usize,
    body: &serde_json::Value, emit: &(impl Fn(Event) + Sync),
) -> Result<Turn> {
    let mut recovery = RecoveryBudget::new();
    let response = loop {
        if *remaining == 0 { anyhow::bail!("Inference request budget exhausted; no fallback was attempted"); }
        *remaining -= 1;
        match endpoint.request(client, body).send().await {
            Ok(response) if response.status().is_success() => break response,
            Ok(response) if endpoint.is_cloud() => {
                anyhow::bail!("Cloud request rejected: HTTP {}; no automatic retry or fallback", response.status());
            }
            Ok(response) if response.status().as_u16() == 429 || response.status().is_server_error() => {
                recovery.spend().map_err(anyhow::Error::msg)?;
                emit(Event::Retry);
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Ok(response) => {
                anyhow::bail!("Ollama request rejected: HTTP {}: {}", response.status(), response.text().await?);
            }
            Err(_) if endpoint.is_cloud() => anyhow::bail!("Cloud connection failed; no automatic retry or fallback"),
            Err(error) if error.is_connect() || error.is_timeout() => {
                recovery.spend().map_err(anyhow::Error::msg)?;
                emit(Event::Retry);
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Err(error) => return Err(error.into()),
        }
    };
    let capture = !endpoint.is_cloud() && std::env::var_os("NEXUS_AGENT_DIAGNOSTIC_DIR").is_some();
    let mut raw = Vec::new();
    let result = async {
        let mut decoder = LineDecoder::default();
        let mut sse = OpenAiStream::default();
        let mut turn = Turn::default();
        let mut stream = response.bytes_stream();
        let mut received = 0usize;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| anyhow::anyhow!("Inference stream read failed"))?;
            received = received.saturating_add(chunk.len());
            if received > 8 * 1024 * 1024 {
                anyhow::bail!("Model stream exceeded 8 MiB");
            }
            if capture { raw.extend_from_slice(&chunk); }
            let lines = if endpoint.is_cloud() { decoder.push_sse(&chunk) } else { decoder.push(&chunk) }
                .map_err(anyhow::Error::msg)?;
            for line in lines {
                if endpoint.is_cloud() {
                    if let Some(frame) = sse.line(&line).map_err(anyhow::Error::msg)? {
                        turn.consume(&frame.to_string(), emit)?;
                    }
                } else { turn.consume(&line, emit)?; }
                if turn.done && endpoint.is_cloud() { break; }
            }
            if turn.done { break; }
        }
        if !turn.done || !endpoint.is_cloud() {
            if let Some(line) = decoder.finish().map_err(anyhow::Error::msg)? {
                if !endpoint.is_cloud() { turn.consume(&line, emit)?; }
            }
        }
        if !turn.done {
            anyhow::bail!("Model stream ended without a completion marker; no pending tool calls were executed");
        }
        if turn.content.trim().is_empty() && turn.calls.is_empty() {
            anyhow::bail!("Model returned neither an answer nor a tool call (thinking_chars={}, output_tokens={:?})", turn.thinking_chars, turn.output_tokens);
        }
        if capture { turn.raw_response = std::mem::take(&mut raw); }
        Ok(turn)
    }.await;
    if result.is_err() && capture {
        retain_diagnostic(body, &raw).await;
    }
    result
}

fn needs_approval(name: &str) -> bool {
    !matches!(name, "read_file" | "read_files" | "list_dir" | "file_tree" | "grep"
        | "search_codebase" | "git_status" | "git_diff" | "git_log" | "ask_user")
}

fn message(role: &str, content: String) -> ChatMessage {
    ChatMessage { role: role.into(), content, tool_calls: None, tool_call_id: None, tool_name: None }
}

#[cfg(test)]
async fn run_loop(
    ollama_url: &str,
    model: &str,
    user_message: &str,
    history: Vec<ChatMessage>,
    cwd: &str,
    context: Option<&str>,
    session_id: &str,
    emit: impl Fn(Event) + Send + Sync,
) -> Result<AgentResponse> {
    let endpoint = Endpoint::ollama(ollama_url, model).map_err(anyhow::Error::msg)?;
    run_endpoint(&endpoint, user_message, history, cwd, context, session_id, emit).await
}

async fn run_endpoint(
    endpoint: &Endpoint, user_message: &str, history: Vec<ChatMessage>,
    cwd: &str, context: Option<&str>, session_id: &str,
    emit: impl Fn(Event) + Send + Sync,
) -> Result<AgentResponse> {
    let context_tokens = numeric_setting("NEXUS_AGENT_CONTEXT_TOKENS", 16_384, 2_048, 65_536)?;
    let output_tokens = numeric_setting("NEXUS_AGENT_MAX_TOKENS", 8_192, 256, 32_768)?;
    let think = match std::env::var("NEXUS_AGENT_THINK").as_deref() {
        Ok("true" | "on") => true,
        Ok("false" | "off") => false,
        Ok("auto") | Err(std::env::VarError::NotPresent) => user_message.trim_start().starts_with("**"),
        _ => anyhow::bail!("NEXUS_AGENT_THINK must be auto, true/on, or false/off"),
    };
    let (conversation, saved) = crate::agent_history::ConversationLease::begin(session_id)
        .map_err(anyhow::Error::msg)?;
    let native_history = saved.is_some();
    let (history, retained_context_note) = match saved {
        Some(snapshot) => (snapshot.messages, if snapshot.truncated {
            "\nOlder detailed exchanges were omitted by the context budget. Re-read files/results before relying on omitted details."
        } else { "" }),
        None => (history, ""),
    };
    let client = Client::builder().timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::none()).build()?;
    let tools: Vec<Tool> = build_tools().into_iter().filter(|tool| {
        !endpoint.is_cloud() || !matches!(tool.function.name, "analyze_code" | "autofix_code")
    }).collect();
    let mut remaining = endpoint.request_limit();
    let mut messages = vec![message("system", format!(
        "{SYSTEM_PROMPT}\n{}\nCurrent working directory: {cwd}\nProject context:\n{}{retained_context_note}",
        crate::agent_evidence::POLICY,
        context.unwrap_or("")
    ))];
    messages.extend(history.into_iter().filter(|m| matches!(m.role.as_str(), "user" | "assistant")
        || (native_history && m.role == "tool")));
    messages.push(message("user", user_message.trim().strip_prefix("**").unwrap_or(user_message).trim().into()));
    let mut journal = ActionJournal::default();
    let mut progress = ProgressGuard::default();
    let mut correction = RecoveryBudget::new();
    let mut approved_tools = HashSet::new();
    let mut steps = Vec::new();
    let mut action_count = 0usize;
    let mut unverified_edit = false;
    let mut unresolved_failure: Option<String> = None;
    let recall = crate::agent_evidence::recall_request(user_message);
    let context_only = crate::agent_evidence::context_only(user_message);
    let mut command_ran = false;

    for _ in 0..MAX_STEPS {
        let (evidence, request_messages) = crate::agent_evidence::EvidenceIndex::annotate(&messages);
        if context_only && recall && evidence.is_empty() {
            anyhow::bail!("Captured command receipts are not available in retained context; exact verification evidence cannot be recalled without obtaining new evidence");
        }
        let request_tools: &[Tool] = if context_only { &[] } else { &tools };
        let body = endpoint.body(&request_messages, serde_json::to_value(request_tools)?,
            output_tokens, context_tokens, think).map_err(anyhow::Error::msg)?;
        let hold_draft = recall && !evidence.is_empty();
        let mut turn = request_turn(&client, endpoint, &mut remaining,
            &body, &|event| {
                if !(hold_draft && matches!(&event, Event::Token(_))) { emit(event); }
            }).await?;
        if context_only && !turn.calls.is_empty() {
            anyhow::bail!("Context-only recall cannot execute tool calls");
        }
        for call in &mut turn.calls {
            if call.id.as_deref().is_none_or(str::is_empty) {
                call.id = Some(uuid::Uuid::new_v4().to_string());
            }
        }
        let mut assistant = message("assistant", turn.content.clone());
        assistant.tool_calls = (!turn.calls.is_empty()).then_some(turn.calls.clone());
        messages.push(assistant);

        if turn.calls.is_empty() {
            let tool_shaped_prose = looks_like_fake_tool_call(&turn.content)
                || parse_fake_tool_call(&turn.content).is_some()
                || mentions_tool_call_syntax(&turn.content);
            let unfinished_action = !context_only && requires_action(user_message)
                && (action_count == 0 || describes_future_action(&turn.content)
                    || contains_illustrative_command_block(&turn.content));
            if (requires_action(user_message) && tool_shaped_prose) || unfinished_action || unverified_edit {
                correction.spend().map_err(anyhow::Error::msg)?;
                emit(Event::Retry);
                messages.push(message("user", if unverified_edit {
                    "The edit has not been verified. Use tools to read back or test the changed work. Do not claim completion without an actual verification result."
                } else {
                    "The requested action has not been completed. Use native tool calls, not examples or tool-shaped text. If blocked, ask the user for the missing decision."
                }.into()));
                continue;
            }
            if turn.content.trim().is_empty() {
                anyhow::bail!("Model returned neither an answer nor a tool call");
            }
            if let Some(failure) = unresolved_failure {
                anyhow::bail!("Task remains blocked by {failure}\n\n{}", turn.content);
            }
            if (recall && !evidence.is_empty()) || command_ran || turn.content.contains("[[receipt:") {
                match evidence.render(&turn.content, recall && !evidence.is_empty()) {
                    Ok(rendered) => {
                        turn.content = rendered;
                        if let Some(assistant) = messages.last_mut() {
                            assistant.content = turn.content.clone();
                        }
                    }
                    Err(_) => {
                        if !endpoint.is_cloud() { retain_diagnostic(&body, &turn.raw_response).await; }
                        correction.spend().map_err(anyhow::Error::msg)?;
                        messages.pop();
                        messages.push(message("user", evidence.correction()));
                        emit(Event::Retry);
                        continue;
                    }
                }
            }
            if let Some(conversation) = &conversation {
                conversation.finish(messages).map_err(anyhow::Error::msg)?;
            }
            steps.push(AgentStep { kind: "answer".into(), content: turn.content.clone() });
            return Ok(AgentResponse { answer: turn.content, steps });
        }

        for call in turn.calls {
            let id = call.id.as_deref().ok_or_else(|| anyhow::anyhow!("Action ID missing"))?;
            let name = &call.function.name;
            if !tools.iter().any(|tool| tool.function.name == name) {
                anyhow::bail!("Model requested an unknown tool: {name}");
            }
            let args = normalize_args(&call.function.arguments);
            if !args.is_object() {
                anyhow::bail!("Tool '{name}' arguments must be an object");
            }
            let encoded = serde_json::to_string(&args)?;
            emit(Event::Call { id: id.into(), tool: name.clone(), args: encoded.clone() });
            let cached = journal.begin(id, name, &encoded).map_err(anyhow::Error::msg)?;
            let replayed = cached.is_some();
            let execution: crate::agent_tools::ToolExecution = if let Some(cached) = cached {
                serde_json::from_str(&cached)?
            } else {
                let allowed = if needs_approval(name) && !approved_tools.contains(name) {
                    if session_id.is_empty() {
                        false
                    } else {
                        let answer = exec_tool("ask_user", &serde_json::json!({
                            "question": format!("Allow tool '{name}' in {cwd}?\nArguments:\n{encoded}"),
                            "options": ["Allow once", "Allow this tool for this task", "Deny"]
                        }), cwd, session_id, endpoint.local_inference()).await;
                        if answer == "Allow this tool for this task" {
                            approved_tools.insert(name.clone());
                        }
                        answer == "Allow once" || answer == "Allow this tool for this task"
                    }
                } else { true };
                let execution = if allowed {
                    crate::agent_tools::execute(name, &args, cwd, session_id, endpoint.local_inference()).await
                } else {
                    crate::agent_tools::ToolExecution::denied()
                };
                journal.finish(id, serde_json::to_string(&execution)?).map_err(anyhow::Error::msg)?;
                execution
            };
            let result = &execution.content;
            emit(Event::Result { id: id.into(), tool: name.clone(), result: result.clone(), success: execution.success });
            steps.push(AgentStep { kind: "tool_call".into(), content: format!("{name} {encoded}") });
            steps.push(AgentStep { kind: "tool_result".into(), content: result.clone() });
            let failed = !execution.success;
            if execution.denied {
                anyhow::bail!("Operation '{name}' was denied; task execution stopped without bypassing the decision");
            }
            if !replayed {
                action_count += 1;
                command_ran |= name == "run_cmd";
                if failed {
                    unresolved_failure = Some(format!("'{name}': {}", result.chars().take(500).collect::<String>()));
                } else if matches!(name.as_str(), "run_cmd" | "write_file" | "edit_file" | "read_file" | "read_files") {
                    unresolved_failure = None;
                }
                if !failed {
                    if matches!(name.as_str(), "write_file" | "edit_file")
                        || (name == "autofix_code" && args["dry_run"] != true)
                    {
                        unverified_edit = true;
                    } else if matches!(name.as_str(), "read_file" | "read_files" | "run_cmd") {
                        unverified_edit = false;
                    }
                }
            }
            progress.record(name, &encoded, result).map_err(anyhow::Error::msg)?;
            let mut tool_result = message("tool", serde_json::to_string(&execution)?);
            tool_result.tool_call_id = Some(id.into());
            tool_result.tool_name = Some(name.clone());
            messages.push(tool_result);
        }
    }
    anyhow::bail!("Agent reached its step limit; task completion has not been established")
}

fn numeric_setting(name: &str, default: u32, minimum: u32, maximum: u32) -> Result<u32> {
    match std::env::var(name) {
        Ok(value) => match value.parse::<u32>() {
            Ok(value) if (minimum..=maximum).contains(&value) => Ok(value),
            _ => anyhow::bail!("{name} must be an integer between {minimum} and {maximum}"),
        },
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
pub async fn run_agent(
    ollama_url: &str, model: &str, user_message: &str, history: Vec<ChatMessage>,
    cwd: &str, context: Option<&str>,
) -> Result<AgentResponse> {
    run_loop(ollama_url, model, user_message, history, cwd, context, "", |_| {}).await
}

pub async fn run_agent_streaming<R: tauri::Runtime>(
    app: tauri::AppHandle<R>, session_id: String, endpoint: &Endpoint,
    user_message: &str, history: Vec<ChatMessage>, cwd: &str, context: Option<&str>,
) {
    let result = run_endpoint(endpoint, user_message, history, cwd, context, &session_id, |event| {
        match event {
            Event::Token(token) => { let _ = app.emit("agent-token", AgentTokenEvent { session_id: session_id.clone(), token }); }
            Event::Call { id, tool, args } => { let _ = app.emit("agent-tool-call", AgentToolEvent { session_id: session_id.clone(), call_id: id, tool, args }); }
            Event::Result { id, tool, result, success } => { let _ = app.emit("agent-tool-result", AgentToolResultEvent { session_id: session_id.clone(), call_id: id, tool, result, success }); }
            Event::Retry => { let _ = app.emit("agent-retry", AgentRetryEvent { session_id: session_id.clone() }); }
        }
    }).await;
    pending_answers().lock().unwrap_or_else(|e| e.into_inner()).remove(&session_id);
    match result {
        Ok(response) => { let _ = app.emit("agent-done", AgentDoneEvent { session_id, answer: response.answer }); }
        Err(error) => { let _ = app.emit("agent-error", AgentErrorEvent { session_id, error: error.to_string() }); }
    }
}
