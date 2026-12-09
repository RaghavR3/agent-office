import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Agent, Helper, WorkEvent, ago, api } from "../api";
import { usePoll } from "../hooks";
import { Markdown } from "../Markdown";

type Block =
  | { kind: "prompt"; text: string; queued?: boolean }
  | { kind: "said"; text: string }
  | { kind: "steps"; steps: { name: string; detail: string }[] };

function group(events: WorkEvent[]): Block[] {
  const out: Block[] = [];
  for (const e of events) {
    if (e.kind === "tool") {
      const last = out[out.length - 1];
      if (last?.kind === "steps") last.steps.push({ name: e.name, detail: e.detail });
      else out.push({ kind: "steps", steps: [{ name: e.name, detail: e.detail }] });
    } else if (e.kind === "prompt") out.push({ kind: "prompt", text: e.text, queued: e.queued });
    else out.push({ kind: e.kind, text: e.text });
  }
  return out;
}

function Steps({ steps }: { steps: { name: string; detail: string }[] }) {
  const [open, setOpen] = useState(false);
  const last = steps[steps.length - 1];
  return (
    <div className="steps">
      <button className="steps-toggle" onClick={() => setOpen(!open)} aria-expanded={open}>
        <b>{steps.length === 1 ? "1 step" : `${steps.length} steps`}</b>
        {!open && (
          <span>
            {last.name}
            {last.detail ? `: ${last.detail}` : ""}
          </span>
        )}
      </button>
      {open && (
        <ol>
          {steps.map((s, i) => (
            <li key={i}>
              <b>{s.name}</b> {s.detail}
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}

/** A thread, like a chat: opens at the latest message and follows it unless you've scrolled up. */
function Thread({ events, asker, className }: { events: WorkEvent[]; asker: string; className: string }) {
  const blocks = group(events);
  const box = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && pinned.current) el.scrollTop = el.scrollHeight;
  }, [events]);
  return (
    <div
      className={className}
      ref={box}
      onScroll={(e) => {
        const el = e.currentTarget;
        pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
      }}
    >
      {blocks.map((b, i) =>
        b.kind === "prompt" ? (
          <div key={i} className="you">
            <span>{b.queued ? `${asker}, waiting its turn` : asker}</span>
            <Markdown text={b.text} />
          </div>
        ) : b.kind === "said" ? (
          <div key={i} className="said">
            <Markdown text={b.text} />
          </div>
        ) : (
          <Steps key={i} steps={b.steps} />
        ),
      )}
    </div>
  );
}

/** One helper's own thread, kept fresh while it runs. */
function HelperThread({ agentId, helper }: { agentId: string; helper: Helper }) {
  const { data: events, error } = usePoll(() => api.helperWork(agentId, helper.id), [agentId, helper.id], helper.running ? 3000 : undefined);
  if (error) return <p className="quiet thread-note">{error}</p>;
  if (!events) return <p className="quiet thread-note">Reading its thread…</p>;
  if (!events.length) return <p className="quiet thread-note">Nothing written yet.</p>;
  return <Thread events={events} asker="Asked" className="work thread" />;
}

export const plainKind = (k: string) => !k || k === "helper" || k === "general-purpose";

/** Every helper the agent started, each opening onto its own thread. */
function Helpers({ agent, open, onOpen, now }: { agent: Agent; open: string | null; onOpen: (id: string | null) => void; now: number }) {
  const { data, error } = usePoll(() => api.helpers(agent.id), [agent.id], 4000);
  const [all, setAll] = useState(false);
  const list = error ? [] : data;
  if (!list?.length) return null;
  const shown = all ? list : list.filter((h, i) => h.running || i < 4 || h.id === open);
  return (
    <section className="threads" aria-label={`${agent.name}'s helpers`}>
      <h3>Helpers</h3>
      <ul>
        {shown.map((h) => (
          <li key={h.id || h.task}>
            <button className="thread-row" disabled={!h.id} aria-expanded={open === h.id} onClick={() => onOpen(open === h.id ? null : h.id)}>
              <i className={h.running ? "pulse" : "tick"} aria-hidden="true" />
              <span className="thread-task">{h.task}</span>
              {!plainKind(h.kind) && <em>{h.kind}</em>}
              <span className="thread-time">{h.running ? "running" : h.updatedAt ? ago(h.updatedAt, now) : "done"}</span>
            </button>
            {open === h.id && <HelperThread agentId={agent.id} helper={h} />}
          </li>
        ))}
      </ul>
      {shown.length < list.length && (
        <button className="link-more" onClick={() => setAll(true)}>
          {list.length - shown.length} earlier
        </button>
      )}
    </section>
  );
}

export function Work({
  agent,
  events,
  error,
  openHelper,
  onOpenHelper,
  now,
}: {
  agent: Agent;
  events: WorkEvent[] | null;
  error: string | null;
  openHelper: string | null;
  onOpenHelper: (id: string | null) => void;
  now: number;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.scrollIntoView({ block: "nearest" });
  }, []);
  return (
    <div className="work-panel" ref={ref}>
      <Helpers agent={agent} open={openHelper} onOpen={onOpenHelper} now={now} />
      {error ? (
        <p className="quiet">{error}</p>
      ) : !events ? (
        <p className="quiet">Reading the transcript…</p>
      ) : events.length === 0 ? (
        <p className="quiet">Nothing written yet.</p>
      ) : (
        <Thread events={events} asker="You" className="work" />
      )}
    </div>
  );
}
