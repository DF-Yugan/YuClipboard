// Archived YSync Quick panel UI. Not bundled by the main desktop app.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

let historyItems = [];
let snippetItems = [];
let visibleItems = [];
let selected = 0;
let composing = false;
let editingSnippet = null;
let activating = false;
let quickKeyboardActive = false;

function esc(value) {
  return String(value ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

function fmtAgo(ms) {
  const seconds = Math.max(0, (Date.now() - ms) / 1000);
  if (seconds < 60) return "刚刚";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} 分钟前`;
  return `${Math.floor(seconds / 3600)} 小时前`;
}

function filterItems() {
  const query = $("quickSearch").value.trim().toLowerCase();
  const snippets = snippetItems.map((item) => ({
    source: "snippet",
    id: item.id,
    kind: "snippet",
    title: item.title,
    text: item.text,
    at: item.updated_at,
    pinned: item.pinned,
  }));
  const history = historyItems.map((item) => ({ ...item, source: "history" }));
  const allItems = snippets.concat(history);
  visibleItems = query
    ? allItems.filter((item) => `${item.title || ""} ${item.text} ${item.kind}`.toLowerCase().includes(query))
    : allItems;
  selected = Math.min(selected, Math.max(0, visibleItems.length - 1));
  render();
}

function render() {
  $("quickStatus").textContent = visibleItems.length
    ? `${visibleItems.length} 条 · ${snippetItems.length ? `${snippetItems.length} 个常用 · ` : ""}${visibleItems.some((item) => item.kind === "image") ? "文字与图片" : "文字"}`
    : "没有匹配的剪贴板记录";
  const list = $("quickList");
  if (!visibleItems.length) {
    list.innerHTML = `<div class="quick-empty"><div><b>没有可用的剪贴板历史</b><br><small>在任意应用复制文字或图片后会出现在这里</small></div></div>`;
    return;
  }
  list.innerHTML = visibleItems
    .map((item, index) => {
      const image = item.kind === "image";
      const snippet = item.kind === "snippet";
      const label = snippet ? item.title : image ? "图片" : item.text;
      const preview = snippet ? window.YSyncSnippets.render(item.text).replace(/\s+/g, " ") : image ? "图片记录" : item.text.replace(/\s+/g, " ");
      return `<button class="quick-item${index === selected ? " selected" : ""}${snippet && item.pinned ? " pinned" : ""}" data-index="${index}">
        <span class="quick-kind${snippet ? " snippet" : ""}">${image && item.thumb ? `<img src="${item.thumb}" alt="">` : snippet ? "常用" : image ? "IMG" : "TXT"}</span>
        <span class="quick-copy"><b>${esc(label)}</b><small>${esc(preview)}</small></span>
        <span class="quick-meta">${snippet ? (item.pinned ? "置顶" : "常用") : item.from === "phone" ? "手机" : "电脑"} · ${fmtAgo(item.at)}</span>
      </button>`;
    })
    .join("");
  list.querySelectorAll(".quick-item").forEach((button) => {
    button.onclick = (event) => {
      const item = visibleItems[Number(button.dataset.index)];
      if (item) activate(item, !event.shiftKey, event);
    };
    button.ondblclick = (event) => {
      const item = visibleItems[Number(button.dataset.index)];
      if (item?.source === "snippet") {
        event.preventDefault();
        openSnippetEditor(item);
      }
    };
  });
  list.querySelector(".selected")?.scrollIntoView({ block: "nearest" });
}

async function activate(item, paste, event) {
  if (activating) return;
  activating = true;
  quickKeyboardActive = false;
  setTimeout(() => {
    activating = false;
  }, 1200);
  try {
    if (item.source === "snippet") {
      await invoke("quick_snippet_activate", {
        id: item.id,
        text: window.YSyncSnippets.render(item.text),
        paste,
      });
    } else {
      await invoke("quick_activate", { id: item.id, paste });
    }
    if (!paste && event) event.preventDefault();
  } catch (error) {
    activating = false;
    $("quickStatus").textContent = String(error);
  }
}

async function refresh() {
  [snippetItems, historyItems] = await Promise.all([
    invoke("snippet_list").catch(() => []),
    invoke("clip_history").catch(() => []),
  ]);
  filterItems();
  $("quickAiTools").hidden = !visibleItems.some((item) => item.kind === "text" || item.kind === "snippet");
}

async function runQuickAi(action) {
  const item = visibleItems[selected];
  if (!item) return;
  const text = item.kind === "snippet" ? window.YSyncSnippets.render(item.text) : item.text;
  if (!text.trim()) {
    $("quickStatus").textContent = "这条记录没有可总结的文字";
    return;
  }
  $("quickAi").hidden = false;
  $("quickAiText").textContent = "正在请求 AI…";
  try {
    const result = await invoke("ai_run", {
      action,
      input: text,
      instruction: $("quickAiPrompt").value.trim() || null,
      language: action === "translate" ? "中文" : null,
    });
    $("quickAiText").textContent = result.text;
  } catch (error) {
    $("quickAiText").textContent = String(error);
  }
}

function openSnippetEditor(item = null) {
  editingSnippet = item;
  $("quickEditorTitle").textContent = item ? "编辑固定短语" : "新建固定短语";
  $("quickEditorName").value = item?.title || "";
  $("quickEditorText").value = item?.text || "";
  $("quickEditorPinned").checked = item ? !!item.pinned : true;
  $("quickEditorDelete").hidden = !item;
  $("quickEditor").hidden = false;
  setTimeout(() => (item ? $("quickEditorText") : $("quickEditorName")).focus(), 30);
}

async function saveSnippet(event) {
  event.preventDefault();
  try {
    await invoke("snippet_save", {
      id: editingSnippet?.id || null,
      title: $("quickEditorName").value,
      text: $("quickEditorText").value,
      pinned: $("quickEditorPinned").checked,
    });
    $("quickEditor").hidden = true;
    await refresh();
    $("quickStatus").textContent = "固定短语已保存";
  } catch (error) {
    $("quickEditorName").placeholder = String(error);
  }
}

async function loadQuickSettings() {
  try {
    const state = await invoke("get_state");
    const ai = await invoke("ai_status");
    $("quickWinV").checked = !!state.settings.win_v_takeover;
    $("quickAiProvider").value = ai.provider || "deepseek";
    $("quickAiBase").value = ai.baseUrl || "";
    $("quickAiModel").value = ai.model || "";
    $("quickAiKey").value = "";
    $("quickSettings").hidden = false;
  } catch (error) {
    $("quickStatus").textContent = String(error);
  }
}

async function saveQuickSettings(event) {
  event.preventDefault();
  try {
    await invoke("set_settings", { patch: { win_v_takeover: $("quickWinV").checked } });
    await invoke("ai_save", {
      provider: $("quickAiProvider").value,
      baseUrl: $("quickAiBase").value,
      model: $("quickAiModel").value,
      apiKey: $("quickAiKey").value.trim() || null,
    });
    $("quickSettings").hidden = true;
    $("quickStatus").textContent = "设置已保存";
  } catch (error) {
    $("quickStatus").textContent = String(error);
  }
}

$("quickClose").onclick = () => {
  quickKeyboardActive = false;
  invoke("quick_hide");
};
$("quickAiClose").onclick = () => ($("quickAi").hidden = true);
$("quickAdd").onclick = () => openSnippetEditor();
$("quickSettingsBtn").onclick = loadQuickSettings;
$("quickEditorForm").onsubmit = saveSnippet;
$("quickEditorCancel").onclick = () => ($("quickEditor").hidden = true);
$("quickEditorDelete").onclick = async () => {
  if (!editingSnippet) return;
  await invoke("snippet_delete", { id: editingSnippet.id }).catch((error) => ($("quickStatus").textContent = String(error)));
  $("quickEditor").hidden = true;
  await refresh();
};
$("quickSettingsForm").onsubmit = saveQuickSettings;
$("quickSettingsCancel").onclick = () => ($("quickSettings").hidden = true);
document.querySelectorAll("[data-quick-ai]").forEach((button) => {
  button.onclick = () => runQuickAi(button.dataset.quickAi);
});
$("quickSearch").addEventListener("compositionstart", () => (composing = true));
$("quickSearch").addEventListener("compositionend", () => {
  composing = false;
  filterItems();
});
$("quickSearch").addEventListener("input", filterItems);
window.addEventListener("keydown", (event) => {
  if (composing || event.isComposing) return;
  if (event.key === "Escape") {
    event.preventDefault();
    invoke("quick_hide");
    return;
  }
  if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
    event.preventDefault();
    runQuickAi("summary");
    return;
  }
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    if (!visibleItems.length) return;
    selected = event.key === "ArrowDown"
      ? (selected + 1) % visibleItems.length
      : (selected - 1 + visibleItems.length) % visibleItems.length;
    render();
    return;
  }
  if (event.key === "Enter" && visibleItems[selected]) {
    event.preventDefault();
    activate(visibleItems[selected], !event.shiftKey, event);
    return;
  }
  if (event.ctrlKey && /^[1-9]$/.test(event.key)) {
    const item = visibleItems[Number(event.key) - 1];
    if (item) {
      event.preventDefault();
      activate(item, true, event);
    }
  }
});
document.addEventListener("contextmenu", (event) => event.preventDefault());
document.addEventListener("pointerdown", (event) => {
  if (event.target.closest(".quick-item") || quickKeyboardActive) return;
  const field = event.target.closest("input, textarea, [contenteditable='true']");
  quickKeyboardActive = true;
  invoke("quick_enable_keyboard")
    .then(() => field?.focus())
    .catch((error) => {
      quickKeyboardActive = false;
      $("quickStatus").textContent = String(error);
    });
}, true);
window.addEventListener("focus", () => {
  activating = false;
  quickKeyboardActive = true;
  refresh();
});
listen("clipHistory", refresh).catch(() => {});
listen("snippetsChanged", refresh).catch(() => {});
refresh();
