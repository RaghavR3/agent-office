//! The loop that keeps the office in step with the terminal app, every half second or sooner
//! when something nudges it.

use crate::office::{now_ms, sticky, Host, Snapshot};
use crate::{cmux, cos, hooks, launch, mcp, orca, pty, terminal, usage, Shared};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

/// Tells you, with a macOS notification, when someone finishes or needs you. Only changes seen
/// while the office is open count, so opening the app never sets off a burst of old news.
struct Notifier {
    agents: HashMap<String, (String, i64)>,
    /// What each agent was last notified about, so the same news never goes out twice.
    told: HashMap<String, (String, String)>,
    asks: HashSet<String>,
    primed: bool,
}

impl Notifier {
    fn check(&mut self, app: &AppHandle, snap: &Snapshot) {
        let mut out: Vec<(String, String)> = vec![];
        for a in snap.agents.iter().filter(|a| a.role == "worker") {
            let now = (a.state.clone(), a.updated_at);
            let changed = self.agents.get(&a.id).is_some_and(|prev| prev.0 != now.0 || (now.1 - prev.1).abs() > 5_000);
            let headline = a.brief.as_ref().map(|b| b.headline.clone()).unwrap_or_default();
            if a.state == "working" {
                self.told.remove(&a.id);
            }
            let repeat = self.told.get(&a.id).is_some_and(|(s, h)| *s == a.state && *h == headline);
            if self.primed && changed && a.unread && !repeat {
                self.told.insert(a.id.clone(), (a.state.clone(), headline.clone()));
                match a.state.as_str() {
                    "needs_you" => out.push((format!("{} needs you", a.name), headline)),
                    "waiting" => out.push((format!("{} is waiting for your OK", a.name), headline)),
                    "done" => out.push((format!("{} finished", a.name), headline)),
                    _ => {}
                }
            }
            self.agents.insert(a.id.clone(), now);
        }
        for r in snap.requests.iter().filter(|r| r.state == "asking") {
            if self.asks.insert(r.id.clone()) && self.primed {
                out.push((format!("{} needs you", snap.cos_name), r.question.clone().unwrap_or_default()));
            }
        }
        // Wait for a snapshot with real data before treating anything as new.
        if !snap.agents.is_empty() {
            self.primed = true;
        }
        if !snap.notifications {
            return;
        }
        for (title, body) in out {
            let _ = app.notification().builder().title(title).body(body).show();
        }
    }
}

pub(crate) async fn poll(app: AppHandle, sh: Shared) {
    let mut tick: u64 = 0;
    let mut last = String::new();
    let mut notifier = Notifier { agents: HashMap::new(), told: HashMap::new(), asks: HashSet::new(), primed: false };
    loop {
        // Every few seconds: is cmux there and letting us in, and is our hook installed?
        if tick.is_multiple_of(10) {
            check_setup(&sh).await;
        }
        // Retry the structure every few seconds while Orca is away.
        if (tick.is_multiple_of(60) || sh.force_structure.swap(false, Ordering::Relaxed)) && !refresh_structure(&sh).await {
            tick = tick - tick % 60 + 54;
        }
        // Plan usage, every half minute. Orca refreshes it from Anthropic when its copy is old.
        if tick % 60 == 2 {
            usage_from_orca(&sh).await;
        }
        // Without Orca, usage comes from the status line of the office's own terminals.
        if tick % 10 == 3 {
            usage_from_status_line(&sh).await;
        }
        sync_terminals(&sh, tick.is_multiple_of(3)).await;

        let due = {
            let mut o = sh.office.lock().await;
            o.finish_signins();
            o.take_due_commands()
        };
        for (id, cmds) in due {
            let s = sh.clone();
            tauri::async_runtime::spawn(async move {
                for cmd in cmds {
                    let _ = terminal::send_to(&s, &id, &cmd).await;
                    tokio::time::sleep(Duration::from_millis(600)).await;
                }
            });
        }

        if tick % 4 == 1 {
            cos::maybe_brief(&sh).await;
        }
        // A chief of staff without the office's settings is closed straight away (it would do
        // the work itself), and whatever was waiting on it goes to a fresh one.
        let rogue = sh.office.lock().await.drop_untrusted_cos();
        if let Some(h) = rogue {
            let _ = terminal::close_agent(&sh, &h).await;
            let waiting: Vec<String> =
                sh.office.lock().await.p.requests.iter().filter(|r| r.state == "sent").map(|r| r.id.clone()).collect();
            // One after another, so they all go to the same new chief of staff.
            let s = sh.clone();
            tauri::async_runtime::spawn(async move {
                for id in waiting {
                    cos::send_to_cos(&s, id, None).await;
                }
            });
        }
        let outdated = sh.office.lock().await.retire_outdated_cos();
        if let Some(h) = outdated {
            let _ = terminal::close_agent(&sh, &h).await;
        }

        let (snap, actions) = {
            let mut o = sh.office.lock().await;
            o.live.status.refresh();
            o.refresh_helpers();
            o.refresh_mcp();
            o.refresh_stable();
            let actions = o.take_cos_reply();
            (o.snapshot(), actions)
        };
        for a in actions {
            tauri::async_runtime::spawn(cos::run_action(sh.clone(), a));
        }
        notifier.check(&app, &snap);
        if let Ok(json) = serde_json::to_string(&snap) && json != last {
            let _ = app.emit("snapshot", &snap);
            last = json;
        }

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            _ = sh.kick.notified() => {}
        }
        tick += 1;
    }
}

async fn check_setup(sh: &Shared) {
    let pw = sh.office.lock().await.p.cmux_password.clone();
    let cmux_up = cmux::socket_path().is_some();
    let access = if cmux_up { cmux::ping(&pw).await.err().map(|e| e.to_string()) } else { None };
    let hooks_on = hooks::installed();
    let mut o = sh.office.lock().await;
    o.live.cmux_up = cmux_up;
    o.live.cmux_access = access;
    o.live.hooks_installed = hooks_on;
    o.live.mcp_known = mcp::configured();
    o.live.claude = pty::find_claude(&o.p.claude_path);
    o.pick_host();
}

/// Orca's repos, workspaces and folders, which the rooms come from. Says whether Orca answered.
async fn refresh_structure(sh: &Shared) -> bool {
    let (repos, worktrees, folders) = tokio::join!(orca::list_repos(), orca::list_worktrees(), orca::list_folders());
    let mut o = sh.office.lock().await;
    let up = match (repos, worktrees, folders) {
        (Ok(r), Ok(w), Ok(f)) => {
            o.live.repos = r["repos"].as_array().cloned().unwrap_or_default();
            o.live.worktrees = w["worktrees"].as_array().cloned().unwrap_or_default();
            o.live.folders = f["folderWorkspaces"].as_array().cloned().unwrap_or_default();
            true
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            if o.live.host == Host::Orca {
                o.live.error = Some(e.to_string());
            }
            false
        }
    };
    o.live.orca_up = up;
    o.pick_host();
    o.refresh_descriptions();
    up
}

async fn usage_from_orca(sh: &Shared) {
    let (up, stale) = {
        let o = sh.office.lock().await;
        let at = o.live.usage.as_ref().and_then(|u| u.limits.as_ref()).map(|l| l.updated_at).unwrap_or(0);
        (o.live.orca_up, now_ms() - at > 180_000)
    };
    let fetched = if up { orca::accounts(stale).await.ok() } else { None };
    sh.office.lock().await.live.usage = fetched.map(|v| usage::parse(&v));
}

async fn usage_from_status_line(sh: &Shared) {
    let mut o = sh.office.lock().await;
    if o.live.orca_up {
        return;
    }
    let path = hooks::usage_path();
    let at = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    o.live.usage = at.and_then(|at| {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
        usage::from_status_line(&v, at)
    });
}

/// Reads who's in the terminal app: from Orca's terminal list every few ticks (or when nudged),
/// and from our hook every tick for cmux and the office's own terminals.
async fn sync_terminals(sh: &Shared, due: bool) {
    sh.office.lock().await.refresh_hooks();
    let host = sh.office.lock().await.live.host;
    let listed = if host == Host::Orca && (due || sh.force_terminals.swap(false, Ordering::Relaxed)) {
        Some(orca::list_terminals().await)
    } else {
        None
    };
    let mut o = sh.office.lock().await;
    match (host, listed) {
        (Host::Orca, None) => return,
        (Host::Orca, Some(Err(e))) => {
            o.live.error = Some(e.to_string());
            return;
        }
        (Host::Orca, Some(Ok(t))) => {
            o.live.terminals = t["terminals"].as_array().cloned().unwrap_or_default();
            o.live.status.refresh();
        }
        (Host::Cmux, _) => o.sync_cmux(),
        (Host::Builtin, _) => {
            if !o.live.builtin_resumed && o.live.claude.is_some() {
                launch::resume_builtin(&mut o);
            }
            o.sync_builtin();
        }
    }
    if o.live.error.as_deref().is_some_and(|e| !sticky(e)) {
        o.live.error = None;
    }
    o.reconcile();
}
