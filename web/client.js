// The Rust app owns all state. This client applies ordered UI operations.
const root = document.querySelector("#app");
const error = document.querySelector("#crusty-error");
const nodes = new Map();
let events, watchdog;
let version, pending = Promise.resolve();

function apply([op, id, a, b, c]) {
  let el = nodes.get(id);
  switch (op) {
    case "text":
      if (el) el.data = a;
      else nodes.set(id, document.createTextNode(a));
      return;
    case "place":
      (a == null ? root : nodes.get(a)).insertBefore(el, b == null ? null : nodes.get(b));
      return;
    case "remove":
      el.remove();
      nodes.delete(id);
      return;
    case "create":
    case "replace": {
      const next = document.createElement(a);
      if (el) {
        next.append(...el.childNodes);
        el.replaceWith(next);
      }
      nodes.set(id, next);
      if (a === "button") next.dataset.id = id;
      next.className = b;
      if (c) next.disabled = true;
      return;
    }
    case "update":
      if (a != null) el.className = a;
      if (b != null) el.disabled = b;
  }
}
function show(message) {
  error.textContent = message || "";
  error.hidden = !message;
}
function receive({data}) {
  keepAlive();
  const msg = JSON.parse(data);
  if ("error" in msg) show(msg.error);
  if (msg.css || (msg.reset && version !== undefined)) document.querySelector("#style").href = "/style.css?" + Date.now();
  if (msg.reset) {
    root.replaceChildren();
    nodes.clear();
    version = msg.version;
  }
  if (msg.ops && msg.version === version) {
    msg.ops.forEach(apply);
    if (msg.reset) {
      const id = version;
      requestAnimationFrame(() => requestAnimationFrame(() => {
        if (version === id) fetch("/frame/" + id, {method:"POST"}).catch(() => {});
      }));
    }
  }
}

// Some mobile browsers leave an apparently open stream after sleep.
function keepAlive() {
  clearTimeout(watchdog);
  watchdog = setTimeout(connect, 13000);
}
function connect() {
  events?.close();
  events = new EventSource("/events");
  events.onmessage = receive;
  events.addEventListener("heartbeat", keepAlive);
  events.onerror = () => show("Preview disconnected. Reconnecting…");
  keepAlive();
}
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) connect();
});
window.addEventListener("online", connect);
window.addEventListener("pageshow", e => { if (e.persisted) connect(); });
connect();
root.addEventListener("click", e => {
  const button = e.target.closest("button[data-id]");
  if (!button || button.disabled) return;
  const path = "/click/" + version + "/" + button.dataset.id;
  pending = pending.then(() => fetch(path, {method:"POST"})).catch(() => {});
});
