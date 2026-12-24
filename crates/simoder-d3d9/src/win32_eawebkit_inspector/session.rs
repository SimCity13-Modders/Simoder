//! Inspector window ownership, lease and protocol admission.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};

const LEASE: Duration = Duration::from_secs(5);
const MAX_COMMANDS: usize = 8;

/// The live AppWindow identity that owns an Inspector lease.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Owner {
    pub(crate) window: String,
    pub(crate) mod_id: String,
    pub(crate) generation: u64,
}

impl Owner {
    /// Only the opted-in, still-current AppWindow may use its inspection origin.
    pub(crate) fn matches_window(&self, spec: &crate::app_windows::AppWindowSpec) -> bool {
        spec.inspection
            && spec.window_id == self.window
            && spec.owner_mod_id == self.mod_id
            && spec.owner_generation == self.generation
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Opening,
    Ready,
    Closing,
    Closed,
}

impl Phase {
    fn label(self) -> &'static str {
        match self {
            Self::Opening => "opening",
            Self::Ready => "ready",
            Self::Closing => "closing",
            Self::Closed => "closed",
        }
    }
}

pub(super) struct Session {
    pub(super) owner: Owner,
    pub(super) phase: Phase,
    pub(super) commands: VecDeque<String>,
    pub(super) events: VecDeque<String>,
    pub(super) event_bytes: usize,
    pub(super) failure: Option<String>,
    deadline: Instant,
}

pub(super) static SESSION: Mutex<Option<Session>> = Mutex::new(None);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    id: u32,
    method: String,
    #[serde(default)]
    params: Option<serde_json::Map<String, Value>>,
}

/// Handle operations admitted by the window's existing owner and Dev UI trust checks.
pub(crate) fn request(owner: Owner, op: &str, args: Value) -> Result<String, String> {
    let mut slot = SESSION.lock();
    if op == "inspector_open"
        && slot
            .as_ref()
            .is_none_or(|session| session.phase == Phase::Closed)
    {
        *slot = Some(Session {
            owner: owner.clone(),
            phase: Phase::Opening,
            commands: VecDeque::new(),
            events: VecDeque::new(),
            event_bytes: 0,
            failure: None,
            deadline: Instant::now() + LEASE,
        });
    }
    let session = slot
        .as_mut()
        .filter(|session| session.owner == owner)
        .ok_or("EAWebKit Inspector is owned by another window or has no open session")?;
    let mut messages = VecDeque::new();
    match op {
        "inspector_open" | "inspector_poll" => {
            session.deadline = Instant::now() + LEASE;
            messages = std::mem::take(&mut session.events);
            session.event_bytes = 0;
        }
        "inspector_send" => {
            if session.phase != Phase::Ready {
                return Err("EAWebKit Inspector is not ready".into());
            }
            if session.commands.len() == MAX_COMMANDS {
                return Err("EAWebKit Inspector command queue is full".into());
            }
            let command: Command =
                serde_json::from_value(args).map_err(|error| error.to_string())?;
            if command.id == 0 || !valid_method(&command.method) {
                return Err("Invalid EAWebKit Inspector command identifier or method".into());
            }
            let mut packet = json!({"id": command.id, "method": command.method});
            if let Some(params) = command.params {
                packet["params"] = Value::Object(params);
            }
            session.commands.push_back(packet.to_string());
        }
        "inspector_close" => {
            if session.phase != Phase::Closed {
                session.phase = Phase::Closing;
            }
        }
        _ => return Err("Unknown EAWebKit Inspector request".into()),
    }
    Ok(json!({"ok": true, "result": {
        "phase": session.phase.label(), "messages": messages, "error": session.failure,
        "commandCapacity": MAX_COMMANDS - session.commands.len(),
    }})
    .to_string())
}

fn valid_method(method: &str) -> bool {
    method.len() <= 96
        && method.split_once('.').is_some_and(|(domain, operation)| {
            [domain, operation].into_iter().all(|part| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        })
}

/// Revoke an Inspector lease when its AppWindow disappears.
pub(crate) fn close_window(window: &str) {
    if let Some(session) = SESSION.lock().as_mut()
        && session.owner.window == window
        && session.phase != Phase::Closed
    {
        session.phase = Phase::Closing;
    }
}

pub(super) fn phase(stopping: bool) -> Option<Phase> {
    let mut slot = SESSION.lock();
    let session = slot.as_mut()?;
    if matches!(session.phase, Phase::Opening | Phase::Ready)
        && (session.deadline <= Instant::now() || stopping)
    {
        session.phase = Phase::Closing;
    }
    Some(session.phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verify that ordinary windows and stale owners cannot opt in implicitly.
    #[test]
    fn inspection_requires_an_explicit_flag_and_exact_window_owner() {
        let owner = Owner {
            window: "tool.main".into(),
            mod_id: "tool".into(),
            generation: 1,
        };
        let mut spec: crate::app_windows::AppWindowSpec = serde_json::from_value(json!({
            "windowId":"tool.main", "ownerModId":"tool", "ownerGeneration":1,
            "title":"Test", "width":800, "height":600, "minWidth":400, "minHeight":300,
            "revision":1, "node":{"type":"Panel"}
        }))
        .unwrap();
        assert!(!owner.matches_window(&spec));
        spec.inspection = true;
        assert!(owner.matches_window(&spec));
        spec.owner_generation += 1;
        assert!(!owner.matches_window(&spec));
        spec.owner_generation = 1;
        spec.owner_mod_id = "other".into();
        assert!(!owner.matches_window(&spec));
        spec.owner_mod_id = owner.mod_id.clone();
        spec.window_id = "tool.other".into();
        assert!(!owner.matches_window(&spec));
    }

    #[test]
    fn session_rejects_foreign_or_reloaded_windows_and_stops_on_close() {
        let owner = Owner {
            window: "inspector.devtools".into(),
            mod_id: "inspector".into(),
            generation: 1,
        };
        let open = request(owner.clone(), "inspector_open", Value::Null).unwrap();
        assert!(open.contains(r#""phase":"opening""#));

        let replacement = Owner {
            generation: 2,
            ..owner.clone()
        };
        assert!(request(replacement, "inspector_poll", Value::Null).is_err());
        assert!(
            request(
                owner.clone(),
                "inspector_send",
                json!({"id": 1, "method": "DOM.getDocument"})
            )
            .is_err()
        );

        SESSION.lock().as_mut().unwrap().phase = Phase::Ready;
        assert!(
            request(
                owner.clone(),
                "inspector_send",
                json!({"id": 1, "method": "DOM.getDocument", "extra": true})
            )
            .is_err()
        );
        assert!(
            request(
                owner.clone(),
                "inspector_send",
                json!({"id": 1, "method": "DOM.getDocument"})
            )
            .is_ok()
        );
        let poll: Value =
            serde_json::from_str(&request(owner.clone(), "inspector_poll", Value::Null).unwrap())
                .unwrap();
        assert_eq!(poll["result"]["commandCapacity"], MAX_COMMANDS - 1);
        close_window(&owner.window);
        assert!(phase(false) == Some(Phase::Closing));
        assert!(
            request(owner, "inspector_poll", Value::Null)
                .unwrap()
                .contains(r#""phase":"closing""#)
        );
        let mut slot = SESSION.lock();
        let session = slot.as_mut().unwrap();
        assert_eq!(session.commands.len(), 1);
        assert_eq!(session.event_bytes, 0);
        *slot = None;
    }
}
