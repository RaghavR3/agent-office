import { useEffect, useState } from "react";
import { Agent, Screen, Snapshot, ago, needsYou, screenSrc } from "../api";
import { Dialog, Portrait } from "./Dialog";
import { ScreenView } from "./ScreenView";

/** A screen with whoever built it, if they're still in the office. */
type Tile = { screen: Screen; agent?: Agent };

const rank = (a?: Agent) => (!a ? 4 : needsYou(a) || a.state === "waiting" ? 0 : a.state === "working" || a.state === "starting" ? 1 : a.state === "done" ? 2 : 3);
const stateWord = (a?: Agent) => (!a ? "Left the office" : rank(a) === 0 ? "Needs you" : rank(a) === 1 ? "Working" : a.state === "done" ? "Done" : "Free");
const stateTone = (a?: Agent) => (!a ? "none" : ["red", "blue", "green", "none"][rank(a)]);

/** Every agent's latest screen, the ones that need you first, then everything they built before. */
export function screenTiles(snap: Snapshot) {
  const workers = snap.agents.filter((a) => a.role === "worker");
  const now: Tile[] = workers
    .filter((a) => a.screens.length)
    .map((a) => ({ screen: a.screens[0], agent: a }))
    .sort((x, y) => rank(x.agent) - rank(y.agent) || y.screen.updatedAt - x.screen.updatedAt);
  const earlier: Tile[] = [
    ...workers.flatMap((a) => a.screens.slice(1).map((screen) => ({ screen, agent: a }))),
    ...snap.earlierScreens.map((screen) => ({ screen })),
  ].sort((x, y) => y.screen.updatedAt - x.screen.updatedAt);
  return { now, earlier };
}

const SHOWN = 12;

/**
 * The Screens view: each tile is the page itself, live and scaled down. Tiles only look; click
 * one to open it, where its buttons work.
 */
export function ScreensView({
  snap,
  now,
  onOpen,
  onClose,
}: {
  snap: Snapshot;
  now: number;
  onOpen: (t: Tile) => void;
  onClose: () => void;
}) {
  const { now: current, earlier } = screenTiles(snap);
  const [all, setAll] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  const grid = (tiles: Tile[]) => (
    <div className="tile-grid">
      {tiles.map((t) => (
        <article key={t.screen.path} className={`tile t-${stateTone(t.agent)}`}>
          <header className="tile-head">
            <Portrait who={{ name: t.screen.agent, role: "worker" }} size={26} />
            <b>{t.screen.agent}</b>
            <span className="quiet">{t.agent ? (snap.rooms.find((r) => r.id === t.agent!.roomId)?.name ?? t.screen.room) : t.screen.room}</span>
            <span className="spacer" />
            <span className={`state t-${stateTone(t.agent)}`}>{stateWord(t.agent)}</span>
          </header>
          <div className="tile-frame">
            <iframe sandbox="allow-scripts" loading="lazy" tabIndex={-1} aria-hidden="true" title="" src={screenSrc(t.screen)} />
          </div>
          <footer className="tile-foot">
            <b>{t.screen.title}</b>
            <span className="quiet">{ago(t.screen.updatedAt, now)}</span>
          </footer>
          <button className="tile-open" aria-label={`Open ${t.screen.agent}'s screen: ${t.screen.title}`} onClick={() => onOpen(t)} />
        </article>
      ))}
    </div>
  );

  return (
    <section className="screens-view" role="dialog" aria-label="Screens">
      <header className="screens-head">
        <div>
          <h2>Screens</h2>
          <p className="quiet">What each agent built for its work, the ones that need you first. Click one to open it.</p>
        </div>
        <button className="close" onClick={onClose} aria-label="Close">
          <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
            <path d="M2 2l8 8M10 2l-8 8" />
          </svg>
        </button>
      </header>
      <div className="screens-body">
        {current.length === 0 && earlier.length === 0 ? (
          <p className="quiet">
            No screens yet. Agents build one when their work is easier to see than to read: a decision, a dashboard, a draft.
          </p>
        ) : (
          <>
            {current.length > 0 && (
              <>
                <h3>Now</h3>
                {grid(current)}
              </>
            )}
            {earlier.length > 0 && (
              <>
                <h3>Earlier</h3>
                {grid(all ? earlier : earlier.slice(0, SHOWN))}
                {!all && earlier.length > SHOWN && (
                  <button className="btn ghost" onClick={() => setAll(true)}>
                    Show {earlier.length - SHOWN} more
                  </button>
                )}
              </>
            )}
          </>
        )}
      </div>
    </section>
  );
}

/** A screen left by an agent who isn't in the office any more: there's nobody to answer it. */
export function EarlierScreenDialog({ screen, now, onClose }: { screen: Screen; now: number; onClose: () => void }) {
  const [note, setNote] = useState<string | null>(null);
  return (
    <Dialog
      label={screen.title}
      wide
      onClose={onClose}
      head={<Portrait who={{ name: screen.agent, role: "worker" }} size={52} />}
      title={screen.agent}
      sub={
        <>
          {screen.room && <span>{screen.room}</span>}
          <span>Left the office</span>
        </>
      }
    >
      <div className="view-bar">
        <b className="screen-title">{screen.title}</b>
        {note ? (
          <span className="screen-note bad" role="status">
            {note}
          </span>
        ) : (
          <span className="quiet">
            Built by {screen.agent} · updated {ago(screen.updatedAt, now)}
          </span>
        )}
      </div>
      <ScreenView
        screen={screen}
        onSend={() => {
          const why = `${screen.agent} isn't in the office any more, so there's nobody to send that to.`;
          setNote(why);
          return Promise.reject(why);
        }}
      />
    </Dialog>
  );
}
