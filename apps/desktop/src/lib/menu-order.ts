import type { MenuPreview } from "../ipc";

// 与原生摘要位序一致，上传、下载分别占用第 7、8 位，共用一个可移动列。
export const headings = ["Codex", "Claude", "今日 Token", "Fable 周", "CPU", "GPU", "RAM", "网速", "", "Antigravity", "DISK"];
export function shownColumns({ order, mask }: MenuPreview): number[] {
  return order.filter(id => mask & (id === 7 ? 384 : 1 << id));
}

export function moveColumn(preview: MenuPreview, source: number, target: number) {
  const visible = shownColumns(preview);
  const from = visible.indexOf(source);
  const to = visible.indexOf(target);
  if (from < 0 || to < 0 || from === to) return preview.order;
  const positions = new Set(visible);
  visible.splice(from, 1);
  visible.splice(to, 0, source);
  let index = 0;
  return preview.order.map(id => positions.has(id) ? visible[index++] : id);
}
