//! Starting Claude Code: agents and the chief of staff in their rooms, and one-off commands like
//! signing in to a server.

use crate::office::{host_of, now_ms, sh_quote, sh_words, Host, Managed, Office, Pending, HQ};
use crate::terminal::{claude_up, focus_agent, send_to, type_line, wait_ready};
use crate::{cmux, hooks, orca, pty, screens, transcript, Shared};

/// Claude's arguments for an agent. Every value is generated here; the task text is typed into
/// Claude afterwards, never put on a command line.
fn claude_args(role: &str, start: [String; 2], contract: &str, attachments: &str, screens: &str, name: &str) -> Vec<String> {
    let mut args: Vec<String> = start.into();
    if role == "cos" {
        args.extend(["--model", "sonnet", "--permission-mode", "auto", "--tools", "", "--strict-mcp-config", "--append-system-prompt-file", contract].map(String::from));
    } else {
        args.extend(worker_flags(contract, attachments, screens));
    }
    args.extend(["-n".into(), name.into()]);
    args
}

/// The settings every worker starts with, so one restarted on another account keeps them.
pub(crate) fn worker_flags(contract: &str, attachments: &str, screens: &str) -> Vec<String> {
    ["--permission-mode", "auto", "--append-system-prompt-file", contract, "--add-dir", attachments, screens, "--disallowedTools", "AskUserQuestion"].map(String::from).into()
}

/// Starts Claude in one of the office's own terminals, with the office's hook and status line.
fn start_builtin(o: &Office, handle: &str, cwd: &str, args: Vec<String>, screens: Option<&std::path::Path>) -> anyhow::Result<()> {
    let claude = o.live.claude.clone().ok_or_else(|| anyhow::anyhow!("Claude Code isn't installed, or isn't where the office looks. Set its path in Settings"))?;
    let mut argv = vec![claude.display().to_string()];
    argv.extend(args);
    argv.extend(["--settings".to_string(), hooks::session_settings()]);
    let mut env = vec![("AGENT_OFFICE_TERMINAL".to_string(), handle.to_string())];
    if let Some(dir) = screens {
        env.push((screens::ENV.into(), dir.display().to_string()));
    }
    if let Some(theirs) = hooks::your_status_line() {
        env.push(("AGENT_OFFICE_STATUSLINE".into(), theirs));
    }
    pty::spawn(pty::Spawn { id: handle.into(), argv, cwd: cwd.into(), env, utility: false })
}

/// Starts again every agent that was running in the office's own terminals when the app last
/// quit, each in its own session, under the same id, so it keeps its name and desk.
pub(crate) fn resume_builtin(o: &mut Office) {
    o.live.builtin_resumed = true;
    let contract = |role: &str| o.contract_path(role).display().to_string();
    let attachments = o.attachments_dir().display().to_string();
    let screens_root = screens::root(&o.data_dir).display().to_string();
    let todo: Vec<(String, Managed, String, String)> = o
        .p
        .managed
        .iter()
        .filter(|(h, m)| host_of(h) == Host::Builtin && !pty::alive(h) && uuid::Uuid::parse_str(&m.session_id).is_ok())
        // A chief of staff only comes back if it's still the one.
        .filter(|(h, m)| m.role != "cos" || o.p.cos_handle.as_deref() == Some(h.as_str()))
        .map(|(h, m)| {
            let name = if m.role == "cos" {
                o.cos_name()
            } else {
                o.p.session_names.get(h).or_else(|| o.p.names.get(h)).cloned().unwrap_or_else(|| "Agent".into())
            };
            (h.clone(), m.clone(), name, contract(&m.role))
        })
        .collect();
    for (h, m, name, contract) in todo {
        let had_turns = transcript::path_for(&m.cwd, &m.session_id).exists();
        let flag = if had_turns { "--resume" } else { "--session-id" };
        let args = claude_args(&m.role, [flag.into(), m.session_id.clone()], &contract, &attachments, &screens_root, &name);
        let screens = (m.role != "cos").then(|| screens::agent_dir(&o.data_dir, o.p.names.get(&h).unwrap_or(&name)));
        match start_builtin(o, &h, &m.cwd, args, screens.as_deref()) {
            // One that never got going (it was waiting on you to trust its folder, say) still has
            // its task to do.
            Ok(()) if !had_turns => {
                if let Some(t) = m.task.clone().filter(|t| !t.trim().is_empty()) {
                    o.live.later.entry(h.clone()).or_default().push(t);
                }
            }
            Ok(()) => {}
            Err(e) => o.live.error = Some(format!("Couldn't bring {name} back: {e}")),
        }
    }
}

/// Opens a new Claude Code session for a room in the terminal app. Every value in the command
/// line is generated here; the task text is typed into Claude afterwards, never through a shell.
pub(crate) async fn spawn(
    sh: &Shared,
    room_id: &str,
    area_id: Option<&str>,
    role: &str,
    task: Option<String>,
    resume: Option<(String, String)>,
    desk: Option<u32>,
) -> anyhow::Result<String> {
    // A saved session comes back with its own id and name; anything else starts fresh.
    let session_id = resume.as_ref().map(|(id, _)| id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let start = match &resume {
        Some((id, _)) => ["--resume".to_string(), id.clone()],
        None => ["--session-id".to_string(), session_id.clone()],
    };
    let pending_id = format!("pending-{session_id}");
    let (selector, cwd, name, args, host, password, screens) = {
        let mut o = sh.office.lock().await;
        let host = o.live.host;
        if host == Host::Cmux && !o.live.hooks_installed {
            anyhow::bail!("Install the status hook in Settings first, so the office can see agents in cmux");
        }
        let room = if role == "cos" {
            o.hq_room()
        } else {
            o.rooms().into_iter().find(|r| r.id == room_id)
        }
        .ok_or_else(|| anyhow::anyhow!("That room isn't there any more"))?;
        // An area is one of the room's named Orca workspaces; the agent starts in that folder.
        let area = area_id.and_then(|id| room.areas.iter().find(|a| a.id == id)).cloned();
        let name = if role == "cos" { o.cos_name() } else { o.pick_name() };
        let contract = o.contract_path(role).display().to_string();
        let attachments = o.attachments_dir().display().to_string();
        let shown = if role == "cos" { &name } else { resume.as_ref().map(|(_, n)| n).unwrap_or(&name) };
        let args = claude_args(role, start, &contract, &attachments, &screens::root(&o.data_dir).display().to_string(), shown);
        let screens = (role != "cos").then(|| screens::hire_dir(&o.data_dir, &name, &room.name));
        o.live.pending.push(Pending {
            id: pending_id.clone(),
            name: name.clone(),
            room_id: if role == "cos" { HQ.into() } else { room.id.clone() },
            role: role.into(),
            area: area.as_ref().map(|a| a.name.clone()),
            handle: None,
            desk,
            since: now_ms(),
        });
        let password = o.p.cmux_password.clone();
        match area {
            Some(a) => (format!("id:{}", a.id), a.path, name, args, host, password, screens),
            None => (room.selector, room.path, name, args, host, password, screens),
        }
    };
    sh.nudge();

    // The leading space is for shells that ask something as they start: oh-my-zsh's "update?
    // [Y/n]" reads a single key, which would otherwise be the c of claude.
    let env = screens.as_ref().map(|d| format!("{}={} ", screens::ENV, sh_quote(&d.display().to_string()))).unwrap_or_default();
    let command = format!(" {env}claude {}", sh_words(&args));
    let created = match host {
        Host::Orca => orca::create_terminal(&selector, &command, &name).await.map(|h| (h, None)),
        Host::Cmux => cmux::create(&cwd, &command, &name, &password).await.map(|(ws, surface)| (format!("cmux:{surface}"), Some(ws))),
        Host::Builtin => {
            let handle = format!("{}{}", pty::PREFIX, uuid::Uuid::new_v4());
            start_builtin(&*sh.office.lock().await, &handle, &cwd, args, screens.as_deref()).map(|_| (handle, None))
        }
    };
    {
        let mut o = sh.office.lock().await;
        match &created {
            Ok((h, _)) => o.live.pending.iter_mut().filter(|p| p.id == pending_id).for_each(|p| p.handle = Some(h.clone())),
            Err(_) => o.live.pending.retain(|p| p.id != pending_id),
        }
        if let Ok((handle, workspace)) = &created {
            if role == "cos" {
                o.p.cos_handle = Some(handle.clone());
            } else {
                o.p.names.insert(handle.clone(), name.clone());
            }
            if let Some((_, saved_name)) = &resume {
                o.p.session_names.insert(handle.clone(), saved_name.clone());
            }
            if let Some(d) = desk {
                o.p.desks.insert(handle.clone(), d);
            }
            o.p.managed.insert(
                handle.clone(),
                Managed {
                    session_id: session_id.clone(),
                    role: role.into(),
                    task: task.clone(),
                    created_at: now_ms(),
                    cwd,
                    workspace: workspace.clone(),
                    incarnation: None,
                },
            );
            o.live.starting.insert(handle.clone());
            o.save();
        }
    }
    sh.nudge();
    let (handle, _) = created?;

    // Typed into a shell, the launch can be mangled by whatever the shell does first. Check
    // Claude really started, and never type the task into a shell. If the shell ran a mangled
    // command and is back at its prompt, type it once more; if it's still waiting on something
    // else, leave it for you, so the command can't arrive twice.
    if matches!(host_of(&handle), Host::Orca | Host::Cmux) && !claude_up(sh, &handle, &session_id, 25).await {
        let failed = host_of(&handle) == Host::Orca
            && orca::read_screen(&handle)
                .await
                .is_ok_and(|s| !s.iter().any(|l| l.trim_start().starts_with("──")) && s.iter().any(|l| l.contains("command not found")));
        if !(failed && type_line(sh, &handle, &command).await.is_ok() && claude_up(sh, &handle, &session_id, 25).await) {
            let mut o = sh.office.lock().await;
            o.live.starting.remove(&handle);
            o.live.pending.retain(|p| p.id != pending_id);
            drop(o);
            sh.nudge();
            anyhow::bail!("{name} didn't start: Claude isn't running in their terminal. Open it to see what the shell says, then remove {name} and hire again.");
        }
    }

    // Claude needs a moment to draw its prompt before it can take input.
    let ready = wait_ready(sh, &handle, &session_id).await;
    let sent = match &task {
        Some(t) if !t.trim().is_empty() && ready => send_to(sh, &handle, t).await,
        // Claude needs you first (to trust the folder, say); the task goes in once it's free.
        Some(t) if !t.trim().is_empty() => {
            sh.office.lock().await.live.later.entry(handle.clone()).or_default().push(t.clone());
            Ok(())
        }
        _ => Ok(()),
    };
    sh.office.lock().await.live.starting.remove(&handle);
    sh.nudge();
    sent?;
    Ok(handle)
}

/// Opens a terminal in HQ for a one-off Claude command, like signing in to a server. It isn't an
/// agent: the office leaves it off the floor, and it closes itself when the command succeeds.
pub(crate) async fn open_utility(sh: &Shared, args: &[String], title: &str, server: &str, room_id: Option<&str>) -> anyhow::Result<()> {
    let (host, room, password, claude) = {
        let o = sh.office.lock().await;
        let room = room_id.and_then(|id| o.rooms().into_iter().find(|r| r.id == id)).or_else(|| o.hq_room());
        (o.live.host, room.ok_or_else(|| anyhow::anyhow!("There's no folder to open a terminal in"))?, o.p.cmux_password.clone(), o.live.claude.clone())
    };
    let command = format!("claude {} && exit", sh_words(args));
    let handle = match host {
        Host::Orca => orca::create_terminal(&room.selector, &command, title).await?,
        Host::Cmux => format!("cmux:{}", cmux::create(&room.path, &command, title, &password).await?.1),
        Host::Builtin => {
            let claude = claude.ok_or_else(|| anyhow::anyhow!("Claude Code isn't installed, or isn't where the office looks"))?;
            let handle = format!("{}{}", pty::PREFIX, uuid::Uuid::new_v4());
            let argv = std::iter::once(claude.display().to_string()).chain(args.iter().cloned()).collect();
            pty::spawn(pty::Spawn { id: handle.clone(), argv, cwd: room.path.clone(), env: vec![], utility: true })?;
            handle
        }
    };
    if !server.is_empty() {
        sh.office.lock().await.live.signins.insert(handle.clone(), (server.to_string(), false));
    }
    // Bring it forward: the sign-in may ask for something, and if it fails the error is there.
    let _ = focus_agent(sh, &handle).await;
    sh.nudge();
    Ok(())
}
