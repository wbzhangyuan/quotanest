import type { DesktopReport } from "$protocol/DesktopReport";
/** 事件与 capability 采用相同的展示边界，不传递会话正文或工作区路径。 */
export function safeReport(value: unknown): DesktopReport | null {
  if (value === null) return null;
  const input = value as DesktopReport;
  const report = input.report;
  return { currentQuotas: input.currentQuotas, menuBarQuotaOptions: input.menuBarQuotaOptions,
    report: { schemaVersion: report.schemaVersion, generatedAt: report.generatedAt, accounts: report.accounts,
      quotas: report.quotas, usage: report.usage, notices: report.notices, sessions: [], turns: [] } };
}
