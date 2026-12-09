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
