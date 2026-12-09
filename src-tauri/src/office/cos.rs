//! The chief of staff as the office sees it: whether the running one can be trusted, what it's
//! told, and what it routes back.

use super::*;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Route {
    #[serde(rename = "ref")]
    reference: String,
    action: String,
    room: String,
    agent: String,
    area: String,
    task: String,
    question: String,
    options: Vec<RouteOption>,
    text: String,
}

pub enum Action {
    Dispatch { request: String, room: String, area: String, agent: String, task: String },
}

impl Office {
    pub fn cos_alive(&self) -> Option<String> {
        let h = self.p.cos_handle.clone()?;
        let listed = self.live.terminals.iter().any(|t| t["handle"] == h.as_str());
        // A cmux session only shows up once it has started, so count one that's on its way.
        let arriving = self.live.pending.iter().any(|p| p.handle.as_deref() == Some(h.as_str()));
        (listed || arriving).then_some(h)
    }

    /// A chief of staff the office didn't start, or one Orca relaunched on its own: it has
    /// all of Claude's tools and none of its instructions, so it would do the work itself.
    pub fn untrusted_cos(&self) -> Option<String> {
        let h = self.cos_alive()?;
        if self.live.pending.iter().any(|p| p.handle.as_deref() == Some(h.as_str())) {
            return None;
        }
        let t = self.live.terminals.iter().find(|t| t["handle"] == h.as_str())?;
        let started_here = self.p.managed.get(&h).filter(|m| m.role == "cos");
        let relaunched = started_here
            .and_then(|m| m.incarnation.as_deref().zip(t["incarnationId"].as_str()))
            .is_some_and(|(was, now)| was != now);
        (started_here.is_none() || relaunched).then_some(h)
    }

    /// Whether the chief of staff has hand-offs in hand: waiting to go, sent, or being routed.
    pub fn routing(&self) -> bool {
        self.p.requests.iter().any(|r| matches!(r.state.as_str(), "queued" | "sent" | "routing"))
    }

    /// Lets go of a chief of staff the office can't trust (see `untrusted_cos`) and keeps its
    /// terminal off the floor. Returns its handle, to close.
    pub fn drop_untrusted_cos(&mut self) -> Option<String> {
        let h = self.untrusted_cos()?;
        self.p.cos_handle = None;
        self.p.ignored.push(h.clone());
        self.p.briefing_pending = false;
        self.save();
        Some(h)
    }

    /// A chief of staff started with older instructions steps aside when idle; the next hand-off
    /// or rundown starts a fresh one. Returns its handle, to close.
    pub fn retire_outdated_cos(&mut self) -> Option<String> {
        let alive = self.cos_alive();
        let busy = self.routing() || self.p.briefing_pending;
        if self.p.cos_contract == crate::contract::COS_VERSION || (alive.is_some() && busy) {
            return None;
        }
        self.p.cos_contract = crate::contract::COS_VERSION;
        if alive.is_some() {
            self.p.cos_handle = None;
        }
        self.save();
        alive
    }

    pub fn request_mut(&mut self, id: &str) -> Option<&mut CosRequest> {
        self.p.requests.iter_mut().find(|r| r.id == id)
    }

    pub fn cos_message(&self, request_id: &str) -> String {
        let Some(req) = self.p.requests.iter().find(|r| r.id == request_id) else {
            return String::new();
        };
        let agents = self.agents();
        let mut s = format!("Request {}:\n\"\"\"\n{}\n\"\"\"\n", req.id, req.text.trim());
        if !req.files.is_empty() {
            s += &format!("Attached files (Agent Office hands them to whoever takes it): {}\n", file_names(&req.files));
        }
        s += "\nRooms:\n";
        for room in self.rooms() {
            let d = self.live.descriptions.get(&room.id).cloned().unwrap_or_default();
            s += &format!("- {} ({}): {}\n", room.name, room.path, if d.is_empty() { "no description" } else { &d });
            if !room.areas.is_empty() {
                let names: Vec<&str> = room.areas.iter().map(|a| a.name.as_str()).collect();
                s += &format!("  areas: {}\n", names.join(", "));
            }
        }
        s += "\nAgents:\n";
        let workers: Vec<&AgentView> = agents.iter().filter(|a| a.role == "worker").collect();
        if workers.is_empty() {
            s += "- none yet\n";
        }
        let rooms = self.rooms();
        for a in workers {
            let room = rooms.iter().find(|r| r.id == a.room_id).map(|r| r.name.as_str()).unwrap_or("?");
            let topic = a.brief.as_ref().map(|b| b.headline.clone()).filter(|h| !h.is_empty()).unwrap_or(a.title.clone());
            let area = a.area.as_ref().map(|x| format!(" ({x})")).unwrap_or_default();
            s += &format!("- {}{} in {}: {} — {}\n", a.name, area, room, a.state, clip(&topic, 90));
        }
        s
    }

    /// Everything the chief of staff needs for a rundown, as plain lines, plus a key that only
    /// changes when something worth reporting does, and how many things need you.
    pub fn rundown(&self) -> (String, String, usize) {
        let rooms = self.rooms();
        let room_name = |id: &str| rooms.iter().find(|r| r.id == id).map(|r| r.name.clone()).unwrap_or_default();
        let mut key = String::new();
        let mut attention = 0;
        let mut s = String::from("Agents:\n");
        for a in self.agents().iter().filter(|a| a.role == "worker" && a.state != "starting") {
            let place = match &a.area {
                Some(area) => format!("{}, {area}", room_name(&a.room_id)),
                None => room_name(&a.room_id),
            };
            let on = if a.task.is_empty() { String::new() } else { format!(" on \"{}\"", clip(&a.task, 60)) };
            let headline = a.brief.as_ref().map(|b| b.headline.clone()).unwrap_or_default();
            let status = match a.state.as_str() {
                "needs_you" => {
                    attention += 1;
                    let mut l = format!("needs you: {headline}");
                    if let Some(qs) = &a.ask {
                        for q in qs.iter().take(3) {
                            let opts: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
                            l += &format!(" | Q: {} [{}]", clip(&q.question, 140), opts.join(" / "));
                        }
                    } else if let Some(b) = &a.brief {
                        for q in b.questions.iter().take(3) {
                            l += &format!(" | Q: {}", clip(&q.q, 140));
                            if !q.options.is_empty() {
                                l += &format!(" [{}]", q.options.join(" / "));
                            }
                        }
                    }
                    l
                }
                "waiting" => {
                    attention += 1;
                    format!("waiting for permission: {headline} {}", a.brief.as_ref().map(|b| b.points.join(" ")).unwrap_or_default())
                }
                "done" if a.unread => {
                    attention += 1;
                    format!("finished, not read yet: {headline}")
                }
                "done" => format!("finished, already read: {headline}"),
                "working" => format!("working{}", a.activity.as_ref().map(|x| format!(": {x}")).unwrap_or_default()),
                _ => "free".into(),
            };
            let helpers = if a.helpers.is_empty() { String::new() } else { format!(" ({} helpers running)", a.helpers.len()) };
            s += &format!("- {} ({place}){on}: {}{helpers}\n", a.name, clip(status.trim(), 600));
            // Working agents change every second; only what they'd be reported for counts.
            let at = if matches!(a.state.as_str(), "needs_you" | "waiting" | "done") { a.updated_at } else { 0 };
            key += &format!("{}:{}:{}:{at}|", a.id, a.state, a.unread);
        }
        // Only servers that fail when used. One nobody has signed in to is left out: an agent
        // that needs it says so, and the Connections panel lists them.
        let failing: Vec<&crate::mcp::Server> = self.live.mcp_servers.iter().filter(|m| matches!(m.status.as_str(), "failed" | "error")).collect();
        if !failing.is_empty() {
            s += "\nConnections (MCP servers) failing when agents use them:\n";
            for m in failing {
                attention += 1;
                let who = if m.waiting.is_empty() { String::new() } else { format!(" (hit by {})", m.waiting.join(", ")) };
                s += &format!("- {}: {}{who}\n", m.name, m.detail.clone().unwrap_or_else(|| "couldn't connect".into()));
                key += &format!("mcp:{}:{}|", m.name, m.status);
            }
        }
        (key, s, attention)
    }

    /// Reads the chief of staff's latest reply and turns any `route` blocks into state changes.
    pub fn take_cos_reply(&mut self) -> Vec<Action> {
        let mut actions = vec![];
        let Some(h) = self.cos_alive() else { return actions };
        let Some(t) = self.live.terminals.iter().find(|t| t["handle"] == h.as_str()) else { return actions };
        let Some(st) = self.pane_status(t).cloned() else { return actions };
        if st.state != "done" || st.updated_at <= self.p.cos_processed_at {
            return actions;
        }
        let Some(msg) = st.last_message.clone() else { return actions };
        self.p.cos_processed_at = st.updated_at;

        let briefings: Vec<Briefing> = brief::all_fenced(&msg, "briefing").iter().filter_map(|b| serde_json::from_str(b).ok()).collect();
        if let Some(mut b) = briefings.into_iter().last() {
            b.at = now_ms();
            b.items.truncate(6);
            self.p.briefing = Some(b);
            self.p.briefing_pending = false;
            if brief::fenced(&msg, "route").is_none() {
                self.save();
                return actions;
            }
        }

        let routes: Vec<Route> = brief::all_fenced(&msg, "route")
            .iter()
            .filter_map(|b| serde_json::from_str(b).ok())
            .collect();
        let mut handled = false;
        for r in routes {
            let Some(req) = self.request_mut(&r.reference) else { continue };
            if req.state != "sent" {
                continue;
            }
            handled = true;
            match r.action.as_str() {
                "dispatch" => {
                    req.state = "routing".into();
                    actions.push(Action::Dispatch {
                        request: r.reference.clone(),
                        room: r.room,
                        area: r.area,
                        agent: r.agent,
                        task: if r.task.trim().is_empty() { req.text.clone() } else { r.task },
                    });
                }
                "ask" => {
                    req.state = "asking".into();
                    req.question = Some(r.question);
                    req.options = r.options;
                }
                _ => {
                    req.state = "replied".into();
                    req.result = Some(if r.text.is_empty() { clip(&msg, 300) } else { r.text });
                }
            }
        }
        if !handled && self.p.briefing_pending && !self.p.requests.iter().any(|r| r.state == "sent") {
            // A rundown that came back without its block; don't leave it hanging.
            self.p.briefing_pending = false;
        } else if !handled {
            // No usable block: show what the chief of staff said on the oldest waiting request.
            let sent_before = st.updated_at;
            if let Some(req) = self
                .p
                .requests
                .iter_mut()
                .find(|r| r.state == "sent" && r.sent_at <= sent_before)
            {
                req.state = "replied".into();
                req.result = Some(clip(&brief::strip_fenced(&msg, "route"), 300));
            }
        }
        self.save();
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::COS_VERSION;

    fn office() -> Office {
        let mut o = Office::load(std::env::temp_dir().join(format!("ao-cos-{}", uuid::Uuid::new_v4())));
        o.live.terminals = vec![json!({ "handle": "t1", "title": "✳ Raggy", "agentIdentity": "claude", "connected": true })];
        o.p.cos_handle = Some("t1".into());
        o
    }

    #[test]
    fn an_untrusted_chief_of_staff_is_let_go() {
        let mut o = office();
        o.p.briefing_pending = true;
        assert_eq!(o.drop_untrusted_cos().as_deref(), Some("t1"));
        assert!(o.p.cos_handle.is_none() && !o.p.briefing_pending);
        assert!(o.agents().is_empty(), "its terminal stays off the floor");
        assert_eq!(o.drop_untrusted_cos(), None);
        std::fs::remove_dir_all(&o.data_dir).ok();
    }

    #[test]
    fn an_outdated_chief_of_staff_steps_aside_once_idle() {
        let mut o = office();
        o.p.cos_contract = COS_VERSION - 1;
        o.p.requests.push(CosRequest { id: "r1".into(), state: "sent".into(), ..Default::default() });
        assert_eq!(o.retire_outdated_cos(), None, "not while a hand-off is with it");
        o.p.requests[0].state = "routed".into();
        assert_eq!(o.retire_outdated_cos().as_deref(), Some("t1"));
        assert!(o.p.cos_handle.is_none());
        assert_eq!(o.p.cos_contract, COS_VERSION, "the next one starts with today's instructions");
        assert_eq!(o.retire_outdated_cos(), None);
        std::fs::remove_dir_all(&o.data_dir).ok();
    }

    #[test]
    fn only_a_chief_of_staff_the_office_started_is_trusted() {
        let dir = std::env::temp_dir().join(format!("ao-office-{}", uuid::Uuid::new_v4()));
        let mut o = Office::load(dir.clone());
        let term = |h: &str, inc: &str| serde_json::json!({ "handle": h, "title": "✳ Raggy", "agentIdentity": "claude", "connected": true, "incarnationId": inc });
        // A Raggy found by its title, which the office never started.
        o.live.terminals = vec![term("t1", "i1")];
        o.reconcile();
        assert_eq!(o.untrusted_cos().as_deref(), Some("t1"));
        // One the office started is fine, until Orca relaunches its process.
        o.p.managed.insert("t1".into(), Managed { role: "cos".into(), created_at: now_ms(), ..Default::default() });
        o.reconcile();
        assert_eq!(o.untrusted_cos(), None);
        o.live.terminals = vec![term("t1", "i2")];
        o.reconcile();
        assert_eq!(o.untrusted_cos().as_deref(), Some("t1"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reads_a_rundown() {
        let b: Briefing = serde_json::from_str(
            r#"{"ref":"b3","summary":"Two things need you","items":[{"kind":"unblock","text":"team-tools is failing for Edie and Theo","agents":["Edie","Theo"],"action":{"type":"mcp","server":"team-tools"}},{"kind":"review","text":"Pax finished the build"}]}"#,
        )
        .unwrap();
        assert_eq!(b.items[0].action.as_ref().unwrap().kind, "mcp");
        assert_eq!(b.items[0].agents, ["Edie", "Theo"]);
        assert!(b.items[1].action.is_none());
    }
}
