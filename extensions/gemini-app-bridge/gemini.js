// 纯解析模块：从 Gemini 网页前端静态资源中定位 UsagePageQuery 签名，
// 并解析 getUsageInfo 返回的纯数值额度窗口。无浏览器 API 依赖，可直接用 Node 测试。

export const ORIGIN = "https://gemini.google.com";
export const ASSET_BASE = "https://www.gstatic.com/bg3/boq-bard-web/islands/assets/";
export const QUERY_PATH = "/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery";

// 与 gemini.google.com/usage 页面一致的查询参数（g1Request 与 workspaceRequest 为非空变量）。
export const QUERY_VARIABLES = {
  includeUsageLimits: true,
  g1Request: {
    entrypoints: [
      "GEMINI_USAGE_SETTINGS_UPGRADE_BANNER",
      "GEMINI_USAGE_SETTINGS_AI_CREDITS_UPSELL_CARD",
      "GEMINI_USAGE_SETTINGS_UPGRADE_AND_CREDITS_BANNER",
    ],
  },
  workspaceRequest: {
    recommendationsForSurfaceRequests: [
      {
        recommendationSurface: { rpOnramp: "GEMINI_CHAT_USAGE_LIMITS_UPSELL", version: "1" },
        maxRecommendationCount: 1,
      },
    ],
  },
};

function usagePageRank(name) {
  if (name.startsWith("UsagePageSurface-")) return 0;
  if (name.startsWith("UsagePageLoading-")) return 1;
  if (name.startsWith("UsagePageError-")) return 3;
  return 2;
}

/** 兼容旧版 import map 布局，提取候选 UsagePage bundle 文件名。 */
export function findUsageBundles(html) {
  const seen = new Set();
  for (const match of html.matchAll(/@messages\/assets\/(UsagePage[A-Za-z0-9_]*-[\w-]+\.js)/g)) {
    seen.add(match[1]);
  }
  return [...seen].sort((a, b) => usagePageRank(a) - usagePageRank(b));
}

const ASSET_SCRIPT = new RegExp(
  `<script\\b[^>]*\\bsrc="${ASSET_BASE.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&")}([\\w-]+\\.js)"`,
  "g",
);

/** 适配 2026-12-11 起的新布局：从页面 HTML 中提取入口脚本（islands-*.js 优先）。 */
export function findEntryScripts(html) {
  const seen = new Set();
  for (const match of html.matchAll(ASSET_SCRIPT)) {
    seen.add(match[1]);
  }
  const rank = (name) => (name.startsWith("islands-") ? 0 : 1);
  return [...seen].sort((a, b) => rank(a) - rank(b));
}

function findImports(js) {
  const seen = new Set();
  for (const match of js.matchAll(/["'`]\.\/([\w-]+\.js)["'`]/g)) {
    seen.add(match[1]);
  }
  return [...seen];
}

/** 从入口脚本中找出 usage 路由分块（usage-*.js）。 */
export function findUsageRoutes(js) {
  return findImports(js).filter((name) => /^usage-[\w-]+\.js$/.test(name));
}

/** 从 usage 路由分块中找出可能包含 UsagePageQuery 签名的分块。 */
export function findQueryChunks(js) {
  const rank = (name) => {
    if (name.startsWith("UsagePage")) {
      return usagePageRank(name) === 3 ? 4 : usagePageRank(name);
    }
    return name.startsWith("shared-") ? 3 : -1;
  };
  return findImports(js)
    .filter((name) => rank(name) >= 0)
    .sort((a, b) => rank(a) - rank(b));
}

/** 从 JS 分块中提取持久化 GraphQL 查询 UsagePageQuery 的签名 id。 */
export function findQueryId(js) {
  const match = /id:(["'`])([^"'`]+)\1,metadata:\{[^}]*\},name:(["'`])UsagePageQuery\3/.exec(js);
  return match ? match[2] : "";
}

/** 构造与官方网页一致的 GET 查询地址。 */
export function queryUrl(queryId) {
  const params = new URLSearchParams({
    query_signature: queryId,
    variables: JSON.stringify(QUERY_VARIABLES),
  });
  return `${ORIGIN}${QUERY_PATH}?${params}`;
}

/**
 * 解析带 `)]}'` 前缀保护的 GraphQL 响应，只返回纯数值额度字段与档位代码。
 */
export function parseUsageResponse(text) {
  const start = text.indexOf("[");
  if (start < 0) {
    throw new Error("响应不是有效的 GraphQL 数组格式");
  }
  let payloads;
  try {
    payloads = JSON.parse(text.slice(start));
  } catch (cause) {
    throw new Error(`响应 JSON 解析失败：${cause.message}`);
  }
  if (!Array.isArray(payloads)) {
    payloads = [payloads];
  }
  for (const payload of payloads) {
    const info = findUsageInfo(payload?.data);
    if (info) {
      return {
        tier: typeof info.subscriptionTier === "string" ? info.subscriptionTier : "",
        pools: info.pools
          .filter((pool) => typeof pool?.poolType === "string")
          .map((pool) => ({
            poolType: pool.poolType,
            percentageUsed: typeof pool.percentageUsed === "number" ? pool.percentageUsed : null,
            windowRefreshesAt: pool.gxu?.windowRefreshesAt ?? null,
          })),
      };
    }
  }
  const err = payloads.find((item) => Array.isArray(item?.errors))?.errors?.[0]?.message;
  throw new Error(err ? `Gemini 接口返回错误：${err}` : "响应中未包含用量窗口信息");
}

/** 在任意嵌套层级中定位 getUsageInfo（兼容 viewer.rpcs 与 viewer.if_can_see_usage_limits.rpcs）。 */
function findUsageInfo(data) {
  const found = [];
  const walk = (node, depth) => {
    if (!node || typeof node !== "object" || depth > 10) {
      return;
    }
    const info = node.getUsageInfo;
    if (info && Array.isArray(info.pools)) {
      found.push(info);
    }
    for (const value of Object.values(node)) {
      walk(value, depth + 1);
    }
  };
  walk(data, 0);
  return found.find((info) => info.pools.length > 0) ?? found[0] ?? null;
}
