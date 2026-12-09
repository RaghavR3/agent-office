import { useCallback, useEffect, useRef, useState } from "react";
import { Agent, Room, WorkEvent, ago, api, needsYou, stateLine } from "../api";
import { BriefView, Reply } from "../BriefView";
import { usePoll } from "../hooks";
import { Markdown } from "../Markdown";
import { Dialog, Portrait } from "./Dialog";
import { ScreenView } from "./ScreenView";
import { Work, plainKind } from "./Work";

/** What the agent reported or made: its PRs, pages, docs and previews. Passing mentions are left out. */
function Links({ agent }: { agent: Agent }) {
  const { data, error } = usePoll(() => api.links(agent.id), [agent.id, agent.updatedAt]);
  const [all, setAll] = useState(false);
  const links = (!error && data) || { top: [], more: [] };
  const shown = all ? [...links.top, ...links.more] : links.top;
  if (!shown.length && !links.more.length) return null;
  return (
    <section className="links-box" aria-label="Links">
      <h3>Links</h3>
      <ul>
        {shown.map((l) => (
          <li key={l.url}>
            <button onClick={() => api.openLink(l.url)} title={l.url}>
              <span className={`kind k-${l.kind.toLowerCase()}`}>{l.kind}</span>
              <span className="label">{l.label}</span>
            </button>
          </li>
        ))}
      </ul>
      {links.more.length > 0 && (
        <button className="link-more" onClick={() => setAll(!all)}>
          {all ? "Fewer" : `${links.more.length} more mentioned along the way`}
        </button>
      )}
    </section>
  );
}

/** The agent's transcript, fetched once for the card and kept fresh while they work. */
function useWork(agent: Agent) {
  const [nudge, setNudge] = useState(0);
  const busy = agent.state === "working" || agent.state === "starting";
  // A message you just sent lands in the transcript a moment later, so look again soon after.
  const { data: events, error } = usePoll(
    () => api.work(agent.id),
    [agent.id, agent.updatedAt, agent.state, nudge],
    busy ? 2500 : undefined,
    nudge ? 700 : undefined,
  );
  return { events, error, reload: () => setNudge((n) => n + 1) };
}

/** The ⋯ menu for actions you need now and then, so the footer stays short as more are added. */
function MoreMenu({ items }: { items: { label: string; onClick: () => void; danger?: boolean; confirm?: string }[] }) {
  const [open, setOpen] = useState(false);
  const [confirming, setConfirming] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return setConfirming(null);
    const onDown = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [open]);
  return (
    <div className="more" ref={ref}>
      <button className="btn ghost more-btn" aria-label="More actions" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>
        <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true">
          <circle cx="3.5" cy="8" r="1.4" />
          <circle cx="8" cy="8" r="1.4" />
          <circle cx="12.5" cy="8" r="1.4" />
        </svg>
      </button>
      {open && (
        <ul className="more-menu" role="menu">
          {items.map((it) => (
            <li key={it.label} role="none">
              <button
                role="menuitem"
                className={it.danger ? "danger" : ""}
                onClick={() => {
                  if (it.confirm && confirming !== it.label) return setConfirming(it.label);
                  setOpen(false);
                  it.onClick();
                }}
              >
                {confirming === it.label ? it.confirm : it.label}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function Clamp({ text, lines }: { text: string; lines: number }) {
  const [open, setOpen] = useState(false);
  const long = text.length > lines * 90 || text.split("\n").length > lines;
  return (
    <>
      <div className={open || !long ? "" : "clamp"} style={{ ["--lines" as string]: lines }}>
        <Markdown text={text} />
      </div>
      {long && (
        <button className="link-more" onClick={() => setOpen(!open)}>
          {open ? "Show less" : "Show all"}
        </button>
      )}
    </>
  );
}

/** What the agent is on, renamable: the name goes to Claude (`/rename`) and the session is saved,
 * so you can bring it back from the room later. */
function SessionName({ agent, room }: { agent: Agent; room: string }) {
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(agent.task);
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => setValue(agent.task), [agent.task]);
  if (agent.role === "cos") return null;
  if (editing)
    return (
      <form
        className="session-rename"
        onSubmit={async (e) => {
          e.preventDefault();
          try {
            await api.renameSession(agent.id, value);
            setEditing(false);
            setNote(`Saved. Bring it back any time from a free desk in ${room}.`);
          } catch (err) {
            setNote(String(err));
          }
        }}
      >
        <input autoFocus value={value} maxLength={60} placeholder="Name this session" aria-label="Session name" onChange={(e) => setValue(e.target.value)} onBlur={() => setEditing(false)} />
      </form>
    );
  return (
    <span className="task">
      {agent.task ? `On: ${agent.task}` : "Unnamed session"}
      <button className="link-btn" onClick={() => setEditing(true)} title="Name this session so you can come back to it">
        Rename
      </button>
      {note && <em className="session-note">{note}</em>}
    </span>
  );
}

/** Claude's own question box, answered here: pick options, write your own, or both. */
function AskForm({ agent, host }: { agent: Agent; host: string }) {
  const qs = agent.ask ?? [];
  const [picked, setPicked] = useState<string[][]>(() => qs.map(() => []));
  const [own, setOwn] = useState<string[]>(() => qs.map(() => ""));
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const answer = (i: number) => [...(picked[i] ?? []), (own[i] ?? "").trim()].filter(Boolean).join(", ");
  const ready = qs.some((_, i) => answer(i));

  const toggle = (i: number, label: string) =>
    setPicked((p) =>
      p.map((cur, j) => {
        if (j !== i) return cur;
        if (qs[i].multiSelect) return cur.includes(label) ? cur.filter((x) => x !== label) : [...cur, label];
        return cur[0] === label ? [] : [label];
      }),
    );

  const send = async () => {
    setSending(true);
    setError(null);
    try {
      await api.answerAsk(
        agent.id,
        qs.map((_, i) => answer(i)),
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setSending(false);
    }
  };

  return (
    <section className="ask-form" aria-label={`Questions from ${agent.name}`}>
      <p className="ask-title">
        {agent.name} has {qs.length === 1 ? "a question" : `${qs.length} questions`} for you
      </p>
      {qs.map((q, i) => (
        <fieldset key={i} className="ask-q">
          <legend>
            {q.header && <span className="ask-header">{q.header}</span>}
            {q.question}
          </legend>
          {q.options.length > 0 && (
            <div className="ask-options">
              {q.options.map((o) => {
                const on = picked[i]?.includes(o.label) ?? false;
                return (
                  <button type="button" key={o.label} className={`ask-opt${on ? " on" : ""}`} aria-pressed={on} onClick={() => toggle(i, o.label)}>
                    <b>{o.label}</b>
                    {o.description && <span>{o.description}</span>}
                  </button>
                );
              })}
            </div>
          )}
          <input
            className="ask-own"
            value={own[i] ?? ""}
            placeholder={q.options.length ? (q.multiSelect ? "Pick any that apply, or add your own" : "Or write your own answer") : "Your answer"}
            aria-label={`Your own answer to: ${q.question}`}
            onChange={(e) => setOwn((o) => o.map((v, j) => (j === i ? e.target.value : v)))}
          />
        </fieldset>
      ))}
      <div className="handoff-row">
        <span className="quiet">Sending closes the question in {host} and passes your answers to {agent.name}.</span>
        <button className="btn primary" disabled={!ready || sending} onClick={send}>
          {sending ? "Sending…" : qs.length > 1 ? "Send answers" : "Send answer"}
        </button>
      </div>
      {error && <p className="error">{error}</p>}
    </section>
  );
}

const same = (a: string, b: string) => a.trim().slice(0, 120) === b.trim().slice(0, 120);

/** Your last message and their latest update, so you know where things stand. */
function Latest({ agent, events, busy, sent }: { agent: Agent; events: WorkEvent[]; busy: boolean; sent: { text: string; at: number } | null }) {
  const found = [...events].reverse().find((e) => e.kind === "prompt");
  // What you just sent shows straight away, until the transcript catches up.
  const fresh = sent && Date.now() - sent.at < 30_000 && !(found?.kind === "prompt" && same(found.text, sent.text));
  const prompt = fresh ? { kind: "prompt" as const, text: sent.text, ts: "", queued: busy } : found;
  const said = [...events].reverse().find((e) => e.kind === "said");
  const showSaid = said && (busy || !agent.brief || !!agent.ask);
  if (!prompt && !showSaid) return null;
  return (
    <div className="latest">
      {prompt && prompt.kind === "prompt" && (
        <div className="latest-you">
          <span>{prompt.queued ? "You, waiting its turn" : "You"}</span>
          <Clamp text={prompt.text} lines={3} />
        </div>
      )}
      {showSaid && said.kind === "said" && (
        <div className="latest-said">
          <span>{busy ? `${agent.name}, latest` : agent.name}</span>
          <Clamp text={said.text} lines={5} />
        </div>
      )}
    </div>
  );
}

const tone = (a: Agent) => (needsYou(a) ? "red" : a.state === "working" ? "blue" : a.state === "done" ? "green" : undefined);

export function AgentDialog({
  agent,
  rooms,
  now,
  host,
  screenPath,
  onClose,
}: {
  agent: Agent;
  rooms: Room[];
  now: number;
  host: string;
  /** Open on this screen, as when you pick it in the Screens view. */
  screenPath?: string;
  onClose: () => void;
}) {
  const [showWork, setShowWork] = useState(false);
  const [openHelper, setOpenHelper] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [resetting, setResetting] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [sent, setSent] = useState<{ text: string; at: number } | null>(null);
  const [restore, setRestore] = useState<{ text: string; n: number } | null>(null);
  // The agent's own page for its work, when it built one; the brief is a tab away.
  const [view, setView] = useState<"screen" | "brief">(screenPath || agent.screens.length ? "screen" : "brief");
  const [picked, setPicked] = useState<string | null>(screenPath ?? null);
  const screen = agent.screens.find((s) => s.path === picked) ?? agent.screens[0];
  const onScreen = view === "screen" && !!screen;
  const room = rooms.find((r) => r.id === agent.roomId)?.name ?? "";
  const busy = agent.state === "working" || agent.state === "starting";
  const { events, error, reload } = useWork(agent);
  const lastPrompt = [...(events ?? [])].reverse().find((e) => e.kind === "prompt");
  const queued = lastPrompt?.kind === "prompt" && !!lastPrompt.queued;

  useEffect(() => {
    if (agent.unread) api.markSeen(agent.id);
  }, [agent.id, agent.unread]);
  useEffect(() => {
    setShowWork(false);
    setOpenHelper(null);
    setNotice(null);
    setSent(null);
    setView(screenPath || agent.screens.length ? "screen" : "brief");
    setPicked(screenPath ?? null);
  }, [agent.id, screenPath]);

  // On a screen, a notice sits in the bar above it for a moment instead of covering the page.
  useEffect(() => {
    if (!onScreen || !notice) return;
    const t = setTimeout(() => setNotice(null), 5000);
    return () => clearTimeout(t);
  }, [onScreen, notice]);

  const sendFromScreen = useCallback(
    (text: string) => {
      setNotice(null);
      return api.messageAgent(agent.id, text).then(
        () => {
          setSent({ text, at: Date.now() });
          setNotice(`Sent to ${agent.name}`);
          reload();
        },
        (e) => {
          setNotice(String(e));
          throw e;
        },
      );
    },
    [agent.id, agent.name, reload],
  );

  // Takes back a message still waiting its turn (it comes back to the box to edit), or
  // interrupts what the agent is doing, as Escape does in the terminal.
  const stop = async () => {
    setStopping(true);
    setNotice(null);
    try {
      const r = await api.stopAgent(agent.id);
      if (r === "unqueued" && lastPrompt?.kind === "prompt") setRestore({ text: lastPrompt.text, n: Date.now() });
      setSent(null);
      setNotice(r === "unqueued" ? "Took your message back. It's in the box below if you want to change it." : `Stopped ${agent.name}.`);
      reload();
    } catch (e) {
      setNotice(String(e));
    } finally {
      setStopping(false);
    }
  };

  return (
    <Dialog
      label={agent.name}
      wide={onScreen}
      onClose={onClose}
      head={<Portrait who={agent} size={52} tone={tone(agent)} />}
      title={agent.name}
      sub={
        <>
          <span>
            {room}
            {agent.area ? `, ${agent.area}` : ""}
          </span>
          <span className={`state t-${tone(agent) ?? "none"}`}>{stateLine(agent, now)}</span>
          <SessionName agent={agent} room={room} />
        </>
      }
      footer={
        <>
          <button
            className="btn ghost"
            aria-expanded={showWork}
            onClick={() => {
              setShowWork(!showWork);
              setView("brief");
            }}
          >
            {showWork ? "Hide work" : "Show work"}
          </button>
          <span className="spacer" />
          {(busy || queued) && (
            <button
              className="btn ghost stop"
              disabled={stopping}
              title={queued ? "Takes back the message that's waiting its turn. What they're doing carries on." : `Interrupts ${agent.name}, like pressing Esc in the terminal`}
              onClick={stop}
            >
              <i aria-hidden="true" />
              {stopping ? "Stopping…" : queued ? "Take back message" : "Stop"}
            </button>
          )}
          {(agent.state === "done" || agent.state === "needs_you" || agent.state === "waiting") && (
            <button
              className="btn ghost"
              title="Marks this unread so it waits in Needs you / Finished until you come back"
              onClick={async () => {
                await api.markUnread(agent.id);
                onClose();
              }}
            >
              Read later
            </button>
          )}
          {!busy && agent.state !== "waiting" && !agent.ask && (
            <button
              className="btn ghost"
              disabled={resetting}
              title={`Clears ${agent.name}'s Claude session. They stay at this desk, ready for the next task.`}
              onClick={async () => {
                setNotice(null);
                setResetting(true);
                try {
                  await api.resetAgent(agent.id);
                } catch (e) {
                  setNotice(String(e));
                } finally {
                  setResetting(false);
                }
              }}
            >
              {resetting ? "Clearing…" : "Done, start fresh"}
            </button>
          )}
          <MoreMenu
            items={[
              { label: `Open in ${host}`, onClick: () => api.openTerminal(agent.id) },
              { label: "Remove", danger: true, confirm: `Close ${agent.name}'s ${host === "the terminal" ? "terminal" : "tab"}`, onClick: () => api.removeAgent(agent.id).then(onClose) },
            ]}
          />
        </>
      }
    >
      {screen && (
        <div className="view-bar">
          <div className="seg" role="group" aria-label="View">
            <button aria-pressed={onScreen} onClick={() => setView("screen")}>
              Screen
            </button>
            <button aria-pressed={!onScreen} onClick={() => setView("brief")}>
              Brief
            </button>
          </div>
          {onScreen && (
            <>
              {agent.screens.length > 1 ? (
                <select className="screen-pick" aria-label="Screen" value={screen.path} onChange={(e) => setPicked(e.target.value)}>
                  {agent.screens.map((s) => (
                    <option key={s.path} value={s.path}>
                      {s.title}
                    </option>
                  ))}
                </select>
              ) : (
                <b className="screen-title">{screen.title}</b>
              )}
              {notice ? (
                <span className="screen-note" role="status">
                  {notice}
                </span>
              ) : (
                <span className="quiet">
                  Built by {agent.name} · updated {ago(screen.updatedAt, now)}
                </span>
              )}
            </>
          )}
        </div>
      )}
      {onScreen ? (
        <ScreenView screen={screen} to={agent.name} onSend={sendFromScreen} />
      ) : (
        <Latest agent={agent} events={events ?? []} busy={busy} sent={sent} />
      )}
      {!onScreen && agent.helpers.length > 0 && (
        <section className="helpers-box" aria-label="Helpers">
          <h3>
            {agent.helpers.length === 1 ? "1 helper" : `${agent.helpers.length} helpers`} {busy ? "" : "still "}working for{" "}
            {agent.name}
          </h3>
          <ul>
            {agent.helpers.map((h, i) => (
              <li key={h.id || i}>
                <button
                  className="helper-link"
                  disabled={!h.id}
                  title={h.id ? "Read what this helper is doing" : undefined}
                  onClick={() => {
                    setShowWork(true);
                    setOpenHelper(h.id);
                  }}
                >
                  <i className="pulse" />
                  {h.task}
                  {!plainKind(h.kind) && <em>{h.kind}</em>}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
      {agent.ask ? <AskForm agent={agent} host={host} /> : !onScreen && !busy && agent.brief && <BriefView agent={agent} />}
      {!onScreen && !busy && !agent.brief && !(events ?? []).length && <p className="quiet">Nothing to report yet.</p>}
      {(agent.state === "waiting" || agent.blocked) && (
        <button className="btn primary" onClick={() => api.openTerminal(agent.id)}>
          Answer in {host}
        </button>
      )}
      {notice && !onScreen && <p className="notice">{notice}</p>}
      {!onScreen && <Links agent={agent} />}
      {agent.state !== "waiting" && !agent.blocked && !agent.ask && (
        <Reply
          agent={agent}
          restore={restore}
          onSent={(text) => {
            setNotice(null);
            setSent({ text, at: Date.now() });
            reload();
          }}
        />
      )}
      {showWork && <Work agent={agent} events={events} error={error} openHelper={openHelper} onOpenHelper={setOpenHelper} now={now} />}
    </Dialog>
  );
}
