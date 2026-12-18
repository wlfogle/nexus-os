//! Local adaptations of Warp's public action/result and bounded recovery patterns.
//! Reference: warpdotdev/warp f8223cef2d167a5858bf233df8a1fb6f74537fa5,
//! app/src/ai/blocklist/{action_model.rs,controller/response_stream.rs}.
//! The server-side Warp agent harness is not part of that public source.
// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::HashMap;

const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;

pub fn text_prefix(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) { end -= 1; }
    &text[..end]
}

#[derive(Default)]
pub struct LineDecoder {
    pending: Vec<u8>,
}

/// Matches Warp's ancestor-rule precedence: WARP.md before AGENTS.md per directory.
pub fn read_project_rules(cwd: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let cwd = cwd.canonicalize().map_err(|error| format!("Cannot resolve project directory: {error}"))?;
    if !cwd.is_dir() {
        return Err("Project working directory is not a directory".into());
    }
    let mut directories: Vec<_> = cwd.ancestors().collect();
    if directories.len() > 64 {
        return Err("Project rule search exceeds 64 ancestor directories".into());
    }
    directories.reverse();
    let mut result = String::new();
    for directory in directories {
        for name in ["WARP.md", "warp.md", "AGENTS.md", "agents.md"] {
            let path = directory.join(name);
            match path.symlink_metadata() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("Cannot inspect {}: {error}", path.display())),
                Ok(_) => {}
            }
            let mut content = String::new();
            std::fs::File::open(&path).map_err(|error| format!("Cannot open {}: {error}", path.display()))?
                .take(64 * 1024 + 1).read_to_string(&mut content)
                .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
            if content.len() > 64 * 1024 {
                return Err(format!("Rule file {} exceeds 64 KiB; read it explicitly", path.display()));
            }
            if result.len() + content.len() > 256 * 1024 {
                return Err("Applicable project rules exceed the 256 KiB context budget".into());
            }
            result.push_str(&format!("=== {} (project rules) ===\n{}\n\n", path.display(), content));
            break;
        }
    }
    Ok(result)
}

impl LineDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, String> {
        self.push_lines(bytes, false)
    }

    pub fn push_sse(&mut self, bytes: &[u8]) -> Result<Vec<String>, String> {
        self.push_lines(bytes, true)
    }

    fn push_lines(&mut self, bytes: &[u8], preserve_empty: bool) -> Result<Vec<String>, String> {
        let mut lines = Vec::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.pending.len().saturating_add(part.len()) > MAX_FRAME_BYTES {
                return Err("Model response frame exceeds 2 MiB".into());
            }
            self.pending.extend_from_slice(part);
            if self.pending.last() == Some(&b'\n') {
                let line = String::from_utf8(std::mem::take(&mut self.pending))
                    .map_err(|_| "Model response contains invalid UTF-8")?;
                if preserve_empty || !line.trim().is_empty() {
                    lines.push(line);
                }
            }
        }
        Ok(lines)
    }

    pub fn finish(&mut self) -> Result<Option<String>, String> {
        if self.pending.is_empty() {
            return Ok(None);
        }
        let line = String::from_utf8(std::mem::take(&mut self.pending))
            .map_err(|_| "Model response ends with invalid UTF-8")?;
        Ok((!line.trim().is_empty()).then_some(line))
    }
}

/// Shared retry budget for one recovery sequence, not a new allowance per branch.
pub struct RecoveryBudget {
    remaining: usize,
}

impl RecoveryBudget {
    pub fn new() -> Self {
        Self { remaining: 3 }
    }

    pub fn spend(&mut self) -> Result<(), String> {
        if self.remaining == 0 {
            return Err("Agent recovery budget exhausted; no further automatic retries".into());
        }
        self.remaining -= 1;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionStatus {
    Running,
    Finished(String),
}

struct Action {
    name: String,
    arguments: String,
    status: ActionStatus,
}

#[derive(Default)]
pub struct ActionJournal {
    actions: HashMap<String, Action>,
}

impl ActionJournal {
    /// Returns a prior result only for a replay of the same action ID and payload.
    /// Identical arguments with a NEW ID are legitimate (e.g. re-running a build).
    pub fn begin(&mut self, id: &str, name: &str, arguments: &str) -> Result<Option<String>, String> {
        if let Some(action) = self.actions.get(id) {
            if action.name != name || action.arguments != arguments {
                return Err("An existing action ID was reused with a different payload".into());
            }
            return match &action.status {
                ActionStatus::Finished(result) => Ok(Some(result.clone())),
                ActionStatus::Running => Err("Action is already running".into()),
            };
        }
        self.actions.insert(id.into(), Action {
            name: name.into(),
            arguments: arguments.into(),
            status: ActionStatus::Running,
        });
        Ok(None)
    }

    pub fn finish(&mut self, id: &str, result: String) -> Result<(), String> {
        let action = self.actions.get_mut(id).ok_or("Cannot finish an unknown action")?;
        if action.status != ActionStatus::Running {
            return Err("Cannot overwrite a finished action result".into());
        }
        action.status = ActionStatus::Finished(result);
        Ok(())
    }
}

#[derive(Default)]
pub struct ProgressGuard {
    last: Option<(String, String, String)>,
    repeats: usize,
}

impl ProgressGuard {
    pub fn record(&mut self, name: &str, arguments: &str, result: &str) -> Result<(), String> {
        let current = (name.into(), arguments.into(), result.into());
        if self.last.as_ref() == Some(&current) {
            self.repeats += 1;
        } else {
            self.repeats = 0;
        }
        self.last = Some(current);
        if self.repeats >= 2 {
            return Err("Agent repeated the same action/result three times without progress".into());
        }
        Ok(())
    }
}

pub fn requires_action(message: &str) -> bool {
    let words = message.trim_start_matches('*').trim().to_lowercase();
    let words = words.strip_prefix("please ").unwrap_or(&words);
    let words = words.strip_prefix("can you ").or_else(|| words.strip_prefix("could you "))
        .unwrap_or(words);
    matches!(words.split_whitespace().next().unwrap_or(""),
        "fix" | "implement" | "refactor" | "create" | "write" | "edit" | "read"
        | "inspect" | "check" | "test" | "run" | "scan" | "install" | "repair"
        | "build" | "list" | "find" | "open" | "search" | "remove" | "delete")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_possible_split_preserves_utf8_and_json_frames() {
        let input = "{\"content\":\"héllo 世界\"}\n{\"done\":true}\n".as_bytes();
        for split in 0..=input.len() {
            let mut decoder = LineDecoder::default();
            let mut frames = decoder.push(&input[..split]).unwrap();
            frames.extend(decoder.push(&input[split..]).unwrap());
            assert_eq!(frames.concat().as_bytes(), input);
            assert!(decoder.finish().unwrap().is_none());
        }
    }

    #[test]
    fn byte_at_a_time_and_unterminated_last_frame_are_preserved() {
        let input = "{\"content\":\"🐱\"}\n{\"done\":true}";
        let mut decoder = LineDecoder::default();
        let mut frames = Vec::new();
        for byte in input.as_bytes() {
            frames.extend(decoder.push(&[*byte]).unwrap());
        }
        frames.extend(decoder.finish().unwrap());
        assert_eq!(frames.concat(), input);
    }

    #[test]
    fn malformed_utf8_and_oversized_frames_are_errors() {
        assert!(LineDecoder::default().push(&[0xff, b'\n']).is_err());
        assert!(LineDecoder::default().push(&vec![b'x'; MAX_FRAME_BYTES + 1]).is_err());
    }

    #[test]
    fn replay_is_not_executed_twice_but_verification_can_repeat() {
        let mut journal = ActionJournal::default();
        assert_eq!(journal.begin("first", "run_cmd", "cargo check").unwrap(), None);
        journal.finish("first", "failed".into()).unwrap();
        assert_eq!(journal.begin("first", "run_cmd", "cargo check").unwrap(), Some("failed".into()));
        assert_eq!(journal.begin("after-edit", "run_cmd", "cargo check").unwrap(), None);
        assert!(journal.begin("first", "run_cmd", "different command").is_err());
    }

    #[test]
    fn results_cannot_be_finished_early_or_overwritten() {
        let mut journal = ActionJournal::default();
        assert!(journal.finish("missing", "result".into()).is_err());
        journal.begin("id", "read_file", "file").unwrap();
        assert!(journal.begin("id", "read_file", "file").is_err());
        journal.finish("id", "result".into()).unwrap();
        assert!(journal.finish("id", "replacement".into()).is_err());
    }

    #[test]
    fn edit_between_builds_counts_as_progress() {
        let mut guard = ProgressGuard::default();
        guard.record("run_cmd", "cargo check", "failed").unwrap();
        guard.record("edit_file", "fix", "written").unwrap();
        guard.record("run_cmd", "cargo check", "failed").unwrap();
        guard.record("edit_file", "another fix", "written").unwrap();
        guard.record("run_cmd", "cargo check", "passed").unwrap();
    }

    #[test]
    fn unchanged_repetition_stops_with_an_error() {
        let mut guard = ProgressGuard::default();
        guard.record("read_file", "same", "same result").unwrap();
        guard.record("read_file", "same", "same result").unwrap();
        assert!(guard.record("read_file", "same", "same result").is_err());
    }

    #[test]
    fn recovery_is_bounded_across_branches() {
        let mut budget = RecoveryBudget::new();
        for _ in 0..3 { budget.spend().unwrap(); }
        assert!(budget.spend().is_err());
    }

    #[test]
    fn questions_do_not_get_forced_into_tool_execution() {
        assert!(!requires_action("What is a Rust lifetime?"));
        assert!(!requires_action("Explain this code example"));
        assert!(requires_action("Please fix the parser"));
        assert!(requires_action("Can you inspect the project?"));
    }
}
