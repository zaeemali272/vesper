"use strict";

/* Vesper chrome UI. Three CEF views load this page: ?role=sidebar,
   ?role=topbar, and ?role=drawer (floating overlay panel for
   settings/saved/history/files). All user/page-derived strings are inserted with
   textContent — never innerHTML — so a crafted page title cannot
   execute script in the privileged chrome. */

const LAYOUT_MODES = ["vertical", "horizontal", "hybrid", "collapsed"];
const queryParams = new URLSearchParams(window.location.search);
const roleParam = queryParams.get("role");
const role = ["topbar", "drawer", "hover", "settings", "corner", "newtab", "popup"].includes(roleParam) ? roleParam : "sidebar";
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
if (role === "corner") {
  // 14px radial-gradient mask rounding one content corner (Zen style).
  // Colour comes from the theme via the normal state poll below.
  const pos = ["tl", "tr", "bl", "br"].includes(queryParams.get("pos"))
    ? queryParams.get("pos") : "tl";
  document.documentElement.style.background = "transparent";
  document.body.style.background = "transparent";
  document.body.innerHTML = "";
  const mask = document.createElement("div");
  mask.className = `corner-mask corner-${pos}`;
  document.body.appendChild(mask);
}
document.body.dataset.role = role;

// Overlay roles float over the page. Windowed CEF surfaces are opaque:
// where the page background is transparent, Blink paints a default
// dark canvas (#121212) instead of letting the page show through, so
// CSS border-radius alone can never round the view's corners. The core
// therefore samples the real page colour under the overlay's corner
// and passes it as ?bg=rrggbb; paint the page that colour and the
// rounded corners blend with the page. When sampling is unavailable
// (e.g. Wayland) the core passes the theme background instead, so
// the corners are at worst theme-coloured, never the dark canvas.
// Without a bg param at all (an old core, or a hand-built URL) keep
// transparent — the old behaviour.
//
// That sample is only colour-matching, not transparency. The corners
// read as rounded because of the geometry around it (Round 7): the
// core insets the view 10px from the window edges, the panel sits
// 12px inside the view with a real drop shadow, and the panel has a
// visible border and 16px radius — so page is visible behind all four
// corners and the curve has contrast against it.
if (role === "popup" || role === "drawer") {
  const bgParam = new URLSearchParams(location.search).get("bg");
  const overlayBg = /^[0-9a-f]{6}$/i.test(bgParam || "") ? `#${bgParam}` : null;
  if (overlayBg) {
    document.documentElement.style.background = overlayBg;
    document.body.style.background = overlayBg;
  } else {
    document.documentElement.style.background = "transparent";
  }
}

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
};

const el = (id) => document.getElementById(id);
/* Bind a listener only when the element exists. Hover/corner overlay
   roles load this file with an empty body, so most chrome elements are
   absent there — an unguarded addEventListener would throw and kill the
   rest of the script (including theme sync). */
const on = (id, event, fn, options) => {
  const node = el(id);
  if (node) node.addEventListener(event, fn, options);
  return node;
};
const sidebarEl = el("sidebar");
const topbarEl = el("topbar");
const sidebarUrlInput = el("sidebar-url-input");
const topbarUrlInput = el("topbar-url-input");
const drawerEl = el("drawer");
const statusMsgEl = el("settings-status");

const state = {
  version: null,
  layout: "collapsed",
  layoutBeforeCollapsed: "vertical",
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
  bannerKind: null, // "permission" | "extension" | null — what the permission card shows
  popupKind: "", // popup overlay kind currently open, from /api/stats
  pendingPermission: null, // [origin, label] of the pending prompt, or null
  pendingExtInstall: null, // extension id awaiting install confirmation, or null
  permCardW: 0, // last posted permission-card size (popup role re-posts on change)
  permCardH: 0,
  // Topbar strip (zoom chip) height, to post suggest-expand
  // only when the measured height changes. Download shelf "Downloaded"
  // display timer (0 = no completed download being shown) and last
  // posted overlay sizes, so the popup role only re-posts when its
  // content changes.
  stripOpen: false,
  stripH: 0, // last posted /api/suggest-expand height (px)
  shelfDoneAt: 0,
  shelfDoneFor: "", // path (or file name) the shelf timer belongs to
  shelfW: 0,
  shelfH: 0,
  menuH: 0,
  suggestH: 0,
  tabsearchH: 0,
  drawerH: 0,
  themeMode: "dark",
  accent: "#8fd0a8",
  findOpen: false,
  // Find-in-page query per tab id: switching tabs restores that
  // tab's query instead of showing the last tab's.
  findByTab: {},
  // Idle minutes after which a background tab sleeps (0 = never).
  tabSleepTimeoutMins: 30,
  allowlist: [],
  loadingTabs: new Set(),
  optimisticLoading: new Set(),
  closedTabIds: new Set(),
  optimisticActiveId: null,
  optimisticTabs: [],
  statsLoaded: false,
  stateLoaded: false,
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
    return true;
  } catch {
    setCoreOnline(false);
    return false;
  }
}

function setCoreOnline(online) {
  if (state.coreOnline === online) return;
  state.coreOnline = online;
  el("core-status")?.classList.toggle("hidden", online);
  el("topbar-core-status")?.classList.toggle("hidden", online);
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
  const wanted = state.optimisticActiveId || ws.active_tab_id;
  return ws.tabs.find((t) => t.id === wanted && !state.closedTabIds.has(t.id))
    || ws.tabs.find((t) => !state.closedTabIds.has(t.id))
    || null;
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
      (a === 192 && b === 168) || (a === 169 && b === 254) ||
      (a === 100 && b >= 64 && b <= 127); // CGNAT 100.64.0.0/10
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

function faviconNode(url, title, isLoading = false) {
  const wrap = document.createElement("span");
  wrap.className = "tab-favicon";
  wrap.setAttribute("aria-hidden", "true");
  const host = hostOf(url);
  if (isLoading) {
    wrap.classList.add("loading");
    const spinner = document.createElement("span");
    spinner.className = "tab-spinner";
    spinner.setAttribute("aria-hidden", "true");
    wrap.appendChild(spinner);
    return wrap;
  }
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
    {
      const present = new Set();
      for (const ws of state.workspaces) {
        ws.tabs = (ws.tabs || []).filter((t) => !state.closedTabIds.has(t.id));
        for (const t of ws.tabs) present.add(t.id);
      }
      // Find queries belong to tabs: forget them when the tab is gone.
      for (const id of Object.keys(state.findByTab)) {
        if (!present.has(id)) delete state.findByTab[id];
      }
      // Poll confirms absence -> forget the id. If core still returns
      // it (POST not landed yet), keep filtering it out locally.
      for (const id of [...state.closedTabIds]) {
        const inCore = (s.workspaces || []).some((ws) => (ws.tabs || []).some((t) => t.id === id));
        if (!inCore) state.closedTabIds.delete(id);
      }
      const activeWs = state.workspaces.find((w) => w.id === s.active_workspace_id);
      if (state.optimisticActiveId && activeWs
          && activeWs.active_tab_id === state.optimisticActiveId) {
        state.optimisticActiveId = null;
      }
      state.optimisticTabs = state.optimisticTabs.filter(
        (t) => !present.has(t.id) && Date.now() - t.createdAt < 5000,
      );
    }
    state.activeWorkspaceId = s.active_workspace_id || "";
    state.splitTabIds = s.split_tab_ids || null;
    state.bookmarks = s.bookmarks || [];
    state.pinned = s.pinned || [];
    state.history = s.history || [];
    state.layout = LAYOUT_MODES.includes(s.layout) ? s.layout : "collapsed";
    // The server remembers the last non-collapsed layout (see
    // "toggle-collapsed"); adopt it so Ctrl+B and the collapse button
    // restore the same layout instead of drifting apart.
    if (LAYOUT_MODES.includes(s.layout_before_collapsed) && s.layout_before_collapsed !== "collapsed") {
      state.layoutBeforeCollapsed = s.layout_before_collapsed;
    }
    state.autoHide = s.auto_hide || "none";
    state.tabSleepTimeoutMins = Number.isFinite(s.tab_sleep_timeout_mins)
      ? s.tab_sleep_timeout_mins
      : 30;
    syncSelect("opt-tab-sleep", String(state.tabSleepTimeoutMins));
    document.querySelectorAll(".opt-tab-sleep-select").forEach((select) => {
      if (document.activeElement !== select) select.value = String(state.tabSleepTimeoutMins);
    });
    document.body.classList.remove("loading");
    state.stateLoaded = true;
    // Per-tab find: switching tabs restores the new tab's query in
    // the find bar (the page keeps its own highlights; only the
    // chrome input is per-tab). Never fight the user mid-typing.
    if (state.findOpen) {
      const { input } = findElements();
      if (input && document.activeElement !== input) {
        const activeId = tabData().activeId;
        const query = activeId ? (state.findByTab[activeId] || "") : "";
        if (input.value !== query) input.value = query;
      }
    }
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
    state.allowlist = Array.isArray(data.adblock_allowlist) ? data.adblock_allowlist : [];
    const nextLoading = new Set(Array.isArray(data.loading_tabs) ? data.loading_tabs : []);
    const loadingChanged = nextLoading.size !== state.loadingTabs.size
      || [...nextLoading].some((id) => !state.loadingTabs.has(id));
    state.loadingTabs = nextLoading;
    for (const id of [...state.optimisticLoading]) {
      if (nextLoading.has(id)) state.optimisticLoading.delete(id);
    }
    state.statsLoaded = true;
    // The shell is the source of truth for the drawer: an outside-click
    // close leaves the local flag stale-true, so the poll corrects it.
    if (typeof data.drawer_open === "boolean") state.drawerOpen = data.drawer_open;
    if (loadingChanged) {
      signatures.delete("tabs");
      signatures.delete("tabs-top");
      renderTabs();
    }
    renderLoadingState();
    if (state.blocked !== data.blocked_count) {
      const increased = (data.blocked_count || 0) > state.blocked;
      state.blocked = data.blocked_count || 0;
      if (increased) pulseBlockedBadge();
      el("blocked-count").textContent = String(state.blocked);
      const badge = el("blocked-badge");
      badge.textContent = state.blocked > 99 ? "99+" : String(state.blocked);
      badge.classList.toggle("hidden", state.blocked === 0);
      el("shield-badge").title = `${state.blocked} ads and trackers blocked`;
    }
    syncToggle("opt-adblock", data.adblock_enabled);
    syncToggle("opt-https", data.https_only);
    syncToggle("opt-strip", data.strip_params);
    syncToggle("sp-opt-adblock", data.adblock_enabled);
    syncToggle("sp-opt-https", data.https_only);
    syncToggle("sp-opt-strip", data.strip_params);
    const filterText = data.filter_status
      ? `Filter lists: ${data.filter_status} · ${Number(data.rule_count || 0).toLocaleString()} rules`
      : `Filter lists: ${Number(data.rule_count || 0).toLocaleString()} rules loaded`;
    for (const id of ["filter-status", "sp-filter-status"]) {
      const node = el(id);
      if (node && node.textContent !== filterText) node.textContent = filterText;
    }
    renderAdblockPanel();
    renderAllowlist();
    renderDownloads();
    const findText = data.find_count > 0
      ? `${data.find_ordinal || 0}/${data.find_count}` : "";
    document.querySelectorAll(".find-count").forEach((node) => {
      if (node.textContent !== findText) node.textContent = findText;
    });
    const zoomChip = el("zoom-chip");
    const chipVisible = (data.zoom_percent || 100) !== 100;
    if (zoomChip) {
      const pct = data.zoom_percent || 100;
      zoomChip.textContent = `${pct}%`;
      // The chip lives in the topbar strip: in the sidebar view it sat
      // on top of the address bar. No topbar in vertical layout means
      // no chip there (the zoom % is still in the browser menu).
      zoomChip.classList.toggle("hidden", !chipVisible || role !== "topbar");
    }
    const zoomReset = el("zoom-reset");
    if (zoomReset) zoomReset.textContent = `${data.zoom_percent || 100}%`;
    document.querySelectorAll('[data-zoom="0"]').forEach((btn) => {
      btn.textContent = `${data.zoom_percent || 100}%`;
    });
    // The permission prompt is a floating card in the popup overlay,
    // not a strip in the topbar: the strip pushed the page down and
    // never read as floating. The topbar/sidebar only *opens* the
    // card (the popup view renders it); the card itself is posted
    // from here so it appears even while the popup view is idle.
    // Never post while an interactive overlay (menu, tab menu, tab
    // search, suggestions) is open — the core ignores the post, and
    // the prompt stays queued and appears when that overlay closes.
    // Post on every poll until the card is open: a post made while a
    // menu was open was ignored, so it must be retried once the menu
    // closes. Once open, stop posting — the card sizes itself from
    // the popup view, and a fresh 420x120 guess here would clobber
    // its measured size on every poll.
    const pending = data.pending_permission;
    const pendingExt =
      typeof data.pending_extension_install === "string" &&
      data.pending_extension_install.length > 0
        ? data.pending_extension_install
        : null;
    state.pendingPermission =
      Array.isArray(pending) && pending.length >= 2 ? pending : null;
    state.pendingExtInstall = pendingExt;
    state.popupKind = data.popup_kind || "";
    if (
      (role === "topbar" || role === "sidebar") &&
      (state.pendingPermission || state.pendingExtInstall) &&
      state.popupKind !== "permission" &&
      !["menu", "tabmenu", "tabsearch", "suggest"].includes(state.popupKind)
    ) {
      post("/api/popup", { kind: "permission", open: true, height: 120, width: 420 });
    }
    // The strip grows to fit the zoom chip exactly, measured from
    // the live DOM — never a hardcoded height. (The permission pill
    // used to live here too; it is a floating card now, so the strip
    // is chip-only. The old constant, 108px, left ~50px of dead space
    // below the pill while open, and the page stayed pushed down
    // until the next poll after dismiss.)
    if (role === "topbar") updateStripHeight();
    const shelf = el("download-shelf");
    if (shelf) {
      const active = state.downloads.find((d) => !d.complete);
      const recent = state.downloads[0];
      let shelfVisible = false;
      if (active) {
        shelfVisible = true;
        state.shelfDoneAt = 0;
        state.shelfDoneFor = "";
      } else if (recent?.complete) {
        // A fast download can start and finish between polls, so no
        // poll ever sees it active: key the 6s "Downloaded" window to
        // the download itself, or a second download never shows.
        const key = recent.path || recent.file_name;
        if (state.shelfDoneFor !== key) {
          state.shelfDoneFor = key;
          state.shelfDoneAt = Date.now();
        }
        shelfVisible = Date.now() - state.shelfDoneAt < 6000;
      }
      if (role === "sidebar" || role === "topbar") {
        // The shelf is a floating overlay (bottom-right pill), not an
        // in-view element: in-view it rendered twice (sidebar + content
        // views) and covered tab-menu rows in the popup view. Re-post
        // every poll: the core ignores the open while a menu is up (and
        // the shelf comes back when the menu closes) and ignores the
        // close while another kind is showing.
        shelf.classList.add("hidden");
        if (shelfVisible) {
          post("/api/popup", { kind: "shelf", open: true, height: 40, width: 320 });
        } else {
          post("/api/popup", { kind: "shelf", open: false });
        }
      } else if (role === "popup" && queryParams.get("panel") === "shelf") {
        // Popup role: fill the overlay with the pill and size the
        // overlay to the text.
        if (active) {
          shelf.textContent = `Downloading ${active.file_name} · ${Math.max(0, Math.min(100, active.percent || 0))}%`;
        } else if (recent?.complete) {
          shelf.textContent = `Downloaded ${recent.file_name}`;
        }
        shelf.classList.toggle("hidden", !shelfVisible);
        if (shelfVisible) {
          // Measure the pill's natural size: it fills the overlay
          // (inset:0), so size it to content first, read, then restore.
          const prevWidth = shelf.style.width;
          const prevHeight = shelf.style.height;
          shelf.style.width = "max-content";
          shelf.style.height = "auto";
          const w = Math.min(shelf.offsetWidth + 2, 560);
          const h = Math.min(shelf.offsetHeight + 2, 80);
          shelf.style.width = prevWidth;
          shelf.style.height = prevHeight;
          if (w !== state.shelfW || h !== state.shelfH) {
            state.shelfW = w;
            state.shelfH = h;
            post("/api/popup", { kind: "shelf", open: true, height: h, width: w });
          }
        }
      } else {
        shelf.classList.add("hidden");
      }
    }
    syncUrlInputs();
    syncBookmarkButtons();
  } catch {
    setCoreOnline(false);
  }
}

function syncToggle(id, value) {
  const input = el(id);
  if (!input) return;
  if (document.activeElement === input) return; // never fight the user
  if (input.checked !== !!value) input.checked = !!value;
}

function syncSelect(id, value) {
  const select = el(id);
  if (!select) return;
  if (document.activeElement === select) return; // never fight the user
  if (select.value !== value) select.value = value;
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
  document.querySelectorAll(".accent-custom-input").forEach((custom) => {
    if (document.activeElement !== custom && /^#[0-9a-f]{6}$/i.test(accent)) {
      custom.value = accent;
    }
  });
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
  const tab = activeTab();
  if (tab) {
    state.optimisticLoading.add(tab.id);
    signatures.delete("tabs");
    signatures.delete("tabs-top");
    renderTabs();
    renderLoadingState();
  }
  const ok = await post("/api/navigate", { url: normalizeUrl(rawUrl) });
  if (!ok && tab) {
    // Core unreachable: drop the optimistic spinner instead of leaving
    // the tab stuck in a loading state forever.
    state.optimisticLoading.delete(tab.id);
    signatures.delete("tabs");
    signatures.delete("tabs-top");
    renderTabs();
    renderLoadingState();
  }
  syncState();
  syncStats();
}

async function tabAction(action, extra = {}) {
  await post("/api/tabs", { action, ...extra });
  await syncState();
}

function optimisticActivate(tabId) {
  state.optimisticActiveId = tabId;
  signatures.delete("tabs");
  signatures.delete("tabs-top");
  renderTabs();
  syncUrlInputs();
}

function optimisticClose(tabId) {
  const ws = activeWorkspace();
  if (!ws) return;
  const visibleTabs = ws.tabs.filter((t) => !state.closedTabIds.has(t.id));
  const index = visibleTabs.findIndex((t) => t.id === tabId);
  state.closedTabIds.add(tabId);
  state.optimisticTabs = state.optimisticTabs.filter((t) => t.id !== tabId);
  state.optimisticLoading.delete(tabId);
  // Fade the row out immediately (max 120ms, non-blocking), then
  // re-render without it and mark the neighbour active instantly.
  document.querySelectorAll(`[data-focus-key="tab:${CSS.escape(tabId)}"], [data-focus-key="tab-top:${CSS.escape(tabId)}"]`)
    .forEach((node) => node.classList.add("tab-closing"));
  const wasActive = (state.optimisticActiveId || ws.active_tab_id) === tabId;
  if (wasActive) {
    const remaining = visibleTabs.filter((t) => t.id !== tabId);
    const neighbour = remaining[Math.min(index, remaining.length - 1)];
    state.optimisticActiveId = neighbour ? neighbour.id : null;
  }
  setTimeout(() => {
    signatures.delete("tabs");
    signatures.delete("tabs-top");
    renderTabs();
    syncUrlInputs();
    renderLoadingState();
  }, 110);
}

async function closeTab(tabId) {
  optimisticClose(tabId);
  await post("/api/tabs", { action: "close", tab_id: tabId });
  await syncState();
}

function currentActiveTabId() {
  const ws = activeWorkspace();
  return state.optimisticActiveId || (ws ? ws.active_tab_id : null);
}

async function activateTab(tabId) {
  // Clicking (or double-clicking) the already-active tab must never
  // re-activate/reload it. Check live state, not the render-time
  // activeId closure, which is stale on the second click of a
  // double-click after optimistic activation.
  if (!tabId || tabId === currentActiveTabId()) return;
  optimisticActivate(tabId);
  await post("/api/tabs", { action: "activate", tab_id: tabId });
  await syncState();
}

let optimisticSeq = 0;
async function createTabOptimistic(url, title) {
  const tempId = `optimistic-${Date.now()}-${++optimisticSeq}`;
  state.optimisticTabs.push({
    id: tempId, url, title: title || hostOf(url) || "New Tab",
    workspaceId: state.activeWorkspaceId, createdAt: Date.now(),
  });
  state.optimisticLoading.add(tempId);
  state.optimisticActiveId = tempId;
  signatures.delete("tabs");
  signatures.delete("tabs-top");
  renderTabs();
  renderLoadingState();
  await post("/api/tabs", { action: "create", url, title });
  await syncState();
  state.optimisticTabs = state.optimisticTabs.filter((t) => t.id !== tempId);
  state.optimisticLoading.delete(tempId);
  if (state.optimisticActiveId === tempId) state.optimisticActiveId = null;
  signatures.delete("tabs");
  signatures.delete("tabs-top");
  renderTabs();
}

async function setLayout(mode) {
  if (!LAYOUT_MODES.includes(mode)) return;
  if (mode !== "collapsed") state.layoutBeforeCollapsed = mode;
  state.layout = mode;
  document.body.dataset.layout = mode;
  renderLayoutChips();
  await post("/api/layout", { mode });
  syncState();
}

function newTab() {
  createTabOptimistic("http://127.0.0.1:7879/?role=newtab", "New Tab")
    .then(() => focusUrlInput());
}

function focusUrlInput(selectAll = true) {
  const input = role === "topbar" || state.layout === "hybrid" || state.layout === "collapsed"
    ? (role === "topbar" ? topbarUrlInput : sidebarUrlInput)
    : sidebarUrlInput;
  const visible = role === "topbar" ? topbarUrlInput : sidebarUrlInput;
  const target = visible.offsetParent !== null || role === "topbar" ? visible : input;
  target.focus();
  if (selectAll) {
    target.select();
  } else {
    // Alt+D: cursor at the end, no selection box.
    const len = target.value.length;
    target.setSelectionRange(len, len);
  }
}

/* ---------------- rendering ---------------- */
function renderChrome() {
  document.body.dataset.layout = state.layout;
  document.body.dataset.autohide = state.autoHide;
  renderLayoutChips();
  document.querySelectorAll(".opt-autohide-select").forEach((select) => {
    if (document.activeElement !== select && select.value !== state.autoHide) {
      select.value = state.autoHide;
    }
  });
  renderPinned();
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
  let url = state.liveUrl || (tab ? tab.url : "");
  if (url.includes("role=newtab")) url = "";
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
        createTabOptimistic(site.url, site.title || ""));
      btn.addEventListener("auxclick", async (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        await post("/api/pinned", { action: "remove", url: site.url });
        syncState();
      });
      return btn;
    }));
}

function tabData() {
  const ws = activeWorkspace();
  const baseTabs = ws ? ws.tabs.filter((t) => !state.closedTabIds.has(t.id)) : [];
  const extra = state.optimisticTabs
    .filter((t) => t.workspaceId === state.activeWorkspaceId)
    .map((t) => ({ id: t.id, title: t.title, url: t.url, pinned: false, sleeping: false }));
  return {
    tabs: [...baseTabs, ...extra],
    activeId: state.optimisticActiveId || (ws ? ws.active_tab_id : null),
    split: state.splitTabIds,
    loading: [...state.loadingTabs, ...state.optimisticLoading].sort(),
  };
}

function renderTabs() {
  const { tabs, activeId, split, loading } = tabData();
  const loadingSet = new Set(loading);
  const inSplit = (id) => Array.isArray(split) && split.includes(id);

  const sidebarChanged = renderList(el("tab-list"), "tabs", { tabs, activeId, split, loading }, () =>
    tabs.map((tab) => {
      const li = document.createElement("li");
      li.className = "tab-item tab-enter"
        + (tab.id === activeId ? " active" : "")
        + (tab.sleeping ? " sleeping" : "")
        + (inSplit(tab.id) ? " in-split" : "");
      li.title = `${displayTitle(tab)}\n${tab.url}`;
      li.tabIndex = 0;
      li.dataset.focusKey = `tab:${tab.id}`;
      li.dataset.tabId = tab.id;
      li.appendChild(faviconNode(tab.url, displayTitle(tab), loadingSet.has(tab.id)));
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
        closeTab(tab.id);
      });
      actions.append(splitBtn, closeBtn);
      li.appendChild(actions);

      li.addEventListener("click", () => activateTab(tab.id));
      li.addEventListener("dblclick", (e) => e.preventDefault());
      li.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          activateTab(tab.id);
        }
      });
      li.addEventListener("auxclick", (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        closeTab(tab.id);
      });
      return li;
    }));

  const topbarChanged = renderList(el("topbar-tabs"), "tabs-top", { tabs, activeId, split, loading }, () =>
    tabs.map((tab) => {
      const btn = document.createElement("button");
      btn.className = "topbar-tab tab-enter"
        + (tab.id === activeId ? " active" : "")
        + (tab.sleeping ? " sleeping" : "")
        + (inSplit(tab.id) ? " in-split" : "");
      btn.title = `${displayTitle(tab)}\n${tab.url}`;
      btn.dataset.focusKey = `tab-top:${tab.id}`;
      btn.dataset.tabId = tab.id;
      btn.appendChild(faviconNode(tab.url, displayTitle(tab), loadingSet.has(tab.id)));
      const title = document.createElement("span");
      title.className = "tab-title";
      title.textContent = displayTitle(tab);
      btn.appendChild(title);
      const closeBtn = document.createElement("span");
      closeBtn.className = "tab-action-btn tab-close";
      closeBtn.title = "Close tab (Ctrl+W)";
      closeBtn.setAttribute("role", "button");
      closeBtn.setAttribute("tabindex", "0");
      closeBtn.setAttribute("aria-label", "Close tab");
      closeBtn.innerHTML = ICONS.close;
      closeBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        closeTab(tab.id);
      });
      closeBtn.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          e.stopPropagation();
          closeTab(tab.id);
        }
      });
      btn.appendChild(closeBtn);
      btn.addEventListener("click", () => activateTab(tab.id));
      btn.addEventListener("dblclick", (e) => e.preventDefault());
      btn.addEventListener("auxclick", (e) => {
        if (e.button !== 1) return;
        e.preventDefault();
        closeTab(tab.id);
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
  if (url && /^https?:\/\//.test(url)) li.appendChild(faviconNode(url, title));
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

function skeletonRows(count = 4) {
  return Array.from({ length: count }, (_, i) => {
    const li = document.createElement("li");
    li.className = `skeleton-row${i % 2 ? " short" : ""}`;
    li.setAttribute("aria-hidden", "true");
    return li;
  });
}

function renderBookmarks() {
  if (!state.stateLoaded) {
    renderList(el("bookmarks-list"), "bookmarks-skeleton", "pending", () => skeletonRows());
    return;
  }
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
  if (!state.stateLoaded) {
    renderList(el("history-list"), "history-skeleton", "pending", () => skeletonRows(5));
    return;
  }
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
  if (!state.statsLoaded) {
    renderList(el("downloads-list"), "downloads-skeleton", "pending", () => skeletonRows(3));
    return;
  }
  renderList(el("downloads-list"), "downloads", state.downloads, () =>
    state.downloads.length === 0
      ? [emptyState("No downloads yet")]
      : state.downloads.map((dl) => {
          const li = entryItem({
            title: dl.file_name,
            sub: dl.path || "",
            meta: dl.complete ? "Done" : `${Math.max(0, Math.min(100, dl.percent || 0))}%`,
            metaDone: !!dl.complete,
            staticItem: true,
          });
          if (dl.complete && dl.path) {
            const actions = document.createElement("span");
            actions.className = "dl-actions";
            for (const [label, folder] of [["Open", false], ["Folder", true]]) {
              const btn = document.createElement("button");
              btn.type = "button";
              btn.className = "chip-btn";
              btn.textContent = label;
              btn.addEventListener("click", () =>
                post("/api/open-path", { path: dl.path, folder }));
              actions.appendChild(btn);
            }
            li.appendChild(actions);
          }
          return li;
        }));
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
  for (const name of ["settings", "adblock", "bookmarks", "history", "downloads", "extensions", "permissions"]) {
    el(`drawer-tab-${name}`).classList.toggle("active", name === panel);
    el(`panel-${name}`).classList.toggle("hidden", name !== panel);
  }
  if (panel === "permissions") loadPermissions();
  const panelEl = el(`panel-${panel}`);
  if (panelEl) {
    panelEl.classList.remove("panel-enter");
    void panelEl.offsetWidth; // restart the entry animation
    panelEl.classList.add("panel-enter");
  }
  syncStats();
  syncDrawerHeight();
}

// Content height of a flex column: sum the visible children's heights
// plus padding and gaps. (Reading scrollHeight on the flex-stretched
// drawer under-measures: the body's flex-basis:0% collapses it, so a
// tall panel measured short and its last row was cut off.)
function measureContentHeight(el) {
  const cs = getComputedStyle(el);
  const padY = parseFloat(cs.paddingTop) + parseFloat(cs.paddingBottom);
  const gap = parseFloat(cs.rowGap) || 0;
  let h = padY;
  let first = true;
  for (const child of el.children) {
    if (child.classList.contains("hidden")) continue;
    const ch = child.offsetHeight;
    if (ch === 0) continue;
    if (!first) h += gap;
    h += ch;
    first = false;
  }
  return h;
}

// Size the drawer overlay to its content: a short panel ("No bookmarks
// yet") must not leave a tall empty drawer behind. Post only when it
// moved by more than 2px to avoid a resize loop. Only post when the
// core says the drawer is open: the drawer view runs at startup too,
// and an unconditional post here opened the drawer on every launch
// (and re-opened it after every close).
function syncDrawerHeight() {
  if (role !== "drawer" || !drawerEl) return;
  if (!state.statsLoaded || !state.drawerOpen) return;
  const tabs = drawerEl.querySelector(".drawer-tabs");
  const panel = drawerEl.querySelector(".drawer-body:not(.hidden)");
  if (!tabs || !panel) return;
  const h = tabs.offsetHeight + measureContentHeight(panel) + 2;
  if (Math.abs(h - state.drawerH) > 2) {
    state.drawerH = h;
    post("/api/drawer", { open: true, panel: state.drawerPanel, height: h });
  }
}

function openDrawer(panel) {
  // Track the flag in every role: the global Esc handler and
  // maybePostHoverClose() read it, and the drawer view itself only sets
  // it when it has focus.
  state.drawerOpen = true;
  if (role === "drawer") {
    showDrawerPanel(panel);
  } else {
    // Ask CEF to float the drawer overlay over the content. The panel
    // name rides along so the overlay can open on the right tab.
    post("/api/drawer", { open: true, panel });
  }
}

function closeDrawer() {
  state.drawerOpen = false;
  post("/api/drawer", { open: false });
  maybePostHoverClose();
}

function toggleDrawer(panel) {
  if (state.drawerOpen) {
    closeDrawer();
  } else {
    openDrawer(panel);
  }
}

/* ---------------- find ---------------- */
function findElements() {
  return role === "topbar"
    ? { form: el("topbar-find-form"), input: el("topbar-find-input"), urlForm: el("topbar-url-form") }
    : { form: el("sidebar-find-form"), input: el("sidebar-find-input"), urlForm: el("sidebar-url-form") };
}

function openFindBar() {
  const { form, input, urlForm } = findElements();
  state.findOpen = true;
  form.classList.remove("hidden");
  if (urlForm) urlForm.classList.add("hidden");
  // Restore this tab's last query (queries persist per tab even
  // after the bar is closed); a tab never searched starts empty.
  const activeId = tabData().activeId;
  const query = activeId ? (state.findByTab[activeId] || "") : "";
  if (input.value !== query) input.value = query;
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
  // Remember the query for this tab, so switching tabs restores it.
  const activeId = tabData().activeId;
  if (activeId) state.findByTab[activeId] = input.value;
  post("/api/find", { query: input.value, forward, stop: false });
}

for (const prefix of ["sidebar", "topbar"]) {
  const form = el(`${prefix}-find-form`);
  const input = el(`${prefix}-find-input`);
  if (!form || !input) continue;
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
on("sidebar-url-form", "submit", (e) => {
  e.preventDefault();
  navigate(sidebarUrlInput.value);
  sidebarUrlInput.blur();
});
on("topbar-url-form", "submit", (e) => {
  e.preventDefault();
  navigate(topbarUrlInput.value);
  topbarUrlInput.blur();
});

const navAction = (action) => post("/api/nav-action", { action });
on("nav-back", "click", () => navAction("back"));
on("nav-forward", "click", () => navAction("forward"));
on("nav-reload", "click", () => navAction(activeTabLoading() ? "stop" : "reload"));
on("top-back", "click", () => navAction("back"));
on("top-forward", "click", () => navAction("forward"));
on("top-reload", "click", () => navAction(activeTabLoading() ? "stop" : "reload"));

function toggleCollapsed() {
  if (state.layout === "collapsed") {
    setLayout(state.layoutBeforeCollapsed || "hybrid");
  } else {
    state.layoutBeforeCollapsed = state.layout;
    setLayout("collapsed");
  }
}
on("sidebar-collapse-btn", "click", toggleCollapsed);
on("top-sidebar-toggle", "click", toggleCollapsed);

on("new-tab-btn", "click", newTab);
on("topbar-new-tab", "click", newTab);

async function pinCurrent() {
  const tab = activeTab();
  const url = state.liveUrl || (tab ? tab.url : "");
  if (!url) return;
  const title = state.liveTitle || (tab ? displayTitle(tab) : url);
  await post("/api/pinned", { action: "add", url, title });
  syncState();
}
on("pin-current-btn", "click", pinCurrent);

async function toggleBookmark() {
  const tab = activeTab();
  const url = state.liveUrl || (tab ? tab.url : "");
  if (!url) return;
  const title = state.liveTitle || (tab ? displayTitle(tab) : url);
  await post("/api/bookmark", { url, title });
  for (const id of ["bookmark-btn", "topbar-bookmark-btn"]) {
    const btn = el(id);
    btn.classList.remove("pop");
    void btn.offsetWidth;
    btn.classList.add("pop");
  }
  syncState();
}
on("bookmark-btn", "click", toggleBookmark);
on("topbar-bookmark-btn", "click", toggleBookmark);

on("open-settings-btn", "click", () => toggleDrawer("settings"));
on("shield-badge", "click", () => toggleDrawer("adblock"));
on("open-bookmarks-btn", "click", () => toggleDrawer("bookmarks"));
on("open-downloads-btn", "click", () => toggleDrawer("downloads"));
on("open-history-btn", "click", () => toggleDrawer("history"));
for (const name of ["settings", "adblock", "bookmarks", "history", "downloads", "extensions", "permissions"]) {
  on(`drawer-tab-${name}`, "click", () => showDrawerPanel(name));
}
on("drawer-close", "click", closeDrawer);

document.querySelectorAll("[data-set-layout]").forEach((btn) => {
  btn.addEventListener("click", () => setLayout(btn.dataset.setLayout));
});

document.querySelectorAll(".opt-autohide-select").forEach((select) => {
  select.addEventListener("change", async (e) => {
    state.autoHide = e.target.value;
    document.body.dataset.autohide = state.autoHide;
    await post("/api/autohide", { mode: state.autoHide });
    syncState();
  });
});

document.querySelectorAll(".opt-tab-sleep-select").forEach((select) => {
  select.addEventListener("change", async (e) => {
    const mins = Math.max(0, parseInt(e.target.value, 10) || 0);
    state.tabSleepTimeoutMins = mins;
    await post("/api/tab-sleep", { timeout_mins: mins });
    syncState();
  });
});

on("zoom-in", "click", () => post("/api/zoom", { level: 0.5 }));
on("zoom-out", "click", () => post("/api/zoom", { level: -0.5 }));
on("zoom-reset", "click", () => post("/api/zoom", { level: 0 }));
document.querySelectorAll("[data-zoom]").forEach((btn) => {
  btn.addEventListener("click", () => post("/api/zoom", { level: Number(btn.dataset.zoom) }));
});

async function savePrivacySettings(sourcePrefix = "") {
  const read = (name) => el(`${sourcePrefix}opt-${name}`).checked;
  const values = {
    adblock_enabled: read("adblock"),
    https_only: read("https"),
    strip_params: read("strip"),
  };
  for (const prefix of ["", "sp-"]) {
    el(`${prefix}opt-adblock`).checked = values.adblock_enabled;
    el(`${prefix}opt-https`).checked = values.https_only;
    el(`${prefix}opt-strip`).checked = values.strip_params;
  }
  await post("/api/privacy", values);
  if (statusMsgEl) statusMsgEl.textContent = "Settings saved.";
  const adblockStatus = el("adblock-status");
  if (adblockStatus) adblockStatus.textContent = "Settings saved.";
  const spStatus = el("sp-status");
  if (spStatus) spStatus.textContent = "Settings saved.";
}
for (const id of ["opt-adblock", "opt-https", "opt-strip"]) {
  on(id, "change", () => savePrivacySettings(""));
}
for (const id of ["sp-opt-adblock", "sp-opt-https", "sp-opt-strip"]) {
  on(id, "change", () => savePrivacySettings("sp-"));
}

async function clearData(statusEl) {
  await post("/api/clear-data", { cache: true, cookies: true });
  if (statusEl) statusEl.textContent = "Cache, cookies, and history cleared.";
  syncState();
  syncStats();
}
on("sp-btn-clear-data", "click", () => clearData(el("sp-status")));

async function updateFilters(statusEl) {
  if (statusEl) statusEl.textContent = "Updating filter lists…";
  await post("/api/update-filters", {});
  setTimeout(syncStats, 1500);
}
on("btn-update-filters", "click", () => updateFilters(el("adblock-status")));
on("sp-btn-update-filters", "click", () => updateFilters(el("sp-status")));

/* ---------------- theme controls ---------------- */
document.querySelectorAll("[data-theme-mode]").forEach((btn) => {
  btn.addEventListener("click", () => setTheme(btn.dataset.themeMode, state.accent));
});
document.querySelectorAll(".accent-swatches").forEach((swatchesEl) => {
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
});
document.querySelectorAll(".accent-custom-input").forEach((input) => {
  input.addEventListener("input", (e) => {
    state.accent = safeAccent(e.target.value);
    applyTheme();
  });
  input.addEventListener("change", (e) => {
    setTheme(state.themeMode, e.target.value);
  });
});


/* ---------------- adblock panel ---------------- */
function currentSiteHost() {
  const tab = activeTab();
  const url = state.liveUrl || (tab ? tab.url : "");
  const host = hostOf(url);
  // Only the chrome UI itself (served from the chrome origin) has no
  // site; a website on 127.0.0.1 is a real site. The old blanket
  // 127.0.0.1/localhost exclusion made the adblock panel say "No site"
  // on every local page.
  if (!host || url.startsWith(location.origin)) return "";
  return host.toLowerCase();
}

function isAllowlisted(host) {
  return state.allowlist.some((entry) => {
    const e = String(entry).toLowerCase();
    return host === e || host.endsWith(`.${e}`);
  });
}

let lastAdblockHost = "";
function renderAdblockPanel() {
  const host = currentSiteHost();
  const power = el("adblock-power");
  const siteEl = el("adblock-site");
  const stateEl = el("adblock-state");
  const blockedEl = el("adblock-blocked-count");
  if (blockedEl) blockedEl.textContent = String(state.blocked || 0);
  if (!power || !siteEl || !stateEl) return;
  if (host !== lastAdblockHost) {
    // New site (or no site): the old "reload to apply" note is stale.
    lastAdblockHost = host;
    el("adblock-reload-note")?.classList.add("hidden");
  }
  if (!host) {
    power.disabled = true;
    power.classList.add("off");
    siteEl.textContent = "No site";
    stateEl.textContent = "Open a website to manage adblock for it.";
    return;
  }
  power.disabled = false;
  const off = isAllowlisted(host);
  power.classList.toggle("off", off);
  power.title = off ? `Turn adblock on for ${host}` : `Turn adblock off for ${host}`;
  siteEl.textContent = host;
  stateEl.textContent = off
    ? "Adblock is off for this site."
    : "Adblock is on for this site.";
}

on("adblock-power", "click", async () => {
  const host = currentSiteHost();
  if (!host) return;
  const wasOff = isAllowlisted(host);
  // Optimistic flip; stats poll reconciles with core truth.
  state.allowlist = wasOff
    ? state.allowlist.filter((e) => !(host === e || host.endsWith(`.${e}`)))
    : [...state.allowlist, host];
  renderAdblockPanel();
  renderAllowlist();
  el("adblock-reload-note").classList.remove("hidden");
  await post("/api/adblock", { action: "toggle", host });
  syncStats();
});
on("adblock-reload-btn", "click", async () => {
  el("adblock-reload-note").classList.add("hidden");
  await navAction("reload");
});

function renderAllowlist() {
  const list = el("allowlist-list");
  if (!list) return;
  renderList(list, "allowlist", state.allowlist, () =>
    state.allowlist.length === 0
      ? [emptyState("No sites — adblock is on everywhere")]
      : state.allowlist.map((host) => {
          const li = document.createElement("li");
          li.className = "allowlist-item";
          const name = document.createElement("span");
          name.className = "allowlist-host";
          name.textContent = host;
          const remove = document.createElement("button");
          remove.type = "button";
          remove.className = "chip-btn";
          remove.textContent = "Remove";
          remove.title = `Turn adblock back on for ${host}`;
          remove.addEventListener("click", async () => {
            state.allowlist = state.allowlist.filter((e) => e !== host);
            renderAllowlist();
            renderAdblockPanel();
            await post("/api/adblock", { action: "block", host });
            syncStats();
          });
          li.append(name, remove);
          return li;
        }));
}

/* ---------------- history clear ---------------- */
async function clearHistory() {
  state.history = [];
  signatures.delete("history");
  renderHistory();
  await post("/api/clear-history", {});
  syncState();
}
on("btn-clear-history", "click", () => {
  el("btn-clear-history").classList.add("hidden");
  el("history-clear-confirm").classList.remove("hidden");
});
on("btn-clear-history-cancel", "click", () => {
  el("history-clear-confirm").classList.add("hidden");
  el("btn-clear-history").classList.remove("hidden");
});
on("btn-clear-history-confirm", "click", async () => {
  el("history-clear-confirm").classList.add("hidden");
  el("btn-clear-history").classList.remove("hidden");
  await clearHistory();
});
on("sp-btn-clear-history", "click", async (e) => {
  const btn = e.currentTarget;
  if (btn.dataset.confirming !== "1") {
    btn.dataset.confirming = "1";
    btn.textContent = "Clear all history? Click again to confirm";
    setTimeout(() => {
      btn.dataset.confirming = "";
      btn.textContent = "Clear history";
    }, 4000);
    return;
  }
  btn.dataset.confirming = "";
  btn.textContent = "Clear history";
  await clearHistory();
  el("sp-status").textContent = "History cleared.";
});

/* ---------------- full settings page ---------------- */
on("btn-open-full-settings", "click", async () => {
  await createTabOptimistic("http://127.0.0.1:7879/?role=settings", "Settings");
  closeDrawer();
});

/* ---------------- loading feedback ---------------- */
function activeTabLoading() {
  const tab = activeTab();
  if (tab && (state.loadingTabs.has(tab.id) || state.optimisticLoading.has(tab.id))) return true;
  return !!state.optimisticActiveId && state.optimisticLoading.has(state.optimisticActiveId);
}

const RELOAD_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 12a8 8 0 1 1-2.34-5.66"/><path d="M20 3v5h-5"/></svg>';
const STOP_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>';
let lastLoadingShown = null;
function renderLoadingState() {
  const loading = activeTabLoading();
  if (loading === lastLoadingShown) return;
  lastLoadingShown = loading;
  document.body.classList.toggle("page-loading", loading);
  for (const id of ["nav-reload", "top-reload"]) {
    const btn = el(id);
    btn.innerHTML = loading ? STOP_ICON : RELOAD_ICON;
    btn.title = loading ? "Stop loading (Esc)" : "Reload (Ctrl+R)";
    btn.setAttribute("aria-label", loading ? "Stop loading" : "Reload");
  }
}

function pulseBlockedBadge() {
  for (const id of ["blocked-badge", "shield-badge"]) {
    const node = el(id);
    if (!node) continue;
    node.classList.remove("pulse");
    void node.offsetWidth;
    node.classList.add("pulse");
  }
}

/* ---------------- auto-hide hover ---------------- */
let hoverCloseTimer = null;
function hoverPanel() {
  return role === "topbar" ? "topbar" : "sidebar";
}
function hoverRelevant() {
  if (role === "drawer" || role === "settings") return false;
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
const hoverTarget = role === "topbar" ? topbarEl : role === "drawer" ? drawerEl : role === "settings" ? el("settings-page") : sidebarEl;
hoverTarget?.addEventListener("mouseenter", () => {
  state.hovering = true;
  clearTimeout(hoverCloseTimer);
  if (hoverRelevant()) post("/api/hover-reveal", { panel: hoverPanel(), open: true });
});
hoverTarget?.addEventListener("mouseleave", () => {
  state.hovering = false;
  clearTimeout(hoverCloseTimer);
  hoverCloseTimer = setTimeout(maybePostHoverClose, 250);
});
for (const input of [sidebarUrlInput, topbarUrlInput]) {
  if (!input) continue;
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
    if (permissionBannerVisible()) { dismissPermission(); return; }
    if (state.drawerOpen) { closeDrawer(); return; }
    if (urlInputFocused()) document.activeElement.blur();
    return;
  }
  if (e.altKey && key === "d") {
    e.preventDefault();
    focusUrlInput(false);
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
    if (tab) closeTab(tab.id);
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
    const { tabs } = tabData();
    if (!tabs.length) return;
    const index = key === "9" ? tabs.length - 1 : Math.min(Number(key) - 1, tabs.length - 1);
    activateTab(tabs[index].id);
  }
});

/* ---------------- startup ---------------- */
applyTheme();
if (role === "hover" || role === "corner") {
  // Lightweight overlay roles clear document.body; keep theme synced
  // without running the full sidebar/topbar DOM pollers.
  (async function pollMinimalTheme() {
    try {
      const since = state.version === null ? "" : `?since=${state.version}`;
      const res = await api(`/api/state${since}`);
      if (res.status !== 204) {
        const data = await res.json();
        state.version = data.version;
        const s = data.state || {};
        state.themeMode = THEME_MODES.includes(s.theme_mode) ? s.theme_mode : "dark";
        state.accent = safeAccent(s.accent);
        applyTheme();
      }
    } catch {}
    setTimeout(pollMinimalTheme, 1200);
  })();
} else {
  if (role === "drawer") {
    const panel = queryParams.get("panel");
    showDrawerPanel(
      ["settings", "adblock", "bookmarks", "history", "downloads", "extensions", "permissions"].includes(panel) ? panel : "settings",
    );
    // The panel sits 12px inside its view (shadow room): a click on
    // that margin is an outside click, so it closes the drawer.
    document.addEventListener("mousedown", (e) => {
      if (drawerEl && !drawerEl.contains(e.target)) closeDrawer();
    });
  }
  if (role === "settings") {
    // The Site Permissions section never loaded: loadPermissions() was
    // only called when the drawer panel switched to it.
    loadPermissions();
  }

  /* ---------------- polling ---------------- */
  async function pollState() {
    await syncState();
    setTimeout(pollState, 600);
  }
  async function pollStats() {
    await syncStats();
    if (role === "drawer") syncDrawerHeight();
    const busy = state.loadingTabs.size > 0 || state.optimisticLoading.size > 0;
    setTimeout(pollStats, busy ? 500 : 2000);
  }
  pollState();
  pollStats();
}

/* Extensions manager (drawer + full settings share one renderer). */
async function apiJson(path, payload) {
  const res = await fetch(path, {
    method: payload ? "POST" : "GET",
    headers: { "Content-Type": "application/json", "X-Vesper-Token": TOKEN },
    body: payload ? JSON.stringify(payload) : undefined,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || "request failed");
  return data;
}
function renderExtensions(list) {
  for (const listId of ["ext-list", "sp-ext-list"]) {
    const ul = el(listId);
    if (!ul) continue;
    ul.textContent = "";
    if (!list.length) {
      const li = document.createElement("li");
      li.className = "ext-empty";
      li.textContent = "No extensions installed yet.";
      ul.appendChild(li);
      continue;
    }
    for (const ext of list) {
      const li = document.createElement("li");
      li.className = "ext-item";
      const meta = document.createElement("div");
      meta.className = "ext-meta";
      const name = document.createElement("div");
      name.className = "ext-name";
      name.textContent = `${ext.name} ${ext.version ? "· " + ext.version : ""}`;
      const desc = document.createElement("div");
      desc.className = "ext-desc";
      desc.textContent = ext.description || ext.id;
      meta.append(name, desc);
      // What the extension can do: API permissions + the sites it
      // can read/change. Nothing here is hidden from the user.
      const perms = [...(ext.permissions || []), ...(ext.host_permissions || [])];
      if (perms.length) {
        const perm = document.createElement("div");
        perm.className = "ext-perms";
        perm.textContent = `Can access: ${perms.join(", ")}`;
        meta.appendChild(perm);
      }
      if (ext.optional_permissions && ext.optional_permissions.length) {
        const opt = document.createElement("div");
        opt.className = "ext-perms ext-perms-optional";
        opt.textContent = `May ask for later: ${ext.optional_permissions.join(", ")}`;
        meta.appendChild(opt);
      }
      const toggle = document.createElement("input");
      toggle.type = "checkbox";
      toggle.className = "switch";
      toggle.checked = ext.enabled;
      toggle.title = "Enable/disable (applies on restart)";
      toggle.addEventListener("change", () =>
        extAction({ action: "toggle", id: ext.id, enabled: toggle.checked }));
      const update = document.createElement("button");
      update.type = "button";
      update.className = "chip-btn";
      update.textContent = "Update";
      update.title = "Download the latest version from the Web Store (only if newer)";
      update.addEventListener("click", () => {
        extStatus("Checking for an update…");
        extAction({ action: "update", id: ext.id });
      });
      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "chip-btn danger-chip";
      remove.textContent = "Remove";
      remove.addEventListener("click", () =>
        extAction({ action: "remove", id: ext.id }));
      li.append(meta, toggle, update, remove);
      ul.appendChild(li);
    }
  }
}
function extStatus(msg) {
  for (const id of ["ext-status", "sp-ext-status"]) {
    const node = el(id);
    if (node) node.textContent = msg;
  }
}
async function extAction(payload) {
  try {
    const data = await apiJson("/api/extensions", payload);
    renderExtensions(data.extensions || []);
    if (data.update) {
      extStatus(`${data.update.message} — restart Vesper to apply.`);
    } else if (data.updates) {
      const done = data.updates.filter((u) => u.updated).length;
      extStatus(
        done
          ? `${done} extension${done === 1 ? "" : "s"} updated — restart Vesper to apply.`
          : "All extensions are up to date.",
      );
    } else {
      extStatus("Done — restart Vesper to apply.");
    }
  } catch (err) {
    extStatus(err.message);
  }
}
async function loadExtensions() {
  try {
    const data = await apiJson("/api/extensions");
    renderExtensions(data.extensions || []);
  } catch { /* core offline */ }
}
for (const [inputId, btnId] of [["ext-input", "ext-install-btn"], ["sp-ext-input", "sp-ext-install-btn"]]) {
  const btn = el(btnId);
  if (!btn) continue;
  btn.addEventListener("click", async () => {
    const input = el(inputId).value.trim();
    if (!input) return;
    extStatus("Downloading extension…");
    await extAction({ action: "install", input });
    el(inputId).value = "";
  });
}
loadExtensions();

const extUpdateAllBtn = el("ext-update-all-btn");
if (extUpdateAllBtn) {
  extUpdateAllBtn.addEventListener("click", async () => {
    extStatus("Checking all extensions for updates…");
    await extAction({ action: "update-all" });
  });
}

/* ---------------- site permissions ---------------- */
function permStatus(msg) {
  for (const id of ["perm-status", "sp-perm-status"]) {
    const node = el(id);
    if (node) node.textContent = msg;
  }
}

function renderPermissions(list) {
  for (const [listId, countId] of [["perm-list", "perm-count"], ["sp-perm-list", "sp-perm-count"]]) {
    const ul = el(listId);
    if (!ul) continue;
    const count = el(countId);
    if (count) {
      count.textContent = list.length
        ? `${list.length} remembered decision${list.length === 1 ? "" : "s"}`
        : "No remembered decisions.";
    }
    ul.textContent = "";
    if (!list.length) {
      const li = document.createElement("li");
      li.className = "ext-empty";
      li.textContent = "Nothing remembered yet — decisions appear here after you answer a permission prompt.";
      ul.appendChild(li);
      continue;
    }
    const now = Math.floor(Date.now() / 1000);
    for (const perm of list) {
      const li = document.createElement("li");
      li.className = "perm-item";
      const meta = document.createElement("div");
      meta.className = "perm-meta";
      const origin = document.createElement("div");
      origin.className = "perm-origin";
      origin.textContent = perm.origin;
      const label = document.createElement("div");
      label.className = "perm-label";
      label.textContent = perm.label;
      meta.append(origin, label);
      const badge = document.createElement("span");
      badge.className = "perm-badge" + (perm.allow ? " perm-allow" : " perm-block");
      badge.textContent = perm.allow ? "Allowed" : "Blocked";
      // Expiry picker: values are absolute times computed from now,
      // the selected one is the bucket the stored expiry falls in.
      const expiry = document.createElement("select");
      expiry.className = "select-input perm-expiry";
      expiry.setAttribute("aria-label", "Expiry");
      const options = [
        ["", "Never"],
        [String(now + 86400), "1 day"],
        [String(now + 7 * 86400), "7 days"],
        [String(now + 30 * 86400), "30 days"],
      ];
      for (const [value, text] of options) {
        const opt = document.createElement("option");
        opt.value = value;
        opt.textContent = text;
        expiry.appendChild(opt);
      }
      const remaining = perm.expires_at ? perm.expires_at - now : null;
      expiry.value = remaining === null
        ? ""
        : remaining <= 36 * 3600
          ? options[1][0]
          : remaining <= 10 * 86400
            ? options[2][0]
            : options[3][0];
      expiry.title = perm.expires_at
        ? `Expires ${new Date(perm.expires_at * 1000).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" })}`
        : "Never expires";
      expiry.addEventListener("change", async () => {
        const expiresAt = expiry.value ? Number(expiry.value) : null;
        await permAction({
          action: "expiry",
          origin: perm.origin,
          label: perm.label,
          expires_at: expiresAt,
        });
      });
      const revoke = document.createElement("button");
      revoke.type = "button";
      revoke.className = "chip-btn danger-chip";
      revoke.textContent = "Revoke";
      revoke.addEventListener("click", () =>
        permAction({ action: "revoke", origin: perm.origin, label: perm.label }));
      li.append(meta, badge, expiry, revoke);
      ul.appendChild(li);
    }
  }
}

async function permAction(payload) {
  try {
    const data = await apiJson("/api/permissions", payload);
    renderPermissions(data.permissions || []);
    permStatus(payload.action === "clear" ? "All decisions cleared." : "");
  } catch (err) {
    permStatus(err.message);
  }
}

async function loadPermissions() {
  try {
    const data = await apiJson("/api/permissions");
    renderPermissions(data.permissions || []);
  } catch { /* core offline */ }
}

for (const id of ["perm-clear-all-btn", "sp-perm-clear-all-btn"]) {
  const btn = el(id);
  if (btn) {
    btn.addEventListener("click", () => permAction({ action: "clear" }));
  }
}

const settingsSearch = el("settings-search");
if (settingsSearch) {
  settingsSearch.addEventListener("input", () => {
    const q = settingsSearch.value.trim().toLowerCase();
    document.querySelectorAll(".settings-section").forEach((section) => {
      section.style.display = !q || section.textContent.toLowerCase().includes(q) ? "" : "none";
    });
  });
}

/* Address-bar suggestions from bookmarks + history. */
function suggestionMatches(query) {
  const q = query.trim().toLowerCase();
  if (!q) return [];
  const seen = new Set();
  const scored = [];
  const consider = (title, url, kind, boost) => {
    if (!url || seen.has(url)) return;
    const host = hostOf(url).toLowerCase();
    const t = (title || "").toLowerCase();
    let score = -1;
    if (host.startsWith(q) || host.replace(/^www\./, "").startsWith(q)) score = 100;
    else if (t.startsWith(q)) score = 80;
    else if (host.includes(q)) score = 60;
    else if (t.includes(q) || url.toLowerCase().includes(q)) score = 40;
    if (score < 0) return;
    seen.add(url);
    scored.push({ title: title || host, url, kind, score: score + boost });
  };
  for (const bm of state.bookmarks) consider(bm.title, bm.url, "Bookmark", 15);
  state.history.forEach((h, i) => consider(h.title, h.url, "History", Math.max(0, 10 - i)));
  return scored.sort((a, b) => b.score - a.score).slice(0, 7);
}
function attachSuggestions(prefix) {
  const form = el(`${prefix}-url-form`);
  const input = el(`${prefix}-url-input`);
  if (!form || !input) return;
  const box = document.createElement("div");
  box.className = "suggest-box hidden";
  box.setAttribute("role", "listbox");
  form.appendChild(box);
  let items = [];
  let active = -1;
  const floating = role === "topbar";
  let popupOpen = false;
  const syncPopup = () => {
    if (!floating) return;
    post("/api/suggest-query", { query: input.value, active });
    if (!items.length) {
      if (popupOpen) {
        popupOpen = false;
        post("/api/popup", { kind: "suggest", open: false });
      }
      return;
    }
    popupOpen = true;
    // Anchor under the URL form: the topbar view spans the window, so
    // its rect is already window coordinates. Rows are ~50px tall (the
    // old 68px guess left a dead slab below the list).
    const rect = form.getBoundingClientRect();
    post("/api/popup", {
      kind: "suggest",
      open: true,
      height: items.length * 51 + 11,
      x: Math.round(rect.left),
      width: Math.round(rect.width),
    });
  };
  const close = () => {
    box.classList.add("hidden");
    box.textContent = "";
    items = [];
    active = -1;
    if (floating && popupOpen) {
      popupOpen = false;
      post("/api/popup", { kind: "suggest", open: false });
    }
  };
  const choose = (item) => {
    close();
    navigate(item.url);
    input.blur();
  };
  const render = () => {
    const query = input.value;
    const matches = suggestionMatches(query);
    box.textContent = "";
    items = [];
    if (!query.trim()) { close(); return; }
    const first = {
      title: query.trim(),
      url: normalizeUrl(query),
      kind: /\s/.test(query.trim()) || !query.includes(".") ? "Search" : "Go",
    };
    // Always offer the typed query itself (Search/Go), even with no
    // matching history or bookmarks — otherwise the sidebar dropdown
    // never opened and the topbar overlay opened as an empty slab.
    items = [first, ...matches];
    active = 0;
    items.forEach((item, i) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "suggest-item" + (i === active ? " active" : "");
      btn.appendChild(faviconNode(item.url, item.title));
      const meta = document.createElement("span");
      meta.className = "suggest-meta";
      const title = document.createElement("span");
      title.className = "suggest-title";
      title.textContent = item.title;
      const url = document.createElement("span");
      url.className = "suggest-url";
      url.textContent = item.url;
      meta.append(title, url);
      const kind = document.createElement("span");
      kind.className = "suggest-kind";
      kind.textContent = item.kind;
      btn.append(meta, kind);
      btn.addEventListener("mousedown", (e) => { e.preventDefault(); choose(item); });
      box.appendChild(btn);
    });
    if (floating) {
      box.classList.add("hidden");
      syncPopup();
    } else {
      box.classList.remove("hidden");
    }
  };
  const move = (delta) => {
    if (!items.length) return;
    active = (active + delta + items.length) % items.length;
    [...box.children].forEach((node, i) =>
      node.classList.toggle("active", i === active));
    syncPopup();
  };
  input.addEventListener("input", render);
  if (floating) {
    // The popup overlay can briefly take focus; closing on blur caused
    // a flicker loop. Close on outside click / Esc / Enter instead.
    document.addEventListener("mousedown", (e) => {
      if (!form.contains(e.target)) close();
    });
  } else {
    input.addEventListener("blur", () => setTimeout(close, 150));
  }
  input.addEventListener("keydown", (e) => {
    if (!items.length) return;
    if (e.key === "ArrowDown") { e.preventDefault(); move(1); }
    else if (e.key === "ArrowUp") { e.preventDefault(); move(-1); }
    else if (e.key === "Enter" && active >= 0) {
      e.preventDefault();
      e.stopPropagation();
      choose(items[active]);
    } else if (e.key === "Escape") { e.preventDefault(); close(); }
    else if (e.key === "Tab" && active > 0) {
      e.preventDefault();
      input.value = items[active].url;
      render();
    }
  }, true);
  form.addEventListener("submit", close);
}
attachSuggestions("sidebar");
attachSuggestions("topbar");

/* Permission banner, zoom chip, download shelf, new tab page. */
function permissionBannerVisible() {
  const banner = el("permission-banner");
  return !!banner && !banner.classList.contains("hidden");
}
// The banner shows one prompt at a time: a site permission or an
// extension install awaiting confirmation. The decision must go to
// the matching endpoint — an install allow must never land in the
// permission store, and vice versa.
function bannerEndpoint() {
  return state.bannerKind === "extension"
    ? "/api/extension-install"
    : "/api/permission";
}
/* Measure the topbar strip (zoom chip only now — the permission
   prompt is a floating card in the popup overlay, not a strip) from
   the live DOM and post the exact extra height. Called on every poll
   and immediately when the chip goes away, so the page is never left
   pushed down after it disappears. */
function updateStripHeight() {
  if (role !== "topbar") return;
  const chip = el("zoom-chip");
  let stripH = 0;
  if (chip && !chip.classList.contains("hidden")) {
    const r = chip.getBoundingClientRect();
    stripH = Math.max(stripH, Math.ceil(r.bottom) + 8 - 46);
  }
  stripH = Math.max(0, stripH);
  if (stripH !== state.stripH) {
    state.stripH = stripH;
    state.stripOpen = stripH > 0;
    post("/api/suggest-expand", { height: stripH });
  }
}
function dismissPermission() {
  // Dismiss is a deny: fail closed, never silently allow.
  el("permission-banner")?.classList.add("hidden");
  post(bannerEndpoint(), { allow: false });
  state.bannerKind = null;
  // In the popup role the card is its own overlay: close it too, so
  // it does not sit open and empty until the next poll.
  if (role === "popup") post("/api/popup", { kind: "permission", open: false });
  updateStripHeight();
}
el("permission-allow")?.addEventListener("click", () => {
  el("permission-banner").classList.add("hidden");
  post(bannerEndpoint(), { allow: true });
  state.bannerKind = null;
  if (role === "popup") post("/api/popup", { kind: "permission", open: false });
  updateStripHeight();
});
el("permission-block")?.addEventListener("click", () => {
  el("permission-banner").classList.add("hidden");
  post(bannerEndpoint(), { allow: false });
  state.bannerKind = null;
  if (role === "popup") post("/api/popup", { kind: "permission", open: false });
  updateStripHeight();
});
el("permission-dismiss")?.addEventListener("click", dismissPermission);
el("zoom-chip")?.addEventListener("click", () => post("/api/zoom", { level: 0 }));
el("download-shelf")?.addEventListener("click", () => {
  // In the popup role the shelf is the overlay itself: close it first,
  // then open the downloads drawer underneath.
  if (role === "popup") post("/api/popup", { kind: "shelf", open: false });
  openDrawer("downloads");
});
if (role === "newtab") {
  el("newtab-search-form").addEventListener("submit", (e) => {
    e.preventDefault();
    navigate(el("newtab-search-input").value);
  });
  const renderShortcuts = () => {
    const wrap = el("newtab-shortcuts");
    wrap.textContent = "";
    const seen = new Set();
    const items = [];
    for (const item of [...state.bookmarks, ...state.history]) {
      const host = hostOf(item.url);
      if (!host || seen.has(host)) continue;
      seen.add(host);
      items.push(item);
      if (items.length >= 8) break;
    }
    for (const item of items) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "newtab-shortcut";
      btn.appendChild(faviconNode(item.url, item.title));
      const label = document.createElement("span");
      label.textContent = item.title || hostOf(item.url);
      btn.appendChild(label);
      btn.addEventListener("click", () => navigate(item.url));
      wrap.appendChild(btn);
    }
  };
  const renderRecent = () => {
    const wrap = el("newtab-recent");
    wrap.textContent = "";
    const seen = new Set();
    const items = [];
    for (const item of state.history) {
      if (!item.url || item.url.includes("role=newtab") || seen.has(item.url)) continue;
      seen.add(item.url);
      items.push(item);
      if (items.length >= 5) break;
    }
    if (!items.length) {
      const empty = document.createElement("div");
      empty.className = "newtab-empty";
      empty.textContent = "Pages you visit will show up here.";
      wrap.appendChild(empty);
      return;
    }
    for (const item of items) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.appendChild(faviconNode(item.url, item.title));
      const title = document.createElement("span");
      title.className = "nt-title";
      title.textContent = item.title || item.url;
      const host = document.createElement("span");
      host.className = "nt-host";
      host.textContent = hostOf(item.url);
      btn.append(title, host);
      btn.addEventListener("click", () => navigate(item.url));
      wrap.appendChild(btn);
    }
  };
  const tickClock = () => {
    const now = new Date();
    el("newtab-clock").textContent = now.toLocaleTimeString([], {
      hour: "numeric", minute: "2-digit",
    });
    el("newtab-date").textContent = now.toLocaleDateString([], {
      weekday: "long", day: "numeric", month: "long", year: "numeric",
    });
    const h = now.getHours();
    el("newtab-greeting").textContent =
      h < 5 ? "Up late" : h < 12 ? "Good morning" : h < 17 ? "Good afternoon" : "Good evening";
  };
  tickClock();
  setInterval(tickClock, 10000);
  // The 1500ms new-tab poll used to rebuild shortcuts/recent
  // unconditionally. Rebuild only when the selected items changed —
  // the same signature-guard pattern as the tab search popup.
  // newtabSignature must mirror renderShortcuts/renderRecent's
  // selection, or a needed re-render gets skipped.
  let lastNewtabSig = "";
  const newtabSignature = () => {
    const seenHosts = new Set();
    const shortcuts = [];
    for (const item of [...state.bookmarks, ...state.history]) {
      const host = hostOf(item.url);
      if (!host || seenHosts.has(host)) continue;
      seenHosts.add(host);
      shortcuts.push(`${item.url}|${item.title || ""}`);
      if (shortcuts.length >= 8) break;
    }
    const seenUrls = new Set();
    const recent = [];
    for (const item of state.history) {
      if (!item.url || item.url.includes("role=newtab") || seenUrls.has(item.url)) continue;
      seenUrls.add(item.url);
      recent.push(`${item.url}|${item.title || ""}`);
      if (recent.length >= 5) break;
    }
    return JSON.stringify([shortcuts, recent]);
  };
  const renderAll = () => {
    const sig = newtabSignature();
    if (sig === lastNewtabSig) return;
    lastNewtabSig = sig;
    renderShortcuts();
    renderRecent();
  };
  setInterval(renderAll, 1500);
  renderAll();
}

/* Three-dot browser menu: everything in one place. */
const browserMenu = el("browser-menu");
function closeBrowserMenu() {
  if (!browserMenu || browserMenu.classList.contains("hidden")) return;
  if (role === "popup") post("/api/popup", { kind: "menu", open: false });
  browserMenu.classList.add("hidden");
}
function toggleBrowserMenu() {
  if (!browserMenu.classList.contains("hidden")) { closeBrowserMenu(); return; }
  // Clear any inline position left by the tab context menu.
  browserMenu.style.left = "";
  browserMenu.style.top = "";
  browserMenu.style.right = "";
  const items = [
    ["New tab", "Ctrl+T", () => newTab()],
    ["New private tab", "Ctrl+Shift+N", () => post("/api/shortcut", { action: "private-tab" })],
    ["Search tabs", "Ctrl+Shift+A", () => post("/api/popup", { kind: "tabsearch", open: true, height: 440 })],
    ["Bookmarks", "", () => openDrawer("bookmarks")],
    ["History", "", () => openDrawer("history")],
    ["Downloads", "", () => openDrawer("downloads")],
    ["Extensions", "", () => openDrawer("extensions")],
    ["Adblock", "", () => openDrawer("adblock")],
    null,
    ["Find in page", "Ctrl+F", () => openFindBar()],
    ["Picture in picture", "Alt+P", () => post("/api/shortcut", { action: "pip" })],
    ["Zoom in", "Ctrl+=", () => post("/api/zoom", { level: 0.5 })],
    ["Zoom out", "Ctrl+-", () => post("/api/zoom", { level: -0.5 })],
    ["Reset zoom", "Ctrl+0", () => post("/api/zoom", { level: 0 })],
    ["Fullscreen", "F11", () => post("/api/window-action", { action: "fullscreen" })],
    null,
    ["Settings", "", () => openDrawer("settings")],
    ["All settings", "", () => el("btn-open-full-settings")?.click()],
  ];
  browserMenu.textContent = "";
  for (const item of items) {
    if (!item) {
      const sep = document.createElement("div");
      sep.className = "menu-sep";
      browserMenu.appendChild(sep);
      continue;
    }
    const [label, hint, action] = item;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.setAttribute("role", "menuitem");
    const text = document.createElement("span");
    text.textContent = label;
    btn.appendChild(text);
    if (hint) {
      const hintEl = document.createElement("span");
      hintEl.className = "menu-hint";
      hintEl.textContent = hint;
      btn.appendChild(hintEl);
    }
    btn.addEventListener("click", () => { closeBrowserMenu(); action(); });
    browserMenu.appendChild(btn);
  }
  browserMenu.classList.remove("hidden");
  if (role === "popup") {
    // Size the overlay to the menu's own height: the old fixed 580px
    // guess was a few px short, so the last row was cut and a
    // scrollbar appeared. Re-posting the same kind only re-positions
    // the overlay (no reload), so this corrects itself once.
    // Measure twice: the first paint can measure short (fonts/layout
    // still settling — a fresh open once measured 576px for a 591px
    // menu and showed a scrollbar for 13 phantom pixels), so
    // re-measure when fonts are ready and once more after 300ms.
    const measureMenu = () => {
      const h = browserMenu.scrollHeight + 2;
      if (h !== state.menuH) {
        state.menuH = h;
        post("/api/popup", { kind: "menu", open: true, height: h });
      }
    };
    measureMenu();
    if (document.fonts?.ready) document.fonts.ready.then(measureMenu);
    setTimeout(measureMenu, 300);
  }
}
function openBrowserMenu() {
  if (role === "topbar") {
    post("/api/popup", { kind: "menu", open: true, height: 580 });
  } else {
    toggleBrowserMenu();
  }
}
/* Tab context menu (sidebar tabs): Duplicate / Pin / Close / Reopen / Sleep.
   In the collapsed rail the 44px sidebar view cannot host an in-view
   menu, so it goes through the core popup overlay like the topbar tabs. */
function openTabContextMenu(e, tab) {
  e.preventDefault();
  if (role === "topbar" || !browserMenu) return;
  if (document.body.dataset.layout === "collapsed") {
    // The sidebar view sits below the 46px topbar, so shift the cursor
    // y into window coordinates; the core clamps the menu in-bounds.
    post("/api/tabmenu", {
      tab_id: tab.id,
      pinned: !!tab.pinned,
      x: e.clientX,
      y: e.clientY + 46,
      open: true,
    });
    return;
  }
  const items = [
    ["Duplicate tab", "", () => createTabOptimistic(tab.url, displayTitle(tab))],
    [tab.pinned ? "Unpin tab" : "Pin tab", "", () => tabAction("pin", { tab_id: tab.id })],
    ["Close tab", "Ctrl+W", () => closeTab(tab.id)],
    ["Reopen closed tab", "Ctrl+Shift+T", () => tabAction("reopen")],
  ];
  if (!tab.sleeping) {
    items.push(["Sleep tab", "", () => tabAction("sleep", { tab_id: tab.id })]);
  }
  browserMenu.textContent = "";
  for (const [label, hint, action] of items) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.setAttribute("role", "menuitem");
    const text = document.createElement("span");
    text.textContent = label;
    btn.appendChild(text);
    if (hint) {
      const hintEl = document.createElement("span");
      hintEl.className = "menu-hint";
      hintEl.textContent = hint;
      btn.appendChild(hintEl);
    }
    btn.addEventListener("click", () => { closeBrowserMenu(); action(); });
    browserMenu.appendChild(btn);
  }
  // Position at the cursor, clamped inside the viewport.
  const menuWidth = 230;
  const menuHeight = items.length * 36 + 10;
  browserMenu.style.left = `${Math.max(8, Math.min(e.clientX, window.innerWidth - menuWidth - 8))}px`;
  browserMenu.style.top = `${Math.max(8, Math.min(e.clientY, window.innerHeight - menuHeight - 8))}px`;
  browserMenu.style.right = "auto";
  browserMenu.classList.remove("hidden");
}
el("menu-btn")?.addEventListener("click", (e) => { e.stopPropagation(); toggleBrowserMenu(); });
el("topbar-menu-btn")?.addEventListener("click", (e) => { e.stopPropagation(); openBrowserMenu(); });
document.addEventListener("click", (e) => {
  if (browserMenu && !browserMenu.contains(e.target)) closeBrowserMenu();
  // A click outside the permission banner dismisses it (deny, fail
  // closed) — the same outside-click rule as the menus.
  if (permissionBannerVisible() && !el("permission-banner").contains(e.target)) {
    dismissPermission();
  }
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeBrowserMenu();
});

// Delegated tab context menus: attached once to the containers, so a
// right-click landing during a tab-list re-render still opens the menu
// instead of the native CEF menu (the old per-element listeners could
// miss it while renderList rebuilt the buttons).
el("tab-list")?.addEventListener("contextmenu", (e) => {
  const node = e.target.closest("[data-tab-id]");
  if (!node) return;
  const tab = tabData().tabs.find((t) => t.id === node.dataset.tabId);
  if (tab) openTabContextMenu(e, tab);
});
el("topbar-tabs")?.addEventListener("contextmenu", (e) => {
  const node = e.target.closest("[data-tab-id]");
  if (!node) return;
  const tab = tabData().tabs.find((t) => t.id === node.dataset.tabId);
  if (!tab) return;
  e.preventDefault();
  post("/api/tabmenu", {
    tab_id: tab.id,
    pinned: !!tab.pinned,
    x: e.clientX,
    y: e.clientY,
    open: true,
  });
});

/* Floating popup overlay: menu + suggestions over the page. */
if (role === "popup" && queryParams.get("panel") === "tabsearch") {
  const box = document.createElement("div");
  box.className = "tabsearch-box";
  const input = document.createElement("input");
  input.placeholder = "Search tabs";
  input.setAttribute("aria-label", "Search tabs");
  const list = document.createElement("div");
  list.className = "tabsearch-list";
  box.append(input, list);
  document.body.appendChild(box);
  // The panel sits 12px inside its view (shadow room): a click on
  // that margin is an outside click, so it closes the popup.
  document.addEventListener("mousedown", (e) => {
    if (!box.contains(e.target)) post("/api/popup", { kind: "tabsearch", open: false });
  });
  let activeIdx = 0;
  const allTabs = () => tabData().tabs;
  let lastTabSig = "";
  const renderList = () => {
    const q = input.value.trim().toLowerCase();
    const tabs = allTabs().filter((t) =>
      !q || (t.title || "").toLowerCase().includes(q) || (t.url || "").toLowerCase().includes(q));
    // Rebuild only when something actually changed — the old 800ms
    // unconditional re-render could swallow the click that picks a tab.
    const sig = `${q}|${activeIdx}|${tabs.map((t) => `${t.id}:${t.title}:${t.url}`).join(",")}`;
    if (sig === lastTabSig && list.children.length) return tabs;
    lastTabSig = sig;
    activeIdx = Math.min(activeIdx, Math.max(0, tabs.length - 1));
    list.textContent = "";
    tabs.forEach((tab, i) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "tabsearch-item" + (i === activeIdx ? " active" : "");
      btn.appendChild(faviconNode(tab.url, tab.title));
      const title = document.createElement("span");
      title.className = "nt-title";
      title.textContent = tab.title || tab.url;
      const host = document.createElement("span");
      host.className = "nt-host";
      host.textContent = hostOf(tab.url);
      btn.append(title, host);
      btn.addEventListener("click", () => {
        activateTab(tab.id);
        post("/api/popup", { kind: "tabsearch", open: false });
      });
      list.appendChild(btn);
    });
    if (!tabs.length) {
      const empty = document.createElement("div");
      empty.className = "newtab-empty";
      empty.textContent = "No matching tabs.";
      list.appendChild(empty);
    }
    // Size the overlay to the content (capped at 440; the list scrolls
    // past that). The box fills the overlay (inset:0), so its
    // scrollHeight is the view height, not the content height — sum
    // the rows instead. The old fixed 440 left ~210px of dead space
    // under a short list.
    const rowsH = [...list.children].reduce((sum, el) => sum + el.offsetHeight, 0);
    const h = Math.min(input.offsetHeight + 10 + rowsH + 24 + 2, 440);
    if (h !== state.tabsearchH) {
      state.tabsearchH = h;
      post("/api/popup", { kind: "tabsearch", open: true, height: h });
    }
    return tabs;
  };
  input.addEventListener("input", () => { activeIdx = 0; renderList(); });
  input.addEventListener("keydown", (e) => {
    const tabs = renderList();
    if (e.key === "ArrowDown") { e.preventDefault(); activeIdx = Math.min(activeIdx + 1, tabs.length - 1); renderList(); }
    else if (e.key === "ArrowUp") { e.preventDefault(); activeIdx = Math.max(activeIdx - 1, 0); renderList(); }
    else if (e.key === "Enter" && tabs[activeIdx]) {
      activateTab(tabs[activeIdx].id);
      post("/api/popup", { kind: "tabsearch", open: false });
    } else if (e.key === "Escape") {
      post("/api/popup", { kind: "tabsearch", open: false });
    }
  });
  setInterval(renderList, 800);
  renderList();
  setTimeout(() => input.focus(), 60);
}
/* Topbar tab context menu: the 46px topbar view cannot host an
   in-view menu, so this runs in the core popup overlay instead.
   Same actions as the sidebar tab menu. */
if (role === "popup" && queryParams.get("panel") === "tabmenu") {
  const tabId = queryParams.get("tab") || "";
  const pinned = queryParams.get("pinned") === "1";
  document.body.dataset.popup = "tabmenu";
  const box = document.createElement("div");
  box.className = "tabmenu-box";
  document.body.appendChild(box);
  const close = () => post("/api/tabmenu", { tab_id: tabId, open: false });
  document.addEventListener("mousedown", (e) => {
    if (!box.contains(e.target)) close();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") close();
  });
  let lastSig = "";
  const renderMenu = () => {
    const tab = tabData().tabs.find((t) => t.id === tabId);
    const sig = tab
      ? `${tab.id}:${tab.pinned}:${tab.sleeping}:${tab.title}:${tab.url}`
      : "missing";
    if (sig === lastSig && box.children.length) return;
    lastSig = sig;
    box.textContent = "";
    if (!tab) {
      const loading = document.createElement("div");
      loading.className = "browser-menu-item";
      loading.textContent = "Loading…";
      box.appendChild(loading);
      return;
    }
    const items = [
      ["Duplicate tab", "", () => createTabOptimistic(tab.url, displayTitle(tab))],
      [tab.pinned ? "Unpin tab" : "Pin tab", "", () => tabAction("pin", { tab_id: tab.id })],
      ["Close tab", "Ctrl+W", () => closeTab(tab.id)],
      ["Reopen closed tab", "Ctrl+Shift+T", () => tabAction("reopen")],
    ];
    if (!tab.sleeping) {
      items.push(["Sleep tab", "", () => tabAction("sleep", { tab_id: tab.id })]);
    }
    for (const [label, shortcut, action] of items) {
      const item = document.createElement("button");
      item.type = "button";
      item.className = "browser-menu-item";
      const labelSpan = document.createElement("span");
      labelSpan.textContent = label;
      item.appendChild(labelSpan);
      if (shortcut) {
        const hint = document.createElement("span");
        hint.className = "menu-shortcut";
        hint.textContent = shortcut;
        item.appendChild(hint);
      }
      item.addEventListener("click", () => {
        action();
        close();
      });
      box.appendChild(item);
    }
  };
  setInterval(renderMenu, 200);
  renderMenu();
}
if (role === "popup" && (queryParams.get("panel") === "menu" || queryParams.get("panel") === "suggest")) {
  const panel = queryParams.get("panel") === "menu" ? "menu" : "suggest";
  document.body.dataset.popup = panel;
  if (panel === "menu") {
    toggleBrowserMenu();
  } else {
    const box = document.createElement("div");
    box.className = "suggest-box popup-suggest";
    document.body.appendChild(box);
    // The panel sits 12px inside its view (shadow room): a click on
    // that margin is an outside click, so it closes the popup.
    document.addEventListener("mousedown", (e) => {
      if (!box.contains(e.target)) post("/api/popup", { kind: "suggest", open: false });
    });
    let lastSig = "";
    const renderPopupSuggest = async () => {
      try {
        const res = await api("/api/stats");
        const data = await res.json();
        const query = data.suggest_query || "";
        const activeIdx = data.suggest_active || 0;
        const sig = `${query}|${activeIdx}|${state.history.length}|${state.bookmarks.length}`;
        if (sig === lastSig) return;
        lastSig = sig;
        const matches = suggestionMatches(query);
        box.textContent = "";
        // No query, or nothing to offer: close the overlay instead of
        // leaving a large empty dark rectangle over the page.
        if (!query.trim()) {
          post("/api/popup", { kind: "suggest", open: false });
          return;
        }
        const items = [{
          title: query.trim(),
          url: normalizeUrl(query),
          kind: /\s/.test(query.trim()) || !query.includes(".") ? "Search" : "Go",
        }, ...matches];
        items.forEach((item, i) => {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "suggest-item" + (i === activeIdx ? " active" : "");
          btn.appendChild(faviconNode(item.url, item.title));
          const meta = document.createElement("span");
          meta.className = "suggest-meta";
          const title = document.createElement("span");
          title.className = "suggest-title";
          title.textContent = item.title;
          const url = document.createElement("span");
          url.className = "suggest-url";
          url.textContent = item.url;
          meta.append(title, url);
          const kind = document.createElement("span");
          kind.className = "suggest-kind";
          kind.textContent = item.kind;
          btn.append(meta, kind);
          btn.addEventListener("mousedown", (e) => {
            e.preventDefault();
            post("/api/popup", { kind: "suggest", open: false });
            navigate(item.url);
          });
          box.appendChild(btn);
        });
        // Size the overlay to the list: the opener's row-height guess
        // left a dead slab below the rounded box.
        const h = box.scrollHeight + 2;
        if (h !== state.suggestH) {
          state.suggestH = h;
          post("/api/popup", { kind: "suggest", open: true, height: h });
        }
      } catch { /* core offline */ }
    };
    setInterval(renderPopupSuggest, 150);
    renderPopupSuggest();
  }
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") post("/api/popup", { kind: panel, open: false });
  });
}
if (role === "popup" && queryParams.get("panel") === "shelf") {
  // Download shelf overlay: the pill fills the overlay (styled by
  // body[data-popup="shelf"] CSS); syncStats fills its text and sizes
  // the overlay to the text. Fill immediately — the stats poll can be
  // up to 2s away and the pill would open empty.
  document.body.dataset.popup = "shelf";
  syncStats();
}
if (role === "popup" && queryParams.get("panel") === "permission") {
  // Permission prompt as a floating card: the same #permission-banner
  // pill, rendered inside the popup overlay instead of the topbar
  // strip, so it floats over the page and never pushes content down.
  // The topbar/sidebar opens the overlay when a prompt is pending;
  // this block renders the card, sizes the overlay to it, and closes
  // the overlay when the prompt is gone. The card's buttons post the
  // decision (Allow / Block / dismiss = deny, fail closed) and close
  // the overlay; a click on the page closes it via the core, which
  // denies the prompt it was showing (see set_popup_visible).
  document.body.dataset.popup = "permission";
  const renderPermissionCard = () => {
    const banner = el("permission-banner");
    if (!banner) return;
    const pending = state.pendingPermission;
    const pendingExt = state.pendingExtInstall;
    if (pending) {
      state.bannerKind = "permission";
      el("permission-text").textContent =
        `${pending[0]} wants to use your ${pending[1]}`;
    } else if (pendingExt) {
      // Extension install awaiting confirmation: same card, but the
      // decision goes to /api/extension-install, not /api/permission.
      state.bannerKind = "extension";
      el("permission-text").textContent =
        `A website wants to install extension ${pendingExt}`;
    } else {
      // Prompt answered or dismissed elsewhere: close the overlay
      // instead of leaving an empty card over the page. (The core
      // also denies on close when the prompt was still pending.)
      if (state.permCardH !== 0) {
        state.permCardH = 0;
        state.permCardW = 0;
        post("/api/popup", { kind: "permission", open: false });
      }
      banner.classList.add("hidden");
      return;
    }
    banner.classList.remove("hidden");
    // Size the overlay to the card: the opener's 420x120 guess is
    // only a starting point; a long origin/label wraps and grows it.
    // Measure the natural width first (max-content, like the shelf),
    // then read the height at the current width — it converges in a
    // poll or two as the core resizes the view to the posted size.
    const prevWidth = banner.style.width;
    banner.style.width = "max-content";
    const naturalW = banner.offsetWidth + 2;
    banner.style.width = prevWidth;
    const w = Math.min(Math.max(naturalW, 340), 560);
    const h = banner.offsetHeight + 2;
    if (w !== state.permCardW || h !== state.permCardH) {
      state.permCardW = w;
      state.permCardH = h;
      post("/api/popup", { kind: "permission", open: true, height: h, width: w });
    }
  };
  // Poll the stats (which carry the pending prompt) and re-render.
  // syncStats also runs the topbar/sidebar open logic, but that is
  // role-gated, so this view never re-opens its own overlay.
  const pollPermissionCard = async () => {
    await syncStats();
    renderPermissionCard();
  };
  setInterval(pollPermissionCard, 300);
  pollPermissionCard();
  // Escape dismisses the card (deny, fail closed) — the generic
  // popup Escape handler only covers the menu/suggest panels.
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") dismissPermission();
  });
}

document.querySelectorAll("[data-qa]").forEach((btn) => {
  btn.addEventListener("click", () => {
    const action = btn.dataset.qa;
    if (action === "tab-search") {
      post("/api/popup", { kind: "tabsearch", open: true, height: 440 });
    } else {
      post("/api/shortcut", { action });
    }
  });
});
