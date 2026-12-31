/** 容量保留一位小数；缺失值与真实零分开显示。 */
export function memoryText(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return "—";
  const mb = bytes / 1024 ** 2;
  const value = mb >= 1024 ? mb / 1024 : mb;
  return `${new Intl.NumberFormat("zh-CN", { maximumFractionDigits: 1 }).format(value)} ${mb >= 1024 ? "GB" : "MB"}`;
}
