//! What the window asks of the office.

use crate::cos::send_to_cos;
use crate::launch::{open_utility, spawn, worker_flags};
use crate::office::{self, file_names, host_of, now_ms, sh_quote, sh_words, CosRequest, Host, Office, Snapshot};
use crate::terminal::{claude_running, close_agent, focus_agent, press_escape, read_screen, send_keys, send_to, type_line};
use crate::{brief, cmux, err, hooks, links, mcp, orca, pty, screens, skills, transcript, usage, Res, Shared};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
pub async fn snapshot(sh: State<'_, Shared>) -> Res<Snapshot> {
    Ok(sh.office.lock().await.snapshot())
}

/// Only files the office saved itself can ride along with a request.
fn own_attachments(dir: &std::path::Path, files: Vec<String>) -> Res<Vec<String>> {
    let root = dir.canonicalize().map_err(err)?;
    for f in &files {
        let ok = std::path::Path::new(f).canonicalize().is_ok_and(|p| p.starts_with(&root) && p.is_file());
        if !ok {
            return Err("That attachment has gone. Attach it again.".into());
        }
    }
    Ok(files)
}

#[tauri::command]
pub async fn delegate(sh: State<'_, Shared>, text: String, files: Option<Vec<String>>) -> Res<String> {
    let text = text.trim().to_string();
    let files = files.unwrap_or_default();
    if text.is_empty() {
        return Err(if files.is_empty() { "Write what you need first" } else { "Say what you'd like done with it" }.into());
    }
    let id = {
        let mut o = sh.office.lock().await;
        let files = own_attachments(&o.attachments_dir(), files)?;
        o.p.next_ref += 1;
        let id = format!("r{}", o.p.next_ref);
        o.p.requests.push(CosRequest {
            id: id.clone(),
            text,
            created_at: now_ms(),
            state: "queued".into(),
            files,
            ..Default::default()
        });
        let keep = o.p.requests.len().saturating_sub(60);
        o.p.requests.drain(..keep);
        o.save();
        id
    };
    let s = sh.inner().clone();
    let rid = id.clone();
    tauri::async_runtime::spawn(async move { send_to_cos(&s, rid, None).await });
    sh.nudge();
    Ok(id)
}

#[tauri::command]
pub async fn choose_route(sh: State<'_, Shared>, request_id: String, label: String, room: String) -> Res<()> {
    let msg = format!("Request {request_id}: the user picked \"{label}\" (room {room}). Route it now.");
    {
        let mut o = sh.office.lock().await;
        let r = o.request_mut(&request_id).ok_or("That request is gone")?;
        r.state = "queued".into();
        r.question = None;
        r.options.clear();
    }
    let s = sh.inner().clone();
    tauri::async_runtime::spawn(async move { send_to_cos(&s, request_id, Some(msg)).await });
    Ok(())
}

/// Answers the chief of staff's question in your own words, with more files if you like.
#[tauri::command]
pub async fn answer_request(sh: State<'_, Shared>, request_id: String, text: String, files: Option<Vec<String>>) -> Res<()> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("Write an answer first".into());
    }
    let msg = {
        let mut o = sh.office.lock().await;
        let more = own_attachments(&o.attachments_dir(), files.unwrap_or_default())?;
        let r = o.request_mut(&request_id).ok_or("That request is gone")?;
        if r.state != "asking" {
            return Err("That's already been handled".into());
        }
        r.state = "queued".into();
        r.question = None;
        r.options.clear();
        let mut msg = format!("Request {request_id}: the user answered:\n\"\"\"\n{text}\n\"\"\"");
        if !more.is_empty() {
            msg += &format!("\nThey also attached: {} (Agent Office hands these on too).", file_names(&more));
        }
        r.files.extend(more);
        o.save();
        msg
    };
    let s = sh.inner().clone();
    tauri::async_runtime::spawn(async move { send_to_cos(&s, request_id, Some(msg)).await });
    sh.nudge();
    Ok(())
}

const ANSWERS: &str = "My answers to your questions:";

/// Answers Claude's question box from the office: Escape closes the box, then your answers go
/// in as an ordinary message, which works for any mix of questions, options and free text.
#[tauri::command]
pub async fn answer_ask(sh: State<'_, Shared>, agent_id: String, answers: Vec<String>) -> Res<()> {
    let (questions, name, path) = {
        let o = sh.office.lock().await;
        let a = o.agent(&agent_id).ok_or("That agent has gone")?;
        (a.ask.ok_or("That question has already been answered")?, a.name, a.transcript)
    };
    if answers.len() != questions.len() || answers.iter().all(|a| a.trim().is_empty()) {
        return Err("Answer at least one question".into());
    }
    // One line, since it's typed straight in and a line break would send it early.
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut msg = String::from(ANSWERS);
    for (i, (q, a)) in questions.iter().zip(&answers).enumerate() {
        let a = one_line(a);
        msg += &format!(" ({}) {} → {}", i + 1, one_line(&q.question), if a.is_empty() { "no answer, use your judgement" } else { &a });
    }
    msg += " (I answered in Agent Office, which closed your question box.)";
    let read = |p: &std::path::Path| transcript::read_last(p, 64_000).unwrap_or_default();

    press_escape(&sh, &agent_id).await.map_err(err)?;
    // Wait until Claude has closed the box, which it notes in the transcript.
    if let Some(p) = &path {
        for _ in 0..25 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if transcript::open_question(&read(p)).is_none() {
                break;
            }
        }
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    type_line(&sh, &agent_id, &msg).await.map_err(err)?;
    // Check it landed, rather than trusting the keystrokes.
    if let Some(p) = &path {
        let mut landed = false;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if transcript::latest(&read(p)).prompt.is_some_and(|t| t.starts_with(ANSWERS)) {
                landed = true;
                break;
            }
        }
        if !landed {
            return Err(format!("{name}'s question box closed, but the answers didn't arrive. Open the terminal and paste them in: {msg}"));
        }
    }
    let mut o = sh.office.lock().await;
    o.live.asks.remove(&agent_id);
    o.p.seen.insert(agent_id, now_ms());
    o.save();
    drop(o);
    sh.nudge();
    Ok(())
}

// ---- MCP connections ------------------------------------------------------------------------

fn valid_server_name(name: &str) -> bool {
    (1..=60).contains(&name.chars().count()) && name.chars().all(|c| c.is_ascii_alphanumeric() || " ._:-".contains(c))
}

/// Signs in to an MCP server with Claude Code's own `claude mcp login`, in a terminal, so the
/// sign-in lands in your keychain where every session reads it.
#[tauri::command]
pub async fn mcp_sign_in(sh: State<'_, Shared>, name: String) -> Res<()> {
    let (name, room) = {
        let o = sh.office.lock().await;
        // The chief of staff may shorten a name ("lorikeet" for "claude.ai Lorikeet").
        let want = name.trim().to_lowercase();
        let server = o
            .live
            .mcp_servers
            .iter()
            .find(|s| s.name.to_lowercase() == want || s.label.to_lowercase() == want || mcp::slug(&s.name).to_lowercase() == mcp::slug(&want))
            .cloned()
            .ok_or("That server isn't set up in Claude Code")?;
        if !valid_server_name(&server.name) {
            return Err("That server isn't set up in Claude Code".into());
        }
        (server.name, server.room)
    };
    let args = ["mcp".to_string(), "login".into(), name.clone()];
    open_utility(&sh, &args, &format!("Sign in to {name}"), &name, room.as_deref()).await.map_err(err)
}

/// Adds a remote MCP server for all your sessions (Claude's user scope) and signs in to it.
#[tauri::command]
pub async fn mcp_add(sh: State<'_, Shared>, name: String, url: String) -> Res<()> {
    let name = name.trim().to_string();
    let url = url.trim().to_string();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || name.len() > 40 {
        return Err("Name it with letters, numbers, - or _".into());
    }
    let ok_url = url.starts_with("https://") && url.len() < 300 && !url.contains(char::is_whitespace) && !url.contains(['\'', '"', '`', '$']);
    if !ok_url {
        return Err("Use the server's https:// address".into());
    }
    if sh.office.lock().await.live.mcp_known.iter().any(|(n, s)| n == &name && s == "you") {
        return Err(format!("You already have a server called {name}"));
    }
    // Adding needs nothing from you, so it runs out of sight; signing in gets a terminal.
    let claude = sh.office.lock().await.live.claude.clone().ok_or("Claude Code isn't installed, or isn't where the office looks")?;
    let (n, u) = (name.clone(), url.clone());
    let added = tauri::async_runtime::spawn_blocking(move || {
        std::process::Command::new(claude)
            .args(["mcp", "add", "--scope", "user", "--transport", "http", &n, &u])
            .env("PATH", pty::login_path())
            .stdin(std::process::Stdio::null())
            .output()
    })
    .await
    .map_err(err)?
    .map_err(err)?;
    if !added.status.success() {
        let why = String::from_utf8_lossy(&added.stderr).trim().to_string();
        return Err(format!("Couldn't add {name}: {}", if why.is_empty() { "Claude Code said no".into() } else { brief::clip(&why, 200) }));
    }
    let args = ["mcp".to_string(), "login".into(), name.clone()];
    open_utility(&sh, &args, &format!("Add {name}"), &name, None).await.map_err(err)
}

/// Has each agent reconnect the servers that are failing for it, as soon as it's free.
#[tauri::command]
pub async fn mcp_reconnect(sh: State<'_, Shared>) -> Res<()> {
    let mut o = sh.office.lock().await;
    let trouble: Vec<(String, HashSet<String>)> = o.live.mcp_trouble.iter().filter(|(_, s)| !s.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (id, servers) in trouble {
        o.live.reconnect.entry(id).or_default().extend(servers);
    }
    drop(o);
    sh.nudge();
    Ok(())
}

/// Asks the chief of staff for a fresh rundown now, rather than when something next changes.
#[tauri::command]
pub async fn brief_now(sh: State<'_, Shared>) -> Res<()> {
    sh.office.lock().await.live.brief_now = true;
    sh.nudge();
    Ok(())
}

/// Takes one item off the rundown, once you've dealt with it or don't care.
#[tauri::command]
pub async fn dismiss_brief_item(sh: State<'_, Shared>, index: usize) -> Res<()> {
    sh.change(|o| {
        if let Some(b) = o.p.briefing.as_mut() && index < b.items.len() {
            b.items.remove(index);
        }
    })
    .await;
    Ok(())
}

/// Calls off a hand-off that hasn't gone to anyone yet. A late answer from the chief of staff
/// is ignored, since only requests still waiting on it get routed.
#[tauri::command]
pub async fn cancel_request(sh: State<'_, Shared>, request_id: String) -> Res<()> {
    let mut o = sh.office.lock().await;
    let r = o.request_mut(&request_id).ok_or("That request is gone")?;
    if !matches!(r.state.as_str(), "queued" | "sent" | "asking") {
        return Err("It's already on its way to an agent".into());
    }
    r.state = "cancelled".into();
    r.dismissed = true;
    o.save();
    drop(o);
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn dismiss_request(sh: State<'_, Shared>, request_id: String) -> Res<()> {
    sh.change(|o| {
        if let Some(r) = o.request_mut(&request_id) {
            r.dismissed = true;
        }
    })
    .await;
    Ok(())
}

#[tauri::command]
pub async fn dismiss_error(sh: State<'_, Shared>) -> Res<()> {
    sh.office.lock().await.live.error = None;
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn spawn_agent(sh: State<'_, Shared>, room_id: String, area: Option<String>, task: Option<String>, desk: Option<u32>) -> Res<()> {
    let s = sh.inner().clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = spawn(&s, &room_id, area.as_deref(), "worker", task, None, desk).await {
            s.office.lock().await.live.error = Some(format!("Couldn't add an agent: {e}"));
        }
    });
    Ok(())
}

/// Names an agent's Claude session (`/rename`, once the agent is free) and keeps it in the
/// saved list, so it can be brought back after its tab is closed.
#[tauri::command]
pub async fn rename_session(sh: State<'_, Shared>, agent_id: String, name: String) -> Res<()> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err("Use 1 to 60 characters".into());
    }
    let mut o = sh.office.lock().await;
    let agent = o.agent(&agent_id).ok_or("That agent has gone")?;
    let session = agent.session_id().ok_or("This session hasn't started yet")?;
    let cwd = o.agent_cwd(&agent_id).unwrap_or_default();
    o.p.session_names.insert(agent_id.clone(), name.clone());
    o.p.saved.retain(|s| s.id != session);
    o.p.saved.push(office::SavedSession { id: session, name: name.clone(), room_id: agent.room_id, cwd, saved_at: now_ms(), open: true });
    let extra = o.p.saved.len().saturating_sub(50);
    o.p.saved.drain(..extra);
    o.live.later.entry(agent_id).or_default().push(format!("/rename {name}"));
    o.save();
    drop(o);
    sh.nudge();
    Ok(())
}

/// Opens a saved session again in its room, with its history (`claude --resume`).
#[tauri::command]
pub async fn resume_session(sh: State<'_, Shared>, session_id: String) -> Res<()> {
    let (room_id, area_id, name) = {
        let o = sh.office.lock().await;
        let s = o.p.saved.iter().find(|s| s.id == session_id).cloned().ok_or("That session isn't saved")?;
        if uuid::Uuid::parse_str(&s.id).is_err() {
            return Err("That session id doesn't look right".into());
        }
        if let Some(a) = o.agents().into_iter().find(|a| a.session_id().as_deref() == Some(s.id.as_str())) {
            return Err(format!("{} already has it open", a.name));
        }
        // Claude files a session under the folder it ran in, so it has to come back there.
        let room = o
            .rooms()
            .into_iter()
            .find(|r| r.areas.iter().any(|a| a.path == s.cwd) || r.path == s.cwd)
            .or_else(|| o.rooms().into_iter().find(|r| r.id == s.room_id))
            .ok_or("Its room isn't in the office any more")?;
        let area = room.areas.iter().find(|a| a.path == s.cwd).map(|a| a.id.clone());
        (room.id, area, s.name)
    };
    let s = sh.inner().clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = spawn(&s, &room_id, area_id.as_deref(), "worker", None, Some((session_id, name)), None).await {
            s.office.lock().await.live.error = Some(format!("Couldn't bring it back: {e}"));
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn forget_session(sh: State<'_, Shared>, session_id: String) -> Res<()> {
    sh.change(|o| o.p.saved.retain(|s| s.id != session_id)).await;
    Ok(())
}

#[tauri::command]
pub async fn message_agent(sh: State<'_, Shared>, agent_id: String, text: String) -> Res<()> {
    if text.trim().is_empty() {
        return Err("Write a message first".into());
    }
    {
        let mut o = sh.office.lock().await;
        let at = o.agent(&agent_id).map(|a| a.updated_at).unwrap_or(0);
        o.p.seen.insert(agent_id.clone(), at.max(now_ms()));
        o.save();
    }
    send_to(&sh, &agent_id, text.trim()).await.map_err(err)?;
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn remove_agent(sh: State<'_, Shared>, agent_id: String) -> Res<()> {
    {
        let mut o = sh.office.lock().await;
        if o.live.pending.iter().any(|p| p.id == agent_id) {
            o.live.pending.retain(|p| p.id != agent_id);
            drop(o);
            sh.nudge();
            return Ok(());
        }
    }
    // A terminal that's already gone, or that won't close, still comes off the floor.
    let closed = close_agent(&sh, &agent_id).await.is_ok();
    let mut o = sh.office.lock().await;
    if !closed {
        o.p.ignored.push(agent_id.clone());
    }
    o.p.managed.remove(&agent_id);
    o.p.names.remove(&agent_id);
    o.p.seen.remove(&agent_id);
    o.p.session_names.remove(&agent_id);
    o.p.desks.remove(&agent_id);
    o.p.titles.remove(&agent_id);
    if o.p.cos_handle.as_deref() == Some(&agent_id) {
        o.p.cos_handle = None;
    }
    o.live.terminals.retain(|t| t["handle"] != agent_id.as_str());
    o.save();
    drop(o);
    sh.nudge();
    Ok(())
}

/// Renames the chief of staff. A running session keeps its old name until it next starts, so an
/// idle one is closed and comes back under the new name with the next request.
#[tauri::command]
pub async fn rename_cos(sh: State<'_, Shared>, name: String) -> Res<String> {
    let name = name.trim().to_string();
    let ok = (1..=20).contains(&name.chars().count())
        && name.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '-' || c == '\'');
    if !ok {
        return Err("Use up to 20 letters, spaces or hyphens".into());
    }
    let idle_cos = {
        let mut o = sh.office.lock().await;
        o.p.cos_name = name.clone();
        o.p.ask_cos_name = false;
        o.write_contracts().map_err(err)?;
        o.save();
        if o.routing() { None } else { o.cos_alive() }
    };
    if let Some(h) = idle_cos {
        let _ = close_agent(&sh, &h).await;
        sh.office.lock().await.p.cos_handle = None;
    }
    sh.nudge();
    Ok(name)
}

/// Makes a folder a room: in Orca it's added as a repo, with cmux the office keeps the list.
#[tauri::command]
pub async fn add_room(sh: State<'_, Shared>, path: String) -> Res<()> {
    let p = std::path::Path::new(&path);
    if !p.is_absolute() || !p.is_dir() {
        return Err("Pick a folder on this Mac".into());
    }
    let host = sh.office.lock().await.live.host;
    match host {
        Host::Cmux | Host::Builtin => sh.office.lock().await.add_folder(&path),
        Host::Orca => {
            orca::call("repo.add", serde_json::json!({ "path": path }), Duration::from_secs(20))
                .await
                .map_err(err)?;
        }
    }
    sh.force_structure.store(true, Ordering::Relaxed);
    sh.nudge();
    Ok(())
}

/// Gives a room an office-only name. An empty name goes back to Orca's.
#[tauri::command]
pub async fn rename_room(sh: State<'_, Shared>, room_id: String, name: String) -> Res<()> {
    let name = name.trim().to_string();
    if name.chars().count() > 40 {
        return Err("Keep room names under 40 characters".into());
    }
    sh.change(|o| {
        if name.is_empty() {
            o.p.room_names.remove(&room_id);
        } else {
            o.p.room_names.insert(room_id, name);
        }
    })
    .await;
    Ok(())
}

/// Leaves a room out of the office (or brings it back). Nothing changes in Orca.
#[tauri::command]
pub async fn set_room_hidden(sh: State<'_, Shared>, room_id: String, hidden: bool) -> Res<()> {
    sh.change(|o| {
        o.p.hidden_rooms.retain(|id| id != &room_id);
        if hidden {
            o.p.hidden_rooms.push(room_id);
        }
    })
    .await;
    Ok(())
}

/// Moves a room one place along the ring.
#[tauri::command]
pub async fn move_room(sh: State<'_, Shared>, room_id: String, delta: i32) -> Res<()> {
    sh.change(|o| {
        let mut order: Vec<String> = o.rooms().into_iter().map(|r| r.id).collect();
        let Some(i) = order.iter().position(|id| id == &room_id) else { return };
        let j = (i as i32 + delta).clamp(0, order.len() as i32 - 1) as usize;
        order.swap(i, j);
        let rest: Vec<String> = o.p.room_order.iter().filter(|id| !order.contains(id)).cloned().collect();
        order.extend(rest);
        o.p.room_order = order;
    })
    .await;
    Ok(())
}

/// "Done, start fresh": the agent keeps its desk, area and Orca tab, but its Claude session is
/// cleared so the next task starts with a clean context.
#[tauri::command]
pub async fn reset_agent(sh: State<'_, Shared>, agent_id: String) -> Res<()> {
    let agent = sh.office.lock().await.agent(&agent_id).ok_or("That agent has gone")?;
    if matches!(agent.state.as_str(), "working" | "starting" | "waiting") || agent.ask.is_some() {
        return Err(format!("{} is in the middle of something. Wait for them to finish, or stop them in the terminal.", agent.name));
    }
    send_to(&sh, &agent_id, "/clear").await.map_err(err)?;
    let mut o = sh.office.lock().await;
    if let Some(m) = o.p.managed.get_mut(&agent_id) {
        m.task = None;
    }
    // The name belonged to the session just cleared; it stays in the saved list.
    o.p.session_names.remove(&agent_id);
    if !agent.title.is_empty() {
        o.p.cleared_titles.insert(agent_id.clone(), agent.title.clone());
    }
    o.p.seen.insert(agent_id, now_ms());
    o.save();
    drop(o);
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn set_notifications(sh: State<'_, Shared>, on: bool) -> Res<()> {
    sh.change(|o| o.p.notifications_off = !on).await;
    Ok(())
}

#[tauri::command]
pub async fn set_dream_house(sh: State<'_, Shared>, on: bool) -> Res<()> {
    sh.change(|o| o.p.dream_house_off = !on).await;
    Ok(())
}

const MAX_ATTACHMENT: u64 = 50 * 1024 * 1024;

/// Keeps the file's own name, so agents can tell notes.md from a screenshot, in a folder of its own.
fn store_attachment(dir: &std::path::Path, name: &str, bytes: &[u8]) -> Res<String> {
    if bytes.len() as u64 > MAX_ATTACHMENT {
        return Err("That file is over 50 MB".into());
    }
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut clean: String = base
        .chars()
        .map(|c| if c.is_alphanumeric() || " ._-()".contains(c) { c } else { '_' })
        .collect::<String>()
        .trim_start_matches(['.', ' '])
        .trim()
        .chars()
        .take(80)
        .collect();
    if clean.is_empty() {
        clean = "file".into();
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let folder = dir.join(&id[..10]);
    std::fs::create_dir_all(&folder).map_err(err)?;
    let path = folder.join(clean);
    std::fs::write(&path, bytes).map_err(err)?;
    Ok(path.display().to_string())
}

/// Saves a pasted or dropped file and returns the path to mention in the message.
#[tauri::command]
pub async fn save_attachment(sh: State<'_, Shared>, name: String, data: String) -> Res<String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(err)?;
    let dir = sh.office.lock().await.attachments_dir();
    store_attachment(&dir, &name, &bytes)
}

/// Copies a file picked from disk into the attachments folder, so any agent can read it.
#[tauri::command]
pub async fn import_attachment(sh: State<'_, Shared>, path: String) -> Res<String> {
    let p = std::path::Path::new(&path);
    let meta = std::fs::metadata(p).map_err(err)?;
    if !meta.is_file() {
        return Err("Attach files, not folders".into());
    }
    if meta.len() > MAX_ATTACHMENT {
        return Err("That file is over 50 MB".into());
    }
    let bytes = std::fs::read(p).map_err(err)?;
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let dir = sh.office.lock().await.attachments_dir();
    store_attachment(&dir, &name, &bytes)
}

/// Asks Orca for fresh plan usage now, rather than at the next half-minute check.
#[tauri::command]
pub async fn refresh_usage(sh: State<'_, Shared>) -> Res<()> {
    let v = orca::accounts(true).await.map_err(err)?;
    sh.office.lock().await.live.usage = Some(usage::parse(&v));
    sh.nudge();
    Ok(())
}

/// Quits Claude in an agent's terminal and resumes the same session there, so it picks up the
/// account now signed in. Same terminal, so its name, desk and area stay as they were.
async fn restart_on_new_account(sh: &Shared, id: &str, command: &str) -> anyhow::Result<()> {
    send_to(sh, id, "/exit").await?;
    let mut gone = false;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if !claude_running(sh, id).await {
            gone = true;
            break;
        }
    }
    if !gone {
        anyhow::bail!("Claude didn't quit");
    }
    // The shell needs a moment to show its prompt again.
    tokio::time::sleep(Duration::from_millis(600)).await;
    type_line(sh, id, command).await
}

/// Who's in the middle of something: a turn, a permission prompt, an open question, or helpers.
/// `here` counts only agents in the office's own terminals, which quitting would stop.
pub(crate) fn busy_names(o: &Office, here: bool) -> Vec<String> {
    let mut names: Vec<String> = o
        .agents()
        .into_iter()
        .filter(|a| a.role == "worker" && (!here || host_of(&a.id) == Host::Builtin))
        .filter(|a| matches!(a.state.as_str(), "working" | "starting" | "waiting") || a.ask.is_some() || !a.helpers.is_empty())
        .map(|a| a.name)
        .collect();
    // Out of sight while the office shows another app, but quitting stops them all the same.
    if here {
        for (id, name) in o.hidden_builtin() {
            if o.live.hook_status.get(&id).is_some_and(|s| matches!(s.state.as_str(), "working" | "waiting")) {
                names.push(name);
            }
        }
    }
    let cos_here = !here || o.cos_alive().is_some_and(|h| host_of(&h) == Host::Builtin);
    if cos_here && (o.routing() || o.p.briefing_pending) {
        names.push(o.cos_name());
    }
    names
}

/// Switches which Claude subscription Orca signs in with, then restarts every agent so it's
/// used straight away. Refused while anyone is mid-task, so nothing gets cut off.
#[tauri::command]
pub async fn switch_account(sh: State<'_, Shared>, account_id: String) -> Res<()> {
    let (sessions, cos) = {
        let o = sh.office.lock().await;
        if o.live.host != Host::Orca {
            return Err("Switching accounts needs Orca, which keeps the saved accounts".into());
        }
        let busy = busy_names(&o, false);
        if !busy.is_empty() {
            let who = match busy.len() {
                1 => busy[0].clone(),
                2 => format!("{} and {}", busy[0], busy[1]),
                n => format!("{}, {} and {} more", busy[0], busy[1], n - 2),
            };
            return Err(format!("{who} {} mid-task. Switch once they're done, since switching restarts every agent.", if busy.len() == 1 { "is" } else { "are" }));
        }
        let flags = worker_flags(
            &o.contract_path("worker").display().to_string(),
            &o.attachments_dir().display().to_string(),
            &screens::root(&o.data_dir).display().to_string(),
        );
        // Each agent comes back in its own session, with the flags the office started it with.
        let sessions: Vec<(String, String)> = o
            .agents()
            .into_iter()
            .filter(|a| a.role == "worker" && !a.id.starts_with("pending-"))
            .filter_map(|a| {
                let sid = a.session_id()?;
                uuid::Uuid::parse_str(&sid).ok()?;
                let command = if o.p.managed.contains_key(&a.id) {
                    let dir = screens::agent_dir(&o.data_dir, &a.name).display().to_string();
                    format!("{}={} claude --resume {sid} {}", screens::ENV, sh_quote(&dir), sh_words(&flags))
                } else {
                    format!("claude --resume {sid}")
                };
                Some((a.id, command))
            })
            .collect();
        (sessions, o.cos_alive())
    };

    orca::select_claude_account(&account_id).await.map_err(err)?;
    let v = orca::accounts(true).await.map_err(err)?;
    {
        let mut o = sh.office.lock().await;
        o.live.usage = Some(usage::parse(&v));
        o.live.restarting.extend(sessions.iter().map(|(id, _)| id.clone()));
        if cos.is_some() {
            o.p.cos_handle = None;
        }
    }
    sh.nudge();

    let s = sh.inner().clone();
    tauri::async_runtime::spawn(async move {
        // The chief of staff has nothing worth keeping; it comes back on the new account when needed.
        if let Some(h) = cos {
            let _ = close_agent(&s, &h).await;
        }
        let mut failed = vec![];
        for (id, command) in sessions {
            if restart_on_new_account(&s, &id, &command).await.is_err() {
                failed.push(id.clone());
            }
            s.office.lock().await.live.restarting.remove(&id);
            s.nudge();
        }
        if !failed.is_empty() {
            let mut o = s.office.lock().await;
            let names: Vec<String> = o.agents().into_iter().filter(|a| failed.contains(&a.id)).map(|a| a.name).collect();
            o.live.error = Some(format!("Couldn't restart {} on the new account. Open their terminal and run claude --resume.", names.join(", ")));
        }
        s.nudge();
    });
    Ok(())
}

/// Skills and slash commands available where an agent works (or in a room, for a new hire).
#[tauri::command]
pub async fn skills(sh: State<'_, Shared>, agent_id: Option<String>, room_id: Option<String>) -> Res<Vec<skills::Skill>> {
    let cwd = {
        let o = sh.office.lock().await;
        agent_id
            .as_deref()
            .and_then(|id| o.agent_cwd(id))
            .or_else(|| room_id.as_deref().and_then(|id| o.rooms().into_iter().find(|r| r.id == id)).map(|r| r.path))
    };
    tauri::async_runtime::spawn_blocking(move || skills::list(cwd.as_deref().map(std::path::Path::new)))
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn open_terminal(sh: State<'_, Shared>, agent_id: String) -> Res<()> {
    focus_agent(&sh, &agent_id).await.map_err(err)
}

// ---- the office's own terminals --------------------------------------------------------------

/// Opens a terminal panel on one of the office's own terminals: what's on screen now, then
/// everything it draws until the panel closes.
#[tauri::command]
pub fn terminal_attach(id: String, on_event: Channel<pty::Event>) -> Res<(u64, String)> {
    if host_of(&id) != Host::Builtin {
        return Err("That terminal isn't one of the office's".into());
    }
    pty::attach(&id, Box::new(move |e| {
        let _ = on_event.send(e);
    }))
    .map_err(err)
}

#[tauri::command]
pub fn terminal_detach(id: String, key: u64) {
    pty::detach(&id, key);
}

#[tauri::command]
pub fn terminal_write(id: String, data: String) -> Res<()> {
    pty::write(&id, data.as_bytes()).map_err(err)
}

#[tauri::command]
pub fn terminal_resize(id: String, cols: u16, rows: u16) -> Res<()> {
    pty::resize(&id, cols, rows).map_err(err)
}

/// Lets go of a one-off terminal (a sign-in, say) when you close its panel: one that failed,
/// once you've read why, or one you've walked away from, which nothing else could reopen.
#[tauri::command]
pub fn terminal_dismiss(id: String) {
    if pty::is_utility(&id) {
        pty::close(&id);
    }
}

/// Signs in to Claude Code, in a terminal panel, for the office's own terminals.
#[tauri::command]
pub async fn claude_sign_in(sh: State<'_, Shared>) -> Res<()> {
    let args = ["auth".to_string(), "login".into()];
    open_utility(&sh, &args, "Sign in to Claude", "", None).await.map_err(err)
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

// ---- setup ---------------------------------------------------------------------------------

/// Where Claude Code is, for the office's own terminals. Empty looks on your login PATH.
#[tauri::command]
pub async fn set_claude_path(sh: State<'_, Shared>, path: String) -> Res<()> {
    let path = path.trim().to_string();
    if !path.is_empty() && pty::find_claude(&path).is_none() {
        return Err("There's no program at that path".into());
    }
    sh.change(|o| {
        o.p.claude_path = path;
        o.live.claude = pty::find_claude(&o.p.claude_path);
    })
    .await;
    Ok(())
}

#[tauri::command]
pub async fn install_hooks(sh: State<'_, Shared>) -> Res<()> {
    hooks::install().map_err(err)?;
    sh.office.lock().await.live.hooks_installed = hooks::installed();
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn uninstall_hooks(sh: State<'_, Shared>) -> Res<()> {
    hooks::uninstall().map_err(err)?;
    sh.office.lock().await.live.hooks_installed = hooks::installed();
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn set_host(sh: State<'_, Shared>, host: String) -> Res<()> {
    if !matches!(host.as_str(), "auto" | "orca" | "cmux" | "builtin") {
        return Err("Pick Automatic, Orca, cmux or Built-in".into());
    }
    let mut o = sh.office.lock().await;
    o.p.host = if host == "auto" { String::new() } else { host };
    o.pick_host();
    o.save();
    drop(o);
    sh.force_structure.store(true, Ordering::Relaxed);
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn set_cmux_password(sh: State<'_, Shared>, password: String) -> Res<()> {
    let password = password.trim().to_string();
    if password.contains(char::is_whitespace) {
        return Err("cmux passwords can't contain spaces".into());
    }
    let mut o = sh.office.lock().await;
    o.p.cmux_password = password.clone();
    o.save();
    drop(o);
    // Check it straight away so Settings shows whether it worked.
    let access = match cmux::socket_path() {
        Some(_) => cmux::ping(&password).await.err().map(|e| e.to_string()),
        None => None,
    };
    sh.office.lock().await.live.cmux_access = access;
    sh.nudge();
    Ok(())
}

#[tauri::command]
pub async fn mark_seen(sh: State<'_, Shared>, agent_id: String) -> Res<()> {
    sh.change(|o| {
        let at = o.agent(&agent_id).map(|a| a.updated_at).unwrap_or(0);
        o.p.seen.insert(agent_id, at);
    })
    .await;
    Ok(())
}

/// Puts an agent's latest news back to unread, so it waits in "Needs you" or "Finished" for later.
#[tauri::command]
pub async fn mark_unread(sh: State<'_, Shared>, agent_id: String) -> Res<()> {
    sh.change(|o| {
        let at = o.agent(&agent_id).map(|a| a.updated_at).unwrap_or(0);
        if at > 0 {
            o.p.seen.insert(agent_id, at - 1);
        }
    })
    .await;
    Ok(())
}

#[tauri::command]
pub async fn work(sh: State<'_, Shared>, agent_id: String) -> Res<Vec<transcript::WorkEvent>> {
    let path = sh
        .office
        .lock()
        .await
        .agent(&agent_id)
        .and_then(|a| a.transcript)
        .ok_or("This agent hasn't written anything yet")?;
    tauri::async_runtime::spawn_blocking(move || transcript::read_work(&path, 4))
        .await
        .map_err(err)?
        .map_err(err)
}

/// Stops what you set going: a message still waiting its turn is taken back (the agent keeps
/// working), otherwise the agent's turn is interrupted, as Escape does in the terminal.
#[tauri::command]
pub async fn stop_agent(sh: State<'_, Shared>, agent_id: String) -> Res<String> {
    if agent_id.starts_with("cmux:") {
        press_escape(&sh, &agent_id).await.map_err(err)?;
        return Ok("stopped".into());
    }
    let screen = read_screen(&agent_id).await.map_err(err)?;
    if !orca::has_queued(&screen) {
        press_escape(&sh, &agent_id).await.map_err(err)?;
        return Ok("stopped".into());
    }
    // Up brings every queued message back into the box; then clear it a line at a time
    // (Ctrl-U empties a line, Backspace joins it to the one above).
    send_keys(&agent_id, "\u{1b}[A").await.map_err(err)?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let lines = orca::message_box(&read_screen(&agent_id).await.map_err(err)?).len();
    send_keys(&agent_id, &"\u{15}\u{7f}".repeat((lines + 2).min(80))).await.map_err(err)?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let left = orca::message_box(&read_screen(&agent_id).await.map_err(err)?);
    if !left.is_empty() {
        return Err(format!("Took your message back, but couldn't clear it from the box. Open the terminal to delete it: {}", brief::clip(&left.join(" "), 80)));
    }
    Ok("unqueued".into())
}

/// Every helper the agent has started this session, running ones first.
#[tauri::command]
pub async fn helpers(sh: State<'_, Shared>, agent_id: String) -> Res<Vec<transcript::Helper>> {
    let mut o = sh.office.lock().await;
    let path = o.agent(&agent_id).and_then(|a| a.transcript).ok_or("This agent hasn't written anything yet")?;
    let tail = transcript::read_last(&path, 400_000).map_err(err)?;
    Ok(match o.live.subagents.list(&path, &tail) {
        Some(all) => all,
        None => transcript::running_helpers(&tail),
    })
}

/// One helper's own thread: what it was asked and what it did.
#[tauri::command]
pub async fn helper_work(sh: State<'_, Shared>, agent_id: String, helper_id: String) -> Res<Vec<transcript::WorkEvent>> {
    let path = sh.office.lock().await.agent(&agent_id).and_then(|a| a.transcript).ok_or("This agent hasn't written anything yet")?;
    let thread = transcript::helper_path(&path, &helper_id).ok_or("That helper's thread isn't there")?;
    tauri::async_runtime::spawn_blocking(move || transcript::read_helper_work(&thread))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub async fn links(sh: State<'_, Shared>, agent_id: String) -> Res<links::Links> {
    let agent = sh.office.lock().await.agent(&agent_id);
    let Some(path) = agent.and_then(|a| a.transcript) else { return Ok(links::Links::default()) };
    tauri::async_runtime::spawn_blocking(move || links::read_links(&path))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub fn open_link(app: AppHandle, url: String) -> Res<()> {
    // Web links, or a preview running on this Mac; nothing else leaves the app.
    let local = ["http://localhost", "http://127.0.0.1", "http://0.0.0.0"]
        .iter()
        .any(|p| url.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/'])));
    let url = url.replacen("http://0.0.0.0", "http://localhost", 1);
    if !(url.starts_with("https://") || local) || url.contains(char::is_whitespace) {
        return Err("Only https links and previews on this Mac open from here".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachments_keep_a_safe_name() {
        let dir = std::env::temp_dir().join(format!("ao-att-{}", uuid::Uuid::new_v4()));
        let p = store_attachment(&dir, "../../etc/Plan 2027.md", b"hi").unwrap();
        assert!(p.starts_with(dir.to_str().unwrap()) && p.ends_with("/Plan 2027.md"));
        assert!(store_attachment(&dir, ".env", b"x").unwrap().ends_with("/env"));
        assert_eq!(own_attachments(&dir, vec![p.clone()]).unwrap(), vec![p]);
        assert!(own_attachments(&dir, vec!["/etc/hosts".into()]).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
