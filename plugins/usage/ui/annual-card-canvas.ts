import type { AnnualCardModel } from "./annual-summary";

const LOGICAL_SIZE = 1080;
const LOGICAL_HEIGHT = 1292;
const EXPORT_SCALE = 2;

const SERIF = '"Songti SC", "STSong", "Noto Serif SC", "PingFang SC", Georgia, serif';
const SANS = '"SF Pro Display", "PingFang SC", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';
const MONO = '"SF Mono", ui-monospace, Menlo, Consolas, monospace';

function roundRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return;
  const radius = Math.max(0, Math.min(r, w / 2, h / 2));
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.arcTo(x + w, y, x + w, y + h, radius);
  ctx.arcTo(x + w, y + h, x, y + h, radius);
  ctx.arcTo(x, y + h, x, y, radius);
  ctx.arcTo(x, y, x + w, y, radius);
  ctx.closePath();
}

function fillStrokeRoundRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
  fill: string | CanvasGradient,
  stroke?: string,
  lineWidth = 1,
) {
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return;
  roundRectPath(ctx, x, y, w, h, r);
  ctx.fillStyle = fill;
  ctx.fill();
  if (stroke) {
    ctx.strokeStyle = stroke;
    ctx.lineWidth = lineWidth;
    ctx.stroke();
  }
}

function fitText(ctx: CanvasRenderingContext2D, text: string, maxWidth: number): string {
  if (ctx.measureText(text).width <= maxWidth) return text;
  let cut = text;
  while (cut.length > 1 && ctx.measureText(`${cut}…`).width > maxWidth) {
    cut = cut.slice(0, -1);
  }
  return `${cut}…`;
}

interface TextRun {
  text: string;
  font: string;
  fill: string | CanvasGradient;
  gapAfter?: number;
}

/**
 * 将中英文/数字混排的多个文字片段按真实字形墨迹底边（actualBoundingBoxDescent）对齐到同一水平线。
 */
function drawBottomAlignedRuns(
  ctx: CanvasRenderingContext2D,
  startX: number,
  bottomY: number,
  runs: TextRun[],
): number {
  let x = startX;
  for (const run of runs) {
    ctx.font = run.font;
    const metrics = ctx.measureText(run.text);
    const descent = Number.isFinite(metrics.actualBoundingBoxDescent)
      ? metrics.actualBoundingBoxDescent
      : 0;
    ctx.fillStyle = run.fill;
    ctx.fillText(run.text, x, bottomY - descent);
    x += metrics.width + (run.gapAfter ?? 0);
  }
  return x;
}

/**
 * 计算与指定中文衬线字号真实墨迹高度一致的拉丁/数字目标字号。
 */
function matchedLatinSize(
  ctx: CanvasRenderingContext2D,
  zhFontFamily: string,
  latinFontFamily: string,
  zhWeight: number,
  latinWeight: number,
  zhSize: number,
  sampleLatin: string,
): number {
  ctx.font = `${zhWeight} ${zhSize}px ${zhFontFamily}`;
  const zhMetrics = ctx.measureText("年度汇总");
  const zhH =
    (Number.isFinite(zhMetrics.actualBoundingBoxAscent) ? zhMetrics.actualBoundingBoxAscent : zhSize * 0.82) +
    (Number.isFinite(zhMetrics.actualBoundingBoxDescent) ? zhMetrics.actualBoundingBoxDescent : zhSize * 0.1);

  ctx.font = `${latinWeight} ${zhSize}px ${latinFontFamily}`;
  const latinMetrics = ctx.measureText(sampleLatin);
  const latinH =
    (Number.isFinite(latinMetrics.actualBoundingBoxAscent) ? latinMetrics.actualBoundingBoxAscent : zhSize * 0.7) +
    (Number.isFinite(latinMetrics.actualBoundingBoxDescent) ? latinMetrics.actualBoundingBoxDescent : 0);

  const ratio = Math.min(1.26, Math.max(1.0, zhH / Math.max(1, latinH)));
  return Math.round(zhSize * ratio * 10) / 10;
}

/**
 * 绘制任意中英数混排衬线单行：拉丁字母与数字自动放大至与汉字等高，并全部按真实墨迹底边齐平。
 */
function drawMatchedSerifLine(
  ctx: CanvasRenderingContext2D,
  anchorX: number,
  bottomY: number,
  text: string,
  zhSize: number,
  weight: number,
  fill: string,
  align: "left" | "center" = "left",
  maxWidth?: number,
) {
  const latinWeight = weight <= 400 ? 500 : weight;
  const latinSize = matchedLatinSize(ctx, SERIF, SERIF, weight, latinWeight, zhSize, "Token2027");
  const zhFont = `${weight} ${zhSize}px ${SERIF}`;
  const latinFont = `${latinWeight} ${latinSize}px ${SERIF}`;

  const rawRuns: TextRun[] = [];
  const regex = /[A-Za-z0-9]+/g;
  let last = 0;
  for (const match of text.matchAll(regex)) {
    const idx = match.index ?? 0;
    if (idx > last) rawRuns.push({ text: text.slice(last, idx), font: zhFont, fill });
    rawRuns.push({ text: match[0], font: latinFont, fill });
    last = idx + match[0].length;
  }
  if (last < text.length) rawRuns.push({ text: text.slice(last), font: zhFont, fill });

  let totalW = 0;
  for (const run of rawRuns) {
    ctx.font = run.font;
    totalW += ctx.measureText(run.text).width;
  }

  let scale = 1;
  if (maxWidth && totalW > maxWidth) {
    scale = maxWidth / totalW;
    totalW = maxWidth;
  }

  const runs =
    scale < 1
      ? rawRuns.map(r => ({
          ...r,
          font: r.font.replace(/(\d+(?:\.\d+)?)px/, (_, n) => `${(Number(n) * scale).toFixed(1)}px`),
        }))
      : rawRuns;

  const startX = align === "center" ? anchorX - totalW / 2 : anchorX;
  drawBottomAlignedRuns(ctx, startX, bottomY, runs);
}

function badgeSymbol(icon: AnnualCardModel["badges"][number]["icon"]): string {
  switch (icon) {
    case "star":
      return "✦";
    case "diamond":
      return "◆";
    case "moon":
      return "☾";
    case "bolt":
      return "⚡";
    case "triangle":
      return "▲";
  }
}

const HEATMAP_COLORS: Record<0 | 1 | 2 | 3 | 4 | 5, string> = {
  0: "#171c1a",
  1: "#164236",
  2: "#1f7158",
  3: "#2eb486",
  4: "#58e2b0",
  5: "#f5d48a",
};

/**
 * 将年度 Token 年鉴模型直接绘制到离屏 Canvas 2D，导出 2x (2160×2160) 高清 PNG Data URL。
 * 不使用 SVG foreignObject，避免 macOS WKWebView canvas taint 限制。
 */
export function renderAnnualCardToPngBase64(model: AnnualCardModel): string {
  const canvas = document.createElement("canvas");
  canvas.width = LOGICAL_SIZE * EXPORT_SCALE;
  canvas.height = LOGICAL_HEIGHT * EXPORT_SCALE;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("无法创建 2D 绘图上下文");

  ctx.scale(EXPORT_SCALE, EXPORT_SCALE);
  ctx.textBaseline = "alphabetic";

  // 1. 整体背景（纯黑金典藏底，无金色渐变）
  ctx.fillStyle = "#080706";
  ctx.fillRect(0, 0, LOGICAL_SIZE, LOGICAL_HEIGHT);

  const outerX = 12;
  const outerY = 12;
  const outerW = LOGICAL_SIZE - 24;
  const outerH = LOGICAL_HEIGHT - 24;

  fillStrokeRoundRect(ctx, outerX, outerY, outerW, outerH, 26, "#0c0b09", "rgba(218, 178, 108, 0.24)", 1.2);

  // 内描边
  roundRectPath(ctx, outerX + 1.5, outerY + 1.5, outerW - 3, outerH - 3, 25);
  ctx.strokeStyle = "rgba(255, 245, 224, 0.05)";
  ctx.lineWidth = 1;
  ctx.stroke();

  const padX = 42;
  const contentW = LOGICAL_SIZE - padX * 2;

  // 2. 顶部 Header
  // 绿点 + ARCHIVED · LOCAL ONLY · QUOTANEST
  ctx.save();
  ctx.fillStyle = "#34d399";
  ctx.shadowColor = "rgba(52, 211, 153, 0.8)";
  ctx.shadowBlur = 8;
  ctx.beginPath();
  ctx.arc(padX + 4, 57, 3.8, 0, Math.PI * 2);
  ctx.fill();
  ctx.restore();

  ctx.font = `500 12.5px ${MONO}`;
  ctx.fillStyle = "#76b99c";
  ctx.fillText("ARCHIVED  ·  LOCAL ONLY  ·  QUOTANEST", padX + 16, 61);

  // 主标题：2026 年度 Token 汇总（数字、字母与汉字真实高度一致，且按墨迹底边对齐，纯色暖金）
  const yearText = String(model.year);
  const titleZhSize = 41;
  const titleZhFont = `600 ${titleZhSize}px ${SERIF}`;
  const matchedYearSize = matchedLatinSize(ctx, SERIF, SANS, 600, 700, titleZhSize, yearText);
  const matchedTokenSize = matchedLatinSize(ctx, SERIF, SERIF, 600, 600, titleZhSize, "Token");

  drawBottomAlignedRuns(ctx, padX, 118, [
    { text: yearText, font: `700 ${matchedYearSize}px ${SANS}`, fill: "#e6c27a", gapAfter: 11 },
    { text: "年度", font: titleZhFont, fill: "#f2ede2", gapAfter: 10 },
    { text: "Token", font: `600 ${matchedTokenSize}px ${SERIF}`, fill: "#f2ede2", gapAfter: 10 },
    { text: "汇总", font: titleZhFont, fill: "#f2ede2" },
  ]);

  // 日期范围
  ctx.font = `400 14.5px ${MONO}`;
  ctx.fillStyle = "#8a8174";
  ctx.fillText(model.dateRangeLabel, padX, 144);

  // 右上角圆章（先定位，再画左侧铭牌）
  const sealR = 42;
  const sealCx = LOGICAL_SIZE - padX - sealR;
  const sealCy = 90;

  ctx.save();
  ctx.beginPath();
  ctx.arc(sealCx, sealCy, sealR, 0, Math.PI * 2);
  ctx.fillStyle = "#18140e";
  ctx.fill();
  ctx.strokeStyle = "rgba(218, 178, 108, 0.72)";
  ctx.lineWidth = 1.6;
  ctx.stroke();

  ctx.beginPath();
  ctx.arc(sealCx, sealCy, sealR - 5.5, 0, Math.PI * 2);
  ctx.strokeStyle = "rgba(218, 178, 108, 0.32)";
  ctx.lineWidth = 1;
  ctx.setLineDash([2, 2.5]);
  ctx.stroke();
  ctx.setLineDash([]);

  ctx.textAlign = "center";
  ctx.font = `600 10.5px ${MONO}`;
  ctx.fillStyle = "#d9b46c";
  ctx.fillText(String(model.year), sealCx, sealCy - 14);

  ctx.font = `600 13.5px ${SERIF}`;
  ctx.fillStyle = "#f0d394";
  ctx.fillText(model.sealSubtitle, sealCx, sealCy + 5);

  ctx.font = `500 8px ${MONO}`;
  ctx.fillStyle = "#b89656";
  ctx.fillText("QUOTANEST", sealCx, sealCy + 22);
  ctx.restore();

  // 铭牌盒子（按署名长度自适应宽度，避免较长用户名被截断）
  ctx.font = `500 11.5px ${MONO}`;
  const serialWidth = ctx.measureText(model.serialTag).width;
  const plateW = Math.min(284, Math.max(204, Math.ceil(serialWidth) + 34));
  const plateH = 66;
  const plateX = sealCx - sealR - 18 - plateW;
  const plateY = 57;
  fillStrokeRoundRect(
    ctx,
    plateX,
    plateY,
    plateW,
    plateH,
    10,
    "rgba(24, 21, 16, 0.85)",
    "rgba(218, 178, 108, 0.28)",
    1,
  );
  ctx.save();
  ctx.textAlign = "center";
  ctx.font = `500 11.5px ${MONO}`;
  ctx.fillStyle = "#c9a667";
  ctx.fillText(fitText(ctx, model.serialTag, plateW - 22), plateX + plateW / 2, plateY + 25);
  ctx.restore();
  drawMatchedSerifLine(
    ctx,
    plateX + plateW / 2,
    plateY + 52,
    model.personaTitle,
    16.5,
    600,
    "#efe8d9",
    "center",
    plateW - 20,
  );

  // 3. 五枚成就徽章条
  const badgeY = 176;
  const badgeH = 34;
  let cursorX = padX;
  for (const badge of model.badges) {
    const sym = badgeSymbol(badge.icon);
    ctx.font = `500 12.5px ${SANS}`;
    const textW = ctx.measureText(badge.text).width;
    const pillW = Math.min(textW + 44, LOGICAL_SIZE - padX - cursorX);
    if (pillW < 60) break;

    fillStrokeRoundRect(
      ctx,
      cursorX,
      badgeY,
      pillW,
      badgeH,
      17,
      "rgba(22, 20, 17, 0.92)",
      "rgba(218, 178, 108, 0.16)",
      1,
    );

    // 图标小圆底
    ctx.beginPath();
    ctx.arc(cursorX + 17, badgeY + badgeH / 2, 9, 0, Math.PI * 2);
    ctx.fillStyle = "rgba(218, 178, 108, 0.12)";
    ctx.fill();

    ctx.save();
    ctx.textAlign = "center";
    ctx.font = `600 11px ${SANS}`;
    ctx.fillStyle = "#e6be71";
    ctx.fillText(sym, cursorX + 17, badgeY + badgeH / 2 + 4);
    ctx.restore();

    ctx.font = `500 12.5px ${SANS}`;
    ctx.fillStyle = "#dcd3c2";
    ctx.fillText(fitText(ctx, badge.text, pillW - 42), cursorX + 32, badgeY + 21.5);

    cursorX += pillW + 10;
  }

  // 4. 上方双列主网格（左侧年度总 Token 卡片压缩至与右侧 2×2 小卡严格等高）
  const mainY = 230;
  const smallGap = 14;
  const smallH = 149;
  const topRowH = smallH * 2 + smallGap; // 312px
  const gap = 16;
  const leftW = 444;
  const rightX = padX + leftW + gap;
  const rightW = contentW - leftW - gap;

  const panelBg = "rgba(20, 18, 16, 0.94)";
  const panelBorder = "rgba(255, 245, 224, 0.09)";

  // 4A. 左栏紧凑大卡：年度总 Token 消耗（高 312px，与右侧 2×2 齐平）
  fillStrokeRoundRect(ctx, padX, mainY, leftW, topRowH, 16, panelBg, panelBorder, 1);

  ctx.font = `500 13px ${SANS}`;
  ctx.fillStyle = "#9d9486";
  ctx.fillText("年度总 Token 消耗", padX + 22, mainY + 29);

  // 巨字（数字与中英文单位按真实墨迹底边对齐，纯色暖金，英文字母与汉字等高）
  const heroUnitZhSize = 20;
  const heroUnitLatinSize = matchedLatinSize(ctx, SERIF, SERIF, 500, 500, heroUnitZhSize, "Token");
  const heroUnitParts = model.heroUnit.split(" ").filter(Boolean);
  const heroRuns: TextRun[] = [
    { text: model.heroNumber, font: `700 56px ${SANS}`, fill: "#e6c27a", gapAfter: 9 },
    ...heroUnitParts.map((part, idx) => ({
      text: part,
      font: `500 ${/^[A-Za-z0-9]+$/.test(part) ? heroUnitLatinSize : heroUnitZhSize}px ${SERIF}`,
      fill: "#e6dfd1",
      gapAfter: idx < heroUnitParts.length - 1 ? 5 : 0,
    })),
  ];
  drawBottomAlignedRuns(ctx, padX + 22, mainY + 86, heroRuns);

  // 趣味换算胶囊
  const funY = mainY + 98;
  const funW = leftW - 44;
  fillStrokeRoundRect(ctx, padX + 22, funY, funW, 29, 8, "rgba(29, 26, 22, 0.96)", "rgba(255, 245, 224, 0.08)", 1);
  ctx.font = `400 12px ${SANS}`;
  ctx.fillStyle = "#bdb4a4";
  ctx.fillText(fitText(ctx, model.funComparison, funW - 22), padX + 33, funY + 19);

  // 四色比例条
  const barX = padX + 22;
  const barY = mainY + 140;
  const barW = leftW - 44;
  const barH = 7;
  fillStrokeRoundRect(ctx, barX, barY, barW, barH, 3.5, "rgba(255, 255, 255, 0.06)");

  const segments: [number, string][] = [
    [model.breakdownShares.input, "#5b8ef4"],
    [model.breakdownShares.cacheRead, "#34d399"],
    [model.breakdownShares.output, "#f59e56"],
    [model.breakdownShares.cacheWrite, "#a78bfa"],
  ].filter(([pct]) => (pct as number) > 0) as [number, string][];

  if (segments.length > 0) {
    const segGap = segments.length > 1 ? 3 : 0;
    const availW = Math.max(1, barW - segGap * (segments.length - 1));
    const rawWidths = segments.map(([pct]) => Math.max(4, (availW * pct) / 100));
    const rawSum = rawWidths.reduce((acc, w) => acc + w, 0);
    const scale = rawSum > availW ? availW / rawSum : 1;
    let sx = barX;
    segments.forEach(([, color], idx) => {
      const remaining = barX + barW - sx;
      if (remaining <= 0.5) return;
      const w = idx === segments.length - 1 ? remaining : Math.min(rawWidths[idx] * scale, remaining);
      if (w > 0.5) {
        fillStrokeRoundRect(ctx, sx, barY, w, barH, 3.5, color);
      }
      sx += w + segGap;
    });
  }

  // 2×2 Token 明细
  const rows: [string, string, string, number, number][] = [
    ["#5b8ef4", "输入", model.inputLabel, barX, mainY + 169],
    ["#f59e56", "输出", model.outputLabel, barX + barW / 2 + 12, mainY + 169],
    ["#34d399", "缓存读取", model.cacheReadLabel, barX, mainY + 193],
    ["#a78bfa", "缓存写入", model.cacheWriteLabel, barX + barW / 2 + 12, mainY + 193],
  ];
  const halfColW = barW / 2 - 12;
  for (const [color, label, val, rx, ry] of rows) {
    fillStrokeRoundRect(ctx, rx, ry - 8.5, 8, 8, 2.5, color);
    ctx.font = `400 12.5px ${SANS}`;
    ctx.fillStyle = "#9d9486";
    ctx.fillText(label, rx + 15, ry);
    ctx.save();
    ctx.textAlign = "right";
    ctx.font = `600 13.5px ${SANS}`;
    ctx.fillStyle = "#efe9dc";
    ctx.fillText(val, rx + halfColW, ry);
    ctx.restore();
  }

  // 底部嵌套等效估值卡
  const estX = padX + 20;
  const estY = mainY + 211;
  const estW = leftW - 40;
  const estH = 86;
  fillStrokeRoundRect(ctx, estX, estY, estW, estH, 11, "#1b1711", "rgba(218, 178, 108, 0.28)", 1);

  ctx.font = `400 11.5px ${SANS}`;
  ctx.fillStyle = "#a39887";
  ctx.fillText("等效 API 估值（USD）", estX + 16, estY + 26);

  ctx.font = `700 28px ${SANS}`;
  ctx.fillStyle = "#e6c27a";
  ctx.fillText(model.estimatedCostLabel, estX + 16, estY + 66);

  ctx.save();
  ctx.textAlign = "right";
  ctx.font = `500 12px ${SANS}`;
  ctx.fillStyle = "#3ddba0";
  ctx.fillText(`缓存命中 ${model.cacheHitRatePct}`, estX + estW - 16, estY + 26);
  ctx.fillText(`估算省下 ${model.cacheSavedLabel}`, estX + estW - 16, estY + 47);
  ctx.font = `400 11px ${SANS}`;
  ctx.fillStyle = "#857d70";
  ctx.fillText(
    model.hasUnpricedModels ? "基于本地价目估算（部分未定价）" : "基于本地价目估算",
    estX + estW - 16,
    estY + 68,
  );
  ctx.restore();

  // 4B. 右栏 2×2 核心指标小卡（与左栏严格等高 312px）
  const smallW = (rightW - smallGap) / 2;
  const row2Y = mainY + smallH + smallGap;

  // 小卡 1：并肩天数与连击
  fillStrokeRoundRect(ctx, rightX, mainY, smallW, smallH, 14, panelBg, panelBorder, 1);
  ctx.font = `500 13px ${SANS}`;
  ctx.fillStyle = "#9d9486";
  ctx.fillText("并肩天数与连击", rightX + 20, mainY + 34);

  ctx.font = `700 32px ${SANS}`;
  ctx.fillStyle = "#f4efe4";
  const daysStr = String(model.activeDays);
  ctx.fillText(daysStr, rightX + 20, mainY + 78);
  const daysW = ctx.measureText(daysStr).width;
  ctx.font = `400 15px ${SANS}`;
  ctx.fillStyle = "#a39a8c";
  ctx.fillText(" 天", rightX + 20 + daysW + 2, mainY + 77);

  ctx.font = `400 12.5px ${SANS}`;
  ctx.fillStyle = "#9a9183";
  ctx.fillText("最长连续打卡 ", rightX + 20, mainY + 108);
  const streakPrefixW = ctx.measureText("最长连续打卡 ").width;
  ctx.font = `600 12.5px ${SANS}`;
  ctx.fillStyle = "#e8e1d3";
  ctx.fillText(`${model.longestStreakDays} 天`, rightX + 20 + streakPrefixW, mainY + 108);

  ctx.font = `400 12px ${MONO}`;
  ctx.fillStyle = "#8a8174";
  ctx.fillText(`首次启用 ${model.firstDayLabel}`, rightX + 20, mainY + 130);

  // 小卡 2：对话与交锋
  const card2X = rightX + smallW + smallGap;
  fillStrokeRoundRect(ctx, card2X, mainY, smallW, smallH, 14, panelBg, panelBorder, 1);
  ctx.font = `500 13px ${SANS}`;
  ctx.fillStyle = "#9d9486";
  ctx.fillText("对话与交锋", card2X + 20, mainY + 34);

  ctx.font = `700 32px ${SANS}`;
  ctx.fillStyle = "#f4efe4";
  ctx.fillText(model.sessionCountLabel, card2X + 20, mainY + 78);
  const sessW = ctx.measureText(model.sessionCountLabel).width;
  ctx.font = `400 15px ${SANS}`;
  ctx.fillStyle = "#a39a8c";
  ctx.fillText(" 次", card2X + 20 + sessW + 2, mainY + 77);

  ctx.font = `400 12.5px ${SANS}`;
  ctx.fillStyle = "#9a9183";
  ctx.fillText("共 ", card2X + 20, mainY + 108);
  const gongW = ctx.measureText("共 ").width;
  ctx.font = `600 12.5px ${SANS}`;
  ctx.fillStyle = "#e8e1d3";
  ctx.fillText(`${model.turnCountLabel} 轮`, card2X + 20 + gongW, mainY + 108);
  const turnsW = ctx.measureText(`${model.turnCountLabel} 轮`).width;
  ctx.font = `400 12.5px ${SANS}`;
  ctx.fillStyle = "#9a9183";
  ctx.fillText(" 往返", card2X + 20 + gongW + turnsW, mainY + 108);

  ctx.fillText(`平均每次 ${model.avgTurnsPerSessionLabel} 轮`, card2X + 20, mainY + 130);

  // 小卡 3：夜战与作息峰值
  fillStrokeRoundRect(ctx, rightX, row2Y, smallW, smallH, 14, panelBg, panelBorder, 1);
  ctx.font = `500 13px ${SANS}`;
  ctx.fillStyle = "#9d9486";
  ctx.fillText("夜战与作息峰值", rightX + 20, row2Y + 34);

  let nx = rightX + 20;
  ctx.font = `700 30px ${SANS}`;
  ctx.fillStyle = "#f4efe4";
  const allNightStr = String(model.allNighterCount);
  ctx.fillText(allNightStr, nx, row2Y + 78);
  nx += ctx.measureText(allNightStr).width + 4;

  ctx.font = `400 13.5px ${SANS}`;
  ctx.fillStyle = "#a39a8c";
  ctx.fillText("通宵 · 连熬 ", nx, row2Y + 77);
  nx += ctx.measureText("通宵 · 连熬 ").width;

  ctx.font = `700 26px ${SANS}`;
  ctx.fillStyle = "#f4efe4";
  const streakNightStr = String(model.longestLateNightStreak);
  ctx.fillText(streakNightStr, nx, row2Y + 78);
  nx += ctx.measureText(streakNightStr).width + 3;

  ctx.font = `400 13.5px ${SANS}`;
  ctx.fillStyle = "#a39a8c";
  ctx.fillText("夜", nx, row2Y + 77);

  ctx.font = `400 12px ${SANS}`;
  ctx.fillStyle = "#9a9183";
  ctx.fillText("00–05h 占 ", rightX + 20, row2Y + 108);
  const latePrefixW = ctx.measureText("00–05h 占 ").width;
  ctx.font = `600 12px ${SANS}`;
  ctx.fillStyle = "#e8e1d3";
  ctx.fillText(model.lateNightShareLabel, rightX + 20 + latePrefixW, row2Y + 108);

  ctx.font = `400 12px ${SANS}`;
  ctx.fillStyle = "#9a9183";
  ctx.fillText(`峰值时段 ${model.peakHourLabel}`, rightX + 20, row2Y + 130);

  // 24h 迷你曲线图（小卡 3 右下）
  const sparkX = rightX + smallW - 108;
  const sparkY = row2Y + 95;
  const sparkW = 90;
  const sparkH = 34;
  const pts = model.hourlyNormalized.map((v, i) => ({
    x: sparkX + (i / 23) * sparkW,
    y: sparkY + sparkH - Math.max(0.06, v) * sparkH,
  }));
  if (pts.length === 24) {
    ctx.save();
    ctx.beginPath();
    ctx.moveTo(pts[0].x, sparkY + sparkH);
    for (const pt of pts) ctx.lineTo(pt.x, pt.y);
    ctx.lineTo(pts[23].x, sparkY + sparkH);
    ctx.closePath();
    ctx.fillStyle = "rgba(230, 194, 122, 0.14)";
    ctx.fill();

    ctx.beginPath();
    ctx.moveTo(pts[0].x, pts[0].y);
    for (let i = 1; i < pts.length; i++) ctx.lineTo(pts[i].x, pts[i].y);
    ctx.strokeStyle = "#e6c27a";
    ctx.lineWidth = 1.6;
    ctx.stroke();

    const peakPt = pts[model.peakHourIndex] ?? pts[0];
    ctx.fillStyle = "#e6c27a";
    ctx.shadowColor = "rgba(247, 223, 157, 0.9)";
    ctx.shadowBlur = 6;
    ctx.beginPath();
    ctx.arc(peakPt.x, peakPt.y, 3, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }

  // 小卡 4：巅峰与最长专注
  fillStrokeRoundRect(ctx, card2X, row2Y, smallW, smallH, 14, panelBg, panelBorder, 1);
  ctx.font = `500 13px ${SANS}`;
  ctx.fillStyle = "#9d9486";
  ctx.fillText("巅峰与最长专注", card2X + 20, row2Y + 34);

  ctx.font = `700 32px ${SANS}`;
  ctx.fillStyle = "#f4efe4";
  ctx.fillText(model.longestFocusValue, card2X + 20, row2Y + 78);
  const focusW = ctx.measureText(model.longestFocusValue).width;
  ctx.font = `400 15px ${SANS}`;
  ctx.fillStyle = "#a39a8c";
  ctx.fillText(` ${model.longestFocusUnit}`, card2X + 20 + focusW + 2, row2Y + 77);

  ctx.font = `400 12px ${MONO}`;
  ctx.fillStyle = "#9a9183";
  ctx.fillText(fitText(ctx, model.longestFocusWindowLabel, smallW - 36), card2X + 20, row2Y + 108);

  ctx.font = `400 12.5px ${SANS}`;
  ctx.fillStyle = "#9a9183";
  ctx.fillText("巅峰单日 ", card2X + 20, row2Y + 130);
  const peakPrefixW = ctx.measureText("巅峰单日 ").width;
  ctx.font = `600 12.5px ${SANS}`;
  ctx.fillStyle = "#e8e1d3";
  ctx.fillText(fitText(ctx, model.peakDayTokensLabel, smallW - 36 - peakPrefixW), card2X + 20 + peakPrefixW, row2Y + 130);

  // 4.5 独立整行全宽卡片：年度搭档 · 最偏爱 Agent 与模型用量占比
  const partnerY = mainY + topRowH + 16;
  const partnerH = 158;
  fillStrokeRoundRect(ctx, padX, partnerY, contentW, partnerH, 16, panelBg, panelBorder, 1);

  ctx.font = `500 13.5px ${SANS}`;
  ctx.fillStyle = "#9d9486";
  ctx.fillText("年度搭档 · 最偏爱 Agent 与模型用量占比", padX + 22, partnerY + 30);

  // 左侧 Agent 水平占比条（宽裕整洁）
  const leftColW = 344;
  const displayVendors = model.vendors.slice(0, 4);
  const vendorRowStep = displayVendors.length >= 4 ? 25 : 30;
  const vendorStartY = partnerY + (displayVendors.length >= 4 ? 61 : 70);
  const trackX = padX + 122;
  const trackW = leftColW - 144;
  displayVendors.forEach((v, index) => {
    const vy = vendorStartY + index * vendorRowStep;
    ctx.beginPath();
    ctx.arc(padX + 26, vy - 4, 3.8, 0, Math.PI * 2);
    ctx.fillStyle = v.color;
    ctx.fill();

    ctx.font = `500 13px ${SANS}`;
    ctx.fillStyle = "#e6dfd1";
    ctx.fillText(fitText(ctx, v.name, 82), padX + 36, vy);

    fillStrokeRoundRect(ctx, trackX, vy - 7.5, trackW, 7, 3.5, "rgba(255, 255, 255, 0.06)");
    const filledW = Math.max(6, (trackW * Math.min(100, v.sharePct)) / 100);
    fillStrokeRoundRect(ctx, trackX, vy - 7.5, filledW, 7, 3.5, v.color);

    ctx.save();
    ctx.textAlign = "right";
    ctx.font = `500 12.5px ${MONO}`;
    ctx.fillStyle = "#c8c0b1";
    ctx.fillText(`${v.sharePct}%`, padX + leftColW + 22, vy);
    ctx.restore();
  });

  // 中间竖细分隔线
  const dividerX = padX + leftColW + 42;
  ctx.save();
  ctx.beginPath();
  ctx.moveTo(dividerX, partnerY + 42);
  ctx.lineTo(dividerX, partnerY + partnerH - 18);
  ctx.strokeStyle = "rgba(255, 245, 224, 0.08)";
  ctx.lineWidth = 1;
  ctx.stroke();
  ctx.restore();

  // 右侧大号模型环形图 + 两列宽敞图例（最多 Top 9 + 其他共 10 项，模型全名完整不截断）
  const shares = model.modelShares.slice(0, 10);
  const ringCx = dividerX + 68;
  const ringCy = partnerY + 95;
  const ringR = 42;
  const ringLineW = 12;

  ctx.save();
  ctx.beginPath();
  ctx.arc(ringCx, ringCy, ringR, 0, Math.PI * 2);
  ctx.strokeStyle = "rgba(255, 255, 255, 0.06)";
  ctx.lineWidth = ringLineW;
  ctx.stroke();

  if (shares.length > 0) {
    let startAngle = -Math.PI / 2;
    const gapAngle = shares.length > 6 ? 0.03 : shares.length > 1 ? 0.05 : 0;
    for (const item of shares) {
      const sweep = (Math.max(0.5, item.sharePct) / 100) * Math.PI * 2;
      const drawSweep = Math.max(0.025, sweep - gapAngle);
      ctx.beginPath();
      ctx.arc(ringCx, ringCy, ringR, startAngle, startAngle + drawSweep);
      ctx.strokeStyle = item.color;
      ctx.lineWidth = ringLineW;
      ctx.lineCap = "butt";
      ctx.stroke();
      startAngle += sweep;
    }

    ctx.textAlign = "center";
    ctx.font = `700 17px ${SANS}`;
    ctx.fillStyle = "#f2ece0";
    ctx.fillText(`${Math.round(shares[0].sharePct)}%`, ringCx, ringCy + 3);
    ctx.font = `400 10.5px ${SANS}`;
    ctx.fillStyle = "#9a9183";
    ctx.fillText("主力", ringCx, ringCy + 18);
  }
  ctx.restore();

  // 两列模型图例（最多 10 项，按行优先排列与界面完全一致，垂直居中贴合环形图）
  const legendStartX = ringCx + ringR + 26;
  const legendAreaW = padX + contentW - 22 - legendStartX;
  const colGap = 20;
  const colW = (legendAreaW - colGap) / 2;
  const totalRows = Math.max(1, Math.ceil(shares.length / 2));
  const legendStep = totalRows >= 5 ? 21 : totalRows === 4 ? 25 : 29;
  const legendSpanH = (totalRows - 1) * legendStep;
  const legendTopY = ringCy - legendSpanH / 2 + 4;
  const legendFontSize = totalRows >= 5 ? 11.5 : 12.5;

  shares.forEach((item, idx) => {
    const row = Math.floor(idx / 2);
    const col = idx % 2;
    const lx = legendStartX + col * (colW + colGap);
    const ly = legendTopY + row * legendStep;
    const pctRight = lx + colW;
    const nameMaxW = Math.max(60, colW - 56);

    fillStrokeRoundRect(ctx, lx, ly - 8, 7, 7, 2, item.color);
    ctx.font = `500 ${legendFontSize}px ${SANS}`;
    ctx.fillStyle = "#dfd7c8";
    ctx.fillText(fitText(ctx, item.name, nameMaxW), lx + 13, ly);

    ctx.save();
    ctx.textAlign = "right";
    ctx.font = `500 ${legendFontSize - 0.5}px ${MONO}`;
    ctx.fillStyle = "#c8c0b1";
    ctx.fillText(`${item.sharePct}%`, pctRight, ly);
    ctx.restore();
  });

  // 4.8 月度模型演进宽卡（1–6 月左列，7–12 月右列，100% 堆叠比例条 + 主力模型占比）
  const monthlyY = partnerY + partnerH + 16;
  const monthlyH = 198;
  fillStrokeRoundRect(ctx, padX, monthlyY, contentW, monthlyH, 16, panelBg, panelBorder, 1);

  ctx.font = `500 13.5px ${SANS}`;
  ctx.fillStyle = "#9d9486";
  ctx.fillText("月度模型演进 · 各月主力模型占比", padX + 22, monthlyY + 30);

  ctx.save();
  ctx.textAlign = "right";
  ctx.font = `400 11.5px ${MONO}`;
  ctx.fillStyle = "#8a8174";
  ctx.fillText("100% 占比分布", padX + contentW - 22, monthlyY + 29);
  ctx.restore();

  const mColGap = 32;
  const mColW = (contentW - 44 - mColGap) / 2;
  const mStartY = monthlyY + 56;
  const mRowStep = 24;

  model.monthlyEvolution.forEach((item, idx) => {
    const col = idx < 6 ? 0 : 1;
    const row = idx % 6;
    const rx = padX + 22 + col * (mColW + mColGap);
    const ry = mStartY + row * mRowStep;

    ctx.font = `500 12px ${MONO}`;
    ctx.fillStyle = item.active ? "#a9a091" : "#5e584e";
    ctx.fillText(item.label, rx, ry);

    const barX = rx + 36;
    const barW = 192;
    const barY = ry - 7.5;
    const barH = 7;
    fillStrokeRoundRect(ctx, barX, barY, barW, barH, 3.5, "rgba(255, 255, 255, 0.05)");

    if (item.active && item.segments.length > 0) {
      ctx.save();
      roundRectPath(ctx, barX, barY, barW, barH, 3.5);
      ctx.clip();
      let segX = barX;
      const segTotal = Math.max(
        1,
        item.segments.reduce((acc, s) => acc + s.sharePct, 0),
      );
      item.segments.forEach((seg, sIdx) => {
        if (seg.sharePct < 0.4) return;
        const w =
          sIdx === item.segments.length - 1
            ? Math.max(0, barX + barW - segX)
            : Math.max(2, (seg.sharePct / segTotal) * barW);
        ctx.fillStyle = seg.color;
        ctx.fillRect(segX, barY, Math.max(1, w - (sIdx < item.segments.length - 1 ? 1 : 0)), barH);
        segX += w;
      });
      ctx.restore();
    }

    const nameX = barX + barW + 14;
    const pctRight = rx + mColW;
    if (item.active && item.topModel) {
      fillStrokeRoundRect(ctx, nameX, ry - 7.5, 6.5, 6.5, 2, item.topModelColor);
      ctx.font = `500 12px ${SANS}`;
      ctx.fillStyle = "#dfd7c8";
      ctx.fillText(fitText(ctx, item.topModel, Math.max(60, pctRight - nameX - 52)), nameX + 12, ry);

      ctx.save();
      ctx.textAlign = "right";
      ctx.font = `500 12px ${MONO}`;
      ctx.fillStyle = "#c8c0b1";
      ctx.fillText(`${item.topModelSharePct}%`, pctRight, ry);
      ctx.restore();
    } else {
      ctx.font = `400 12px ${MONO}`;
      ctx.fillStyle = "#5e584e";
      ctx.fillText("—", nameX, ry);
    }
  });

  // 5. 全年热力图宽卡
  const heatY = monthlyY + monthlyH + 16;
  const heatH = 210;
  fillStrokeRoundRect(ctx, padX, heatY, contentW, heatH, 16, panelBg, panelBorder, 1);

  ctx.font = `500 14px ${SANS}`;
  ctx.fillStyle = "#e6dfd1";
  ctx.fillText(model.heatmapTitle, padX + 22, heatY + 34);

  // 右上图例
  const legendRight = padX + contentW - 22;
  ctx.save();
  ctx.textAlign = "right";
  ctx.font = `400 12px ${SANS}`;
  ctx.fillStyle = "#8a8174";
  ctx.fillText("巅峰日", legendRight, heatY + 33);
  const peakTextW = ctx.measureText("巅峰日").width;
  let lx = legendRight - peakTextW - 18;
  const legendLevels: (0 | 1 | 2 | 3 | 4 | 5)[] = [5, 4, 3, 2, 1, 0];
  for (const lv of legendLevels) {
    fillStrokeRoundRect(ctx, lx, heatY + 23, 10, 10, 2.5, HEATMAP_COLORS[lv]);
    lx -= 14;
  }
  ctx.font = `400 12px ${SANS}`;
  ctx.fillStyle = "#8a8174";
  ctx.fillText("低", lx + 6, heatY + 33);
  ctx.restore();

  // 7 × N 点阵网格
  const gridX = padX + 22;
  const gridY = heatY + 52;
  const gridW = contentW - 44;
  const gridH = heatH - 72;
  const cols = Math.max(1, model.heatmapWeeks);
  const rowsCount = 7;
  const cellGap = cols > 45 ? 4 : 5;
  const cellW = (gridW - cellGap * (cols - 1)) / cols;
  const cellH = (gridH - cellGap * (rowsCount - 1)) / rowsCount;
  const cellSize = Math.min(cellW, cellH);
  const totalGridW = cellSize * cols + cellGap * (cols - 1);
  const totalGridH = cellSize * rowsCount + cellGap * (rowsCount - 1);
  const offsetX = gridX + (gridW - totalGridW) / 2;
  const offsetY = gridY + (gridH - totalGridH) / 2;

  for (let i = 0; i < model.heatmapCells.length; i++) {
    const cell = model.heatmapCells[i];
    const col = Math.floor(i / 7);
    const row = i % 7;
    const cx = offsetX + col * (cellSize + cellGap);
    const cy = offsetY + row * (cellSize + cellGap);
    if (cell.outside) {
      fillStrokeRoundRect(ctx, cx, cy, cellSize, cellSize, 3, "rgba(255, 255, 255, 0.025)");
      continue;
    }
    ctx.save();
    if (cell.level === 5) {
      ctx.shadowColor = "rgba(245, 212, 138, 0.72)";
      ctx.shadowBlur = 7;
    }
    fillStrokeRoundRect(ctx, cx, cy, cellSize, cellSize, 3, HEATMAP_COLORS[cell.level]);
    ctx.restore();
  }

  // 6. 底部 Footer
  const footerLineY = heatY + heatH + 26;
  ctx.save();
  ctx.beginPath();
  ctx.setLineDash([4, 4]);
  ctx.moveTo(padX, footerLineY);
  ctx.lineTo(padX + contentW, footerLineY);
  ctx.strokeStyle = "rgba(218, 178, 108, 0.16)";
  ctx.lineWidth = 1;
  ctx.stroke();
  ctx.restore();

  ctx.font = `400 17.5px ${SERIF}`;
  const openQuoteIndent = model.quoteLine1.startsWith("“") ? ctx.measureText("“").width : 0;
  drawMatchedSerifLine(ctx, padX, footerLineY + 40, model.quoteLine1, 17.5, 400, "#e0d8c8", "left", 660);
  drawMatchedSerifLine(
    ctx,
    padX + openQuoteIndent,
    footerLineY + 70,
    model.quoteLine2,
    17.5,
    400,
    "#e0d8c8",
    "left",
    660 - openQuoteIndent,
  );

  ctx.save();
  ctx.textAlign = "right";
  ctx.font = `600 13.5px ${MONO}`;
  ctx.fillStyle = "#c9a667";
  ctx.fillText(`QUOTANEST  ·  ${model.year}`, padX + contentW, footerLineY + 35);
  ctx.font = `400 12px ${SANS}`;
  ctx.fillStyle = "#8a8174";
  ctx.fillText(model.footerMeta, padX + contentW, footerLineY + 57);
  ctx.font = `400 11.5px ${SANS}`;
  ctx.fillStyle = "#6c655a";
  ctx.fillText("不含对话正文与项目路径", padX + contentW, footerLineY + 76);
  ctx.restore();

  const dataUrl = canvas.toDataURL("image/png");
  return dataUrl.replace(/^data:image\/png;base64,/, "");
}
