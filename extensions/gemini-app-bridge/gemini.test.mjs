import assert from "node:assert/strict";
import test from "node:test";

import {
  ASSET_BASE,
  findEntryScripts,
  findQueryChunks,
  findQueryId,
  findUsageBundles,
  findUsageRoutes,
  parseUsageResponse,
  queryUrl,
} from "./gemini.js";

test("从旧版 import map 与新版入口脚本定位 UsagePageQuery", () => {
  const legacyHtml = `<script type="importmap">{"imports":{"@messages/assets/UsagePageError-aaa.js":"x","@messages/assets/UsagePageSurface-bbb.js":"y"}}</script>`;
  assert.deepEqual(findUsageBundles(legacyHtml), [
    "UsagePageSurface-bbb.js",
    "UsagePageError-aaa.js",
  ]);

  const modernHtml = `<script type="module" src="${ASSET_BASE}other-111.js"></script><script type="module" src="${ASSET_BASE}islands-222.js"></script>`;
  assert.deepEqual(findEntryScripts(modernHtml), ["islands-222.js", "other-111.js"]);

  const entryJs = `import("./home-1.js");import("./usage-abc123.js");`;
  assert.deepEqual(findUsageRoutes(entryJs), ["usage-abc123.js"]);

  const routeJs = `import("./vendor-1.js");import("./shared-999.js");import("./UsagePageSurface-xyz.js");`;
  assert.deepEqual(findQueryChunks(routeJs), ["UsagePageSurface-xyz.js", "shared-999.js"]);

  const queryJs = `const q={id:\`2/abcDEF123=\`,metadata:{},name:\`UsagePageQuery\`};`;
  assert.equal(findQueryId(queryJs), "2/abcDEF123=");
  assert.match(queryUrl("2/abcDEF123="), /query_signature=2%2FabcDEF123%3D/);
});

test("解析新版嵌套 if_can_see_usage_limits 与旧版 viewer.rpcs 响应", () => {
  const modernBody = `)]}'\n${JSON.stringify([
    {
      data: {
        viewer: {
          if_can_see_usage_limits: {
            rpcs: {
              getUsageInfo: {
                subscriptionTier: "TIER1",
                pools: [
                  {
                    poolType: "GXU_FIVE_HOURLY",
                    percentageUsed: 0.24,
                    gxu: { windowRefreshesAt: "2026-12-16T07:00:00Z" },
                  },
                  {
                    poolType: "GXU_WEEKLY",
                    percentageUsed: 0.06,
                    gxu: { windowRefreshesAt: "2026-12-23T02:00:00Z" },
                  },
                ],
              },
            },
          },
        },
      },
      errors: [{ message: "Unrelated upsell unavailable" }],
    },
  ])}`;
  const parsed = parseUsageResponse(modernBody);
  assert.equal(parsed.tier, "TIER1");
  assert.equal(parsed.pools.length, 2);
  assert.equal(parsed.pools[0].poolType, "GXU_FIVE_HOURLY");
  assert.equal(parsed.pools[0].percentageUsed, 0.24);
  assert.equal(parsed.pools[0].windowRefreshesAt, "2026-12-16T07:00:00Z");

  assert.throws(
    () => parseUsageResponse(`)]}'\n[{"errors":[{"message":"signed out"}]}]`),
    /signed out/,
  );
});
