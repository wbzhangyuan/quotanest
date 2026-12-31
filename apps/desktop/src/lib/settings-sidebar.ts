export const sidebarMinWidth = 180;
export const sidebarWideLimit = 320;
export const sidebarCompactLimit = 184;

export function settingsSidebarLimit(windowWidth: number): number {
  // 未完成首轮测量时先沿用宽窗偏好。
  return windowWidth > 0 && windowWidth < 850 ? sidebarCompactLimit : sidebarWideLimit;
}
