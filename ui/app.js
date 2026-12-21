const LAYOUT_MODES = ["vertical", "horizontal", "hybrid", "collapsed"];
const role = new URLSearchParams(window.location.search).get("role") || "sidebar";
document.body.dataset.role = role;

const ICONS = {
  search: `<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg>`,
  code: `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m16 18 6-6-6-6"/><path d="m8 6-6 6 6 6"/></svg>`,
  mail: `<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="2"/><path d="m3 7 9 6 9-6"/></svg>`,
  close: `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6L6 18M6 6l12 12"/></svg>`,
  personal: `<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="8" r="4"/><path d="M4 20c0-4 4-6 8-6s8 2 8 6"/></svg>`,
  work: `<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="7" width="18" height="13" rx="2"/><path d="M8 7V5a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>`,
  research: `<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><polygon points="16.24 7.76 14.12 14.12 7.76 16.24 9.88 9.88 16.24 7.76"/></svg>`,
};

function spaceIcon(id, accent) {
  const svg = id === "ws-work" ? ICONS.work : id === "ws-research" ? ICONS.research : ICONS.personal;
  return `<span class="ws-icon" style="color:${accent}">${svg}</span>`;
}

function faviconHtml(url, title) {
  let host = "";
  try {
    host = new URL(url).hostname;
  } catch {
    host = "";
  }
  const fallback = title.slice(0, 1).toUpperCase();
  if (!host || host === "127.0.0.1" || host === "localhost") {
    return `<span class="tab-favicon">${fallback}</span>`;
  }
  const src = `https://icons.duckduckgo.com/ip3/${host}.ico`;
  return `<span class="tab-favicon"><img src="${src}" alt="" onerror="this.replaceWith(document.createTextNode('${fallback}'))"/></span>`;
}

const state = {
  layout: "vertical",
  pinned: [],
  workspaces: [],
  activeWorkspaceId: "ws-personal",
  bookmarks: [],
  downloads: [],
  blockedTrackers: 0,
  history: [],
  liveUrl: "",
  liveTitle: "",
};

const essentialsGridEl = document.getElementById("essentials-grid");
const workspaceListEl = document.getElementById("workspace-list");
const topbarWorkspacesEl = document.getElementById("topbar-workspaces");
const tabListEl = document.getElementById("tab-list");
const topbarTabsEl = document.getElementById("topbar-tabs");
const sidebarUrlInput = document.getElementById("sidebar-url-input");
const topbarUrlInput = document.getElementById("topbar-url-input");
const drawerEl = document.getElementById("drawer");
const panelSettingsEl = document.getElementById("panel-settings");
const panelBookmarksEl = document.getElementById("panel-bookmarks");
const panelHistoryEl = document.getElementById("panel-history");
const panelDownloadsEl = document.getElementById("panel-downloads");
const bookmarksListEl = document.getElementById("bookmarks-list");
const historyListEl = document.getElementById("history-list");
const downloadsListEl = document.getElementById("downloads-list");
const bookmarkBtn = document.getElementById("bookmark-btn");
const findBarEl = document.getElementById("find-bar");
const findInputEl = document.getElementById("find-input");
const statusMsgEl = document.getElementById("settings-status");

function activeWorkspace() {
  return state.workspaces.find((w) => w.id === state.activeWorkspaceId) || state.workspaces[0];
}

function activeTab() {
  const ws = activeWorkspace();
  if (!ws) return null;
  return ws.tabs.find((t) => t.id === ws.active_tab_id) || ws.tabs[0] || null;
}

function normalizeUrl(raw) {
  const trimmed = raw.trim();
  if (!trimmed) return "https://duckduckgo.com";
  if (trimmed.startsWith("https://")) return trimmed;
  if (trimmed.startsWith("http://")) return trimmed.replace(/^http:\/\//, "https://");
  if (trimmed.includes(".") && !trimmed.includes(" ")) return `https://${trimmed}`;
  return `https://duckduckgo.com/?q=${encodeURIComponent(trimmed)}`;
}

async function navigateCore(url) {
  await fetch("/api/navigate", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ url }),
  });
  await syncFromCore();
}

async function tabAction(action, extra = {}) {
  await fetch("/api/tabs", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ action, ...extra }),
  });
  await syncFromCore();
}

async function sendNavAction(action) {
  await fetch("/api/nav-action", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ action }),
  });
}

async function sendWindowAction(action) {
  await fetch("/api/window-action", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ action }),
  });
}

async function setLayout(mode) {
  state.layout = LAYOUT_MODES.includes(mode) ? mode : "vertical";
  render();
  await fetch("/api/layout", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ mode: state.layout }),
  });
}

async function switchWorkspace(wsId) {
  await fetch("/api/workspace", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id: wsId }),
  });
  await syncFromCore();
}

async function submitUrl(rawValue) {
  await navigateCore(normalizeUrl(rawValue));
}

function openDrawer(tab) {
  if (state.layout === "collapsed") {
    setLayout("hybrid");
  }
  drawerEl.classList.remove("hidden");
  document.getElementById("drawer-tab-settings").classList.toggle("active", tab === "settings");
  document.getElementById("drawer-tab-bookmarks").classList.toggle("active", tab === "bookmarks");
  document.getElementById("drawer-tab-history").classList.toggle("active", tab === "history");
  document.getElementById("drawer-tab-downloads").classList.toggle("active", tab === "downloads");
  panelSettingsEl.classList.toggle("hidden", tab !== "settings");
  panelBookmarksEl.classList.toggle("hidden", tab !== "bookmarks");
  panelHistoryEl.classList.toggle("hidden", tab !== "history");
  panelDownloadsEl.classList.toggle("hidden", tab !== "downloads");
  syncStats();
}

function renderBookmarks() {
  bookmarksListEl.innerHTML = "";
  if (state.bookmarks.length === 0) {
    const li = document.createElement("li");
    li.className = "history-item";
    li.textContent = "No bookmarks yet";
    bookmarksListEl.appendChild(li);
    return;
  }
  for (const bm of state.bookmarks) {
    const li = document.createElement("li");
    li.className = "history-item";
    li.title = bm.url;
    li.textContent = bm.title || bm.url.replace(/^https?:\/\//, "");
    li.onclick = () => submitUrl(bm.url);
    bookmarksListEl.appendChild(li);
  }
}

function renderDownloads() {
  downloadsListEl.innerHTML = "";
  if (state.downloads.length === 0) {
    const li = document.createElement("li");
    li.className = "history-item";
    li.textContent = "No downloads yet";
    downloadsListEl.appendChild(li);
    return;
  }
  for (const dl of state.downloads) {
    const li = document.createElement("li");
    li.className = "history-item";
    li.textContent = dl.complete ? `✓ ${dl.file_name}` : `${dl.percent}% · ${dl.file_name}`;
    downloadsListEl.appendChild(li);
  }
}

function renderHistory() {
  historyListEl.innerHTML = "";
  if (state.history.length === 0) {
    const li = document.createElement("li");
    li.className = "history-item";
    li.textContent = "No history yet";
    historyListEl.appendChild(li);
    return;
  }
  for (const url of state.history) {
    const li = document.createElement("li");
    li.className = "history-item";
    li.title = url;
    li.textContent = url.replace(/^https?:\/\//, "");
    li.onclick = () => submitUrl(url);
    historyListEl.appendChild(li);
  }
}

function render() {
  const ws = activeWorkspace();
  if (ws) {
    document.documentElement.style.setProperty("--accent", ws.accent);
  }
  document.body.dataset.layout = state.layout;
  document.getElementById("blocked-count").textContent = String(state.blockedTrackers);

  document.querySelectorAll("[data-set-layout]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.setLayout === state.layout);
  });

  essentialsGridEl.innerHTML = "";
  for (const ess of state.pinned) {
    const btn = document.createElement("button");
    btn.className = "essential-tile";
    btn.title = `${ess.title} (middle-click to unpin)`;
    btn.innerHTML = `${faviconHtml(ess.url, ess.title)}<span class="label">${ess.title}</span>`;
    btn.onclick = () => tabAction("create", { url: ess.url, title: ess.title });
    btn.addEventListener("auxclick", async (e) => {
      if (e.button === 1) {
        e.preventDefault();
        await fetch("/api/pinned", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ action: "remove", url: ess.url }),
        });
        await syncFromCore();
      }
    });
    essentialsGridEl.appendChild(btn);
  }

  workspaceListEl.innerHTML = "";
  topbarWorkspacesEl.innerHTML = "";
  for (const w of state.workspaces) {
    const btn = document.createElement("button");
    btn.className = `workspace-btn${ws && w.id === ws.id ? " active" : ""}`;
    btn.title = state.workspaces.length > 1 ? `${w.name} (middle-click to remove)` : w.name;
    btn.innerHTML = `${spaceIcon(w.id, w.accent)}<span class="label">${w.name}</span>`;
    btn.onclick = () => switchWorkspace(w.id);
    btn.addEventListener("auxclick", async (e) => {
      if (e.button === 1 && state.workspaces.length > 1) {
        e.preventDefault();
        await fetch("/api/spaces", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ action: "delete", id: w.id }),
        });
        await syncFromCore();
      }
    });
    workspaceListEl.appendChild(btn);

    const topBtn = document.createElement("button");
    topBtn.className = `topbar-tab${ws && w.id === ws.id ? " active" : ""}`;
    topBtn.innerHTML = `${spaceIcon(w.id, w.accent)}<span>${w.name}</span>`;
    topBtn.onclick = () => switchWorkspace(w.id);
    topbarWorkspacesEl.appendChild(topBtn);
  }

  const tabs = ws ? ws.tabs : [];
  const current = activeTab();
  const displayUrl = state.liveUrl || (current ? current.url : "https://duckduckgo.com");
  if (document.activeElement !== sidebarUrlInput) sidebarUrlInput.value = displayUrl;
  if (document.activeElement !== topbarUrlInput) topbarUrlInput.value = displayUrl;
  if (bookmarkBtn) {
    bookmarkBtn.classList.toggle("bookmarked", state.bookmarks.some((b) => b.url === displayUrl));
  }

  tabListEl.innerHTML = "";
  topbarTabsEl.innerHTML = "";
  for (const t of tabs) {
    const isActive = current && t.id === current.id;
    const li = document.createElement("li");
    li.className = `tab-item${isActive ? " active" : ""}`;
    li.title = t.url;
    li.innerHTML = `
      ${faviconHtml(t.url, t.title)}
      <span class="tab-title label">${t.title}</span>
      <button class="tab-close label" title="Close tab" aria-label="Close tab">${ICONS.close}</button>
    `;
    li.onclick = (e) => {
      if (e.target.closest(".tab-close")) {
        tabAction("close", { tab_id: t.id });
        return;
      }
      tabAction("activate", { tab_id: t.id });
    };
    li.addEventListener("auxclick", (e) => {
      if (e.button === 1) {
        e.preventDefault();
        tabAction("close", { tab_id: t.id });
      }
    });
    tabListEl.appendChild(li);

    const topTab = document.createElement("button");
    topTab.className = `topbar-tab${isActive ? " active" : ""}`;
    topTab.innerHTML = `${faviconHtml(t.url, t.title)}<span>${t.title}</span>`;
    topTab.onclick = () => tabAction("activate", { tab_id: t.id });
    topTab.addEventListener("auxclick", (e) => {
      if (e.button === 1) {
        e.preventDefault();
        tabAction("close", { tab_id: t.id });
      }
    });
    topbarTabsEl.appendChild(topTab);
  }
}

document.getElementById("sidebar-url-form").onsubmit = (e) => {
  e.preventDefault();
  submitUrl(sidebarUrlInput.value);
};

document.getElementById("topbar-url-form").onsubmit = (e) => {
  e.preventDefault();
  submitUrl(topbarUrlInput.value);
};

document.getElementById("nav-back").onclick = () => sendNavAction("back");
document.getElementById("nav-forward").onclick = () => sendNavAction("forward");
document.getElementById("nav-reload").onclick = () => sendNavAction("reload");
document.getElementById("top-back").onclick = () => sendNavAction("back");
document.getElementById("top-forward").onclick = () => sendNavAction("forward");
document.getElementById("top-reload").onclick = () => sendNavAction("reload");
document.getElementById("pip-btn").onclick = () => sendWindowAction("pip");
document.getElementById("topbar-pip").onclick = () => sendWindowAction("pip");
document.getElementById("fs-btn").onclick = () => sendWindowAction("fullscreen");
document.getElementById("topbar-fs").onclick = () => sendWindowAction("fullscreen");

document.getElementById("sidebar-collapse-btn").onclick = () =>
  setLayout(state.layout === "hybrid" ? "collapsed" : state.layout === "collapsed" ? "hybrid" : "vertical");
document.getElementById("top-sidebar-toggle").onclick = () =>
  setLayout(state.layout === "horizontal" ? "collapsed" : state.layout === "collapsed" ? "hybrid" : state.layout === "hybrid" ? "horizontal" : "vertical");

document.getElementById("opt-autohide").onchange = async (e) => {
  await fetch("/api/autohide", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ mode: e.target.value }),
  });
  statusMsgEl.textContent = "Auto-hide updated.";
};

async function sendHoverReveal(panel, open) {
  const hide = document.body.dataset.autohide || "none";
  if (hide === "none") return;
  try {
    await fetch("/api/hover-reveal", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ panel, open }),
    });
  } catch {
    // ignore
  }
}

const sidebarEl = document.getElementById("sidebar");
const topbarEl = document.getElementById("topbar");
sidebarEl.addEventListener("mouseenter", () => sendHoverReveal("sidebar", true));
sidebarEl.addEventListener("mouseleave", () => sendHoverReveal("sidebar", false));
topbarEl.addEventListener("mouseenter", () => sendHoverReveal("topbar", true));
topbarEl.addEventListener("mouseleave", () => sendHoverReveal("topbar", false));

document.getElementById("open-settings-btn").onclick = () => openDrawer("settings");
document.getElementById("open-bookmarks-btn").onclick = () => openDrawer("bookmarks");
document.getElementById("open-downloads-btn").onclick = () => openDrawer("downloads");
document.getElementById("open-history-btn").onclick = () => openDrawer("history");
document.getElementById("drawer-tab-settings").onclick = () => openDrawer("settings");
document.getElementById("drawer-tab-bookmarks").onclick = () => openDrawer("bookmarks");
document.getElementById("drawer-tab-history").onclick = () => openDrawer("history");
document.getElementById("drawer-tab-downloads").onclick = () => openDrawer("downloads");
document.getElementById("drawer-close").onclick = () => drawerEl.classList.add("hidden");

if (bookmarkBtn) {
  bookmarkBtn.onclick = async () => {
    const current = activeTab();
    const url = state.liveUrl || (current ? current.url : "https://duckduckgo.com");
    const title = state.liveTitle || (current ? current.title : url);
    await fetch("/api/bookmark", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ url, title }),
    });
    await syncFromCore();
  };
}

document.getElementById("zoom-in").onclick = () =>
  fetch("/api/zoom", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ level: 0.5 }) });
document.getElementById("zoom-out").onclick = () =>
  fetch("/api/zoom", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ level: -0.5 }) });
document.getElementById("zoom-reset").onclick = () =>
  fetch("/api/zoom", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ level: 0.0 }) });

window.openFindBar = () => {
  findBarEl.classList.remove("hidden");
  findInputEl.focus();
  findInputEl.select();
};
findBarEl.onsubmit = (e) => {
  e.preventDefault();
  fetch("/api/find", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ query: findInputEl.value, forward: true, stop: false }) });
};
document.getElementById("find-next").onclick = () =>
  fetch("/api/find", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ query: findInputEl.value, forward: true, stop: false }) });
document.getElementById("find-prev").onclick = () =>
  fetch("/api/find", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ query: findInputEl.value, forward: false, stop: false }) });
document.getElementById("find-close").onclick = () => {
  findBarEl.classList.add("hidden");
  fetch("/api/find", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ query: "", stop: true }) });
};

async function savePrivacySettings() {
  const payload = {
    adblock_enabled: document.getElementById("opt-adblock").checked,
    https_only: document.getElementById("opt-https").checked,
    strip_params: document.getElementById("opt-strip").checked,
  };
  await fetch("/api/privacy", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  statusMsgEl.textContent = "Settings saved.";
}

document.getElementById("opt-adblock").onchange = savePrivacySettings;
document.getElementById("opt-https").onchange = savePrivacySettings;
document.getElementById("opt-strip").onchange = savePrivacySettings;

document.getElementById("btn-clear-data").onclick = async () => {
  await fetch("/api/clear-data", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ cache: true, cookies: true }),
  });
  state.history = [];
  renderHistory();
  statusMsgEl.textContent = "Cache, cookies, and history cleared.";
};

document.getElementById("btn-update-filters").onclick = async () => {
  await fetch("/api/update-filters", { method: "POST" });
  statusMsgEl.textContent = "Updating ad blocker lists…";
};

document.querySelectorAll("[data-set-layout]").forEach((btn) => {
  btn.onclick = () => setLayout(btn.dataset.setLayout);
});

const onNewTab = async () => {
  await tabAction("create", { url: "https://duckduckgo.com", title: "New Tab" });
};

document.getElementById("new-tab-btn").onclick = onNewTab;
document.getElementById("topbar-new-tab").onclick = onNewTab;

document.getElementById("pin-current-btn").onclick = async () => {
  const current = activeTab();
  const url = state.liveUrl || (current ? current.url : "https://duckduckgo.com");
  const title = state.liveTitle || (current ? current.title : url);
  await fetch("/api/pinned", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ action: "add", url, title }),
  });
  await syncFromCore();
};

document.getElementById("new-space-btn").onclick = async () => {
  await fetch("/api/spaces", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ action: "create", name: "" }),
  });
  await syncFromCore();
};

window.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "l") {
    e.preventDefault();
    const input = role === "topbar" ? topbarUrlInput : sidebarUrlInput;
    input.focus();
    input.select();
  } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "t") {
    e.preventDefault();
    onNewTab();
  }
});

async function syncStats() {
  try {
    const res = await fetch("/api/stats");
    if (!res.ok) return;
    const data = await res.json();
    state.blockedTrackers = data.blocked_count || 0;
    state.history = data.history || [];
    state.downloads = data.downloads || [];
    state.liveUrl = data.live_url || "";
    state.liveTitle = data.live_title || "";
    document.getElementById("blocked-count").textContent = String(state.blockedTrackers);
    document.getElementById("opt-adblock").checked = !!data.adblock_enabled;
    document.getElementById("opt-https").checked = !!data.https_only;
    document.getElementById("opt-strip").checked = !!data.strip_params;
    renderHistory();
    renderBookmarks();
    renderDownloads();
  } catch {
    // ignore
  }
}

async function syncFromCore() {
  try {
    const res = await fetch("/api/state");
    if (!res.ok) return;
    const data = await res.json();
    if (data.theme) {
      const root = document.documentElement.style;
      root.setProperty("--bg", data.theme.background);
      root.setProperty("--surface", data.theme.surface);
      root.setProperty("--surface-hover", data.theme.surface_hover);
      root.setProperty("--text", data.theme.text);
      root.setProperty("--muted", data.theme.muted);
    }
    if (data.state) {
      state.workspaces = data.state.workspaces || [];
      state.activeWorkspaceId = data.state.active_workspace_id || "ws-personal";
      state.bookmarks = data.state.bookmarks || [];
      state.pinned = data.state.pinned || [];
      state.layout = LAYOUT_MODES.includes(data.state.layout) ? data.state.layout : "vertical";
      document.body.dataset.autohide = data.state.auto_hide || "none";
      const hideEl = document.getElementById("opt-autohide");
      if (hideEl && data.state.auto_hide) hideEl.value = data.state.auto_hide;
    }
    render();
  } catch {
    // ignore
  }
}

syncFromCore();
syncStats();
setInterval(() => {
  syncFromCore();
  syncStats();
}, 1000);
