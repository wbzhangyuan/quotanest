const POOL_LABELS = {
  GXU_FIVE_HOURLY: "5 小时额度",
  GXU_WEEKLY: "每周额度",
  BOUNDED_CAP_DAILY: "每日上限（按日限额）",
  OVERAGE_CREDITS: "AI Credits 超额",
};

const POOL_HINTS = {
  BOUNDED_CAP_DAILY: "独立于 5 小时／每周额度的按日配额，首次消耗后开始重置倒计时",
};

const POOL_ORDER = {
  GXU_FIVE_HOURLY: 0,
  GXU_WEEKLY: 1,
  BOUNDED_CAP_DAILY: 2,
  OVERAGE_CREDITS: 3,
};

const TIER_LABELS = {
  TIER1: "Google AI Pro",
  TIER2: "Google AI Ultra",
  TIER_NEON: "Google AI（Neon 档位）",
  FREE: "Free",
};

const bridgeStatusEl = document.getElementById("bridge-status");
const contentEl = document.getElementById("content");
const intervalEl = document.getElementById("interval");
const refreshBtn = document.getElementById("refresh");
const openUsageBtn = document.getElementById("open-usage");
const updatedEl = document.getElementById("updated");

function formatTime(iso) {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "—";
  return date.toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

function render(last, online) {
  bridgeStatusEl.textContent = online ? "QuotaNest 已连接" : "QuotaNest 未运行";
  bridgeStatusEl.className = `badge ${online ? "ok" : "err"}`;

  if (!last) {
    contentEl.innerHTML = `<div class="sub">尚未读取到额度数据，请先登录 gemini.google.com 后点击「立即刷新」。</div>`;
    updatedEl.textContent = "从未同步";
    return;
  }

  updatedEl.textContent = `上次：${formatTime(last.fetchedAt)}${last.delivered ? " · 已推送" : " · 未推送"}`;

  if (last.error) {
    contentEl.innerHTML = `<div class="error-box">${escapeHtml(last.error)}</div>`;
    return;
  }

  const pools = (Array.isArray(last.pools) ? [...last.pools] : []).sort(
    (a, b) => (POOL_ORDER[a.poolType] ?? 99) - (POOL_ORDER[b.poolType] ?? 99),
  );
  if (pools.length === 0) {
    contentEl.innerHTML = `<div class="sub">当前账号未返回 Gemini App 用量窗口。</div>`;
    return;
  }

  const tierText = last.tier ? TIER_LABELS[last.tier] ?? last.tier : "";
  const headerHtml = tierText
    ? `<div class="row"><span class="sub">当前套餐</span><span class="sub">${escapeHtml(tierText)}</span></div>`
    : "";

  const rowsHtml = pools
    .map((pool) => {
      const label = POOL_LABELS[pool.poolType] ?? pool.poolType;
      const pct = typeof pool.percentageUsed === "number"
        ? Math.max(0, Math.min(100, Math.round(pool.percentageUsed * 100)))
        : 0;
      const remain = Math.max(0, 100 - pct);
      const reset = pool.windowRefreshesAt ? `重置：${formatTime(pool.windowRefreshesAt)}` : "";
      const hint = POOL_HINTS[pool.poolType] ?? "";
      const note = [reset, hint].filter(Boolean).join(" · ");
      return `
        <div class="row">
          <span class="label">${escapeHtml(label)}</span>
          <span>剩余 ${remain}%</span>
        </div>
        <div class="bar-wrap"><div class="bar" style="width:${remain}%"></div></div>
        ${note ? `<div class="sub" style="margin:-4px 0 6px">${escapeHtml(note)}</div>` : ""}
      `;
    })
    .join("");

  contentEl.innerHTML = headerHtml + rowsHtml;
}

function escapeHtml(text) {
  return String(text)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

async function refreshView() {
  const [{ last, pollMinutes }, health] = await Promise.all([
    chrome.storage.local.get(["last", "pollMinutes"]),
    chrome.runtime.sendMessage({ type: "health" }).catch(() => ({ online: false })),
  ]);
  if (pollMinutes) {
    intervalEl.value = String(pollMinutes);
  }
  render(last, Boolean(health?.online));
}

refreshBtn.addEventListener("click", async () => {
  refreshBtn.disabled = true;
  refreshBtn.textContent = "同步中…";
  try {
    await chrome.runtime.sendMessage({ type: "poll" });
  } finally {
    refreshBtn.disabled = false;
    refreshBtn.textContent = "立即刷新";
    await refreshView();
  }
});

intervalEl.addEventListener("change", async () => {
  await chrome.runtime.sendMessage({
    type: "setInterval",
    minutes: Number(intervalEl.value),
  });
});

openUsageBtn.addEventListener("click", () => {
  chrome.tabs.create({ url: "https://gemini.google.com/usage" });
});

void refreshView();
