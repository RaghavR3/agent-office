// Agent Office screen kit: lets a screen talk to the office around it.
// office.send("…") messages the agent that built the screen, as if you'd typed it.
// office.open(url) opens a web link in your browser.
// Any element with data-send="…" sends that text when clicked (or its own text, if empty).
(() => {
  const post = (msg) => window.parent.postMessage({ agentOffice: 1, ...msg }, "*");
  window.office = {
    send: (text) => post({ type: "send", text: String(text) }),
    open: (url) => post({ type: "open", url: String(url) }),
  };
  // The office reloads a screen when it changes; this keeps your place on the page.
  const at = /#office-y=(\d+)/.exec(location.hash);
  if (at) addEventListener("load", () => scrollTo(0, Number(at[1])));
  let t = 0;
  addEventListener("scroll", () => {
    clearTimeout(t);
    t = setTimeout(() => post({ type: "scroll", y: scrollY }), 150);
  }, { passive: true });
  document.addEventListener("click", (e) => {
    const el = e.target instanceof Element ? e.target.closest("[data-send], a[href]") : null;
    if (!el) return;
    if (el.hasAttribute("data-send")) {
      e.preventDefault();
      window.office.send(el.getAttribute("data-send") || el.textContent.trim());
    } else if (/^https?:/.test(el.href)) {
      e.preventDefault();
      window.office.open(el.href);
    }
  });
})();
