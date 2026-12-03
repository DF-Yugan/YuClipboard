const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

const PAGES = {
  home: { title: "Home", crumb: "Home", eyebrow: "Workspace", description: "设备、同步和最近活动，一眼看清。" },
  devices: { title: "设备", crumb: "设备", eyebrow: "Devices", description: "每台设备的连接状态、发送入口和配对管理。" },
  notifications: { title: "通知", crumb: "通知", eyebrow: "Messages", description: "短信、验证码和 App 通知，只在需要时出现。" },
  files: { title: "文件", crumb: "文件", eyebrow: "Transfers", description: "接收、发送、排队和投屏集中在一处。" },
  clipboard: { title: "剪贴板", crumb: "剪贴板", eyebrow: "Clipboard", description: "文字和图片的同步范围与最近历史。" },
  ai: { title: "AI", crumb: "AI", eyebrow: "Assistant", description: "按需总结、翻译、改写和提问，结果只复制。" },
  cloud: { title: "云端", crumb: "云端", eyebrow: "Relay", description: "离开同一网络后，由密文中继保持通知畅通。" },
  settings: { title: "设置", crumb: "设置", eyebrow: "System", description: "电脑、音频、启动方式和高级维护。" },
};
let currentPage = localStorage.getItem("ysync.page");
if (!PAGES[currentPage]) currentPage = "home";

let state = null;
let qrTimer = null;
let currentReq = null;
let available = null; // newer release version found by "检查更新"
let audioState = null;
let audioStatusPromise = null;
let audioStatusQueued = false;
let audioSetTail = Promise.resolve();
let audioSetPending = 0;
const audioControlLocks = new Map();
const audioVolumeTimers = new Map();
const audioPointerLocks = new Map();
const audioKeyboardLocks = new Map();
const audioFocusLocks = new Map();
let historyFingerprint = "";
let snippetItems = [];
let snippetFingerprint = "\u0000";
let snippetEditing = null;
let aiState = null;
let aiBusy = false;
let cloudRefreshPromise = null;
let cloudRefreshQueued = false;
let cloudServerRefreshAt = 0;

const PHONE_ICON = '<svg viewBox="0 0 24 24"><rect x="7" y="3" width="10" height="18" rx="2.5"/><path d="M11 18h2"/></svg>';

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

function fmtSize(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 ** 2) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(1)} MB`;
  return `${(n / 1024 ** 3).toFixed(2)} GB`;
}

function toast(text, kind = "") {
  const el = document.createElement("div");
  el.className = `toast ${kind}`;
  el.textContent = text;
  $("toasts").appendChild(el);
  setTimeout(() => el.remove(), kind === "error" ? 5000 : 2600);
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toast(String(e), "error");
    throw e;
  }
}

function applyTheme(theme) {
  const t = theme || "system";
  document.documentElement.dataset.theme = t;
  document.querySelectorAll("[data-theme-opt]").forEach((b) => b.classList.toggle("on", b.dataset.themeOpt === t));
}

function setPage(name, persist = true) {
  if (!PAGES[name]) name = "home";
  currentPage = name;
  if (persist) localStorage.setItem("ysync.page", name);
  document.querySelectorAll("[data-page]").forEach((page) => (page.hidden = page.dataset.page !== name));
  document.querySelectorAll("[data-nav]").forEach((item) => {
    const active = item.dataset.nav === name;
    item.classList.toggle("active", active);
    item.setAttribute("aria-current", active ? "page" : "false");
  });
  const meta = PAGES[name];
  $("pageTitle").textContent = meta.title;
  $("pageCrumb").textContent = meta.crumb;
  $("pageEyebrow").textContent = meta.eyebrow;
  $("pageDescription").textContent = meta.description;
  $("pageScroll").scrollTop = 0;
}

function updateShell(s) {
  const online = s.peers.filter((p) => p.connected);
  $("sideDeviceName").textContent = s.name || "这台电脑";
  $("sideStatus").innerHTML = `<span class="dot ${online.length ? "on" : ""}"></span>${online.length ? `${online.length} 台在线` : "等待设备"}`;
  $("navDeviceBadge").textContent = String(online.length);
  $("homeOnline").textContent = String(online.length);
  $("homeTotal").textContent = String(s.peers.length);
  $("homeQueue").textContent = String(s.transfers.length);
  $("homeSync").textContent = s.paused ? "暂停" : "开启";
  $("homeNetwork").textContent = s.ips.length ? "LAN 就绪" : "未联网";
  $("navFileBadge").hidden = s.transfers.length === 0;
  $("navFileBadge").textContent = String(s.transfers.length);
}

function render() {
  const s = state;
  updateShell(s);
  applyTheme(s.settings.theme);
  $("syncToggle").checked = !s.paused;
  // A pause switch, not a status: nothing to pause until a phone is paired.
  $("syncPill").hidden = !s.peers.length;
  $("syncLabel").textContent = s.paused ? "同步已暂停" : "同步已开启";

  const online = s.peers.filter((p) => p.connected);
  // YSync clients can exchange clipboard and files. TwinFile only browses this PC.
  const syncDevices = online.filter((p) => !p.app);
  const phones = syncDevices.filter((p) => p.platform !== "windows");
  const computers = syncDevices.filter((p) => p.platform === "windows");
  const appOnly = online.length > 0 && syncDevices.length === 0;
  const dot = $("statusDot");
  if (online.length) {
    dot.className = "dot on";
    $("statusLabel").textContent = online.length === 1 ? `已连接 · ${online[0].addr || ""}` : `已连接 ${online.length} 台设备`;
    $("statusTitle").textContent = online.length === 1 ? online[0].name : online.map((p) => p.name).join("、");
    $("statusSub").textContent = appOnly
      ? "TwinFile 可以浏览这台电脑的文件。剪贴板同步、发送文件、文件管理和手机控制需要手机上安装 YSync App"
      : s.paused
        ? "同步已暂停，点右上角恢复"
        : computers.length
          ? "电脑之间会自动同步剪贴板；点设备旁的「发送文件」可定向发送"
          : "复制的文字和图片会自动出现在另一端";
  } else if (s.peers.length) {
    dot.className = "dot wait";
    $("statusLabel").textContent = "未连接";
    $("statusTitle").textContent = "等待设备连接";
    $("statusSub").textContent = "确认设备在同一网络并能发现这台电脑";
  } else {
    dot.className = "dot";
    $("statusLabel").textContent = "未配对";
    $("statusTitle").textContent = "还没有配对的设备";
    $("statusSub").textContent = "点「添加设备」，可配对新电脑或手机";
  }
  $("sendBtn").disabled = syncDevices.length === 0;
  $("filesBtn").disabled = appOnly;
  // The panel controls the phone picked in the device list (the first online one by default).
  renderPhone(panelTarget(), appOnly);

  const peers = $("peers");
  if (!s.peers.length) {
    peers.innerHTML = `<div class="empty">没有设备</div>`;
  } else {
    peers.innerHTML = s.peers
      .map(
        (p) => `<div class="item${p.connected && phones.length > 1 && p.platform !== "windows" && !p.app ? " pickable" : ""}${p.id === phoneStatus?.id && phones.length > 1 ? " picked" : ""}" data-pick="${esc(p.id)}">
          <div class="meta">
            <div class="name">${esc(p.name)}${p.alias ? `<span class="model">${esc(p.model)}</span>` : ""}${p.app === "twinfile" ? `<span class="model">TwinFile</span>` : ""}</div>
            <div class="sub"><span class="dot ${p.connected ? "on" : ""}"></span>${p.connected && p.app ? "在线 · 只能浏览电脑文件" : p.connected ? `${p.platform === "windows" ? "电脑" : "手机"} · 在线` : p.keyMismatch ? "配对信息不一致，请取消配对后重新连接" : "离线"}${p.addr && !(p.keyMismatch && !p.connected) ? " · " + esc(p.addr) : ""}</div>
          </div>
          ${p.connected && p.app ? `<button class="btn small" disabled>发送文件</button>` : ""}
          ${p.connected && !p.app ? `<button class="btn small" data-send="${esc(p.id)}">发送文件</button>${p.platform === "windows" ? "" : `
          <button class="icon-btn" title="停止手机服务" data-stop="${esc(p.id)}" data-name="${esc(p.name)}"><svg viewBox="0 0 24 24" style="width:15px;height:15px"><path d="M12 3v8M6.3 6.8a8 8 0 1011.4 0"/></svg></button>`}` : ""}
          <button class="icon-btn" title="备注" data-alias="${esc(p.id)}"><svg viewBox="0 0 24 24" style="width:15px;height:15px"><path d="M4 20h4L19 9l-4-4L4 16v4zM13.5 6.5l4 4"/></svg></button>
          <button class="icon-btn" title="取消配对" data-unpair="${esc(p.id)}" data-name="${esc(p.name)}"><svg viewBox="0 0 12 12"><path d="M2.5 2.5l7 7m0-7l-7 7"/></svg></button>
        </div>`
      )
      .join("");
  }

  renderTransfers();

  document.querySelectorAll("[data-setting]").forEach((el) => (el.checked = !!s.settings[el.dataset.setting]));
  document.querySelectorAll(".notif-sub").forEach((el) => (el.hidden = !s.settings.phone_notifications));
  $("autostart").checked = s.autostart;
  $("sendto").checked = s.sendto;
  $("downloadDir").textContent = s.downloadDir;
  if (!$("updateBadge").disabled) {
    $("updateBadge").hidden = !available;
    $("updateBadge").textContent = available ? `有新版本 v${available}` : "";
  }
  $("versionInfo").textContent = available ? `v${s.version} · 有新版本 v${available}` : `v${s.version}`;
  $("adbPath").textContent = s.adb ? `adb：${s.adb}` : "未找到 adb";
  $("scrcpyPath").textContent = s.scrcpy ? `scrcpy：${s.scrcpy}` : "未找到 scrcpy";
  $("hotkeyHint").textContent = s.settings.hotkey
    ? `当前 ${s.settings.hotkey} · 按一次显示，再按一次收进托盘`
    : "未设置 · 按一次显示，再按一次收进托盘";
  $("quickHotkeyHint").textContent = s.settings.quick_hotkey
    ? `当前 ${s.settings.quick_hotkey} · 搜索、复制并粘贴最近记录`
    : "未设置 · 无法从其他应用快速呼出";
  document.querySelectorAll("[data-mirror-opt]").forEach((el) => el.classList.toggle("on", (s.settings.mirror_quality || "smooth") === el.dataset.mirrorOpt));
  $("ips").textContent = s.ips.join(" 或 ") || "（未检测到局域网地址）";

  if (s.pairRequests.length && !currentReq) showPairRequest(s.pairRequests[0]);
}

function renderTransfers() {
  const list = state.transfers;
  $("transfersSection").hidden = list.length === 0;
  $("transfers").innerHTML = list
    .map((t) => {
      const dir = t.incoming ? "收到" : "发送";
      let sub, bar = "";
      if (t.type === "fileProgress") {
        const pct = t.total ? Math.floor((t.done / t.total) * 100) : 0;
        sub = `${dir}中 · ${fmtSize(t.done)} / ${fmtSize(t.total)}`;
        bar = `<div class="bar"><i style="width:${pct}%"></i></div>`;
      } else if (t.type === "fileDone") {
        sub = t.incoming ? "已收到 · 点击打开文件夹" : "已发送";
      } else {
        sub = `${dir}失败 · ${esc(t.reason)}`;
      }
      return `<div class="item" ${t.type === "fileDone" && t.incoming ? 'data-open="1" style="cursor:pointer"' : ""}>
        <div class="meta"><div class="name">${esc(t.name)}</div><div class="sub">${sub}</div>${bar}</div>
      </div>`;
    })
    .join("");
}

async function refresh() {
  state = await invoke("get_state");
  render();
}

// ---------- LAN devices (P4) ----------

function lanRow(d) {
  const li = document.createElement("li");
  const who = document.createElement("span");
  who.className = "who";
  const label = d.name || d.id;
  const platform = d.platform === "windows" ? "电脑" : d.platform === "android" ? "手机" : d.platform || "设备";
  const endpoint = d.addr ? `${d.addr}${d.port ? `:${d.port}` : ""}` : "";
  who.innerHTML = `${esc(label)} <span class="sub">${esc(platform)}${endpoint ? " · " + esc(endpoint) : ""}</span>`;
  const btn = document.createElement("button");
  btn.className = "btn small";
  btn.textContent = "配对";
  btn.onclick = async () => {
    if (!d.addr) {
      toast("这个设备没有可用地址，请手动扫描一次");
      return;
    }
    const endpoint = d.addr.includes(":") ? d.addr : `${d.addr}:${d.port || 53317}`;
    btn.disabled = true;
    btn.textContent = "配对中…";
    try {
      const r = await invoke("lan_pair", { addr: endpoint });
      toast(`已与 ${r.name} 配对，正在建立连接`);
      refresh();
    } catch (e) {
      toast(String(e));
    } finally {
      btn.disabled = false;
      btn.textContent = "配对";
    }
  };
  li.append(who, btn);
  return li;
}

function renderLan(list) {
  const box = $("lanList");
  if (!box) return;
  box.innerHTML = "";
  if (!list || !list.length) {
    const li = document.createElement("li");
    li.className = "fine";
    li.textContent = DISCOVERING_TEXT;
    box.append(li);
    return;
  }
  list.forEach((d) => box.append(lanRow(d)));
}

const DISCOVERING_TEXT = "正在搜索局域网设备…";

function renderLanDiagnostics(d) {
  const box = $("lanDiagResult");
  const interfaces = (d.interfaces || [])
    .map((n) => `<li><b>${esc(n.name)}</b> · ${esc(n.ip)}/${esc(n.prefix)} · 广播 ${esc(n.broadcast)}</li>`)
    .join("");
  const online = (d.peers || [])
    .filter((p) => p.connected)
    .map((p) => p.name)
    .filter(Boolean);
  const hints = (d.hints || []).map((h) => `<li>${esc(h)}</li>`).join("");
  box.innerHTML = `
    <div class="lan-diag-row"><span>本机引擎探测</span><span class="${d.selfProbe ? "good" : "bad"}">${d.selfProbe ? "正常" : "失败"}</span></div>
    <div class="lan-diag-row"><span>监听端口</span><span>TCP ${esc(d.listeningPort)} · 发现 UDP ${esc(d.discoveryPort)}</span></div>
    <div class="lan-diag-row"><span>在线设备</span><span>${online.length ? esc(online.join("、")) : "无"}</span></div>
    <div class="lan-diag-row"><span>当前网卡</span><span>${(d.interfaces || []).length} 个</span></div>
    ${interfaces ? `<ul>${interfaces}</ul>` : ""}
    ${hints ? `<ul>${hints}</ul>` : ""}`;
  box.hidden = false;
}

async function runLanDiagnostics() {
  const btn = $("lanDiag");
  boxHide();
  btn.disabled = true;
  const label = btn.textContent;
  btn.textContent = "检查中…";
  try {
    renderLanDiagnostics(await call("lan_diagnostics"));
  } finally {
    btn.disabled = false;
    btn.textContent = label;
  }
}

function boxHide() {
  const box = $("lanDiagResult");
  if (box) box.hidden = true;
}

window.addEventListener("DOMContentLoaded", () => {
  listen("lan", (e) => tab === "lan" && renderLan(e.payload.devices)).catch(() => {});
  listen("lanScan", (e) => {
    const items = (e.payload.hosts || []).map((h) => ({ addr: h, name: "未知设备", platform: "windows" }));
    renderLan(items);
    if (!items.length) toast("本网段没有发现设备");
  }).catch(() => {});
  listen("lanCode", (e) => toast(`配对码 ${e.payload.code} · 请在对方电脑上确认`)).catch(() => {});
  const scan = $("lanScan");
  if (scan) scan.onclick = () => { toast("正在扫描本网段…"); invoke("lan_scan").catch((e) => toast(String(e))); };
  const diag = $("lanDiag");
  if (diag) diag.onclick = () => runLanDiagnostics().catch(() => {});
});

// ---------- adding a phone ----------

let tab = "install";

function setStatus(stage, text) {
  const el = $("setupStatus");
  el.hidden = !text;
  el.className = `setup-status ${stage || ""}`;
  $("setupText").textContent = text || "";
}

async function showTab(name) {
  tab = name;
  // On-demand LAN discovery: only the add-device panel searches for devices.
  invoke("lan_discover", { enable: name === "lan" }).catch(() => {});
  if (name !== "lan") $("lanList") && ($("lanList").innerHTML = "");
  const step = name === "install" ? "2" : name === "lan" ? "3" : "1";
  document.querySelectorAll(".stepper li").forEach((li) => li.classList.toggle("on", li.dataset.step === step));
  document.querySelectorAll("[data-pane]").forEach((p) => (p.hidden = p.dataset.pane !== name));
  clearInterval(qrTimer);
  setStatus("", "");
  await invoke("setup_cancel");
  if (name === "wifi") {
    $("wifiQr").innerHTML = "";
    const load = async () => {
      const r = await call("setup_wifi");
      $("wifiQr").innerHTML = r.svg;
      setStatus("", "等待手机扫码…");
    };
    await load();
    // The QR's pairing token lasts 30 minutes; replacing it abandons a scan in progress.
    // Not while a phone is mid-pairing: a new QR restarts the flow.
    qrTimer = setInterval(() => tab === "wifi" && !$("setupStatus").classList.contains("progress") && load(), 25 * 60 * 1000);
  } else if (name === "app") {
    $("appQr").innerHTML = "";
    const r = await call("pairing_qr");
    $("appQr").innerHTML = r.svg;
    setStatus("", "等待手机 App 扫码…");
    qrTimer = setInterval(() => tab === "app" && load(), 10 * 60 * 1000);
    const load = async () => {
      const q = await call("pairing_qr");
      $("appQr").innerHTML = q.svg;
    };
  } else if (name === "usb") {
    await call("setup_usb");
  } else if (name === "install") {
    if (!$("apkQr").innerHTML) {
      const r = await call("apk_qr");
      $("apkQr").innerHTML = r.svg;
      $("apkName").textContent = $("apkName2").textContent = r.apk;
    }
  } else if (name === "hotspot") {
    $("hotspotQr").innerHTML = "";
    try {
      const h = await call("hotspot_start");
      $("hotspotQr").innerHTML = h.svg;
      $("hotspotName").textContent = h.ssid;
    } catch {
      showTab("wifi");
    }
  }
}

function openPair() {
  $("pairSheet").hidden = false;
  // v1 只支持 LSPosed：直接给 App 配对二维码，adb 无线调试那条路不再作为入口。
  showTab("app");
}

function closePair() {
  if ($("pairSheet").hidden) return;
  $("pairSheet").hidden = true;
  clearInterval(qrTimer);
  invoke("setup_cancel");
  invoke("hotspot_stop");
}

document.querySelectorAll("[data-go]").forEach((b) => (b.onclick = () => showTab(b.dataset.go)));
$("toConnect").onclick = () => showTab("app");

listen("setup", (e) => {
  const { stage, text } = e.payload;
  setStatus(stage, text);
  if (stage === "done") setTimeout(closePair, 1500);
});

function showPairRequest(r) {
  currentReq = r;
  $("codeTitle").textContent = `「${r.name}」请求配对`;
  $("codeDigits").textContent = r.code;
  $("codeSheet").hidden = false;
}

async function answer(accept) {
  if (!currentReq) return;
  const req = currentReq.req;
  currentReq = null;
  $("codeSheet").hidden = true;
  await call("answer_pair", { req, accept });
  refresh();
}

// ---------- events ----------

const win = window.__TAURI__.window.getCurrentWindow();
$("minBtn").onclick = () => win.minimize();
$("closeBtn").onclick = () => win.close();
$("addBtn").onclick = openPair;
$("githubBtn").onclick = $("releasesLink").onclick = () => call("open_releases");
document.querySelectorAll("[data-nav]").forEach((item) => (item.onclick = () => setPage(item.dataset.nav)));
$("closePair").onclick = closePair;
// Block bodies: an on* handler that returns false cancels the click (and form submits).
$("pairSheet").onclick = (e) => {
  if (e.target.id === "pairSheet") closePair();
};
$("acceptBtn").onclick = () => answer(true);
$("rejectBtn").onclick = () => answer(false);
$("sendBtn").onclick = () => call("pick_and_send", { peer: null });
$("folderBtn2").onclick = () => call("open_downloads");
$("downloadPick").onclick = () => call("pick_download_dir");
$("filesBtn").onclick = () => setPage("files");
$("openFilesAppBtn").onclick = () => call("open_files");
$("testNotify").onclick = () => call("test_notification").then(() => toast("已发送，右下角应该能看到")).catch(() => {});
$("syncToggle").onchange = (e) => call("set_paused", { paused: !e.target.checked, minutes: null });
$("autostart").onchange = (e) => call("set_autostart", { on: e.target.checked }).catch(refresh);
$("sendto").onchange = (e) =>
  call("set_sendto", { on: e.target.checked })
    .then(() => e.target.checked && toast("已添加：在文件上右键 → 发送到 → YSync 手机"))
    .catch(refresh);
$("updateBtn").onclick = async () => {
  const btn = $("updateBtn");
  btn.disabled = true;
  try {
    if (!available) {
      btn.textContent = "正在检查…";
      const r = await call("check_update");
      if (!r.newer) return toast(`已是最新版本（v${r.current}）`);
      available = r.latest;
      render();
      if (!confirm(`发现新版本 v${r.latest}（当前 v${r.current}）。现在下载并重启 YSync？`)) return;
    }
    btn.textContent = "正在下载…";
    $("updateBadge").disabled = true;
    $("updateBadge").textContent = "正在下载…";
    $("updateBar").firstElementChild.style.width = "0%";
    $("updateBar").hidden = false;
    await call("install_update", { version: available });
  } catch {
    // call() already showed the error
  } finally {
    $("updateBar").hidden = true;
    $("updateBadge").disabled = false;
    render();
    btn.disabled = false;
    btn.textContent = available ? `更新到 v${available}` : "检查更新";
    btn.classList.toggle("ink", !!available);
  }
};
// Shown when the startup check found a newer release: one click to update.
$("updateBadge").onclick = () => {
  if (!available || $("updateBtn").disabled) return;
  if (!confirm(`下载并安装 v${available}？完成后 YSync 会自动重启。`)) return;
  $("updateBtn").scrollIntoView({ behavior: "smooth", block: "center" });
  $("updateBtn").click();
};
$("adbBtn").onclick = async () => {
  $("adbBtn").disabled = true;
  try {
    toast(await call("adb_start"));
  } finally {
    $("adbBtn").disabled = false;
  }
};

document.querySelectorAll("[data-theme-opt]").forEach((b) => {
  b.onclick = () => {
    applyTheme(b.dataset.themeOpt);
    call("set_settings", { patch: { theme: b.dataset.themeOpt } });
  };
});

document.querySelectorAll("[data-setting]").forEach((el) => {
  el.onchange = () => call("set_settings", { patch: { [el.dataset.setting]: el.checked } });
});

document.querySelectorAll("[data-mirror-opt]").forEach((b) => {
  b.onclick = () => {
    document.querySelectorAll("[data-mirror-opt]").forEach((x) => x.classList.toggle("on", x === b));
    call("set_settings", { patch: { mirror_quality: b.dataset.mirrorOpt } });
  };
});

$("scrcpyPick").onclick = () => call("pick_scrcpy");

$("peers").onclick = async (e) => {
  const send = e.target.closest("[data-send]");
  if (send) return call("pick_and_send", { peer: send.dataset.send });
  const stop = e.target.closest("[data-stop]");
  if (stop && confirm(`停止「${stop.dataset.name}」上的 YSync 服务？之后需要在手机上或用数据线重新启动。`)) {
    return call("stop_phone_service", { id: stop.dataset.stop });
  }
  const al = e.target.closest("[data-alias]");
  if (al) return openAlias(state.peers.find((p) => p.id === al.dataset.alias));
  const un = e.target.closest("[data-unpair]");
  if (un && confirm(`取消与「${un.dataset.name}」的配对？之后需要重新扫码。`)) {
    await call("unpair", { id: un.dataset.unpair });
    refresh();
  }
};
$("transfers").onclick = (e) => {
  if (e.target.closest("[data-open]")) call("open_downloads");
};

listen("state", (e) => {
  state = e.payload;
  render();
});

listen("updateProgress", (e) => {
  const { done, total } = e.payload;
  const mb = (n) => (n / 1048576).toFixed(1);
  if (total > 0) {
    $("updateBar").firstElementChild.style.width = `${Math.min(100, (done * 100) / total)}%`;
    $("updateBtn").textContent = $("updateBadge").textContent = `正在下载 ${Math.floor((done * 100) / total)}%`;
  } else {
    $("updateBtn").textContent = $("updateBadge").textContent = `正在下载 ${mb(done)} MB`;
  }
});

listen("toast", (e) => toast(e.payload.text, e.payload.kind));

listen("engine", (e) => {
  const ev = e.payload;
  switch (ev.type) {
    case "paired":
      setStatus("done", `已与「${ev.name}」配对`);
      setTimeout(closePair, 1500);
      refresh();
      break;
    case "pairFailed":
      toast(ev.reason, "error");
      break;
    case "pairRequest":
      refresh();
      break;
    case "keyMismatch":
      toast(`「${ev.name}」的配对信息不一致，请重新配对`, "error");
      refresh();
      break;
    case "peerConnected":
    case "peerDisconnected":
      refresh();
      break;
    case "fileProgress":
    case "fileDone":
    case "fileFailed": {
      state.transfers = [ev, ...state.transfers.filter((t) => t.id !== ev.id)].slice(0, 20);
      renderTransfers();
      if (ev.type === "fileDone" && ev.incoming) toast(`收到文件：${ev.name}`);
      if (ev.type === "fileFailed") toast(`${ev.name}：${ev.reason}`, "error");
      break;
    }
  }
});

// Drag & drop files onto the window to send them.
listen("tauri://drag-enter", () => state?.peers.some((p) => p.connected) && ($("drop").hidden = false));
listen("tauri://drag-leave", () => ($("drop").hidden = true));
listen("tauri://drag-drop", (e) => {
  $("drop").hidden = true;
  const paths = e.payload.paths || [];
  if (paths.length) call("send_paths", { peer: null, paths }).then(() => toast(`正在发送 ${paths.length} 个文件`));
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    closePair();
  }
});
document.addEventListener("contextmenu", (e) => e.preventDefault());

setPage(currentPage, false);
refresh();

// Look for a newer release quietly at startup; errors (offline) are ignored.
setTimeout(() => {
  invoke("check_update").then((r) => {
    if (r.newer) {
      available = r.latest;
      if (state) render();
    }
  }).catch(() => {});
}, 3000);

// ---------- phone panel (status and controls) ----------

let phoneStatus = null; // { id, ... } of the phone the panel shows
let panelPeer = null;
function panelTarget() {
  // Phone controls only apply to Android clients, never a paired computer or TwinFile.
  const online = (state?.peers || []).filter((p) => p.connected && !p.app && p.platform !== "windows");
  return online.find((p) => p.id === panelPeer) || online[0];
}
$("peers").addEventListener("click", (e) => {
  const it = e.target.closest("[data-pick]");
  if (!it || e.target.closest("button") || !it.classList.contains("pickable")) return;
  panelPeer = it.dataset.pick;
  render();
});
let statusTimer = null;
let ringing = false;

function renderPhone(p, appOnly = false) {
  $("phonePanel").hidden = !p && !appOnly;
  if (!p) {
    phoneStatus = null;
    if (appOnly) {
      // Show what a YSync phone would offer, greyed out.
      $("phoneStats").innerHTML = `<span>手机上安装并启动 YSync App 后，可以在这里查看电量、找手机、控制播放和锁屏</span>`;
      $("phonePanel").querySelectorAll(".ctl").forEach((b) => (b.disabled = true));
    }
    return;
  }
  if (phoneStatus?.id !== p.id) {
    phoneStatus = { id: p.id };
    refreshPhoneStatus();
  }
  const st = phoneStatus;
  const parts = [];
  if (st.battery != null) {
    const cls = st.charging || st.full ? "charging" : st.battery <= 15 ? "low" : "";
    parts.push(`<span><span class="battery ${cls}"><i style="width:${st.battery}%"></i></span>${st.battery}%${st.full ? " · 已充满" : st.charging ? " · 充电中" : ""}</span>`);
  }
  if (st.storageTotal) parts.push(`<span>存储可用 ${fmtSize(st.storageFree)} / ${fmtSize(st.storageTotal)}</span>`);
  if (st.model) parts.push(`<span>${esc(st.model)} · Android ${esc(st.android)}</span>`);
  if (st.unsupported) parts.push(`<span>更新手机 App 后可在这里查看电量、控制手机</span>`);
  $("phoneStats").innerHTML = parts.join("");
  $("phonePanel").querySelectorAll(".ctl").forEach((b) => (b.disabled = !!st.unsupported));
  $("ringBtn").classList.toggle("on", ringing);
  $("ringBtn").querySelector("span").textContent = ringing ? "停止响铃" : "找手机";
}

async function refreshPhoneStatus() {
  const id = phoneStatus?.id;
  if (!id) return;
  try {
    const r = await invoke("phone_fs", { peer: id, op: "status", args: {} });
    if (phoneStatus?.id === id) phoneStatus = { id, ...r };
  } catch (e) {
    // An older phone app doesn't answer.
    if (phoneStatus?.id === id) phoneStatus = { id, unsupported: /更新/.test(String(e)) };
  }
  if (state) renderPhone(panelTarget());
}

function phoneCmd(op, args) {
  if (!phoneStatus?.id) return Promise.reject();
  return call("phone_fs", { peer: phoneStatus.id, op, args }).catch((e) => {
    toast(String(e), "error");
    throw e;
  });
}

$("phonePanel").addEventListener("click", async (e) => {
  const b = e.target.closest("[data-ctl]");
  if (!b) return;
  const a = b.dataset.ctl;
  if (a === "ring") {
    const stop = ringing;
    ringing = !ringing;
    renderPhone(panelTarget());
    await phoneCmd("ring", { stop }).catch(() => (ringing = false));
    if (ringing) {
      toast("手机正在响铃，找到后可在手机上按音量键或在这里停止");
      clearTimeout(b._t);
      b._t = setTimeout(() => {
        ringing = false;
        renderPhone(panelTarget());
      }, 60000);
    }
    return;
  }
  if (a === "link") {
    const last = (await invoke("clip_history").catch(() => [])).find((h) => /^https?:\/\//.test(h.text.trim()));
    $("linkInput").value = last ? last.text.trim() : "";
    $("linkSheet").hidden = false;
    setTimeout(() => $("linkInput").select());
    return;
  }
  if (a === "mirror") {
    call("mirror", { peer: phoneStatus.id })
      .then((ip) => toast(`已在电脑上打开投屏（${ip}）`))
      .catch((e) => toast(String(e)));
    return;
  }
  b.disabled = true;
  phoneCmd("media", { action: a })
    .then((r) => {
      if (r && r.volume != null) toast(`手机媒体音量 ${r.volume}/${r.max}`);
      else if (a === "lock") toast("已锁定手机");
    })
    .catch(() => {})
    .finally(() => (b.disabled = false));
});

$("linkForm").onsubmit = async (e) => {
  e.preventDefault();
  let url = $("linkInput").value.trim();
  if (!url) return;
  if (!/^https?:\/\//.test(url)) url = "https://" + url;
  $("linkSheet").hidden = true;
  await phoneCmd("open", { url }).then(() => toast("已在手机上打开")).catch(() => {});
};
$("linkCancel").onclick = () => ($("linkSheet").hidden = true);
$("linkSheet").onclick = (e) => {
  if (e.target.id === "linkSheet") $("linkSheet").hidden = true;
};

// ---------- clipboard history ----------

let historyAll = false;
function fmtAgo(ms) {
  const s = Math.max(0, (Date.now() - ms) / 1000);
  if (s < 60) return "刚刚";
  if (s < 3600) return `${Math.floor(s / 60)} 分钟前`;
  if (s < 86400) return `${Math.floor(s / 3600)} 小时前`;
  return new Date(ms).toLocaleDateString();
}
async function refreshHistory() {
  const items = await invoke("clip_history").catch(() => []);
  const fingerprint = `${historyAll ? "all" : "short"}\u001f${items.map((h) => `${h.id}\u001f${h.kind}\u001f${h.text}\u001f${h.thumb?.length || 0}\u001f${h.from}\u001f${h.at}`).join("\u001e")}`;
  if (fingerprint === historyFingerprint) return;
  historyFingerprint = fingerprint;
  $("historySection").hidden = !items.length;
  $("navClipBadge").hidden = items.length === 0;
  $("navClipBadge").textContent = String(items.length);
  const shown = historyAll ? items : items.slice(0, 5);
  $("history").innerHTML =
    shown.map((h, i) => `<div class="h-item" data-i="${i}" title="点击复制">${h.kind === "image" ? `<img class="h-thumb" src="${h.thumb || ""}" alt="">` : ""}<div class="h-text">${esc(h.kind === "image" ? "图片" : h.text)}</div><div class="h-meta">${h.from === "phone" ? "手机" : "电脑"}<br>${fmtAgo(h.at)}</div></div>`).join("") +
    (items.length > 5 ? `<button class="h-more" id="historyMore">${historyAll ? "收起" : `显示全部 ${items.length} 条`}</button>` : "");
  $("history").querySelectorAll(".h-item").forEach((el) => {
    el.onclick = async () => {
      await call("clip_recopy_id", { id: shown[+el.dataset.i].id });
      toast("已复制到电脑和手机");
      refreshHistory();
    };
  });
  const more = $("historyMore");
  if (more) more.onclick = () => ((historyAll = !historyAll), refreshHistory());
}

function renderSnippets() {
  const box = $("snippets");
  if (!snippetItems.length) {
    box.innerHTML = `<div class="empty">还没有常用片段。把账号、手机号或固定回复保存到这里，快捷面板会置顶显示。</div>`;
    return;
  }
  box.innerHTML = snippetItems
    .map(
      (item, index) => `<article class="snippet-card${item.pinned ? " pinned" : ""}" data-i="${index}" title="点击复制">
        <div class="snippet-card-head"><b>${esc(item.title)}</b>${item.pinned ? `<span class="snippet-pin">置顶</span>` : ""}</div>
        <div class="snippet-preview">${esc(item.text.replace(/\s+/g, " ").slice(0, 220))}</div>
        <div class="snippet-card-foot"><span>${fmtAgo(item.updated_at)}</span><span class="row-btns"><button class="link" data-snippet-action="edit">编辑</button></span></div>
      </article>`
    )
    .join("");
}

async function refreshSnippets() {
  const items = await invoke("snippet_list").catch(() => []);
  const fingerprint = items.map((item) => `${item.id}\u001f${item.version}\u001f${item.pinned}\u001f${item.updated_at}`).join("\u001e");
  if (fingerprint === snippetFingerprint) return;
  snippetFingerprint = fingerprint;
  snippetItems = items;
  renderSnippets();
}

function openSnippetEditor(item = null) {
  snippetEditing = item;
  $("snippetSheetTitle").textContent = item ? "编辑常用片段" : "新建常用片段";
  $("snippetTitle").value = item?.title || "";
  $("snippetText").value = item?.text || "";
  $("snippetPinned").checked = !!item?.pinned;
  $("snippetDelete").hidden = !item;
  $("snippetSheet").hidden = false;
  setTimeout(() => (item ? $("snippetText") : $("snippetTitle")).focus(), 30);
}

function closeSnippetEditor() {
  $("snippetSheet").hidden = true;
  snippetEditing = null;
}

$("snippetAdd").onclick = () => openSnippetEditor();
$("snippets").onclick = async (event) => {
  const card = event.target.closest(".snippet-card");
  if (!card) return;
  const item = snippetItems[Number(card.dataset.i)];
  if (!item) return;
  if (event.target.closest('[data-snippet-action="edit"]')) {
    openSnippetEditor(item);
    return;
  }
  await call("snippet_activate", { id: item.id, text: window.YSyncSnippets.render(item.text) });
  toast("已复制到电脑和手机");
  refreshHistory();
};
$("snippetForm").onsubmit = async (event) => {
  event.preventDefault();
  try {
    await call("snippet_save", {
      id: snippetEditing?.id || null,
      title: $("snippetTitle").value,
      text: $("snippetText").value,
      pinned: $("snippetPinned").checked,
    });
    closeSnippetEditor();
    await refreshSnippets();
    toast("常用片段已保存");
  } catch (error) {
    $("snippetHint").textContent = String(error);
  }
};
$("snippetDelete").onclick = async () => {
  if (!snippetEditing || !confirm(`删除「${snippetEditing.title}」？`)) return;
  try {
    await call("snippet_delete", { id: snippetEditing.id });
    closeSnippetEditor();
    await refreshSnippets();
    toast("已删除常用片段");
  } catch (error) {
    $("snippetHint").textContent = String(error);
  }
};
$("snippetCancel").onclick = closeSnippetEditor;
$("snippetSheet").onclick = (event) => {
  if (event.target.id === "snippetSheet") closeSnippetEditor();
};

const AI_DEFAULTS = {
  deepseek: { base: "", model: "deepseek-chat", baseHint: "留空使用 https://api.deepseek.com/v1" },
  openai: { base: "", model: "", baseHint: "填写兼容服务的 Base URL，例如 https://…/v1" },
  ollama: { base: "http://127.0.0.1:11434/v1", model: "qwen2.5:7b", baseHint: "本机 Ollama 默认使用 127.0.0.1:11434" },
};

function applyAiProviderDefaults(force = false) {
  const defaults = AI_DEFAULTS[$("aiProvider").value] || AI_DEFAULTS.deepseek;
  $("aiBaseHint").textContent = defaults.baseHint;
  $("aiModelHint").textContent = defaults.model ? `默认 ${defaults.model}` : "必填";
  if (force || !$("aiBaseUrl").value) $("aiBaseUrl").placeholder = defaults.base || "https://…/v1";
  if (force || !$("aiModel").value) $("aiModel").placeholder = defaults.model || "模型名";
}

function renderAi() {
  if (!aiState) {
    $("aiConfigStatus").textContent = "读取配置中…";
    $("aiReadyPill").hidden = true;
    return;
  }
  $("aiProvider").value = aiState.provider || "deepseek";
  $("aiBaseUrl").value = aiState.baseUrl || "";
  $("aiModel").value = aiState.model || "";
  $("aiKeyHint").textContent = aiState.keySet
    ? "Key 已加密保存；留空不会修改"
    : $("aiProvider").value === "ollama"
      ? "Ollama 可以留空"
      : "使用 Windows DPAPI 加密保存在本机";
  $("aiConfigStatus").textContent = aiState.configured
    ? `${aiState.provider === "ollama" ? "Ollama" : aiState.provider === "openai" ? "OpenAI 兼容" : "DeepSeek"} 已就绪`
    : "尚未配置";
  $("aiReadyPill").hidden = !aiState.configured;
  document.querySelectorAll("[data-ai-action]").forEach((button) => (button.disabled = !aiState.configured || aiBusy));
  applyAiProviderDefaults();
}

async function loadAi() {
  try {
    aiState = await invoke("ai_status");
  } catch (error) {
    aiState = null;
    $("aiConfigStatus").textContent = String(error);
  }
  renderAi();
}

async function saveAi(apiKey = null) {
  try {
    aiState = await call("ai_save", {
      provider: $("aiProvider").value,
      baseUrl: $("aiBaseUrl").value,
      model: $("aiModel").value,
      apiKey,
    });
    $("aiKey").value = "";
    renderAi();
    toast("AI 配置已保存");
  } catch (error) {
    $("aiConfigStatus").textContent = String(error);
  }
}

async function runAi(action) {
  const input = $("aiInput").value.trim();
  if (!input) {
    toast("请先输入或粘贴文本", "error");
    $("aiInput").focus();
    return;
  }
  if (!aiState?.configured) {
    toast("请先保存 AI 配置", "error");
    return;
  }
  aiBusy = true;
  renderAi();
  $("aiResult").hidden = false;
  $("aiResultMeta").textContent = "正在请求 AI…";
  $("aiResultText").textContent = "";
  try {
    const result = await invoke("ai_run", {
      action,
      input,
      instruction: $("aiInstruction").value.trim() || null,
      language: action === "translate" ? $("aiLanguage").value : null,
    });
    $("aiResultText").textContent = result.text;
    $("aiResultMeta").textContent = `${result.provider === "ollama" ? "Ollama" : result.provider} · ${result.model} · 已复制到剪贴板`;
    toast("AI 结果已复制");
  } catch (error) {
    $("aiResultText").textContent = String(error);
    $("aiResultMeta").textContent = "请求失败";
  } finally {
    aiBusy = false;
    renderAi();
  }
}

$("aiProvider").onchange = () => {
  $("aiBaseUrl").value = "";
  $("aiModel").value = "";
  applyAiProviderDefaults(true);
};
$("aiSave").onclick = () => {
  const key = $("aiKey").value.trim();
  saveAi(key ? key : null);
};
$("aiClearKey").onclick = () => saveAi("");
$("aiResultClose").onclick = () => ($("aiResult").hidden = true);
document.querySelectorAll("[data-ai-action]").forEach((button) => {
  button.onclick = () => runAi(button.dataset.aiAction);
});

// Keeps transfers still running.
$("transfersClear").onclick = async () => {
  await call("transfers_clear");
  state.transfers = state.transfers.filter((t) => t.type === "fileProgress");
  renderTransfers();
};
async function openApps() {
  const apps = await call("notif_apps");
  $("appsList").innerHTML = apps.length
    ? apps
        .map(
          (a) => `<label class="row"><span>${esc(a.name)}<small>${esc(a.pkg)}</small></span><span class="switch"><input type="checkbox" data-pkg="${esc(a.pkg)}" ${a.muted ? "" : "checked"} /><i></i></span></label>`
        )
        .join("")
    : `<p class="fine">还没有收到过手机通知。手机上开启「手机通知同步」后，发来通知的 App 会出现在这里。</p>`;
  $("appsSheet").hidden = false;
}
$("appsBtn").onclick = () => {
  openApps();
};$("appsList").onchange = (e) => {
  const pkg = e.target.dataset.pkg;
  if (pkg) call("set_app_muted", { pkg, muted: !e.target.checked });
};
$("appsDone").onclick = () => {
  $("appsSheet").hidden = true;
};
$("appsSheet").onclick = (e) => {
  if (e.target.id === "appsSheet") $("appsSheet").hidden = true;
};

let aliasPeer = null;
function openAlias(p) {
  if (!p) return;
  aliasPeer = p;
  $("aliasInput").value = p.alias || "";
  $("aliasInput").placeholder = p.model;
  $("aliasHint").textContent = `型号：${p.model}。留空则显示型号。`;
  $("aliasSheet").hidden = false;
  setTimeout(() => $("aliasInput").select());
}
$("aliasForm").onsubmit = async (e) => {
  e.preventDefault();
  $("aliasSheet").hidden = true;
  if (aliasPeer) await call("set_alias", { id: aliasPeer.id, alias: $("aliasInput").value });
};
$("aliasCancel").onclick = () => {
  $("aliasSheet").hidden = true;
};
$("aliasSheet").onclick = (e) => {
  if (e.target.id === "aliasSheet") $("aliasSheet").hidden = true;
};
$("historyClear").onclick = async () => {
  await call("clip_history_clear");
  refreshHistory();
};

// Global shortcut: recapture when the dialog is open, save through set_hotkey.
function comboFromEvent(e) {
  const mods = [];
  if (e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  if (e.metaKey) mods.push("Win");
  const c = e.code || "";
  let key = "";
  if (/^Key[A-Z]$/.test(c)) key = c.slice(3);
  else if (/^Digit\d$/.test(c)) key = c.slice(5);
  else if (/^F\d{1,2}$/.test(c)) key = c;
  else if (c === "Space") key = "Space";
  if (!key || !mods.length) return "";
  return mods.concat(key).join("+");
}
let hotkeyTarget = "main";
function openHotkeyEditor(target) {
  hotkeyTarget = target;
  $("hotkeyTitle").textContent = target === "quick" ? "呼出快捷面板的快捷键" : "呼出完整窗口的快捷键";
  $("hotkeyInput").value = (state && state.settings[target === "quick" ? "quick_hotkey" : "hotkey"]) || "";
  $("hotkeySheet").hidden = false;
}
$("hotkeyBtn").onclick = () => openHotkeyEditor("main");
$("quickHotkeyBtn").onclick = () => openHotkeyEditor("quick");
window.addEventListener(
  "keydown",
  (e) => {
    if ($("hotkeySheet").hidden) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") {
      $("hotkeySheet").hidden = true;
      return;
    }
    if (e.key === "Backspace" || e.key === "Delete") {
      $("hotkeyInput").value = "";
      return;
    }
    e.stopImmediatePropagation();
    const combo = comboFromEvent(e);
    if (combo) $("hotkeyInput").value = combo;
  },
  true
);
$("hotkeyForm").onsubmit = async (e) => {
  e.preventDefault();
  const v = $("hotkeyInput").value.trim();
  try {
    await call(hotkeyTarget === "quick" ? "set_quick_hotkey" : "set_hotkey", { hotkey: v });
    $("hotkeySheet").hidden = true;
    toast(v ? `快捷键已改为 ${v}` : "已关闭快捷键");
  } catch (err) {
    toast(String(err));
  }
};
$("hotkeyCancel").onclick = () => {
  $("hotkeySheet").hidden = true;
};
$("hotkeySheet").onclick = (e) => {
  if (e.target.id === "hotkeySheet") $("hotkeySheet").hidden = true;
};

// ---------- cloud relay ----------
let cloud = null;
let cloudAi = null;

function refreshCloud(includeServer = false) {
  if (cloudRefreshPromise) {
    cloudRefreshQueued = true;
    return cloudRefreshPromise;
  }
  cloudRefreshPromise = (async () => {
    do {
      cloudRefreshQueued = false;
      try {
        cloud = await invoke("cloud_status");
        const serverDue = includeServer || !cloudAi || Date.now() - cloudServerRefreshAt > 5 * 60 * 1000;
        if (cloud?.bound && serverDue) {
          cloudAi = await invoke("cloud_server_settings");
          cloudServerRefreshAt = Date.now();
        }
      } catch (e) {
        cloud = null;
        cloudAi = null;
      }
      renderCloud();
    } while (cloudRefreshQueued);
  })().finally(() => {
    cloudRefreshPromise = null;
  });
  return cloudRefreshPromise;
}

function fmtTime(ms) {
  if (!ms) return "";
  const d = new Date(ms);
  return `${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")} ${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

function renderCloud() {
  if (!cloud) return;
  $("cloudEnabled").checked = !!cloud.enabled;
  $("cloudPill").hidden = !cloud.connected;
  $("cloudNotif").checked = !!cloud.notifications;
  $("cloudMail").checked = !!cloud.mail;
  $("cloudAiHint").textContent = cloudAi
    ? (cloudAi.ai_key_set ? "Key 已配置，当前使用 AI 摘要" : "未配置 Key，当前使用规则摘要")
    : "绑定并连接服务器后可配置";
  $("cloudBindBtn").textContent = cloud.bound ? "重新绑定" : "绑定";
  $("cloudDeviceHint").textContent = cloud.bound
    ? `已绑定 ${cloud.device}${cloud.connected ? " · 云端在线" : cloud.lastError ? ` · ${cloud.lastError}` : " · 离线"}`
    : "尚未绑定 · 在 status.df-yugan.online 查看 6 位绑定码";
  $("cloudLastSync").textContent = cloud.lastSync
    ? `${fmtTime(cloud.lastSync)} · ${cloud.channel === "cloud" ? "云端" : "未知通道"}`
    : "尚未收到云端消息";
  document.querySelectorAll("#cloudRetention button").forEach((b) => b.classList.toggle("on", Number(b.dataset.days) === Number(cloud.retention)));
}

async function loadCloudHistory() {
  const box = $("cloudHistoryGroup");
  if (!box.hidden) {
    box.hidden = true;
    $("cloudHistoryClear").hidden = true;
    return;
  }
  try {
    const data = await invoke("cloud_history", { before: null, limit: 40 });
    const items = data.items || [];
    $("cloudServerInfo").textContent = `服务器保留 ${data.retention_days === 0 ? "永久" : data.retention_days + " 天"} · ${data.total} 条`;
    box.innerHTML = items.length
      ? items.map((n) => `<div class="item"><div class="meta"><div class="name">${esc(n.app || n.package || "邮件")}${n.code ? `<span class="model">验证码 ${esc(n.code)}</span>` : ""}</div><div class="sub">${esc(n.summary || "")} · ${esc(n.kind === "mail" ? "邮件" : n.category)} · ${esc(fmtTime(n.ts))}</div></div></div>`).join("")
      : '<div class="empty">没有记录</div>';
    box.hidden = false;
    $("cloudHistoryClear").hidden = items.length === 0;
  } catch (e) {
    toast(String(e), "error");
  }
}

$("cloudEnabled").onchange = async (e) => {
  try {
    cloud = await invoke("cloud_set_enabled", { enabled: e.target.checked });
    renderCloud();
    toast(e.target.checked ? "云端中继已开启" : "云端中继已关闭");
  } catch (err) {
    toast(String(err), "error");
  }
};
$("cloudBindBtn").onclick = () => {
  const row = $("cloudCodeRow");
  row.hidden = !row.hidden;
  if (!row.hidden) $("cloudCode").focus();
};
$("cloudCodeOk").onclick = async () => {
  const code = $("cloudCode").value.trim();
  if (!/^\d{6}$/.test(code)) return toast("请输入 6 位数字", "error");
  try {
    const r = await invoke("cloud_enroll", { code, name: null });
    $("cloudCode").value = "";
    $("cloudCodeRow").hidden = true;
    toast(`绑定成功：${r.device}`);
    refreshCloud();
  } catch (e) {
    toast(String(e), "error");
  }
};
$("cloudNotif").onchange = async (e) => {
  cloud = await invoke("cloud_update_prefs", { notifications: e.target.checked, retention: null, mail: null, deepseekKey: null });
  renderCloud();
};
$("cloudMail").onchange = async (e) => {
  try {
    cloud = await invoke("cloud_update_prefs", { notifications: null, retention: null, mail: e.target.checked, deepseekKey: null });
    renderCloud();
  } catch (err) {
    toast(String(err), "error");
    refreshCloud();
  }
};
$("diagBtn").onclick = async () => {
  try {
    const text = await invoke("diagnostics_text");
    try {
      await navigator.clipboard.writeText(text);
      toast("诊断日志已复制");
    } catch (_) {
      prompt("复制下面的诊断日志：", text);
    }
  } catch (e) {
    toast(String(e), "error");
  }
};
$("cloudAiBtn").onclick = () => {
  const row = $("cloudAiRow");
  row.hidden = !row.hidden;
  if (!row.hidden) $("cloudAiKey").focus();
};
$("cloudAiSave").onclick = async () => {
  try {
    await invoke("cloud_update_prefs", { notifications: null, retention: null, mail: null, deepseekKey: $("cloudAiKey").value.trim() });
    $("cloudAiKey").value = "";
    $("cloudAiRow").hidden = true;
    await refreshCloud(true);
    toast("AI Key 已更新");
  } catch (e) {
    toast(String(e), "error");
  }
};
$("cloudRetention").onclick = async (e) => {
  const b = e.target.closest("button[data-days]");
  if (!b) return;
  cloud = await invoke("cloud_update_prefs", { notifications: null, retention: Number(b.dataset.days), mail: null, deepseekKey: null });
  renderCloud();
};
$("cloudHistoryBtn").onclick = loadCloudHistory;
$("cloudHistoryClear").onclick = async () => {
  if (!confirm("清空服务器上的通知历史？")) return;
  await invoke("cloud_history_clear");
  toast("已清空");
  loadCloudHistory();
  loadCloudHistory();
};
$("mailTestBtn").onclick = async () => {
  const user = $("mailUser").value.trim();
  const pass = $("mailPass").value.trim();
  if (!user || !pass) return toast("请输入邮箱和授权码", "error");
  $("mailTestResult").textContent = "连接中…";
  try {
    await invoke("cloud_mail_test", { user, pass });
    $("mailTestResult").textContent = "已保存，IMAP 连接正常";
    $("mailPass").value = "";
    toast("邮箱已保存");
  } catch (e) {
    $("mailTestResult").textContent = String(e);
  }
};

// ---------- Windows audio devices ----------

function audioRevision(value) {
  const revision = Number(value?.revision);
  return Number.isFinite(revision) ? revision : -1;
}

function audioErrorText(value) {
  const text = String(value || "");
  if (text.includes("AUDIO_UNSUPPORTED_PLATFORM")) return "当前系统不支持音频设备控制";
  if (text.includes("AUDIO_DEVICE_NOT_FOUND")) return "音频设备不存在或已经被移除";
  if (text.includes("AUDIO_DEVICE_INACTIVE")) return "音频设备当前不可用";
  if (text.includes("AUDIO_INVALID_VALUE")) return "音频设置值无效";
  if (text.includes("AUDIO_SET_DEFAULT_FAILED")) return "切换默认音频设备失败";
  if (text.includes("AUDIO_SET_VOLUME_FAILED")) return "调整音量失败";
  if (text.includes("AUDIO_SET_MUTE_FAILED")) return "切换静音失败";
  if (text.includes("AUDIO_WASAPI_ERROR")) return "Windows 音频服务读取失败";
  return text || "音频设备操作失败";
}

function audioControlKey(element) {
  if (!element) return "";
  if (element.id === "audioDefaultOutput" || element.id === "audioDefaultInput") return element.id;
  return element.dataset?.audioVolume ? `volume:${element.dataset.audioVolume}` : "";
}

function addAudioControlLock(element, source) {
  const key = audioControlKey(element);
  if (!key) return null;
  const lock = { key, token: Symbol(source) };
  const locks = audioControlLocks.get(key) || new Set();
  locks.add(lock.token);
  audioControlLocks.set(key, locks);
  return lock;
}

function releaseAudioControlLock(lock) {
  if (!lock) return;
  const locks = audioControlLocks.get(lock.key);
  if (!locks) return;
  locks.delete(lock.token);
  if (!locks.size) audioControlLocks.delete(lock.key);
  if (!audioControlLocks.size) renderAudio();
}

function acquireInteractionLock(registry, element, source) {
  const key = audioControlKey(element);
  if (!key || registry.has(key)) return;
  const lock = addAudioControlLock(element, source);
  if (lock) registry.set(key, lock);
}

function releaseInteractionLock(registry, key) {
  const lock = registry.get(key);
  if (!lock) return;
  registry.delete(key);
  releaseAudioControlLock(lock);
}

function releaseAllInteractionLocks(registry) {
  for (const key of [...registry.keys()]) releaseInteractionLock(registry, key);
}

function acceptAudioSnapshot(next) {
  if (!next) return false;
  if (audioState && audioRevision(next) < audioRevision(audioState)) return false;
  audioState = next;
  if (!audioControlLocks.size) renderAudio();
  return true;
}

function audioDeviceOptions(devices, kind) {
  return devices
    .filter((d) => d.kind === kind && d.state === "active")
    .map((d) => {
      const selected = d.defaultRoles.includes("multimedia") || d.defaultRoles.includes("communications");
      return `<option value="${esc(d.id)}"${selected ? " selected" : ""}>${esc(d.name)}</option>`;
    })
    .join("");
}

function audioDeviceState(d) {
  const labels = { active: "在线", disabled: "已禁用", unplugged: "未插入", notPresent: "不可用" };
  const roles = (d.defaultRoles || []).map((r) => ({ console: "默认", multimedia: "媒体默认", communications: "通信默认" }[r] || r));
  return `${labels[d.state] || d.state}${roles.length ? " · " + roles.join(" / ") : ""}`;
}

function audioDeviceRow(d) {
  const active = d.state === "active";
  const volume = Math.max(0, Math.min(100, Number(d.volumePercent) || 0));
  return `<div class="audio-device${active ? "" : " off"}" data-audio-id="${esc(d.id)}">
    <div class="audio-device-meta">
      <div class="audio-device-name">${esc(d.name)}${d.isVirtual ? `<span class="model">虚拟</span>` : ""}</div>
      <div class="audio-device-sub">${esc(d.description || d.id)} · ${esc(audioDeviceState(d))}</div>
    </div>
    <div class="audio-device-controls">
      <input type="range" min="0" max="100" step="1" value="${volume}"
        ${active && d.volumeSupported ? "" : "disabled"} data-audio-volume="${esc(d.id)}" aria-label="${esc(d.name)} 音量" />
      <span class="audio-volume-value">${d.muted ? "静音" : volume + "%"}</span>
      <button class="btn small audio-mute${d.muted ? " ink" : ""}" ${active && d.muteSupported ? "" : "disabled"}
        data-audio-mute="${esc(d.id)}">${d.muted ? "取消静音" : "静音"}</button>
    </div>
  </div>`;
}

function renderAudio() {
  const hint = $("audioStatusHint");
  const controls = $("audioControls");
  if (!audioState) {
    hint.textContent = "正在读取 Windows 音频设备…";
    hint.hidden = false;
    controls.hidden = true;
    return;
  }
  if (!audioState.supported) {
    hint.textContent = audioErrorText(audioState.error);
    hint.hidden = false;
    controls.hidden = true;
    return;
  }
  const devices = Array.isArray(audioState.devices) ? audioState.devices : [];
  // Keep the panel focused on usable endpoints. Inactive devices remain in the
  // backend snapshot for diagnostics and future routing, but are hidden here.
  const outputs = devices.filter((d) => d.kind === "output" && d.state === "active");
  const inputs = devices.filter((d) => d.kind === "input" && d.state === "active");
  const outputValue = outputs.find((d) => d.defaultRoles.includes("multimedia"))?.id || outputs.find((d) => d.defaultRoles.length)?.id || "";
  const inputValue = inputs.find((d) => d.defaultRoles.includes("communications"))?.id || inputs.find((d) => d.defaultRoles.length)?.id || "";
  $("audioDefaultOutput").innerHTML = `<option value="">未设置</option>${audioDeviceOptions(devices, "output")}`;
  $("audioDefaultInput").innerHTML = `<option value="">未设置</option>${audioDeviceOptions(devices, "input")}`;
  $("audioDefaultOutput").value = outputValue;
  $("audioDefaultInput").value = inputValue;
  $("audioOutputList").innerHTML = outputs.length ? outputs.map(audioDeviceRow).join("") : `<div class="empty">没有在线的输出设备</div>`;
  $("audioInputList").innerHTML = inputs.length ? inputs.map(audioDeviceRow).join("") : `<div class="empty">没有在线的输入设备</div>`;
  hint.textContent = audioSetPending ? "正在应用音频设置…" : "在线设备和设置已同步";
  hint.hidden = false;
  controls.hidden = false;
  $("audioDefaultOutput").disabled = !audioState.capabilities?.setDefault;
  $("audioDefaultInput").disabled = !audioState.capabilities?.setDefault;
}

function refreshAudioStatus() {
  if (audioStatusPromise) {
    audioStatusQueued = true;
    return audioStatusPromise;
  }
  audioStatusPromise = (async () => {
    do {
      audioStatusQueued = false;
      try {
        acceptAudioSnapshot(await invoke("audio_status"));
      } catch (e) {
        toast(String(e), "error");
        if (!audioState) {
          audioState = { supported: false, error: String(e), devices: [], capabilities: {} };
          renderAudio();
        }
      }
    } while (audioStatusQueued);
  })().finally(() => {
    audioStatusPromise = null;
  });
  return audioStatusPromise;
}

function enqueueAudioSet(request, element = null) {
  const requestLock = element ? addAudioControlLock(element, "request") : null;
  audioSetPending++;
  const task = audioSetTail.then(async () => {
    try {
      acceptAudioSnapshot(await invoke("audio_set", { request }));
    } catch (e) {
      toast(String(e), "error");
    } finally {
      audioSetPending--;
      releaseAudioControlLock(requestLock);
      if (!audioControlLocks.size) renderAudio();
    }
  });
  audioSetTail = task.catch(() => {});
  return task;
}

function scheduleAudioVolume(element) {
  const deviceId = element.dataset.audioVolume;
  if (!deviceId) return;
  let entry = audioVolumeTimers.get(deviceId);
  if (!entry) {
    entry = {
      timer: null,
      lock: addAudioControlLock(element, "volume-debounce"),
    };
    audioVolumeTimers.set(deviceId, entry);
  }
  clearTimeout(entry.timer);
  entry.timer = setTimeout(() => {
    const current = audioVolumeTimers.get(deviceId);
    if (!current) return;
    audioVolumeTimers.delete(deviceId);
    const request = { op: "setVolume", deviceId, volumePercent: Number(element.value) };
    enqueueAudioSet(request, element);
    releaseAudioControlLock(current.lock);
  }, 150);
}

$("audioRefreshBtn").onclick = refreshAudioStatus;
$("audioDefaultOutput").onchange = (e) => {
  if (e.target.value) enqueueAudioSet({ op: "setDefault", deviceId: e.target.value, role: "all" }, e.target);
};
$("audioDefaultInput").onchange = (e) => {
  if (e.target.value) enqueueAudioSet({ op: "setDefault", deviceId: e.target.value, role: "all" }, e.target);
};
$("audioPanel").addEventListener("input", (e) => {
  const volume = e.target.closest("[data-audio-volume]");
  if (volume) scheduleAudioVolume(volume);
});
$("audioPanel").addEventListener("pointerdown", (e) => {
  const control = e.target.closest("[data-audio-volume], #audioDefaultOutput, #audioDefaultInput");
  if (control) acquireInteractionLock(audioPointerLocks, control, "pointer");
});
$("audioPanel").addEventListener("keydown", (e) => {
  const control = e.target.closest("[data-audio-volume]");
  if (control) acquireInteractionLock(audioKeyboardLocks, control, "keyboard");
});
$("audioPanel").addEventListener("focusin", (e) => {
  const select = e.target.closest("#audioDefaultOutput, #audioDefaultInput");
  if (select) acquireInteractionLock(audioFocusLocks, select, "focus");
});
$("audioPanel").addEventListener("focusout", (e) => {
  const select = e.target.closest("#audioDefaultOutput, #audioDefaultInput");
  if (select) releaseInteractionLock(audioFocusLocks, audioControlKey(select));
});
$("audioPanel").addEventListener("click", (e) => {
  const button = e.target.closest("[data-audio-mute]");
  if (!button) return;
  const device = audioState?.devices?.find((d) => d.id === button.dataset.audioMute);
  if (device) enqueueAudioSet({ op: "setMute", deviceId: device.id, muted: !device.muted });
});
window.addEventListener("pointerup", () => releaseAllInteractionLocks(audioPointerLocks), true);
window.addEventListener("pointercancel", () => releaseAllInteractionLocks(audioPointerLocks), true);
window.addEventListener("keyup", () => releaseAllInteractionLocks(audioKeyboardLocks), true);
window.addEventListener("blur", () => {
  releaseAllInteractionLocks(audioPointerLocks);
  releaseAllInteractionLocks(audioKeyboardLocks);
  releaseAllInteractionLocks(audioFocusLocks);
});
listen("audioState", (e) => {
  const next = e.payload;
  if (acceptAudioSnapshot(next) && audioStatusPromise) audioStatusQueued = true;
});
listen("clipHistory", () => refreshHistory()).catch(() => {});
listen("snippetsChanged", () => refreshSnippets()).catch(() => {});

// Only while this window exists (it is destroyed in light mode): no background polling.
refreshCloud(true);
listen("cloud", (e) => {
  if (e.payload && (e.payload.connected !== undefined || e.payload.push)) refreshCloud();
});
listen("cloud-clip", () => toast("验证码已复制到剪贴板"));
statusTimer = setInterval(() => document.visibilityState === "visible" && refreshPhoneStatus(), 30000);
window.addEventListener("focus", () => {
  refreshSnippets();
  refreshHistory();
  refreshPhoneStatus();
});
refreshSnippets();
refreshHistory();
loadAi();
