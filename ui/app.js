"use strict";

/* Vesper chrome UI. Three CEF views load this page: ?role=sidebar,
   ?role=topbar, and ?role=drawer (floating overlay panel for
   settings/saved/history/files). All user/page-derived strings are inserted with
   textContent — never innerHTML — so a crafted page title cannot
   execute script in the privileged chrome. */

const LAYOUT_MODES = ["vertical", "horizontal", "hybrid", "collapsed"];
const queryParams = new URLSearchParams(window.location.search);
const roleParam = queryParams.get("role");
const role = ["topbar", "drawer", "hover"].includes(roleParam) ? roleParam : "sidebar";
if (role === "hover") {
  // Invisible edge strip: touching it reveals the auto-hidden bar.
  document.documentElement.style.background = "transparent";
  document.body.style.background = "transparent";
  document.body.innerHTML = "";
  const panel = queryParams.get("panel") === "topbar" ? "topbar" : "sidebar";
  document.addEventListener("mouseenter", () => {
    post("/api/hover-reveal", { panel, open: true });
  });
}
document.body.dataset.role = role;

/* Session token injected by the core into index.html. The core replaces
   every occurrence of the placeholder, including the variable name, so
   recover the token from the script text if the global is missing. */
function resolveToken() {
  const injected = window.__VESPER_TOKEN__;
  if (typeof injected === "string" && injected && !injected.includes("__VESPER")) {
    return injected;
  }
  for (const script of document.scripts) {
    const match = script.textContent.match(/window\.([0-9a-f]{16,})\s*=\s*"([0-9a-f]{16,})"/i);
    if (match) return match[2];
  }
  return "";
}
const TOKEN = resolveToken();

const ICONS = {
  close: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>',
  split: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="2"/><path d="M12 5v14"/></svg>',
  personal: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="8" r="3.6"/><path d="M5 20c.8-3.4 3.6-5 7-5s6.2 1.6 7 5"/></svg>',
  work: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="7.5" width="18" height="12" rx="2"/><path d="M8.5 7.5V6a2 2 0 0 1 2-2h3a2 2 0 0 1 2 2v1.5"/></svg>',
  research: '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="8.5"/><path d="m15.5 8.5-1.8 5.2-5.2 1.8 1.8-5.2z"/></svg>',
  layers: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m12 3.5 9 4.5-9 4.5-9-4.5z"/><path d="m3.5 12.5 8.5 4.2 8.5-4.2"/><path d="m3.5 16.5 8.5 4.2 8.5-4.2"/></svg>',
};

const el = (id) => document.getElementById(id);
const sidebarEl = el("sidebar");
const topbarEl = el("topbar");
const sidebarUrlInput = el("sidebar-url-input");
const topbarUrlInput = el("topbar-url-input");
const drawerEl = el("drawer");
const statusMsgEl = el("settings-status");

const state = {
  version: null,
  layout: "vertical",
  autoHide: "none",
  workspaces: [],
  activeWorkspaceId: "",
  splitTabIds: null,
  bookmarks: [],
  pinned: [],
  history: [],
  liveUrl: "",
  liveTitle: "",
  blocked: 0,
  downloads: [],
  drawerOpen: false,
  drawerPanel: "settings",
  themeMode: "dark",
  accent: "#8fd0a8",
  findOpen: false,
  editingSpaceId: null,
  hovering: false,
  coreOnline: null,
};

const signatures = new Map();
function signatureChanged(key, value) {
  const sig = JSON.stringify(value);
  if (signatures.get(key) === sig) return false;
  signatures.set(key, sig);
  return true;
}

/* ---------------- API ---------------- */
async function api(path, options = {}) {
  const headers = { "X-Vesper-Token": TOKEN };
  let body;
  if (options.body !== undefined) {
    headers["Content-Type"] = "application/json";
    body = JSON.stringify(options.body);
  }
  const res = await fetch(path, { method: options.method || "GET", headers, body });
  if (!res.ok && res.status !== 204) throw new Error(`HTTP ${res.status}`);
  return res;
}

async function post(path, body) {
  try {
    await api(path, { method: "POST", body: body ?? {} });
    setCoreOnline(true);
  } catch {
    setCoreOnline(false);
  }
}

function setCoreOnline(online) {
  if (state.coreOnline === online) return;
  state.coreOnline = online;
  el("core-status").classList.toggle("hidden", online);
  el("topbar-core-status").classList.toggle("hidden", online);
  if (online) document.body.classList.remove("loading");
}

/* ---------------- helpers ---------------- */
const HEX_COLOR = /^#[0-9a-f]{3,8}$/i;
function safeAccent(value, fallback = "#8fd0a8") {
  return typeof value === "string" && HEX_COLOR.test(value.trim()) ? value.trim() : fallback;
}

function activeWorkspace() {
  return state.workspaces.find((w) => w.id === state.activeWorkspaceId) || state.workspaces[0] || null;
}
function activeTab() {
  const ws = activeWorkspace();
  if (!ws) return null;
  return ws.tabs.find((t) => t.id === ws.active_tab_id) || ws.tabs[0] || null;
}
function hostOf(url) {
  try {
    return new URL(url).hostname;
  } catch {
    return "";
  }
}
function displayTitle(tab) {
  const title = (tab.title || "").trim();
  if (title) return title;
  return hostOf(tab.url) || "New Tab";
}

function isPrivateOrLocalHost(host) {
  const h = host.toLowerCase().replace(/^\[|\]$/g, "");
  if (h === "localhost" || h === "::1" || h.endsWith(".local") || h.endsWith(".lan") ||
      h.endsWith(".home") || h.endsWith(".internal")) return true;
  const parts = h.split(".").map(Number);
  if (parts.length === 4 && parts.every((n) => Number.isInteger(n) && n >= 0 && n <= 255)) {
    const [a, b] = parts;
    return a === 10 || a === 127 || (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) || (a === 169 && b === 254);
  }
  return false;
}

function normalizeUrl(raw) {
  const trimmed = String(raw || "").trim();
  if (!trimmed) return "https://duckduckgo.com";
  if (/\s/.test(trimmed)) {
    return `https://duckduckgo.com/?q=${encodeURIComponent(trimmed)}`;
  }
  if (trimmed.startsWith("//")) return `https:${trimmed}`;
  // host:port (localhost:5173, 127.0.0.1:7878, mybox:8080, example.com:8443)
  const hostPort = trimmed.match(/^(\[[^\]]+\]|[^\s/:?#]+):(\d{1,5})(\/.*)?$/);
  if (hostPort) {
    const host = hostPort[1];
    const scheme = isPrivateOrLocalHost(host) || !host.includes(".") ? "http" : "https";
    return `${scheme}://${trimmed}`;
  }
  // Already has a scheme (https:, http:, about:blank, file:, view-source:…)
  // — pass through; the core handles HTTPS upgrade and tracking cleanup.
  if (/^[a-z][a-z0-9+.-]*:/i.test(trimmed)) return trimmed;
  const host = trimmed.split(/[/?#]/)[0];
  if (isPrivateOrLocalHost(host)) return `http://${trimmed}`;
  if (host.includes(".")) return `https://${trimmed}`;
  return `https://duckduckgo.com/?q=${encodeURIComponent(trimmed)}`;
}

function faviconNode(url, title) {
  const wrap = document.createElement("span");
  wrap.className = "tab-favicon";
  wrap.setAttribute("aria-hidden", "true");
  const host = hostOf(url);
  const letter = (title || host || "?").trim().slice(0, 1).toUpperCase() || "?";
  wrap.textContent = letter;
  if (host && host !== "127.0.0.1" && host !== "localhost") {
    const img = document.createElement("img");
    img.alt = "";
    img.src = `https://icons.duckduckgo.com/ip3/${encodeURIComponent(host)}.ico`;
    img.addEventListener("error", () => img.remove());
    wrap.appendChild(img);
  }
  return wrap;
}

function spaceIconNode(workspace) {
  const span = document.createElement("span");
  span.className = "ws-icon";
  span.style.color = safeAccent(workspace.accent);
  const key = `${workspace.id} ${workspace.name}`.toLowerCase();
  const icon = key.includes("work") ? ICONS.work
    : key.includes("research") ? ICONS.research
    : key.includes("personal") ? ICONS.personal
    : ICONS.layers;
  span.innerHTML = icon; // static icon markup only, no user data
  return span;
}

/* Rebuild a list only when its signature changed, preserving scroll
   position and keyboard focus across the rebuild. */
function renderList(container, key, data, build) {
  if (!signatureChanged(key, data)) return false;
  const scrollTop = container.scrollTop;
  const scrollLeft = container.scrollLeft;
  const focused = container.contains(document.activeElement)
    ? document.activeElement.dataset.focusKey
    : null;
  container.replaceChildren(...build());
  container.scrollTop = scrollTop;
  container.scrollLeft = scrollLeft;
  if (focused) {
    const next = container.querySelector(`[data-focus-key="${CSS.escape(focused)}"]`);
    if (next) next.focus({ preventScroll: true });
  }
  return true;
}

function emptyState(text) {
  const li = document.createElement("li");
  li.className = "empty-state";
  li.textContent = text;
  return li;
}

/* ---------------- actions ---------------- */
async function syncState() {
  try {
    const since = state.version === null ? "" : `?since=${state.version}`;
    const res = await api(`/api/state${since}`);
    setCoreOnline(true);
    if (res.status === 204) return;
    const data = await res.json();
    state.version = data.version;
    const s = data.state || {};
    const nextMode = THEME_MODES.includes(s.theme_mode) ? s.theme_mode : "dark";
    const nextAccent = safeAccent(s.accent);
    if (nextMode !== state.themeMode || nextAccent !== state.accent) {
      state.themeMode = nextMode;
      state.accent = nextAccent;
      applyTheme();
    }
    state.workspaces = s.workspaces || [];
    state.activeWorkspaceId = s.active_workspace_id || "";
    state.splitTabIds = s.split_tab_ids || null;
    state.bookmarks = s.bookmarks || [];
    state.pinned = s.pinned || [];
    state.history = s.history || [];
    state.layout = LAYOUT_MODES.includes(s.layout) ? s.layout : "vertical";
    state.autoHide = s.auto_hide || "none";
    document.body.classList.remove("loading");
    renderChrome();
  } catch {
    setCoreOnline(false);
  }
}

async function syncStats() {
  try {
    const res = await api("/api/stats");
    if (res.status === 204) return;
    const data = await res.json();
    setCoreOnline(true);
    state.liveUrl = data.live_url || "";
    state.liveTitle = data.live_title || "";
    state.downloads = data.downloads || [];
    if (state.blocked !== data.blocked_count) {
      state.blocked = data.blocked_count || 0;
      el("blocked-count").textContent = String(state.blocked);
      const badge = el("blocked-badge");
      badge.textContent = state.blocked > 99 ? "99+" : String(state.blocked);
      badge.classList.toggle("hidden", state.blocked === 0);
      el("shield-badge").title = `${state.blocked} ads and trackers blocked`;
    }
    syncToggle("opt-adblock", data.adblock_enabled);
    syncToggle("opt-https", data.https_only);
    syncToggle("opt-strip", data.strip_params);
    const filterText = data.filter_status
      ? `Filter lists: ${data.filter_status} · ${Number(data.rule_count || 0).toLocaleString()} rules`
      : `Filter lists: ${Number(data.rule_count || 0).toLocaleString()} rules loaded`;
    if (el("filter-status").textContent !== filterText) {
      el("filter-status").textContent = filterText;
    }
    renderDownloads();
    syncUrlInputs();
    syncBookmarkButtons();
  } catch {
    setCoreOnline(false);
  }
}

function syncToggle(id, value) {
  const input = el(id);
  if (document.activeElement === input) return; // never fight the user
  if (input.checked !== !!value) input.checked = !!value;
}

/* Theme palettes — must match src/theme.rs exactly. Auto resolves
   against the OS colour scheme here in the chrome (core stores "auto"
   and uses dark for the window frame; the chrome itself follows the OS). */
const THEME_MODES = ["auto", "dark", "amoled", "light"];
const ACCENT_SWATCHES = [
  "#8fd0a8", "#8fc3e8", "#b4a7e8", "#e29bb0",
  "#e0b184", "#e8e3a1", "#7fd4c1", "#f0f0f0",
];
const PALETTES = {
  dark: {
    "--bg": "#0c0f10", "--surface": "#14181a", "--surface-hover": "#1f2629",
    "--text": "#e7ebe9", "--muted": "#9aa5a0",
    "--border": "rgba(255, 255, 255, 0.07)",
    "--border-strong": "rgba(255, 255, 255, 0.14)",
    "--danger": "#e08a8a", scheme: "dark",
  },
  amoled: {
    "--bg": "#000000", "--surface": "#050607", "--surface-hover": "#12161a",
    "--text": "#f2f5f3", "--muted": "#8b968f",
    "--border": "rgba(255, 255, 255, 0.09)",
    "--border-strong": "rgba(255, 255, 255, 0.18)",
    "--danger": "#e08a8a", scheme: "dark",
  },
  light: {
    "--bg": "#eef1ef", "--surface": "#f7f9f7", "--surface-hover": "#e3e9e4",
    "--text": "#18201b", "--muted": "#5d6a61",
    "--border": "rgba(24, 32, 27, 0.12)",
    "--border-strong": "rgba(24, 32, 27, 0.22)",
    "--danger": "#b23a3a", scheme: "light",
  },
};
const darkSchemeQuery = window.matchMedia("(prefers-color-scheme: dark)");

function resolvedThemeMode() {
  if (state.themeMode !== "auto") return state.themeMode;
  return darkSchemeQuery.matches ? "dark" : "light";
}

function onAccentColor(accent) {
  // Readable text on a filled accent surface (badges).
  const hex = accent.replace("#", "");
  if (hex.length !== 6) return "#0c0f10";
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return luminance > 0.55 ? "#10151a" : "#f7f9f7";
}

function applyTheme() {
  const palette = PALETTES[resolvedThemeMode()] || PALETTES.dark;
  const root = document.documentElement.style;
  for (const [cssVar, value] of Object.entries(palette)) {
    if (cssVar.startsWith("--")) root.setProperty(cssVar, value);
  }
  const accent = safeAccent(state.accent);
  root.setProperty("--accent", accent);
  root.setProperty("--on-accent", onAccentColor(accent));
  root.setProperty("color-scheme", palette.scheme);
  document.body.dataset.theme = resolvedThemeMode();
  renderThemeControls();
}

function renderThemeControls() {
  document.querySelectorAll("[data-theme-mode]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.themeMode === state.themeMode);
  });
  const accent = safeAccent(state.accent).toLowerCase();
  document.querySelectorAll(".swatch").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.accent === accent);
  });
  const custom = el("accent-custom");
  if (custom && document.activeElement !== custom && /^#[0-9a-f]{6}$/i.test(accent)) {
    custom.value = accent;
  }
}

async function setTheme(mode, accent) {
  if (THEME_MODES.includes(mode)) state.themeMode = mode;
  if (accent) state.accent = safeAccent(accent);
  applyTheme(); // instant, before the round-trip
  await post("/api/theme", { mode: state.themeMode, accent: state.accent });
  syncState();
}

darkSchemeQuery.addEventListener?.("change", () => {
  if (state.themeMode === "auto") applyTheme();
});

async function navigate(rawUrl) {
  await post("/api/navigate", { url: normalizeUrl(rawUrl) });
  syncState();
}

async function tabAction(action, extra = {}) {
  await post("/api/tabs", { action, ...extra });
  syncState();
}

async function setLayout(mode) {
  if (!LAYOUT_MODES.includes(mode)) return;
  state.layout = mode;
  document.body.dataset.layout = mode;
  renderLayoutChips();
  await post("/api/layout", { mode });
  syncState();
}

function newTab() {
  tabAction("create", { url: "https://duckduckgo.com", title: "New Tab" })
    .then(() => focusUrlInput());
}

function focusUrlInput() {
  const input = role === "topbar" || state.layout === "hybrid" || state.layout === "collapsed"
    ? (role === "topbar" ? topbarUrlInput : sidebarUrlInput)
    : sidebarUrlInput;
  const visible = role === "topbar" ? topbarUrlInput : sidebarUrlInput;
  const target = visible.offsetParent !== null || role === "topbar" ? visible : input;
  target.focus();
  target.select();
}

/* ---------------- rendering ---------------- */
function renderChrome() {
  document.body.dataset.layout = state.layout;
  document.body.dataset.autohide = state.autoHide;
  renderLayoutChips();
  const autohideSelect = el("opt-autohide");
  if (document.activeElement !== autohideSelect && autohideSelect.value !== state.autoHide) {
    autohideSelect.value = state.autoHide;
  }
  renderPinned();
  renderSpaces();
  renderTabs();
  renderBookmarks();
  renderHistory();
  syncUrlInputs();
  syncBookmarkButtons();
}

function renderLayoutChips() {
  document.querySelectorAll("[data-set-layout]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.setLayout === state.layout);
  });
}

function syncUrlInputs() {
  const tab = activeTab();
  const url = state.liveUrl || (tab ? tab.url : "");
  for (const input of [sidebarUrlInput, topbarUrlInput]) {
    if (document.activeElement !== input && input.value !== url) input.value = url;
  }
}

function syncBookmarkButtons() {
  const tab = activeTab();
  const url = state.liveUrl || (tab ? tab.url : "");
  const bookmarked = state.bookmarks.some((b) => b.url === url);
  el("bookmark-btn").classList.toggle("bookmarked", bookmarked);
  el("topbar-bookmark-btn").classList.toggle("bookmarked", bookmarked);
}

function renderPinned() {
  const section = el("pinned-section");
  section.classList.toggle("hidden", state.pinned.length === 0);
  renderList(el("essentials-grid"), "pinned", state.pinned, () =>
    state.pinned.map((site) => {
      const btn = document.createElement("button");
      btn.className = "essential-tile";
      btn.dataset.focusKey = `pin:${site.url}`;
      btn.title = `${site.title || site.url}\n${site.url}\nMiddle-click to unpin`;
      btn.appendChild(faviconNode(site.url, site.title));
      const label = document.createElement("span");
      label.className = "tile-label";
      label.textContent = site.title || hostOf(site.url) || site.url;
      btn.appendChild(label);
      btn.addEventListener("click", () =>
        tabAction("create", { url: site.url, title: site.title || "" }));
      btn.addEventListener("auxclick", async (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        await post("/api/pinned", { action: "remove", url: site.url });
        syncState();
      });
      return btn;
    }));
}

function renderSpaces() {
  if (state.editingSpaceId) return; // don't clobber an inline rename
  const data = {
    spaces: state.workspaces.map((w) => ({ id: w.id, name: w.name, accent: w.accent })),
    active: state.activeWorkspaceId,
  };
  renderList(el("workspace-list"), "spaces", data, () =>
    state.workspaces.map((w) => {
      const btn = document.createElement("button");
      btn.className = `workspace-btn${w.id === state.activeWorkspaceId ? " active" : ""}`;
      btn.dataset.focusKey = `space:${w.id}`;
      btn.title = state.workspaces.length > 1
        ? `${w.name}\nDouble-click to rename · Middle-click to delete`
        : `${w.name}\nDouble-click to rename`;
      btn.appendChild(spaceIconNode(w));
      const name = document.createElement("span");
      name.className = "ws-name";
      name.textContent = w.name;
      btn.appendChild(name);
      btn.addEventListener("click", () => switchWorkspace(w.id));
      btn.addEventListener("dblclick", (e) => {
        e.preventDefault();
        startRenameSpace(btn, w);
      });
      btn.addEventListener("auxclick", async (e) => {
        if (e.button !== 1 || state.workspaces.length <= 1) return;
        e.preventDefault();
        await post("/api/spaces", { action: "delete", id: w.id });
        syncState();
      });
      return btn;
    }));

  renderList(el("topbar-workspaces"), "spaces-top", data, () =>
    state.workspaces.map((w) => {
      const btn = document.createElement("button");
      btn.className = `workspace-chip${w.id === state.activeWorkspaceId ? " active" : ""}`;
      btn.dataset.focusKey = `space-top:${w.id}`;
      btn.title = w.name;
      btn.appendChild(spaceIconNode(w));
      const name = document.createElement("span");
      name.className = "ws-name";
      name.textContent = w.name;
      btn.appendChild(name);
      btn.addEventListener("click", () => switchWorkspace(w.id));
      return btn;
    }));
}

async function switchWorkspace(id) {
  if (id === state.activeWorkspaceId) return;
  await post("/api/workspace", { id });
  syncState();
}

function startRenameSpace(btn, workspace) {
  if (state.layout === "collapsed") return;
  state.editingSpaceId = workspace.id;
  const nameSpan = btn.querySelector(".ws-name");
  const input = document.createElement("input");
  input.className = "ws-rename-input";
  input.value = workspace.name;
  input.setAttribute("aria-label", "Rename space");
  nameSpan.replaceWith(input);
  input.focus();
  input.select();
  let done = false;
  const finish = async (commit) => {
    if (done) return;
    done = true;
    state.editingSpaceId = null;
    signatures.delete("spaces");
    signatures.delete("spaces-top");
    const name = input.value.trim();
    if (commit && name && name !== workspace.name) {
      await post("/api/spaces", { action: "rename", id: workspace.id, name });
    }
    syncState();
    renderSpaces();
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("blur", () => finish(true));
  input.addEventListener("click", (e) => e.stopPropagation());
}

function tabData() {
  const ws = activeWorkspace();
  return {
    tabs: ws ? ws.tabs : [],
    activeId: ws ? ws.active_tab_id : null,
    split: state.splitTabIds,
  };
}

function renderTabs() {
  const { tabs, activeId, split } = tabData();
  const inSplit = (id) => Array.isArray(split) && split.includes(id);

  const sidebarChanged = renderList(el("tab-list"), "tabs", { tabs, activeId, split }, () =>
    tabs.map((tab) => {
      const li = document.createElement("li");
      li.className = "tab-item"
        + (tab.id === activeId ? " active" : "")
        + (tab.sleeping ? " sleeping" : "")
        + (inSplit(tab.id) ? " in-split" : "");
      li.title = `${displayTitle(tab)}\n${tab.url}`;
      li.tabIndex = 0;
      li.dataset.focusKey = `tab:${tab.id}`;
      li.appendChild(faviconNode(tab.url, displayTitle(tab)));
      const title = document.createElement("span");
      title.className = "tab-title";
      title.textContent = displayTitle(tab);
      li.appendChild(title);

      const actions = document.createElement("span");
      actions.className = "tab-actions";
      const splitBtn = document.createElement("button");
      splitBtn.className = "tab-action-btn tab-split-btn";
      splitBtn.title = inSplit(tab.id) ? "Exit split view (Ctrl+\\)" : "Split view with this tab (Ctrl+\\)";
      splitBtn.setAttribute("aria-label", "Toggle split view");
      splitBtn.innerHTML = ICONS.split;
      splitBtn.addEventListener("click", async (e) => {
        e.stopPropagation();
        await post("/api/split", { tab_id: tab.id });
        syncState();
      });
      const closeBtn = document.createElement("button");
      closeBtn.className = "tab-action-btn tab-close";
      closeBtn.title = "Close tab (Ctrl+W)";
      closeBtn.setAttribute("aria-label", "Close tab");
      closeBtn.innerHTML = ICONS.close;
      closeBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        tabAction("close", { tab_id: tab.id });
      });
      actions.append(splitBtn, closeBtn);
      li.appendChild(actions);

      li.addEventListener("click", () => {
        if (tab.id !== activeId) tabAction("activate", { tab_id: tab.id });
      });
      li.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          tabAction("activate", { tab_id: tab.id });
        }
      });
      li.addEventListener("auxclick", (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        tabAction("close", { tab_id: tab.id });
      });
      return li;
    }));

  const topbarChanged = renderList(el("topbar-tabs"), "tabs-top", { tabs, activeId, split }, () =>
    tabs.map((tab) => {
      const btn = document.createElement("button");
      btn.className = "topbar-tab"
        + (tab.id === activeId ? " active" : "")
        + (inSplit(tab.id) ? " in-split" : "");
      btn.title = `${displayTitle(tab)}\n${tab.url}`;
      btn.dataset.focusKey = `tab-top:${tab.id}`;
      btn.appendChild(faviconNode(tab.url, displayTitle(tab)));
      const title = document.createElement("span");
      title.className = "tab-title";
      title.textContent = displayTitle(tab);
      btn.appendChild(title);
      const closeBtn = document.createElement("span");
      closeBtn.className = "tab-action-btn tab-close";
      closeBtn.title = "Close tab (Ctrl+W)";
      closeBtn.innerHTML = ICONS.close;
      closeBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        tabAction("close", { tab_id: tab.id });
      });
      btn.appendChild(closeBtn);
      btn.addEventListener("click", () => {
        if (tab.id !== activeId) tabAction("activate", { tab_id: tab.id });
      });
      btn.addEventListener("auxclick", (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        tabAction("close", { tab_id: tab.id });
      });
      return btn;
    }));

  // Keep the active tab visible when the strip/list overflows.
  if (sidebarChanged) {
    el("tab-list").querySelector(".tab-item.active")
      ?.scrollIntoView({ block: "nearest" });
  }
  if (topbarChanged) {
    el("topbar-tabs").querySelector(".topbar-tab.active")
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }
}

function entryItem({ title, sub, meta, metaDone, url, staticItem }) {
  const li = document.createElement("li");
  li.className = `entry-item${staticItem ? " static" : ""}`;
  if (url) li.title = url;
  const main = document.createElement("div");
  main.className = "entry-main";
  const titleEl = document.createElement("span");
  titleEl.className = "entry-title";
  titleEl.textContent = title;
  main.appendChild(titleEl);
  if (sub) {
    const subEl = document.createElement("span");
    subEl.className = "entry-sub";
    subEl.textContent = sub;
    main.appendChild(subEl);
  }
  li.appendChild(main);
  if (meta) {
    const metaEl = document.createElement("span");
    metaEl.className = `entry-meta${metaDone ? " done" : ""}`;
    metaEl.textContent = meta;
    li.appendChild(metaEl);
  }
  if (url && !staticItem) {
    li.addEventListener("click", async () => {
      closeDrawer();
      await navigate(url);
    });
  }
  return li;
}

function renderBookmarks() {
  renderList(el("bookmarks-list"), "bookmarks", state.bookmarks, () =>
    state.bookmarks.length === 0
      ? [emptyState("No bookmarks yet")]
      : state.bookmarks.map((bm) => entryItem({
          title: bm.title || hostOf(bm.url) || bm.url,
          sub: hostOf(bm.url),
          url: bm.url,
        })));
}

function renderHistory() {
  renderList(el("history-list"), "history", state.history, () =>
    state.history.length === 0
      ? [emptyState("No history yet")]
      : state.history.map((entry) => entryItem({
          title: entry.title || hostOf(entry.url) || entry.url,
          sub: hostOf(entry.url),
          url: entry.url,
        })));
}

function renderDownloads() {
  renderList(el("downloads-list"), "downloads", state.downloads, () =>
    state.downloads.length === 0
      ? [emptyState("No downloads yet")]
      : state.downloads.map((dl) => entryItem({
          title: dl.file_name,
          sub: dl.path || "",
          meta: dl.complete ? "Done" : `${Math.max(0, Math.min(100, dl.percent || 0))}%`,
          metaDone: !!dl.complete,
          url: dl.path || "",
          staticItem: true,
        })));
}

/* ---------------- drawer (floating overlay) ----------------
   The drawer lives in its own CEF overlay view (?role=drawer) that
   floats above the page. Sidebar/topbar views never render it and
   never expand — their menu buttons only ask the core to show the
   overlay. Inside the drawer view, tabs switch locally; close/Esc and
   navigating from an entry ask the core to hide the overlay. */
window.setDrawerPanel = (panel) => showDrawerPanel(panel);
function showDrawerPanel(panel) {
  state.drawerPanel = panel;
  state.drawerOpen = true;
  drawerEl.classList.remove("hidden");
  for (const name of ["settings", "bookmarks", "history", "downloads"]) {
    el(`drawer-tab-${name}`).classList.toggle("active", name === panel);
    el(`panel-${name}`).classList.toggle("hidden", name !== panel);
  }
  syncStats();
}

function openDrawer(panel) {
  if (role === "drawer") {
    showDrawerPanel(panel);
  } else {
    // Ask CEF to float the drawer overlay over the content. The panel
    // name rides along so the overlay can open on the right tab.
    post("/api/drawer", { open: true, panel });
  }
}

function closeDrawer() {
  if (role === "drawer") {
    state.drawerOpen = false;
    post("/api/drawer", { open: false });
  }
  maybePostHoverClose();
}

function toggleDrawer(panel) {
  openDrawer(panel);
}

/* ---------------- find ---------------- */
function findElements() {
  return role === "topbar"
    ? { form: el("topbar-find-form"), input: el("topbar-find-input"), urlForm: el("topbar-url-form") }
    : { form: el("sidebar-find-form"), input: el("sidebar-find-input"), urlForm: null };
}

function openFindBar() {
  const { form, input, urlForm } = findElements();
  state.findOpen = true;
  form.classList.remove("hidden");
  if (urlForm) urlForm.classList.add("hidden");
  input.focus();
  input.select();
}
window.openFindBar = openFindBar;

function closeFindBar() {
  if (!state.findOpen) return;
  const { form, urlForm } = findElements();
  state.findOpen = false;
  form.classList.add("hidden");
  if (urlForm) urlForm.classList.remove("hidden");
  post("/api/find", { query: "", forward: true, stop: true });
}

function runFind(forward) {
  const { input } = findElements();
  post("/api/find", { query: input.value, forward, stop: false });
}

for (const prefix of ["sidebar", "topbar"]) {
  const form = el(`${prefix}-find-form`);
  const input = el(`${prefix}-find-input`);
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    runFind(!e.shiftKey);
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      runFind(!e.shiftKey);
    } else if (e.key === "Escape") {
      e.preventDefault();
      closeFindBar();
    }
    e.stopPropagation();
  });
  form.querySelector(".find-next").addEventListener("click", () => runFind(true));
  form.querySelector(".find-prev").addEventListener("click", () => runFind(false));
  form.querySelector(".find-close").addEventListener("click", closeFindBar);
}

/* ---------------- wiring ---------------- */
el("sidebar-url-form").addEventListener("submit", (e) => {
  e.preventDefault();
  navigate(sidebarUrlInput.value);
  sidebarUrlInput.blur();
});
el("topbar-url-form").addEventListener("submit", (e) => {
  e.preventDefault();
  navigate(topbarUrlInput.value);
  topbarUrlInput.blur();
});

const navAction = (action) => post("/api/nav-action", { action });
el("nav-back").addEventListener("click", () => navAction("back"));
el("nav-forward").addEventListener("click", () => navAction("forward"));
el("nav-reload").addEventListener("click", () => navAction("reload"));
el("top-back").addEventListener("click", () => navAction("back"));
el("top-forward").addEventListener("click", () => navAction("forward"));
el("top-reload").addEventListener("click", () => navAction("reload"));
el("pip-btn").addEventListener("click", () => post("/api/window-action", { action: "pip" }));
el("topbar-pip").addEventListener("click", () => post("/api/window-action", { action: "pip" }));
el("fs-btn").addEventListener("click", () => post("/api/window-action", { action: "fullscreen" }));
el("topbar-fs").addEventListener("click", () => post("/api/window-action", { action: "fullscreen" }));

function toggleCollapsed() {
  setLayout(state.layout === "collapsed" ? "hybrid" : "collapsed");
}
el("sidebar-collapse-btn").addEventListener("click", toggleCollapsed);
el("top-sidebar-toggle").addEventListener("click", toggleCollapsed);

el("new-tab-btn").addEventListener("click", newTab);
el("topbar-new-tab").addEventListener("click", newTab);

async function pinCurrent() {
  const tab = activeTab();
  const url = state.liveUrl || (tab ? tab.url : "");
  if (!url) return;
  const title = state.liveTitle || (tab ? displayTitle(tab) : url);
  await post("/api/pinned", { action: "add", url, title });
  syncState();
}
el("pin-current-btn").addEventListener("click", pinCurrent);

el("new-space-btn").addEventListener("click", async () => {
  await post("/api/spaces", { action: "create", name: "" });
  syncState();
});

async function toggleBookmark() {
  const tab = activeTab();
  const url = state.liveUrl || (tab ? tab.url : "");
  if (!url) return;
  const title = state.liveTitle || (tab ? displayTitle(tab) : url);
  await post("/api/bookmark", { url, title });
  syncState();
}
el("bookmark-btn").addEventListener("click", toggleBookmark);
el("topbar-bookmark-btn").addEventListener("click", toggleBookmark);

el("open-settings-btn").addEventListener("click", () => toggleDrawer("settings"));
el("topbar-settings-btn").addEventListener("click", () => toggleDrawer("settings"));
el("open-bookmarks-btn").addEventListener("click", () => toggleDrawer("bookmarks"));
el("open-downloads-btn").addEventListener("click", () => toggleDrawer("downloads"));
el("open-history-btn").addEventListener("click", () => toggleDrawer("history"));
for (const name of ["settings", "bookmarks", "history", "downloads"]) {
  el(`drawer-tab-${name}`).addEventListener("click", () => showDrawerPanel(name));
}
el("drawer-close").addEventListener("click", closeDrawer);

document.querySelectorAll("[data-set-layout]").forEach((btn) => {
  btn.addEventListener("click", () => setLayout(btn.dataset.setLayout));
});

el("opt-autohide").addEventListener("change", async (e) => {
  state.autoHide = e.target.value;
  document.body.dataset.autohide = state.autoHide;
  await post("/api/autohide", { mode: state.autoHide });
  syncState();
});

el("zoom-in").addEventListener("click", () => post("/api/zoom", { level: 0.5 }));
el("zoom-out").addEventListener("click", () => post("/api/zoom", { level: -0.5 }));
el("zoom-reset").addEventListener("click", () => post("/api/zoom", { level: 0 }));

async function savePrivacySettings() {
  await post("/api/privacy", {
    adblock_enabled: el("opt-adblock").checked,
    https_only: el("opt-https").checked,
    strip_params: el("opt-strip").checked,
  });
  statusMsgEl.textContent = "Settings saved.";
}
for (const id of ["opt-adblock", "opt-https", "opt-strip"]) {
  el(id).addEventListener("change", savePrivacySettings);
}

el("btn-clear-data").addEventListener("click", async () => {
  await post("/api/clear-data", { cache: true, cookies: true });
  statusMsgEl.textContent = "Cache, cookies, and history cleared.";
  syncState();
  syncStats();
});

el("btn-update-filters").addEventListener("click", async () => {
  statusMsgEl.textContent = "Updating filter lists…";
  await post("/api/update-filters", {});
  setTimeout(syncStats, 1500);
});

/* ---------------- theme controls ---------------- */
document.querySelectorAll("[data-theme-mode]").forEach((btn) => {
  btn.addEventListener("click", () => setTheme(btn.dataset.themeMode, state.accent));
});
{
  const swatchesEl = el("accent-swatches");
  for (const accent of ACCENT_SWATCHES) {
    const btn = document.createElement("button");
    btn.className = "swatch";
    btn.dataset.accent = accent;
    btn.style.background = accent;
    btn.title = `Accent ${accent}`;
    btn.setAttribute("aria-label", `Accent colour ${accent}`);
    btn.addEventListener("click", () => setTheme(state.themeMode, accent));
    swatchesEl.appendChild(btn);
  }
}
el("accent-custom").addEventListener("input", (e) => {
  state.accent = safeAccent(e.target.value);
  applyTheme();
});
el("accent-custom").addEventListener("change", (e) => {
  setTheme(state.themeMode, e.target.value);
});

/* ---------------- auto-hide hover ---------------- */
let hoverCloseTimer = null;
function hoverPanel() {
  return role === "topbar" ? "topbar" : "sidebar";
}
function hoverRelevant() {
  if (role === "drawer") return false;
  const mode = state.autoHide;
  return mode === "all" || mode === "zen" || mode === hoverPanel();
}
function urlInputFocused() {
  return document.activeElement === sidebarUrlInput ||
    document.activeElement === topbarUrlInput;
}
function maybePostHoverClose() {
  if (!hoverRelevant() || state.hovering || state.drawerOpen || urlInputFocused()) return;
  post("/api/hover-reveal", { panel: hoverPanel(), open: false });
}
const hoverTarget = role === "topbar" ? topbarEl : role === "drawer" ? drawerEl : sidebarEl;
hoverTarget.addEventListener("mouseenter", () => {
  state.hovering = true;
  clearTimeout(hoverCloseTimer);
  if (hoverRelevant()) post("/api/hover-reveal", { panel: hoverPanel(), open: true });
});
hoverTarget.addEventListener("mouseleave", () => {
  state.hovering = false;
  clearTimeout(hoverCloseTimer);
  hoverCloseTimer = setTimeout(maybePostHoverClose, 250);
});
for (const input of [sidebarUrlInput, topbarUrlInput]) {
  input.addEventListener("blur", () => {
    clearTimeout(hoverCloseTimer);
    hoverCloseTimer = setTimeout(maybePostHoverClose, 250);
  });
}

/* ---------------- keyboard ---------------- */
window.addEventListener("keydown", (e) => {
  const mod = e.ctrlKey || e.metaKey;
  const key = e.key.toLowerCase();

  if (e.key === "Escape") {
    if (state.findOpen) { closeFindBar(); return; }
    if (state.drawerOpen) { closeDrawer(); return; }
    if (urlInputFocused()) document.activeElement.blur();
    return;
  }
  if (!mod) return;

  if (key === "l") {
    e.preventDefault();
    focusUrlInput();
  } else if (key === "t" && !e.shiftKey) {
    e.preventDefault();
    newTab();
  } else if (key === "t" && e.shiftKey) {
    e.preventDefault();
    tabAction("reopen");
  } else if (key === "w") {
    e.preventDefault();
    const tab = activeTab();
    if (tab) tabAction("close", { tab_id: tab.id });
  } else if (key === "tab") {
    e.preventDefault();
    tabAction(e.shiftKey ? "cycle-prev" : "cycle-next");
  } else if (key === "b") {
    e.preventDefault();
    toggleCollapsed();
  } else if (key === "\\") {
    e.preventDefault();
    post("/api/split", {}).then(syncState);
  } else if (key === "f") {
    e.preventDefault();
    openFindBar();
  } else if (/^[1-9]$/.test(key)) {
    e.preventDefault();
    const ws = activeWorkspace();
    if (!ws || ws.tabs.length === 0) return;
    const index = key === "9" ? ws.tabs.length - 1 : Math.min(Number(key) - 1, ws.tabs.length - 1);
    tabAction("activate", { tab_id: ws.tabs[index].id });
  }
});

/* ---------------- startup ---------------- */
applyTheme();
if (role === "drawer") {
  const panel = queryParams.get("panel");
  showDrawerPanel(
    ["settings", "bookmarks", "history", "downloads"].includes(panel) ? panel : "settings",
  );
}

/* ---------------- polling ---------------- */
async function pollState() {
  await syncState();
  setTimeout(pollState, 600);
}
async function pollStats() {
  await syncStats();
  setTimeout(pollStats, 2000);
}
pollState();
pollStats();
