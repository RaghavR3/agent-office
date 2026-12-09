//! The chief of staff: hand-offs going to it, what it routes back, and its rundowns.

use crate::launch::spawn;
use crate::office::{self, host_of, now_ms, with_files, Action, Host, HQ};
use crate::terminal::send_to;
use crate::{err, pty, Shared};
use std::time::Duration;

pub(crate) async fn ensure_cos(sh: &Shared) -> anyhow::Result<String> {
    {
        let mut o = sh.office.lock().await;
        if let Some(h) = o.cos_alive() {
            return Ok(h);
        }
        // One left in the office's own terminals while the office shows another app has nothing
        // worth keeping; the new one replaces it rather than leaving it running out of sight.
        if let Some(old) = o.p.cos_handle.clone().filter(|h| host_of(h) == Host::Builtin && o.live.host != Host::Builtin) {
            pty::close(&old);
            o.p.managed.remove(&old);
            o.p.cos_handle = None;
            o.save();
        }
    }
    spawn(sh, HQ, None, "cos", None, None, None).await
}

pub(crate) async fn send_to_cos(sh: &Shared, request_id: String, text: Option<String>) {
    let result = async {
        let handle = ensure_cos(sh).await?;
        let msg = match text {
            Some(t) => t,
            None => sh.office.lock().await.cos_message(&request_id),
        };
        {
            let mut o = sh.office.lock().await;
            if let Some(r) = o.request_mut(&request_id) {
                r.state = "sent".into();
                r.sent_at = now_ms();
            }
            o.save();
        }
        send_to(sh, &handle, &msg).await
    }
    .await;
    if let Err(e) = result {
        let mut o = sh.office.lock().await;
        let cos = o.cos_name();
        if let Some(r) = o.request_mut(&request_id) {
            r.state = "failed".into();
            r.result = Some(format!("Couldn't reach {cos}: {e}"));
        }
        o.save();
    }
    sh.nudge();
}

pub(crate) async fn run_action(sh: Shared, action: Action) {
    let Action::Dispatch { request, room, area, agent, task } = action;
    let (target, cos, task) = {
        let o = sh.office.lock().await;
        let cos = o.cos_name();
        let files = o.p.requests.iter().find(|r| r.id == request).map(|r| r.files.clone()).unwrap_or_default();
        let task = with_files(&task, &files);
        let found = o
            .rooms()
            .into_iter()
            .find(|r| r.name.eq_ignore_ascii_case(room.trim()) || r.original.eq_ignore_ascii_case(room.trim()) || r.id == room);
        let target = found.map(|r| {
            let reuse = o
                .agents()
                .into_iter()
                .find(|a| {
                    a.room_id == r.id
                        && a.role == "worker"
                        && a.name.eq_ignore_ascii_case(agent.trim())
                        && matches!(a.state.as_str(), "idle" | "done" | "needs_you")
                })
                .map(|a| (a.id, a.name));
            let area_id = r.areas.iter().find(|a| a.name.eq_ignore_ascii_case(area.trim())).map(|a| a.id.clone());
            (r, reuse, area_id)
        });
        (target, cos, task)
    };
    let outcome: Result<(String, String), String> = match target {
        None => Err(format!("{cos} picked a room that isn't in the office: {room}")),
        Some((r, Some((id, name)), _)) => send_to(&sh, &id, &task)
            .await
            .map(|_| (id, format!("Sent to {name} in {}", r.name)))
            .map_err(err),
        Some((r, None, area_id)) => match spawn(&sh, &r.id, area_id.as_deref(), "worker", Some(task.clone()), None, None).await {
            Ok(id) => {
                let name = sh.office.lock().await.p.names.get(&id).cloned().unwrap_or_default();
                Ok((id, format!("Sent to {name} in {}", r.name)))
            }
            Err(e) => Err(e.to_string()),
        },
    };
    let mut o = sh.office.lock().await;
    if let Some(req) = o.request_mut(&request) {
        match outcome {
            Ok((id, text)) => {
                req.state = "routed".into();
                req.result = Some(text);
                req.agent_id = Some(id);
            }
            Err(e) => {
                req.state = "failed".into();
                req.result = Some(e);
            }
        }
    }
    o.save();
    drop(o);
    sh.nudge();
}

/// At most once an hour, and only if something changed, asks the chief of staff for a rundown:
/// what needs you, what's stuck, and what one agent should know from another. Refresh asks now.
pub(crate) async fn maybe_brief(sh: &Shared) {
    let msg = {
        let mut o = sh.office.lock().await;
        let (key, text, attention) = o.rundown();
        let now = now_ms();
        if key != o.live.brief_seen.0 {
            o.live.brief_seen = (key.clone(), now);
        }
        let forced = o.live.brief_now;
        let settled = now - o.live.brief_seen.1 > 15_000;
        let routing = o.routing();
        let awaiting = o.p.briefing_pending && now - o.p.briefing_sent_at < 120_000;
        if attention == 0 {
            // Nothing needs you: say so without asking anyone.
            o.live.brief_now = false;
            if o.p.briefing.as_ref().is_none_or(|b| !b.items.is_empty()) {
                o.p.briefing = Some(office::Briefing { summary: "Nothing needs you right now.".into(), items: vec![], at: now });
                o.p.briefing_key = key;
                o.save();
            }
            None
        } else if routing || awaiting || !(forced || (key != o.p.briefing_key && settled && now - o.p.briefing_sent_at > 3_600_000)) {
            None
        } else {
            o.live.brief_now = false;
            o.p.next_brief += 1;
            let id = format!("b{}", o.p.next_brief);
            o.p.briefing_key = key;
            o.p.briefing_sent_at = now;
            o.p.briefing_pending = true;
            o.p.briefs_since_clear += 1;
            let clear = o.p.briefs_since_clear > 15;
            if clear {
                o.p.briefs_since_clear = 0;
            }
            o.save();
            Some((format!("Briefing {id}:\n{text}"), clear))
        }
    };
    let Some((msg, clear)) = msg else { return };
    let s = sh.clone();
    tauri::async_runtime::spawn(async move {
        let sent = async {
            let cos = ensure_cos(&s).await?;
            // Each rundown carries the whole picture, so old ones can go to keep the session small.
            if clear {
                send_to(&s, &cos, "/clear").await?;
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            send_to(&s, &cos, &msg).await
        }
        .await;
        if sent.is_err() {
            s.office.lock().await.p.briefing_pending = false;
        }
    });
}
