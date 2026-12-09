mod brief;
mod cmux;
mod commands;
mod contract;
mod cos;
mod hooks;
mod launch;
mod links;
mod mcp;
mod office;
mod orca;
mod poll;
mod pty;
mod screens;
mod skills;
mod status;
mod terminal;
mod transcript;
mod usage;

use office::Office;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{Mutex, Notify};

#[derive(Clone)]
pub struct Shared {
    /// None only in tests, which run without a window.
    app: Option<AppHandle>,
    office: Arc<Mutex<Office>>,
    kick: Arc<Notify>,
    force_terminals: Arc<AtomicBool>,
    force_structure: Arc<AtomicBool>,
}

impl Shared {
    fn new(app: Option<AppHandle>, office: Office) -> Self {
        Shared {
            app,
            office: Arc::new(Mutex::new(office)),
            kick: Arc::new(Notify::new()),
            force_terminals: Arc::new(AtomicBool::new(false)),
            force_structure: Arc::new(AtomicBool::new(false)),
        }
    }

    fn nudge(&self) {
        self.force_terminals.store(true, Ordering::Relaxed);
        self.kick.notify_one();
    }

    /// Changes the office, saves it, and shows the change straight away.
    async fn change<T>(&self, f: impl FnOnce(&mut Office) -> T) -> T {
        let mut o = self.office.lock().await;
        let out = f(&mut o);
        o.save();
        drop(o);
        self.nudge();
        out
    }
}

type Res<T> = Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn show_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Quits, but first asks while agents in the office's own terminals are mid-task, since
/// quitting stops them. They all come back on the next launch.
fn request_quit(app: &AppHandle) {
    let sh = app.state::<Shared>().inner().clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let busy = commands::busy_names(&*sh.office.lock().await, true);
        if busy.is_empty() {
            app.exit(0);
        } else {
            show_window(&app);
            let _ = app.emit("confirm-quit", busy);
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Screens agents build, sandboxed: see screens.rs.
        .register_uri_scheme_protocol("screen", |ctx, req| match ctx.app_handle().path().app_data_dir() {
            Ok(d) => screens::serve(&d, req.uri().path()),
            Err(_) => screens::not_found(),
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let office = Office::load(app.path().app_data_dir()?);
            office.write_contracts()?;
            let _ = screens::write_kit(&office.data_dir);
            let sh = Shared::new(Some(app.handle().clone()), office);
            app.manage(sh.clone());
            app.set_menu(menu(app.handle())?)?;
            tauri::async_runtime::spawn(poll::poll(app.handle().clone(), sh));
            Ok(())
        })
        .on_menu_event(|app, e| {
            if e.id() == "quit" {
                request_quit(app);
            }
        })
        // Closing the window hides it, so agents in the office's own terminals keep working.
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::delegate,
            commands::choose_route,
            commands::dismiss_request,
            commands::dismiss_error,
            commands::answer_request,
            commands::answer_ask,
            commands::brief_now,
            commands::dismiss_brief_item,
            commands::rename_session,
            commands::resume_session,
            commands::forget_session,
            commands::mcp_sign_in,
            commands::mcp_add,
            commands::mcp_reconnect,
            commands::cancel_request,
            commands::spawn_agent,
            commands::message_agent,
            commands::remove_agent,
            commands::open_terminal,
            commands::skills,
            commands::refresh_usage,
            commands::switch_account,
            commands::install_hooks,
            commands::uninstall_hooks,
            commands::set_host,
            commands::set_cmux_password,
            commands::rename_cos,
            commands::add_room,
            commands::rename_room,
            commands::reset_agent,
            commands::set_notifications,
            commands::set_dream_house,
            commands::save_attachment,
            commands::import_attachment,
            commands::set_room_hidden,
            commands::move_room,
            commands::mark_seen,
            commands::mark_unread,
            commands::work,
            commands::helpers,
            commands::helper_work,
            commands::stop_agent,
            commands::links,
            commands::open_link,
            commands::terminal_attach,
            commands::terminal_detach,
            commands::terminal_write,
            commands::terminal_resize,
            commands::terminal_dismiss,
            commands::claude_sign_in,
            commands::set_claude_path,
            commands::quit_app
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Agent Office")
        .run(|app, event| match event {
            // Clicking the Dock icon brings a hidden window back.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => show_window(app),
            tauri::RunEvent::Exit => pty::close_all(),
            _ => {}
        });
}

/// The app menu, with Quit going through `request_quit` so it can ask first.
fn menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem as P, Submenu};
    let quit = MenuItem::with_id(app, "quit", "Quit Agent Office", true, Some("CmdOrCtrl+Q"))?;
    let app_menu = Submenu::with_items(
        app,
        "Agent Office",
        true,
        &[&P::about(app, Some("About Agent Office"), None)?, &P::separator(app)?, &P::hide(app, None)?, &P::hide_others(app, None)?, &P::show_all(app, None)?, &P::separator(app)?, &quit],
    )?;
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[&P::undo(app, None)?, &P::redo(app, None)?, &P::separator(app)?, &P::cut(app, None)?, &P::copy(app, None)?, &P::paste(app, None)?, &P::select_all(app, None)?],
    )?;
    let window = Submenu::with_items(app, "Window", true, &[&P::minimize(app, None)?, &P::close_window(app, None)?])?;
    Menu::with_items(app, &[&app_menu, &edit, &window])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::{Host, Managed};
    use std::time::Duration;

    /// A hire in the office's own terminals, in a folder Claude hasn't been trusted with: the
    /// task waits while Claude asks, then goes in once you've answered. Runs real Claude Code
    /// (one short message on your plan): `cargo test hire_end_to_end -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn hire_end_to_end() {
        let base = std::env::temp_dir().join(format!("ao-e2e-{}", uuid::Uuid::new_v4()));
        let room = base.join("room");
        std::fs::create_dir_all(&room).unwrap();
        let room = room.canonicalize().unwrap().display().to_string();
        let mut office = Office::load(base.join("data"));
        office.p.host = "builtin".into();
        office.p.cos_name = "Raggy".into();
        office.p.folders = vec![room.clone()];
        office.live.claude = pty::find_claude("");
        office.write_contracts().unwrap();
        office.pick_host();
        assert_eq!(office.live.host, Host::Builtin);
        let sh = Shared::new(None, office);
        let tick = || async {
            let mut o = sh.office.lock().await;
            o.refresh_hooks();
            o.sync_builtin();
            o.reconcile();
            o.refresh_helpers();
            o.take_due_commands()
        };
        let task = "Reply with just the word OK, then your brief.";
        let id = launch::spawn(&sh, &format!("dir:{room}"), None, "worker", Some(task.into()), None, None).await.unwrap();
        tick().await;
        {
            let o = sh.office.lock().await;
            let a = o.agents().into_iter().find(|a| a.id == id).unwrap();
            eprintln!("before trusting: {} {:?}", a.state, a.brief.as_ref().map(|b| &b.headline));
            assert_eq!(a.state, "needs_you", "Claude asking to trust the folder needs you");
            assert_eq!(o.live.later.get(&id).map(|l| l.len()), Some(1), "the task waits");
        }
        // You open the terminal and trust the folder: down to "Yes", then Return.
        for _ in 0..40 {
            if pty::screen(&id).iter().any(|l| l.trim_start().starts_with("❯") && l.contains("Yes")) {
                break;
            }
            pty::write(&id, b"\x1b[B").unwrap();
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        pty::write(&id, b"\r").unwrap();
        let mut done = None;
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            for (to, cmds) in tick().await {
                for c in cmds {
                    terminal::send_to(&sh, &to, &c).await.unwrap();
                }
            }
            let o = sh.office.lock().await;
            let a = o.agents().into_iter().find(|a| a.id == id).unwrap();
            if a.state == "done" {
                done = Some(a);
                break;
            }
        }
        let a = done.expect("the agent finished");
        eprintln!("finished: {} {:?} task={:?} prompt={:?}", a.name, a.brief.as_ref().map(|b| &b.headline), a.task, a.prompt);
        assert_eq!(a.prompt.as_deref(), Some(task));
        let m = sh.office.lock().await.p.managed.get(&id).cloned().unwrap();
        assert!(transcript::path_for(&m.cwd, &m.session_id).exists(), "resuming will find its session");

        // You quit; on the next launch the same agent comes back in its own session.
        pty::close(&id);
        for _ in 0..40 {
            if !pty::alive(&id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        launch::resume_builtin(&mut *sh.office.lock().await);
        assert!(pty::alive(&id), "started again under the same id");
        let mut back = None;
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            tick().await;
            let o = sh.office.lock().await;
            if pty::ready(&pty::screen(&id)) {
                back = o.agents().into_iter().find(|a| a.id == id);
                break;
            }
        }
        let back = back.expect("the agent is back at its desk");
        eprintln!("back: {} {} prompt={:?}", back.name, back.state, back.prompt);
        assert_eq!(back.name, a.name);
        assert!(pty::screen(&id).iter().any(|l| l.contains("Reply with just the word OK")), "with its conversation");
        pty::close(&id);
        std::fs::remove_dir_all(&base).ok();
    }

    /// Showing another app, the office keeps agents in its own terminals in view as names, and a
    /// new chief of staff there replaces one left running in them.
    #[tokio::test]
    async fn built_in_agents_out_of_sight() {
        let base = std::env::temp_dir().join(format!("ao-away-{}", uuid::Uuid::new_v4()));
        let worker = format!("{}away-w-{}", pty::PREFIX, uuid::Uuid::new_v4());
        let cos = format!("{}away-c-{}", pty::PREFIX, uuid::Uuid::new_v4());
        for id in [&worker, &cos] {
            let argv = vec!["/bin/cat".to_string()];
            pty::spawn(pty::Spawn { id: id.clone(), argv, cwd: std::env::temp_dir().display().to_string(), env: vec![], utility: false }).unwrap();
        }
        let mut office = Office::load(base.clone());
        office.p.cos_name = "Penny".into();
        office.p.names.insert(worker.clone(), "Jude".into());
        office.p.cos_handle = Some(cos.clone());
        office.p.managed.insert(cos.clone(), Managed { role: "cos".into(), ..Default::default() });
        office.live.host = Host::Builtin;
        assert!(office.hidden_builtin().is_empty(), "in view on Built-in");
        office.live.host = Host::Cmux;
        // Other tests run terminals of their own at the same time; only these two count here.
        let mut names: Vec<String> = office.hidden_builtin().into_iter().filter(|(id, _)| *id == worker || *id == cos).map(|(_, n)| n).collect();
        names.sort();
        assert_eq!(names, ["Jude", "Penny"]);
        let sh = Shared::new(None, office);
        // cmux has no hook here, so the new chief of staff can't start; the old one still goes.
        assert!(cos::ensure_cos(&sh).await.is_err());
        for _ in 0..40 {
            if !pty::alive(&cos) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!pty::alive(&cos), "the old chief of staff is closed");
        assert!(pty::alive(&worker), "workers keep going");
        let o = sh.office.lock().await;
        assert!(o.p.cos_handle.is_none() && !o.p.managed.contains_key(&cos));
        drop(o);
        pty::close(&worker);
        std::fs::remove_dir_all(&base).ok();
    }

}
