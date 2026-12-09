//! Talking to the terminal app. Agent ids say where they live: "cmux:<surface>" for cmux,
//! "pty:<id>" for the office's own terminals, Orca's terminal handle otherwise.

use crate::office::{host_of, Host};
use crate::{cmux, orca, pty, show_window, Shared};
use std::time::Duration;
use tauri::Emitter;

pub(crate) async fn send_to(sh: &Shared, id: &str, text: &str) -> anyhow::Result<()> {
    match host_of(id) {
        Host::Cmux => {
            let pw = sh.office.lock().await.p.cmux_password.clone();
            cmux::send_prompt(&id[5..], text, &pw).await
        }
        Host::Builtin => {
            // Typed into a permission prompt or the folder-trust question, a message would pick
            // one of its options (Return on the trust question is "No, exit"); like Orca, hold
            // it until Claude is free. Its session has started once our hook has heard from it.
            let mut o = sh.office.lock().await;
            let held = match o.live.hook_status.get(id) {
                None => true,
                Some(s) => s.state == "waiting" || o.live.blocked.contains_key(id),
            };
            if held {
                o.live.later.entry(id.to_string()).or_default().push(text.to_string());
                return Ok(());
            }
            drop(o);
            pty::send(id, text).await
        }
        Host::Orca => {
            // A terminal back at a shell prompt would run your message as a command.
            let shell = sh.office.lock().await.live.terminals.iter().any(|t| t["handle"] == id && t["agentIdentity"] != "claude");
            if shell {
                anyhow::bail!("Claude isn't running in this terminal any more, so the message wasn't sent. Open it to see why.");
            }
            orca::send_prompt(id, text).await
        }
    }
}

pub(crate) async fn close_agent(sh: &Shared, id: &str) -> anyhow::Result<()> {
    match host_of(id) {
        Host::Cmux => {
            let (pw, ws) = {
                let o = sh.office.lock().await;
                // Only close the whole workspace if the office opened it for this agent.
                (o.p.cmux_password.clone(), o.p.managed.get(id).and_then(|m| m.workspace.clone()))
            };
            cmux::close(&id[5..], ws.as_deref(), &pw).await
        }
        Host::Builtin => {
            pty::close(id);
            Ok(())
        }
        Host::Orca => orca::close_terminal(id).await,
    }
}

pub(crate) async fn focus_agent(sh: &Shared, id: &str) -> anyhow::Result<()> {
    match host_of(id) {
        Host::Cmux => {
            let (pw, ws) = {
                let o = sh.office.lock().await;
                (o.p.cmux_password.clone(), o.cmux_workspace(id))
            };
            cmux::focus(&id[5..], ws.as_deref(), &pw).await
        }
        // The office's own terminals open in its terminal panel.
        Host::Builtin => {
            let app = sh.app.as_ref().ok_or_else(|| anyhow::anyhow!("There's no window to open it in"))?;
            show_window(app);
            app.emit("open-terminal", id).map_err(Into::into)
        }
        Host::Orca => orca::focus_terminal(id).await,
    }
}

/// One line typed straight in, for when the terminal app's own prompt route would hold it back.
pub(crate) async fn type_line(sh: &Shared, id: &str, text: &str) -> anyhow::Result<()> {
    match host_of(id) {
        Host::Cmux => {
            let pw = sh.office.lock().await.p.cmux_password.clone();
            cmux::send_prompt(&id[5..], text, &pw).await
        }
        Host::Builtin => pty::send(id, text).await,
        Host::Orca => orca::type_line(id, text).await,
    }
}

pub(crate) async fn press_escape(sh: &Shared, id: &str) -> anyhow::Result<()> {
    match host_of(id) {
        Host::Cmux => {
            let pw = sh.office.lock().await.p.cmux_password.clone();
            cmux::press_escape(&id[5..], &pw).await
        }
        Host::Builtin => pty::write(id, b"\x1b"),
        Host::Orca => orca::press_escape(id).await,
    }
}

pub(crate) async fn read_screen(id: &str) -> anyhow::Result<Vec<String>> {
    match host_of(id) {
        Host::Builtin => Ok(pty::screen(id)),
        _ => orca::read_screen(id).await,
    }
}

pub(crate) async fn send_keys(id: &str, keys: &str) -> anyhow::Result<()> {
    match host_of(id) {
        Host::Builtin => pty::write(id, keys.as_bytes()),
        _ => orca::send_keys(id, keys).await,
    }
}

/// Waits until a new session can take a prompt. Says whether it can: in the office's own
/// terminals, Claude may first need you to trust the folder or sign in.
pub(crate) async fn wait_ready(sh: &Shared, handle: &str, session_id: &str) -> bool {
    match host_of(handle) {
        Host::Cmux => {
            // Our hook reports the session starting; give Claude a moment to draw its prompt.
            for _ in 0..150 {
                if sh.office.lock().await.live.hooks.started(session_id) {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            true
        }
        Host::Builtin => {
            for _ in 0..90 {
                let screen = pty::screen(handle);
                if !pty::alive(handle) || pty::waiting_on_you(&screen).is_some() {
                    return false;
                }
                // The screen alone can mislead mid-redraw; the session starting can't.
                if pty::ready(&screen) && sh.office.lock().await.live.hooks.started(session_id) {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            false
        }
        Host::Orca => {
            if orca::wait_ready(handle, 45_000).await.is_err() {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            true
        }
    }
}

/// Whether Claude is running in a terminal yet, rather than the shell it was typed into.
pub(crate) async fn claude_up(sh: &Shared, handle: &str, session_id: &str, secs: u64) -> bool {
    for _ in 0..secs * 2 {
        {
            let o = sh.office.lock().await;
            let up = match host_of(handle) {
                Host::Orca => o.live.terminals.iter().any(|t| t["handle"] == handle && t["agentIdentity"] == "claude"),
                _ => o.live.hooks.started(session_id),
            };
            if up {
                return true;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    false
}

/// Whether Claude is still running in an agent's terminal.
pub(crate) async fn claude_running(sh: &Shared, id: &str) -> bool {
    if host_of(id) == Host::Builtin {
        return pty::alive(id);
    }
    match id.strip_prefix("cmux:") {
        Some(surface) => sh.office.lock().await.live.hooks.sessions().any(|s| s.surface.as_deref() == Some(surface) && !s.ended()),
        None => match orca::list_terminals().await {
            Ok(t) => t["terminals"].as_array().into_iter().flatten().any(|x| x["handle"] == id && x["agentIdentity"] == "claude"),
            Err(_) => true,
        },
    }
}
