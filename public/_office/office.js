// Agent Office screen kit: lets a screen talk to the office around it.
// - data-send="…" on a button sends that text to the agent that built the screen, as your reply.
//   The button is marked once the office has passed it on, and a note at the bottom says so.
//   The office remembers what was sent, so the marks come back when the page reloads.
// - On a page with more than one question (each in a .question box, or an element with
//   data-question="…"), clicks pick one answer per question instead, and a bar at the bottom
//   sends them all in one message. <body data-office-send="instant|batch"> overrides the choice.
// - office.send("…") sends from a script; office.open(url) opens a web link in your browser.
(() => {
  let seq = 0;
  const waiting = new Map();
  const post = (msg) => window.parent.postMessage({ agentOffice: 1, ...msg }, "*");
  const send = (text, done, keys = []) => {
    const id = ++seq;
    waiting.set(id, done || (() => {}));
    post({ type: "send", text: String(text), id, keys });
  };
  window.office = {
    send: (text) => send(text),
    open: (url) => post({ type: "open", url: String(url) }),
  };
  // The office answers every send: passed on to the agent, or why not. On load it also says
  // which answers were already sent from this page.
  addEventListener("message", (e) => {
    const d = e.data;
    if (e.source !== window.parent || !d || d.agentOffice !== 1) return;
    if (d.type === "answered" && Array.isArray(d.keys)) return showAnswered(d.keys);
    if (d.type !== "ack") return;
    const done = waiting.get(d.id);
    waiting.delete(d.id);
    if (done) done(d);
  });
  addEventListener("DOMContentLoaded", () => post({ type: "hello" }));

  // The office reloads a screen when it changes; this keeps your place on the page.
  const at = /#office-y=(\d+)/.exec(location.hash);
  if (at) addEventListener("load", () => scrollTo(0, Number(at[1])));
  let t = 0;
  addEventListener("scroll", () => {
    clearTimeout(t);
    t = setTimeout(() => post({ type: "scroll", y: scrollY }), 150);
  }, { passive: true });

  // ---- the bar at the bottom: answers picked so far, or what just happened ----
  let bar = null;
  let fade = 0;
  const showBar = (text, tone, actions = []) => {
    clearTimeout(fade);
    if (!bar) {
      bar = document.createElement("div");
      bar.className = "office-bar";
      bar.setAttribute("role", "status");
      document.body.appendChild(bar);
      document.body.classList.add("office-has-bar");
    }
    bar.className = `office-bar${tone ? ` ${tone}` : ""}`;
    bar.replaceChildren(Object.assign(document.createElement("span"), { textContent: text }));
    for (const [label, main, onClick] of actions) {
      const b = Object.assign(document.createElement("button"), { type: "button", textContent: label, className: main ? "main" : "" });
      b.addEventListener("click", onClick);
      bar.appendChild(b);
    }
  };
  const hideBarSoon = () => {
    clearTimeout(fade);
    fade = setTimeout(() => {
      bar?.remove();
      bar = null;
      document.body.classList.remove("office-has-bar");
    }, 4000);
  };

  // ---- questions and answers ----
  const groupOf = (el) => el.closest(".question, [data-question]");
  const answerOf = (el) => el.getAttribute("data-send") || el.textContent.replace(/\s+/g, " ").trim();
  const questionOf = (g) => {
    if (g.dataset.question) return g.dataset.question;
    const h = g.querySelector("h1, h2, h3, h4");
    if (h) return h.textContent.replace(/\s+/g, " ").trim();
    const c = g.cloneNode(true);
    c.querySelectorAll("button, [data-send]").forEach((n) => n.remove());
    return c.textContent.replace(/\s+/g, " ").trim().slice(0, 200);
  };
  // Which answer to which question, so a reload can find it again.
  const keyOf = (el) => {
    const g = groupOf(el);
    return `${g ? questionOf(g) : ""} → ${answerOf(el)}`;
  };
  const showAnswered = (keys) => {
    const sent = new Set(keys);
    document.querySelectorAll("[data-send]").forEach((el) => sent.has(keyOf(el)) && mark(el, "office-sent"));
  };
  // A message sent while the agent is busy waits for its turn to end.
  const waits = (r) => (r.queued ? ` It waits until ${r.to || "the agent"} finishes this turn.` : "");
  const groups = () => [...new Set([...document.querySelectorAll("[data-send]")].map(groupOf).filter(Boolean))];
  const batch = () => {
    const mode = document.body.dataset.officeSend;
    return mode === "batch" || (mode !== "instant" && groups().length > 1);
  };
  const mark = (el, cls) => {
    const g = groupOf(el) || el.parentElement;
    g.querySelectorAll("[data-send]").forEach((b) => {
      b.classList.remove("office-picked", "office-sent", "office-dim");
      if (b !== el && groupOf(b) === groupOf(el)) b.classList.add("office-dim");
    });
    el.classList.add(cls);
  };
  const picks = new Map();

  const showPicks = () => {
    const all = groups();
    if (!picks.size) {
      bar?.remove();
      bar = null;
      document.body.classList.remove("office-has-bar");
      return;
    }
    showBar(`${picks.size} of ${all.length} answered`, "", [
      ["Clear", false, clear],
      [picks.size === 1 ? "Send answer" : "Send answers", true, sendPicks],
    ]);
  };
  const clear = () => {
    picks.forEach((el) => {
      const g = groupOf(el);
      g.querySelectorAll("[data-send]").forEach((b) => b.classList.remove("office-picked", "office-dim"));
    });
    picks.clear();
    showPicks();
  };
  const sendPicks = () => {
    const order = groups().filter((g) => picks.has(g));
    const lines = order.map((g) => `- ${questionOf(g)} → ${answerOf(picks.get(g))}`);
    const text = lines.length === 1 ? lines[0].slice(2) : `My answers from your screen:\n${lines.join("\n")}`;
    showBar("Sending…", "");
    send(text, (r) => {
      if (r.ok) {
        order.forEach((g) => mark(picks.get(g), "office-sent"));
        picks.clear();
        showBar(`Sent ${order.length === 1 ? "your answer" : `${order.length} answers`}${r.to ? ` to ${r.to}` : ""}.${waits(r)}`, "ok");
        hideBarSoon();
      } else {
        showBar(r.error || "That didn't send. Try again.", "bad", [["Send again", true, sendPicks]]);
      }
    }, order.map((g) => keyOf(picks.get(g))));
  };

  document.addEventListener("click", (e) => {
    const el = e.target instanceof Element ? e.target.closest("[data-send], a[href]") : null;
    if (!el || (bar && bar.contains(el))) return;
    if (!el.hasAttribute("data-send")) {
      if (/^https?:/.test(el.href)) {
        e.preventDefault();
        window.office.open(el.href);
      }
      return;
    }
    e.preventDefault();
    const g = groupOf(el);
    if (batch() && g) {
      if (picks.get(g) === el) {
        picks.delete(g);
        g.querySelectorAll("[data-send]").forEach((b) => b.classList.remove("office-picked", "office-dim"));
      } else {
        picks.set(g, el);
        mark(el, "office-picked");
      }
      showPicks();
      return;
    }
    el.classList.add("office-busy");
    send(answerOf(el), (r) => {
      el.classList.remove("office-busy");
      if (r.ok) {
        mark(el, "office-sent");
        showBar(`Sent${r.to ? ` to ${r.to}` : ""}: ${answerOf(el)}${waits(r)}`, "ok");
      } else {
        showBar(r.error || "That didn't send. Try again.", "bad");
      }
      hideBarSoon();
    }, [keyOf(el)]);
  });
})();
