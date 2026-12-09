//! Keeping the office in step, every tick, with the terminal app, our hook and the transcripts.

use super::*;

impl Office {
    /// Makes a room for a folder Claude runs in, unless one already covers it.
    fn ensure_folder(&mut self, cwd: &str) -> bool {
        if cwd.is_empty() || self.p.folders.iter().any(|f| cwd == f || cwd.starts_with(&format!("{f}/"))) {
            return false;
        }
        let home = dirs::home_dir().unwrap_or_default();
        let dir = Path::new(cwd);
        // The repo it's in, if any, so a session in a subfolder doesn't get a room of its own.
        let root = dir.ancestors().take_while(|a| *a != home).find(|a| a.join(".git").exists()).unwrap_or(dir);
        // A linked worktree is an area of its repo, not a room of its own.
        let root = main_checkout(root).unwrap_or_else(|| root.to_path_buf());
        let root = root.display().to_string();
        let skip = root == home.display().to_string() || root == "/" || ["/tmp", "/private", "/var", "/Volumes"].iter().any(|p| root.starts_with(p));
        if skip || self.p.folders.contains(&root) {
            return false;
        }
        self.p.folders.push(root);
        true
    }

    /// The room a folder belongs to, and the area within it: the deepest match wins.
    fn folder_place(rooms: &[Room], cwd: &str) -> (String, Option<String>) {
        let within = |p: &str| cwd == p || cwd.starts_with(&format!("{p}/"));
        let area = rooms.iter().flat_map(|r| r.areas.iter().map(move |a| (r, a))).filter(|(_, a)| within(&a.path)).max_by_key(|(_, a)| a.path.len());
        if let Some((r, a)) = area {
            return (r.id.clone(), Some(a.name.clone()));
        }
        let room = rooms.iter().filter(|r| within(&r.path)).max_by_key(|r| r.path.len());
        (room.map(|r| r.id.clone()).unwrap_or_default(), None)
    }

    fn ensure_names(&mut self) -> bool {
        let mut changed = false;
        let terms: Vec<(String, String)> = self
            .live
            .terminals
            .iter()
            .filter(|t| self.is_agent(t))
            .filter_map(|t| Some((t["handle"].as_str()?.to_string(), clean_title(t["title"].as_str().unwrap_or_default()))))
            .collect();
        let cos = self.cos_name();
        // The chief of staff's own session, if the office lost track of it (its terminal changed).
        if self.cos_alive().is_none() && let Some((h, _)) = terms.iter().find(|(_, t)| t.eq_ignore_ascii_case(&cos)) {
            self.p.names.remove(h);
            self.p.cos_handle = Some(h.clone());
            changed = true;
        }
        for (h, title) in &terms {
            if self.p.cos_handle.as_deref() == Some(h) {
                continue;
            }
            let taken = |o: &Office, n: &str| terms.iter().any(|(x, _)| x != h && o.p.names.get(x).is_some_and(|m| m == n));
            if !self.p.names.contains_key(h) {
                // A session we knew, back in a new terminal: same name, desk and settings.
                let back = (!generic_title(title)).then(|| self.p.retired.iter().position(|r| &r.title == title)).flatten();
                if let Some(r) = back.map(|i| self.p.retired.remove(i)) {
                    if r.was_cos && self.cos_alive().is_none() {
                        self.p.cos_handle = Some(h.clone());
                    } else {
                        let name = if taken(self, &r.name) { self.pick_name() } else { r.name };
                        self.p.names.insert(h.clone(), name);
                        if let Some(m) = r.managed {
                            self.p.managed.insert(h.clone(), m);
                        }
                        if let Some(d) = r.desk {
                            self.p.desks.insert(h.clone(), d);
                        }
                        if let Some(n) = r.session_name {
                            self.p.session_names.insert(h.clone(), n);
                        }
                    }
                } else {
                    let n = self.pick_name();
                    self.p.names.insert(h.clone(), n);
                }
                changed = true;
            }
            // Sessions the office started are titled with the agent's name; that name wins.
            if NAMES.contains(&title.as_str()) && self.p.names.get(h) != Some(title) && !taken(self, title) {
                self.p.names.insert(h.clone(), title.clone());
                changed = true;
            }
        }
        changed
    }

    /// Drops records for terminals that no longer exist in Orca.
    fn prune(&mut self) -> bool {
        if self.live.terminals.is_empty() && self.live.error.is_some() {
            return false;
        }
        let live: HashSet<&str> =
            self.live.terminals.iter().filter_map(|t| t["handle"].as_str()).collect();
        // Agents in another terminal app keep their names for when you switch back.
        let host = self.live.host;
        let keep = |h: &str| host_of(h) != host || live.contains(h);
        // Remember whoever's leaving by their session's title, in case the session comes back.
        let now = now_ms();
        let mut leaving: Vec<String> = self.p.names.keys().filter(|h| !keep(h)).cloned().collect();
        if let Some(c) = self.p.cos_handle.clone().filter(|c| !keep(c)) {
            leaving.push(c);
        }
        for h in leaving {
            let Some(title) = self.p.titles.get(&h).cloned().filter(|t| !generic_title(t)) else { continue };
            self.p.retired.retain(|r| r.title != title);
            self.p.retired.push(Retired {
                title,
                name: self.p.names.get(&h).cloned().unwrap_or_default(),
                managed: self.p.managed.get(&h).cloned(),
                desk: self.p.desks.get(&h).copied(),
                session_name: self.p.session_names.get(&h).cloned(),
                was_cos: self.p.cos_handle.as_deref() == Some(h.as_str()),
                at: now,
            });
        }
        self.p.retired.retain(|r| now - r.at < 7 * 86_400_000);
        let extra = self.p.retired.len().saturating_sub(100);
        self.p.retired.drain(..extra);
        self.p.titles.retain(|h, _| keep(h));
        self.p.ignored.retain(|h| live.contains(h.as_str()));
        let before = self.p.names.len() + self.p.managed.len();
        self.p.names.retain(|h, _| keep(h));
        self.p.managed.retain(|h, _| keep(h));
        self.p.seen.retain(|h, _| keep(h));
        self.p.session_names.retain(|h, _| keep(h));
        self.p.desks.retain(|h, _| keep(h));
        if let Some(c) = &self.p.cos_handle && !keep(c) {
            self.p.cos_handle = None;
        }
        before != self.p.names.len() + self.p.managed.len()
    }

    /// Called after each terminal list refresh.
    pub fn reconcile(&mut self) {
        let listed: HashSet<String> = self.live.terminals.iter().filter_map(|t| t["handle"].as_str().map(str::to_string)).collect();
        // A hire whose terminal never turned up within two minutes isn't coming.
        let now = now_ms();
        self.live.pending.retain(|p| p.handle.as_ref().is_none_or(|h| !listed.contains(h)) && now - p.since < 120_000);
        let titles: Vec<(String, String)> = self
            .live
            .terminals
            .iter()
            .filter(|t| is_agent_terminal(t))
            .filter_map(|t| Some((t["handle"].as_str()?.to_string(), clean_title(t["title"].as_str().unwrap_or_default()))))
            .filter(|(_, t)| !generic_title(t))
            .collect();
        self.p.titles.extend(titles);
        let a = self.prune();
        let live: HashSet<String> = self.live.terminals.iter().filter_map(|t| t["handle"].as_str().map(str::to_string)).collect();
        let host = self.live.host;
        self.p.cleared_titles.retain(|h, _| host_of(h) != host || live.contains(h));
        let b = self.ensure_names();
        for t in &self.live.terminals {
            let (Some(h), Some(inc)) = (t["handle"].as_str(), t["incarnationId"].as_str()) else { continue };
            if let Some(m) = self.p.managed.get_mut(h).filter(|m| m.incarnation.is_none() && now - m.created_at < 180_000) {
                m.incarnation = Some(inc.to_string());
            }
        }
        // Sessions that were already running when we first saw them start out read, so the
        // "waiting on you" list only fills with things that happen while the office is open.
        let fresh: Vec<(String, i64)> = self
            .live
            .terminals
            .iter()
            .filter(|t| self.is_agent(t))
            .filter_map(|t| {
                let h = t["handle"].as_str()?.to_string();
                // No status yet counts as "now", so a late-loading status can't make it look new.
                (self.p.seen.get(&h).copied().unwrap_or(0) == 0 && !self.p.managed.contains_key(&h))
                    .then(|| (h, self.pane_status(t).map(|s| s.updated_at).unwrap_or_else(now_ms)))
            })
            .collect();
        let c = !fresh.is_empty();
        self.p.seen.extend(fresh);
        if a || b || c {
            self.save();
        }
    }

    /// Re-reads our hook's files and works out each agent's status from them.
    pub fn refresh_hooks(&mut self) {
        self.live.hooks.refresh();
        let newest = newest_by(&self.live.hooks, |s| match (&s.orca, &s.surface, &s.pty) {
            (Some(h), _, _) => Some(h.clone()),
            (None, Some(surface), _) => Some(format!("cmux:{surface}")),
            (None, None, pty) => pty.clone(),
        });
        let now = now_ms();
        let mut out = HashMap::new();
        let mut read = HashSet::new();
        for (key, s) in newest.into_iter().filter(|(_, s)| !s.ended()) {
            let mut st = s.status();
            if let Some(path) = st.transcript_path.clone().map(PathBuf::from) {
                let d = self.digest(&path, now);
                read.insert(path);
                if st.prompt.is_none() {
                    st.prompt = d.prompt;
                }
                // Esc doesn't send a stop event, but it does leave a note in the transcript.
                if st.state == "working" && d.interrupted {
                    st.state = "idle".into();
                    st.tool_name = None;
                    st.tool_input = None;
                }
            }
            out.insert(key, st);
        }
        self.live.digests.retain(|p, _| read.contains(p));
        self.live.hook_status = out;
    }

    /// What a transcript says now, re-read at most every 1.5s and only when it has grown.
    fn digest(&mut self, path: &Path, now: i64) -> transcript::Latest {
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if let Some((l, at, d)) = self.live.digests.get(path) && (*l == len || now - at < 1500) {
            return d.clone();
        }
        let d = transcript::read_last(path, 256_000).map(|raw| transcript::latest(&raw)).unwrap_or_default();
        self.live.digests.insert(path.to_path_buf(), (len, now, d.clone()));
        d
    }

    /// With cmux, the agents are the Claude sessions our hook has heard from in cmux terminals.
    pub fn sync_cmux(&mut self) {
        let newest = newest_by(&self.live.hooks, |s| s.surface.clone().filter(|_| s.orca.is_none()));
        let sessions: Vec<Session> = newest.into_values().filter(|s| !s.ended()).collect();
        let cos = self.p.cos_handle.clone().unwrap_or_default();
        let mut added = false;
        for s in &sessions {
            if cos != format!("cmux:{}", s.surface.as_deref().unwrap_or_default()) {
                added |= self.ensure_folder(&s.cwd);
            }
        }
        if added {
            self.save();
        }
        let rooms = self.folder_rooms();
        self.live.terminals = sessions
            .iter()
            .map(|s| {
                let (room, area) = Self::folder_place(&rooms, &s.cwd);
                json!({
                    "handle": format!("cmux:{}", s.surface.as_deref().unwrap_or_default()),
                    "agentIdentity": "claude",
                    "worktreeId": room,
                    "title": "",
                    "lastOutputAt": s.at_ms,
                    "workspace": s.workspace,
                    "cwd": s.cwd,
                    "area": area,
                })
            })
            .collect();
    }

    /// With the office's own terminals, the agents are the Claude sessions running in them.
    pub fn sync_builtin(&mut self) {
        let terms = crate::pty::list();
        let newest = newest_by(&self.live.hooks, |s| s.pty.clone());
        // A session moves on after /clear; the next launch resumes the one it's on now.
        let mut moved = false;
        for (id, s) in newest.iter().filter(|(_, s)| !s.ended()) {
            if let Some(m) = self.p.managed.get_mut(id).filter(|m| m.session_id != s.session_id) {
                m.session_id = s.session_id.clone();
                moved = true;
            }
        }
        if moved {
            self.save();
        }
        // Claude stuck on a screen only you can answer: the agent asks for you until it's past it.
        let now = now_ms();
        let was = std::mem::take(&mut self.live.blocked);
        for t in terms.iter().filter(|t| !t.utility && t.exit.is_none()) {
            if let Some(why) = crate::pty::waiting_on_you(&crate::pty::screen(&t.id)) {
                let since = was.get(&t.id).map(|(_, at)| *at).unwrap_or(now);
                self.live.blocked.insert(t.id.clone(), (why.to_string(), since));
            }
        }
        // A sign-in that failed stays on screen to be read, and doesn't count as signed in.
        for t in terms.iter().filter(|t| t.utility && t.exit.is_some_and(|c| c != 0)) {
            self.live.signins.remove(&t.id);
        }
        let rooms = self.folder_rooms();
        self.live.terminals = terms
            .iter()
            .map(|t| {
                let (room, area) = Self::folder_place(&rooms, &t.cwd);
                json!({
                    "handle": t.id,
                    "agentIdentity": if t.utility { "utility" } else { "claude" },
                    "worktreeId": room,
                    "title": t.title,
                    "lastOutputAt": t.last_output,
                    "cwd": t.cwd,
                    "area": area,
                    "connected": t.exit.is_none(),
                })
            })
            .collect();
    }

    /// Automatic: Orca when it's running, then cmux, then the office's own terminals. While
    /// agents are running in the office's own terminals, it stays on them.
    pub fn pick_host(&mut self) {
        self.live.host = match self.p.host.as_str() {
            "cmux" => Host::Cmux,
            "orca" => Host::Orca,
            "builtin" => Host::Builtin,
            _ if crate::pty::list().iter().any(|t| !t.utility) => Host::Builtin,
            _ if self.live.orca_up => Host::Orca,
            _ if self.live.cmux_up => Host::Cmux,
            _ => Host::Builtin,
        };
    }

    /// Works out every MCP server's state across the agents, reading only new transcript lines.
    pub fn refresh_mcp(&mut self) {
        let agents: Vec<(String, String, String, PathBuf)> = self
            .agents()
            .into_iter()
            .filter(|a| a.role == "worker")
            .filter_map(|a| a.transcript.map(|t| (a.id, a.name, a.room_id, t)))
            .collect();
        let mut views = vec![];
        let mut trouble = HashMap::new();
        let mut work = HashMap::new();
        for (id, name, room, path) in &agents {
            if let Some(s) = self.live.mcp.read(path) {
                work.insert(id.clone(), s.tool_calls);
                let slugs: HashSet<String> = s.needs_sign_in.iter().chain(&s.failed).chain(s.last_error.keys()).cloned().collect();
                trouble.insert(id.clone(), slugs);
                views.push((name.clone(), s.clone(), room.clone()));
            }
        }
        self.live.mcp.keep(&agents.iter().map(|(_, _, _, p)| p.clone()).collect());
        let refs: Vec<(String, &crate::mcp::SessionMcp, String)> = views.iter().map(|(n, s, r)| (n.clone(), s, r.clone())).collect();
        self.live.mcp_servers = crate::mcp::summarise(&self.live.mcp_known, &refs);
        self.live.work = work;
        // `/mcp reconnect` takes the server's name, not the slug in its tool names.
        let names: HashMap<String, String> = self.live.mcp_servers.iter().map(|s| (crate::mcp::slug(&s.name), s.name.clone())).collect();
        self.live.mcp_trouble = trouble
            .into_iter()
            .map(|(id, slugs)| (id, slugs.iter().filter_map(|sl| names.get(sl).cloned()).collect()))
            .collect();
    }

    /// A sign-in terminal that has closed itself means the sign-in worked: agents whose session
    /// was waiting on that server reconnect as soon as they're free.
    pub fn finish_signins(&mut self) {
        let listed: HashSet<String> = self.live.terminals.iter().filter_map(|t| t["handle"].as_str().map(str::to_string)).collect();
        let mut done = vec![];
        for (h, (server, seen)) in self.live.signins.iter_mut() {
            if listed.contains(h) {
                *seen = true;
            } else if *seen {
                done.push((h.clone(), server.clone()));
            }
        }
        for (h, server) in done {
            self.live.signins.remove(&h);
            let ids: Vec<String> = self.live.mcp_trouble.iter().filter(|(_, s)| s.contains(&server)).map(|(id, _)| id.clone()).collect();
            for id in ids {
                self.live.reconnect.entry(id).or_default().insert(server.clone());
            }
        }
    }

    /// Commands and messages waiting for agents that are now free, taken off their lists.
    pub fn take_due_commands(&mut self) -> Vec<(String, Vec<String>)> {
        let agents = self.agents();
        // Only agents at rest: typed into a running turn, the command would wait as a message.
        let free: Vec<(String, Vec<String>)> = agents
            .iter()
            .filter(|a| matches!(a.state.as_str(), "idle" | "done" | "needs_you") && a.ask.is_none())
            // In the office's own terminals, only once the session has started (our hook has heard
            // from it) and Claude's message box is showing.
            .filter(|a| {
                host_of(&a.id) != Host::Builtin
                    || (self.live.hook_status.contains_key(&a.id) && !self.live.blocked.contains_key(&a.id) && crate::pty::ready(&crate::pty::screen(&a.id)))
            })
            .filter_map(|a| {
                let mut cmds = self.live.later.get(&a.id).cloned().unwrap_or_default();
                // This Claude Code takes one server per `/mcp reconnect`; "all" isn't a name it knows.
                cmds.extend(self.live.reconnect.get(&a.id).into_iter().flatten().map(|s| format!("/mcp reconnect {s}")));
                (!cmds.is_empty()).then(|| (a.id.clone(), cmds))
            })
            .collect();
        let alive: HashSet<&str> = agents.iter().map(|a| a.id.as_str()).collect();
        let keep = |id: &String| alive.contains(id.as_str()) && !free.iter().any(|(f, _)| f == id);
        self.live.reconnect.retain(|id, _| keep(id));
        self.live.later.retain(|id, _| keep(id));
        free
    }

    /// Re-reads running subagents and open questions, only for transcripts that have grown.
    pub fn refresh_helpers(&mut self) {
        let workers: Vec<(String, PathBuf)> = self
            .agents()
            .into_iter()
            .filter(|a| a.role == "worker")
            .filter_map(|a| a.transcript.map(|t| (a.id, t)))
            .collect();
        let ids: HashSet<&String> = workers.iter().map(|(id, _)| id).collect();
        self.live.helpers.retain(|id, _| ids.contains(id));
        self.live.prompts.retain(|id, _| ids.contains(id));
        self.live.subagents.keep(&workers.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>());
        self.live.asks.retain(|id, _| ids.contains(id));
        self.live.interrupted.retain(|id| ids.contains(id));
        for (id, path) in workers {
            let Ok(len) = std::fs::metadata(&path).map(|m| m.len()) else { continue };
            if self.live.helpers.get(&id).is_some_and(|(l, _, _)| *l == len) {
                continue;
            }
            let changed = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or_else(now_ms);
            let raw = transcript::read_last(&path, 400_000).unwrap_or_default();
            match transcript::open_question(&raw) {
                Some(qs) => self.live.asks.insert(id.clone(), qs),
                None => self.live.asks.remove(&id),
            };
            let latest = transcript::latest(&raw);
            if latest.interrupted {
                self.live.interrupted.insert(id.clone());
            } else {
                self.live.interrupted.remove(&id);
            }
            // A long run of tool output can push your last message out of the tail; look further back once.
            let prompt = latest.prompt.or_else(|| {
                (!self.live.prompts.contains_key(&id))
                    .then(|| transcript::read_work(&path, 1).ok())
                    .flatten()
                    .and_then(|ev| ev.into_iter().rev().find_map(|e| match e {
                        transcript::WorkEvent::Prompt { text, .. } => Some(text),
                        _ => None,
                    }))
            });
            if let Some(p) = prompt {
                self.live.prompts.insert(id.clone(), p);
            }
            let running = match self.live.subagents.list(&path, &raw) {
                Some(all) => all.into_iter().filter(|h| h.running).collect(),
                None => transcript::running_helpers(&raw),
            };
            self.live.helpers.insert(id, (len, running, changed));
        }
    }

    /// Remembers when each agent's state or message last really changed.
    pub fn refresh_stable(&mut self) {
        let now: Vec<(String, u64, i64)> = self.agents().into_iter().map(|a| (a.id.clone(), signature(&a.state, a.brief.as_ref()), a.updated_at)).collect();
        let ids: HashSet<&String> = now.iter().map(|(id, _, _)| id).collect();
        self.live.stable.retain(|id, _| ids.contains(id));
        for (id, sig, at) in now {
            if self.live.stable.get(&id).is_none_or(|(s, _)| *s != sig) {
                self.live.stable.insert(id, (sig, at));
            }
        }
    }
}

/// Our hook's latest session for each key `key` gives, leaving out sessions it gives none.
fn newest_by(hooks: &HookCache, key: impl Fn(&Session) -> Option<String>) -> HashMap<String, Session> {
    let mut newest: HashMap<String, Session> = HashMap::new();
    for s in hooks.sessions() {
        let Some(k) = key(s) else { continue };
        if newest.get(&k).is_none_or(|o| s.at_ms >= o.at_ms) {
            newest.insert(k, s.clone());
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn office() -> Office {
        Office::load(std::env::temp_dir().join(format!("ao-sync-{}", uuid::Uuid::new_v4())))
    }

    fn servers(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_finished_sign_in_reconnects_whoever_needed_it() {
        let mut o = office();
        o.live.signins.insert("s1".into(), ("Linear".into(), false));
        o.live.mcp_trouble.insert("a1".into(), servers(&["Linear"]));
        o.live.mcp_trouble.insert("a2".into(), servers(&["Notion"]));
        o.finish_signins();
        assert!(o.live.signins.contains_key("s1"), "not listed yet, so it may still be opening");
        o.live.terminals = vec![json!({ "handle": "s1" })];
        o.finish_signins();
        assert!(o.live.reconnect.is_empty(), "still signing in");
        o.live.terminals = vec![];
        o.finish_signins();
        assert!(o.live.signins.is_empty());
        assert_eq!(o.live.reconnect.get("a1"), Some(&servers(&["Linear"])));
        assert!(!o.live.reconnect.contains_key("a2"));
    }

    #[test]
    fn commands_wait_until_an_agent_is_free() {
        let mut o = office();
        let term = |h: &str| json!({ "handle": h, "title": "", "agentIdentity": "claude", "connected": true, "worktreeId": "r1" });
        o.live.terminals = vec![term("t1"), term("t2")];
        o.live.hook_status.insert("t2".into(), PaneStatus { state: "working".into(), updated_at: now_ms(), ..Default::default() });
        o.live.later.insert("t1".into(), vec!["/rename Sync".into()]);
        o.live.reconnect.insert("t1".into(), servers(&["Linear"]));
        o.live.later.insert("t2".into(), vec!["/clear".into()]);
        o.live.later.insert("gone".into(), vec!["/clear".into()]);
        let due = o.take_due_commands();
        assert_eq!(due, vec![("t1".to_string(), vec!["/rename Sync".to_string(), "/mcp reconnect Linear".to_string()])]);
        assert!(o.live.reconnect.is_empty());
        assert_eq!(o.live.later.keys().collect::<Vec<_>>(), ["t2"], "a busy agent keeps its commands; a gone one's are dropped");
        std::fs::remove_dir_all(&o.data_dir).ok();
    }
}
