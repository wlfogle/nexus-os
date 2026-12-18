//! Conversation-owned history, following Warp's separation of tasks and exchanges.
//! Reference: warpdotdev/warp f8223cef2d167a5858bf233df8a1fb6f74537fa5,
//! app/src/ai/agent/{conversation,task_store}.rs.
// SPDX-License-Identifier: AGPL-3.0-only
use crate::agent::ChatMessage;
use std::{collections::HashMap, sync::{Mutex, OnceLock}, time::Instant};

const MAX_CONVERSATIONS: usize = 32;
const MAX_HISTORY_BYTES: usize = 128 * 1024;

struct Conversation {
    messages: Vec<ChatMessage>,
    truncated: bool,
    busy: bool,
    touched: Instant,
}

static CONVERSATIONS: OnceLock<Mutex<HashMap<String, Conversation>>> = OnceLock::new();

fn conversations() -> &'static Mutex<HashMap<String, Conversation>> {
    CONVERSATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct ConversationLease {
    key: String,
}

pub struct Snapshot {
    pub messages: Vec<ChatMessage>,
    pub truncated: bool,
}

impl ConversationLease {
    pub fn begin(session: &str) -> Result<(Option<Self>, Option<Snapshot>), String> {
        let Some((key, _)) = session.split_once(':') else {
            return Ok((None, None));
        };
        if key.is_empty() || key.len() > 128 {
            return Err("Invalid conversation identity".into());
        }
        let mut store = conversations().lock().map_err(|_| "Conversation history lock failed")?;
        if !store.contains_key(key) && store.len() >= MAX_CONVERSATIONS {
            let oldest = store.iter().filter(|(_, value)| !value.busy)
                .min_by_key(|(_, value)| value.touched).map(|(key, _)| key.clone())
                .ok_or("All conversation slots are active")?;
            store.remove(&oldest);
        }
        let entry = store.entry(key.into()).or_insert_with(|| Conversation {
            messages: Vec::new(), truncated: false, busy: false, touched: Instant::now(),
        });
        if entry.busy {
            return Err("This conversation already has an active task".into());
        }
        entry.busy = true;
        entry.touched = Instant::now();
        let snapshot = (!entry.messages.is_empty() || entry.truncated).then(|| Snapshot {
            messages: entry.messages.clone(), truncated: entry.truncated,
        });
        Ok((Some(Self { key: key.into() }), snapshot))
    }

    pub fn finish(&self, messages: Vec<ChatMessage>) -> Result<(), String> {
        let mut messages: Vec<_> = messages.into_iter().filter(|m| m.role != "system").collect();
        let mut truncated = false;
        while serde_json::to_vec(&messages).map_err(|e| e.to_string())?.len() > MAX_HISTORY_BYTES {
            // Remove whole exchanges, never half an assistant/tool-result pair.
            let next = messages.iter().enumerate().skip(2)
                .find(|(_, m)| m.role == "assistant" || m.role == "user").map(|(i, _)| i);
            match next {
                Some(end) => { messages.drain(1..end); }
                None => { messages.clear(); truncated = true; break; }
            }
            truncated = true;
        }
        let mut store = conversations().lock().map_err(|_| "Conversation history lock failed")?;
        let entry = store.get_mut(&self.key).ok_or("Conversation history disappeared")?;
        entry.messages = messages;
        entry.truncated |= truncated;
        entry.touched = Instant::now();
        Ok(())
    }
}

impl Drop for ConversationLease {
    fn drop(&mut self) {
        if let Ok(mut store) = conversations().lock() {
            if let Some(entry) = store.get_mut(&self.key) {
                entry.busy = false;
                entry.touched = Instant::now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> String {
        format!("{}:task", uuid::Uuid::new_v4())
    }

    #[test]
    fn active_task_excludes_another_task_until_released() {
        let id = identity();
        let (lease, _) = ConversationLease::begin(&id).unwrap();
        assert!(ConversationLease::begin(&id).is_err());
        drop(lease);
        assert!(ConversationLease::begin(&id).is_ok());
    }

    #[test]
    fn native_tool_result_is_retained_and_conversations_are_isolated() {
        let id = identity();
        let (lease, _) = ConversationLease::begin(&id).unwrap();
        lease.as_ref().unwrap().finish(vec![ChatMessage {
            role: "tool".into(), content: "full output 世界".into(),
            tool_calls: None, tool_call_id: Some("read-1".into()), tool_name: Some("read_file".into()),
        }]).unwrap();
        drop(lease);
        let (_, snapshot) = ConversationLease::begin(&id).unwrap();
        assert_eq!(snapshot.unwrap().messages[0].content, "full output 世界");
        let (_, other) = ConversationLease::begin(&identity()).unwrap();
        assert!(other.is_none());
    }
}
