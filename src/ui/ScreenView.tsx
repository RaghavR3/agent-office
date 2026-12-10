import { useEffect, useRef } from "react";
import { api, Screen, screenSrc } from "../api";

// Answers sent from each screen, so a page that reloads (the agent changed it, or you came back
// to it) can mark them again. Kept while the office is open.
const answered = new Map<string, string[]>();

/**
 * A page an agent built for its work. It runs sandboxed: its own scripts work, but it can't
 * reach the office, your files or the network. Its buttons message the agent through office.js,
 * and only count while your pointer is on the page, so a page can't send things on its own.
 * Every send gets an answer back, so the page can show it went (or didn't).
 */
export function ScreenView({
  screen,
  to,
  working,
  onSend,
}: {
  screen: Screen;
  to?: string;
  /** The agent is at work, so the page may change: a line moves along its top edge. */
  working?: boolean;
  /** Resolves with whether the message waits for the agent's turn to end. */
  onSend: (text: string) => Promise<{ queued?: boolean } | void>;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const over = useRef(false);
  const lastSend = useRef(0);
  // Where you'd scrolled to, so a reload after the agent changes the page keeps your place.
  const scroll = useRef<Record<string, number>>({});

  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      if (e.source !== frame.current?.contentWindow) return;
      const d = e.data;
      if (!d || d.agentOffice !== 1) return;
      if (d.type === "scroll" && typeof d.y === "number") {
        scroll.current[screen.path] = d.y;
      } else if (d.type === "open" && typeof d.url === "string" && /^https?:\/\//i.test(d.url) && over.current) {
        api.openLink(d.url);
      } else if (d.type === "send" && typeof d.text === "string") {
        const ack = (r: { ok: boolean; queued?: boolean; error?: string }) =>
          frame.current?.contentWindow?.postMessage({ agentOffice: 1, type: "ack", id: d.id, to, ...r }, "*");
        const text = d.text.trim().slice(0, 8000);
        if (!text || !over.current) return ack({ ok: false, error: "Only a click on the page can send." });
        if (Date.now() - lastSend.current < 1000) return ack({ ok: false, error: "One at a time: try again in a second." });
        lastSend.current = Date.now();
        onSend(text).then(
          (r) => {
            const keys = Array.isArray(d.keys) ? d.keys.filter((k: unknown) => typeof k === "string").slice(0, 50) : [];
            answered.set(screen.path, [...(answered.get(screen.path) ?? []), ...keys]);
            ack({ ok: true, queued: !!r?.queued });
          },
          (e) => ack({ ok: false, error: String(e) }),
        );
      } else if (d.type === "hello") {
        const keys = answered.get(screen.path) ?? [];
        if (keys.length) frame.current?.contentWindow?.postMessage({ agentOffice: 1, type: "answered", keys }, "*");
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [screen.path, to, onSend]);

  return (
    <div className="screen-wrap">
      <iframe
        ref={frame}
        className="screen-frame"
        title={screen.title}
        sandbox="allow-scripts"
        src={screenSrc(screen, scroll.current[screen.path])}
        onMouseEnter={() => (over.current = true)}
        onMouseLeave={() => (over.current = false)}
      />
      {working && <div className="screen-busy" aria-hidden="true" />}
    </div>
  );
}
