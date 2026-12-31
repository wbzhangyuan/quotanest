export type TimeRange = "all" | "30d" | "7d";
export type ChartMetric = "sessions" | "calls";
export type DetailTab = "unused" | "used" | "all" | "extras";
export type SkillStatus = "high" | "normal" | "low" | "maint-only" | "unused";

export interface PathEntry {
  id: string;
  label: string;
  kind: "skills" | "logs";
  path: string;
  exists: boolean;
}

export interface SummaryMeta {
  range: TimeRange;
  totalEnabled: number;
  usedEnabled: number;
  unusedEnabled: number;
  usedRate: number;
  pluginTotal: number;
  pluginUnused: number;
  pluginRedundancyRate: number;
  scannedSessions: number;
  agySessions: number;
  codexSessions: number;
  claudeSessions: number;
  totalCalls: number;
  paths: PathEntry[];
}

export interface GroupSummary {
  id: string;
  label: string;
  total: number;
  used: number;
  unused: number;
  rate: number;
  calls: number;
}

export interface SkillRow {
  name: string;
  groupId: string;
  group: string;
  sourceDetail: string | null;
  sessions: number;
  calls: number;
  agy: number;
  codex: number;
  claude: number;
  agyCalls: number;
  codexCalls: number;
  claudeCalls: number;
  maint: number;
  lastUsedAt: string | null;
  status: SkillStatus;
}

export interface SummaryResponse {
  scanning: boolean;
  updatedAt: string | null;
  cacheEntries: number;
  lastError: string | null;
  truncatedExtrasCount?: number;
  meta: SummaryMeta;
  groups: GroupSummary[];
  rows: SkillRow[];
  extras: SkillRow[];
}

export interface PathsResponse {
  paths: PathEntry[];
  dataDirectory: string;
  cachePath: string;
  cacheEntries: number;
  scanning: boolean;
  updatedAt: string | null;
  lastError: string | null;
}

export interface RefreshResult {
  started: boolean;
  scanning: boolean;
}

export const statusLabels: Record<SkillStatus, string> = {
  high: "高频",
  normal: "常规",
  low: "低频",
  "maint-only": "仅维护改动",
  unused: "零调用",
};

export function formatDateTime(iso: string | null, timeZone: string | null): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "—";
  try {
    return new Intl.DateTimeFormat("zh-CN", {
      timeZone: timeZone || undefined,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    }).format(date);
  } catch {
    return date.toISOString().slice(0, 16).replace("T", " ");
  }
}

export function formatShortDate(iso: string | null, timeZone: string | null): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "—";
  try {
    return new Intl.DateTimeFormat("zh-CN", {
      timeZone: timeZone || undefined,
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    }).format(date);
  } catch {
    return date.toISOString().slice(5, 16).replace("T", " ");
  }
}

function escapeCsvCell(value: string | number | null | undefined): string {
  const text = value == null ? "" : String(value);
  if (/[",\r\n]/.test(text)) {
    return `"${text.replace(/"/g, '""')}"`;
  }
  return text;
}

export function buildCsv(rows: SkillRow[], timeZone: string | null): string {
  const header = [
    "Skill 名称",
    "来源分组",
    "子来源",
    "状态",
    "触发会话",
    "总读取次数",
    "AGY 会话",
    "Codex 会话",
    "Claude 会话",
    "AGY 读取",
    "Codex 读取",
    "Claude 读取",
    "维护会话",
    "最近调用",
  ];
  const lines = [header.map(escapeCsvCell).join(",")];
  for (const row of rows) {
    lines.push(
      [
        row.name,
        row.group,
        row.sourceDetail ?? "",
        statusLabels[row.status] ?? row.status,
        row.sessions,
        row.calls,
        row.agy,
        row.codex,
        row.claude,
        row.agyCalls,
        row.codexCalls,
        row.claudeCalls,
        row.maint,
        row.lastUsedAt ? formatDateTime(row.lastUsedAt, timeZone) : "",
      ]
        .map(escapeCsvCell)
        .join(","),
    );
  }
  return "\uFEFF" + lines.join("\r\n");
}
