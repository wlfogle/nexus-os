//! Separates tool outcome metadata from untrusted file/command text.
// SPDX-License-Identifier: AGPL-3.0-only
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Clone, Serialize, Deserialize)]
pub struct ToolExecution {
    pub success: bool,
    pub denied: bool,
    pub content: String,
    pub exit_code: Option<i32>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn error_text_in_a_real_file_is_data_not_a_failed_read() {
        let directory = tempfile::tempdir().unwrap();
        tokio::fs::write(directory.path().join("log.txt"), "ERROR: application log 世界").await.unwrap();
        let result = execute("read_file", &serde_json::json!({ "path": "log.txt" }),
            directory.path().to_str().unwrap(), "", None).await;
        assert!(result.success);
        assert_eq!(result.content, "ERROR: application log 世界");
    }

    #[tokio::test]
    async fn absent_files_and_nonzero_command_status_are_real_failures() {
        let directory = tempfile::tempdir().unwrap();
        let result = execute("read_file", &serde_json::json!({ "path": "missing" }),
            directory.path().to_str().unwrap(), "", None).await;
        assert!(!result.success);
        #[cfg(unix)]
        {
            let result = execute("run_cmd", &serde_json::json!({ "cmd": "printf 'ordinary output'; exit 7" }),
                directory.path().to_str().unwrap(), "", None).await;
            assert!(!result.success);
            assert_eq!(result.exit_code, Some(7));
            assert!(result.content.contains("ordinary output"));
        }
    }

    #[tokio::test]
    async fn large_unicode_views_are_bounded_without_panicking() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("unicode.txt");
        tokio::fs::write(&path, "世界🐱".repeat(10_000)).await.unwrap();
        let result = execute("read_file", &serde_json::json!({ "path": path }),
            directory.path().to_str().unwrap(), "", None).await;
        assert!(result.success);
        assert!(result.truncated);
        assert!(result.content.len() <= 32_000);
    }
}

impl ToolExecution {
    pub fn success(content: impl Into<String>) -> Self {
        Self { success: true, denied: false, content: content.into(), exit_code: None, truncated: false,
            command: None, working_directory: None }
    }
    pub fn error(content: impl Into<String>) -> Self {
        Self { success: false, ..Self::success(content) }
    }
    pub fn denied() -> Self {
        Self { denied: true, ..Self::error("The operation was not authorized. Do not bypass the user's decision.") }
    }
}

async fn command_result(command: Command, timeout: u64) -> ToolExecution {
    let working_directory = command.as_std().get_current_dir().map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .and_then(|path| {
            if path.is_absolute() { Some(path) }
            else { std::env::current_dir().ok().map(|base| base.join(path)) }
        }).map(|path| path.to_string_lossy().into_owned());
    match crate::agent_process::capture(command, Duration::from_secs(timeout)).await {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            ToolExecution {
                success: output.status.success(), denied: false,
                content: if stderr.is_empty() { stdout.into_owned() }
                    else { format!("{stdout}\nSTDERR:\n{stderr}") },
                exit_code: output.status.code(), truncated: false,
                command: None, working_directory,
            }
        }
        Err(error) => ToolExecution::error(error),
    }
}

async fn read_file(path: &str, args: &Value) -> ToolExecution {
    let result = async {
        let metadata = tokio::fs::metadata(path).await?;
        if !metadata.is_file() {
            return Err(std::io::Error::other("read_file supports regular files only"));
        }
        let file = tokio::fs::File::open(path).await?;
        let mut bytes = Vec::new();
        file.take(1024 * 1024 + 1).read_to_end(&mut bytes).await?;
        let limited = bytes.len() > 1024 * 1024;
        if limited { bytes.truncate(1024 * 1024); }
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) if limited && error.utf8_error().error_len().is_none() => {
                let end = error.utf8_error().valid_up_to();
                String::from_utf8(error.into_bytes()[..end].to_vec())
                    .map_err(std::io::Error::other)?
            }
            Err(_) => return Err(std::io::Error::other("File is not UTF-8 text; use an image or binary-aware tool")),
        };
        let text = if args.get("start_line").is_some() || args.get("end_line").is_some() {
            let start = args["start_line"].as_u64().unwrap_or(1);
            let end = args["end_line"].as_u64().unwrap_or(u64::MAX);
            if start == 0 || end < start {
                return Err(std::io::Error::other("Invalid line range"));
            }
            text.lines().enumerate().filter(|(i, _)| (*i as u64 + 1) >= start && (*i as u64 + 1) <= end)
                .map(|(_, line)| line).collect::<Vec<_>>().join("\n")
        } else { text };
        let truncated = limited || text.len() > 32_000;
        let content = crate::agent_runtime::text_prefix(&text, 32_000).to_string();
        Ok((content, truncated))
    }.await;
    match result {
        Ok((content, truncated)) => ToolExecution { truncated, ..ToolExecution::success(content) },
        Err(error) => ToolExecution::error(format!("Cannot read {path}: {error}")),
    }
}

pub async fn execute(
    name: &str, args: &Value, cwd: &str, session: &str, inference: Option<(&str, &str)>,
) -> ToolExecution {
    let mut args = args.clone();
    if let Some(path) = args["path"].as_str() {
        let resolved = if Path::new(path).is_absolute() { path.to_string() }
            else { Path::new(cwd).join(path).to_string_lossy().into_owned() };
        if let Some(object) = args.as_object_mut() { object.insert("path".into(), Value::String(resolved)); }
    }
    let args = &args;
    let path = args["path"].as_str().unwrap_or(cwd);
    match name {
        "read_file" => read_file(path, args).await,
        "read_files" => {
            let Some(paths) = args["paths"].as_array().filter(|paths| !paths.is_empty() && paths.len() <= 16) else {
                return ToolExecution::error("read_files requires between 1 and 16 paths");
            };
            let mut result = ToolExecution::success("");
            for path in paths {
                let Some(path) = path.as_str() else { return ToolExecution::error("File paths must be strings") };
                let resolved = if Path::new(path).is_absolute() { path.to_string() }
                    else { Path::new(cwd).join(path).to_string_lossy().into_owned() };
                let file = read_file(&resolved, &Value::Null).await;
                if result.content.len() + file.content.len() > 64 * 1024 {
                    result.truncated = true;
                    break;
                }
                result.success &= file.success;
                result.truncated |= file.truncated;
                result.content.push_str(&format!("=== {path} ===\n{}\n", file.content));
            }
            result
        }
        "list_dir" => {
            let result = async {
                let mut directory = tokio::fs::read_dir(path).await?;
                let mut entries = Vec::new();
                while let Some(entry) = directory.next_entry().await? {
                    let suffix = if entry.file_type().await?.is_dir() { "/" } else { "" };
                    entries.push(format!("{}{suffix}", entry.file_name().to_string_lossy()));
                    if entries.len() >= 2000 { break; }
                }
                entries.sort();
                Ok::<_, std::io::Error>(entries.join("\n"))
            }.await;
            match result {
                Ok(content) => ToolExecution::success(content),
                Err(error) => ToolExecution::error(format!("Cannot list {path}: {error}")),
            }
        }
        "grep" | "search_codebase" => {
            let pattern = args[if name == "grep" { "pattern" } else { "query" }].as_str().unwrap_or("");
            if pattern.is_empty() { return ToolExecution::error("A non-empty search pattern is required") }
            let mut command = Command::new("grep");
            command.current_dir(cwd).arg("--binary-files=without-match")
                .args(["--exclude-dir=.git", "--exclude-dir=target", "--exclude-dir=node_modules"]);
            if name == "search_codebase" {
                command.args(["-ril", "--include=*.rs", "--include=*.ts", "--include=*.tsx",
                    "--include=*.js", "--include=*.jsx", "--include=*.py", "--include=*.toml",
                    "--include=*.json", "--include=*.md"]);
            } else {
                command.arg(if args["recursive"].as_bool().unwrap_or(true) { "-rn" } else { "-n" });
            }
            command.arg("--").arg(pattern).arg(path);
            let mut result = command_result(command, 15).await;
            if result.exit_code == Some(1) {
                result.success = true;
                result.content = "No matches".into();
            }
            result
        }
        "git_status" | "git_diff" | "git_log" => {
            let mut command = Command::new("git");
            command.args(["-C", path, "--no-pager", "--no-optional-locks", "-c", "core.fsmonitor=false"]);
            match name {
                "git_status" => { command.args(["status", "--short", "--branch"]); }
                "git_diff" => { command.args(["diff", "--no-ext-diff", "--no-textconv"]); }
                _ => {
                    command.args(["log", "--oneline", "-n"])
                        .arg(args["count"].as_u64().unwrap_or(10).min(100).to_string());
                }
            }
            command_result(command, 15).await
        }
        "run_cmd" => {
            let Some(cmd) = args["cmd"].as_str().filter(|cmd| !cmd.trim().is_empty()) else {
                return ToolExecution::error("A non-empty command is required");
            };
            let mut command = Command::new("sh");
            command.arg("-c").arg(cmd).current_dir(args["cwd"].as_str().unwrap_or(cwd));
            let mut result = command_result(command, 30).await;
            result.command = Some(cmd.to_string());
            result
        }
        "file_tree" => {
            if !Path::new(path).is_dir() { return ToolExecution::error("Tree root is not a directory") }
            let depth = args["depth"].as_u64().unwrap_or(3).min(16) as usize;
            let path = path.to_string();
            match tokio::task::spawn_blocking(move || {
                let mut text = String::new();
                let mut truncated = false;
                for entry in walkdir::WalkDir::new(&path).max_depth(depth).into_iter()
                    .filter_entry(|entry| ![".git", "node_modules", "target", "__pycache__"]
                        .contains(&entry.file_name().to_string_lossy().as_ref()))
                {
                    let entry = entry.map_err(|error| error.to_string())?;
                    text.push_str(&format!("{}\n", entry.path().display()));
                    if text.len() >= 32_000 { truncated = true; break; }
                }
                Ok::<_, String>(ToolExecution { truncated, ..ToolExecution::success(text) })
            }).await {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => ToolExecution::error(error),
                Err(error) => ToolExecution::error(error.to_string()),
            }
        }
        _ => {
            let content = crate::agent::exec_tool(name, args, cwd, session, inference).await;
            let failed = content.starts_with("ERROR:") || content.starts_with("ERROR ")
                || content.starts_with("EXIT ") || content.starts_with("HTTP 4") || content.starts_with("HTTP 5");
            ToolExecution { success: !failed, ..ToolExecution::success(content) }
        }
    }
}
