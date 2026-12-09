import { ReactNode, useEffect } from "react";
import { portraitURL } from "../office/art";

export function Portrait({ who, size = 28, tone }: { who: { name: string; role: string }; size?: number; tone?: string }) {
  return (
    <span className={`portrait${tone ? ` t-${tone}` : ""}`} style={{ width: size, height: size }}>
      <img src={portraitURL(who)} alt="" width={size} height={size} />
    </span>
  );
}

/** A dialog's head when there's no one to show: an icon on an empty tile. */
export function IconHead({ children }: { children: ReactNode }) {
  return (
    <span className="portrait t-empty" style={{ width: 52, height: 52 }} aria-hidden="true">
      <svg viewBox="0 0 16 16" width="22" height="22">
        {children}
      </svg>
    </span>
  );
}

/** The card you get when you talk to someone: a game-style dialog anchored to the bottom. */
export function Dialog({
  label,
  wide,
  head,
  title,
  sub,
  onClose,
  children,
  footer,
}: {
  label: string;
  /** Room for a screen: nearly the whole window. */
  wide?: boolean;
  head: ReactNode;
  title: ReactNode;
  sub?: ReactNode;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        // Escape closes an open skill list first, not the whole card.
        if (document.querySelector(".slash-menu, .more-menu")) return;
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  return (
    <section className={wide ? "dialog wide" : "dialog"} role="dialog" aria-label={label}>
      <header className="dialog-head">
        {head}
        <div className="dialog-title">
          <h2>{title}</h2>
          {sub && <p>{sub}</p>}
        </div>
        <button className="close" onClick={onClose} aria-label="Close">
          <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
            <path d="M2 2l8 8M10 2l-8 8" />
          </svg>
        </button>
      </header>
      <div className="dialog-body">{children}</div>
      {footer && <footer className="dialog-foot">{footer}</footer>}
    </section>
  );
}
