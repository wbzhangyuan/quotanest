// QuotaNest Gemini App Bridge Service Worker
//
// 默认每 5 分钟在浏览器内只读一次 gemini.google.com/usage 的用量窗口，
// 仅把纯数值快照（档位、已用比例、重置时间、错误状态）POST 到本机
// http://127.0.0.1:47835/api/v1/gemini-app/usage。
// 绝不传出任何 Cookie、Token 或网页正文；遇 HTTP 429 自动指数退避。

import {
  ASSET_BASE,
  ORIGIN,
  findEntryScripts,
  findQueryChunks,
  findQueryId,
  findUsageBundles,
  findUsageRoutes,
  parseUsageResponse,
  queryUrl,
} from "./gemini.js";

const BRIDGE_BASE = "http://127.0.0.1:47835";
const BRIDGE_USAGE_URL = `${BRIDGE_BASE}/api/v1/gemini-app/usage`;
const BRIDGE_HEALTH_URL = `${BRIDGE_BASE}/health`;
const ALARM_NAME = "quotanest-gemini-poll";
const DEFAULT_POLL_MINUTES = 5;
const ALLOWED_POLL_MINUTES = [2, 5, 10, 15];
const DISCOVER_MS = 6 * 60 * 60 * 1000;
const FETCH_TIMEOUT_MS = 15 * 1000;
const DELIVER_TIMEOUT_MS = 5 * 1000;
const ORIGIN_HOST = new URL(ORIGIN).host;

chrome.runtime.onInstalled.addListener(() => {
  void start();
});
chrome.runtime.onStartup.addListener(() => {
  void start();
});
chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === ALARM_NAME) {
    void poll(false);
  }
});
chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
  if (msg?.type === "poll") {
    void (async () => {
      try {
        await poll(true);
      } finally {
        reply({ ok: true });
      }
    })();
    return true;
  }
  if (msg?.type === "setInterval") {
    void (async () => {
      const minutes = ALLOWED_POLL_MINUTES.includes(Number(msg.minutes))
        ? Number(msg.minutes)
        : DEFAULT_POLL_MINUTES;
      await chrome.storage.local.set({ pollMinutes: minutes, backoffUntil: 0 });
      await scheduleAlarm(minutes);
      reply({ ok: true, pollMinutes: minutes });
    })();
    return true;
  }
  if (msg?.type === "health") {
    void (async () => {
      reply({ online: await checkBridgeHealth() });
    })();
    return true;
  }
  return false;
});

async function getPollMinutes() {
  const { pollMinutes } = await chrome.storage.local.get("pollMinutes");
  return ALLOWED_POLL_MINUTES.includes(Number(pollMinutes))
    ? Number(pollMinutes)
    : DEFAULT_POLL_MINUTES;
}

async function scheduleAlarm(minutes) {
  await chrome.alarms.clear(ALARM_NAME);
  chrome.alarms.create(ALARM_NAME, {
    periodInMinutes: minutes,
    delayInMinutes: minutes,
  });
}

async function start() {
  const minutes = await getPollMinutes();
  await scheduleAlarm(minutes);
  await poll(false);
}

let inflight = null;

function poll(manual) {
  inflight ??= pollOnce(manual).finally(() => {
    inflight = null;
  });
  return inflight;
}

async function pollOnce(manual) {
  const now = Date.now();
  const state = await chrome.storage.local.get(["backoffUntil", "backoffStep", "last"]);
  if (!manual && state.backoffUntil && now < state.backoffUntil) {
    return;
  }

  const fetchedAt = new Date(now).toISOString();
  let report;
  let nextBackoffStep = 0;
  let nextBackoffUntil = 0;

  try {
    const usage = await readUsage();
    report = {
      fetchedAt,
      tier: usage.tier || null,
      pools: usage.pools,
      error: null,
      signedOut: false,
      rateLimited: false,
    };
  } catch (cause) {
    const signedOut = Boolean(cause?.signedOut);
    const rateLimited = Boolean(cause?.rateLimited);
    if (rateLimited) {
      nextBackoffStep = Math.min((state.backoffStep || 0) + 1, 3);
      const waitMinutes = nextBackoffStep === 1 ? 10 : nextBackoffStep === 2 ? 20 : 30;
      nextBackoffUntil = now + waitMinutes * 60 * 1000;
    }
    report = {
      fetchedAt,
      tier: state.last?.tier ?? null,
      pools: [],
      error: String(cause?.message ?? cause),
      signedOut,
      rateLimited,
    };
  }

  const delivered = await deliver(report);
  await chrome.storage.local.set({
    backoffStep: nextBackoffStep,
    backoffUntil: nextBackoffUntil,
    last: {
      ...report,
      delivered,
      backoffUntil: nextBackoffUntil,
    },
  });
}

async function readUsage() {
  let found = await queryId(false);
  try {
    return await runQuery(found.id);
  } catch (cause) {
    if (cause?.signedOut || cause?.rateLimited) {
      throw cause;
    }
    const fresh = await queryId(true);
    if (fresh.id === found.id) {
      throw cause;
    }
    return await runQuery(fresh.id);
  }
}

function signedOutError(status) {
  const err = new Error(`尚未登录 gemini.google.com（HTTP ${status}）`);
  err.signedOut = true;
  return err;
}

function rateLimitedError() {
  const err = new Error("触发 Google 临时限流（HTTP 429），已自动延长轮询间隔");
  err.rateLimited = true;
  return err;
}

function isSignedOut(resp) {
  return (
    resp.status === 401 ||
    resp.status === 403 ||
    (resp.url && new URL(resp.url).host !== ORIGIN_HOST)
  );
}

async function runQuery(id) {
  const resp = await fetch(queryUrl(id), {
    credentials: "include",
    headers: { Accept: "application/json" },
    signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
  });
  if (resp.status === 429) {
    throw rateLimitedError();
  }
  if (isSignedOut(resp)) {
    throw signedOutError(resp.status);
  }
  if (!resp.ok) {
    throw new Error(`查询 Gemini 用量失败（HTTP ${resp.status}）`);
  }
  return parseUsageResponse(await resp.text());
}

async function queryId(force) {
  const { query } = await chrome.storage.local.get("query");
  if (!force && query?.id && Date.now() - query.foundAt < DISCOVER_MS) {
    return query;
  }
  const html = await fetchOriginText(`${ORIGIN}/app`);
  const bundles = findUsageBundles(html);
  const entries = findEntryScripts(html);
  const named = [...bundles, ...entries];
  if (named.length === 0) {
    throw new Error("未在 gemini.google.com 页面中找到用量脚本入口");
  }
  if (!force && query?.bundle && named.includes(query.bundle) && query.id) {
    const same = { ...query, foundAt: Date.now() };
    await chrome.storage.local.set({ query: same });
    return same;
  }
  const found = (await fromImportMap(bundles)) ?? (await fromEntryScripts(entries));
  if (!found) {
    throw new Error(`未在前端脚本中找到 UsagePageQuery 签名（${named.join(", ")}）`);
  }
  const stored = { ...found, foundAt: Date.now() };
  await chrome.storage.local.set({ query: stored });
  return stored;
}

async function fromImportMap(bundles) {
  for (const bundle of bundles) {
    const id = findQueryId(await fetchAssetText(ASSET_BASE + bundle));
    if (id) {
      return { id, bundle };
    }
  }
  return null;
}

async function fromEntryScripts(entries) {
  for (const entry of entries) {
    for (const route of findUsageRoutes(await fetchAssetText(ASSET_BASE + entry))) {
      const routeJs = await fetchAssetText(ASSET_BASE + route);
      const inRoute = findQueryId(routeJs);
      if (inRoute) {
        return { id: inRoute, bundle: entry };
      }
      for (const chunk of findQueryChunks(routeJs)) {
        const id = findQueryId(await fetchAssetText(ASSET_BASE + chunk));
        if (id) {
          return { id, bundle: entry };
        }
      }
    }
  }
  return null;
}

async function fetchOriginText(url) {
  const resp = await fetch(url, {
    credentials: "include",
    signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
  });
  if (resp.status === 429) {
    throw rateLimitedError();
  }
  if (isSignedOut(resp)) {
    throw signedOutError(resp.status);
  }
  if (!resp.ok) {
    throw new Error(`${url} 返回 HTTP ${resp.status}`);
  }
  return resp.text();
}

async function fetchAssetText(url) {
  const resp = await fetch(url, {
    credentials: "omit",
    signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
  });
  if (!resp.ok) {
    throw new Error(`${url} 返回 HTTP ${resp.status}`);
  }
  return resp.text();
}

async function checkBridgeHealth() {
  try {
    const resp = await fetch(BRIDGE_HEALTH_URL, {
      method: "GET",
      signal: AbortSignal.timeout(DELIVER_TIMEOUT_MS),
    });
    return resp.ok;
  } catch {
    return false;
  }
}

async function deliver(report) {
  try {
    const resp = await fetch(BRIDGE_USAGE_URL, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(report),
      signal: AbortSignal.timeout(DELIVER_TIMEOUT_MS),
    });
    return resp.ok;
  } catch {
    return false;
  }
}
