import { useEffect, useRef } from "react";
import { api, Screen, screenSrc } from "../api";

/**
 * A page an agent built for its work. It runs sandboxed: its own scripts work, but it can't
 * reach the office, your files or the network. Its buttons message the agent through office.js,
 * and only count while your pointer is on the page, so a page can't send things on its own.
 */
export function ScreenView({ screen, onSend }: { screen: Screen; onSend: (text: string) => void }) {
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
        const text = d.text.trim().slice(0, 4000);
        if (!text || !over.current || Date.now() - lastSend.current < 1000) return;
        lastSend.current = Date.now();
        onSend(text);
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [screen.path, onSend]);

  return (
    <iframe
      ref={frame}
      className="screen-frame"
      title={screen.title}
      sandbox="allow-scripts"
      src={screenSrc(screen, scroll.current[screen.path])}
      onMouseEnter={() => (over.current = true)}
      onMouseLeave={() => (over.current = false)}
    />
  );
}
