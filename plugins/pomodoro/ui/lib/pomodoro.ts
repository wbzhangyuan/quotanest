import type { PomodoroPhase } from "$protocol/PomodoroPhase";
export type { PomodoroPhase };
export const phaseSeconds = (phase: PomodoroPhase) => phase === "focus" ? 25 * 60 : 5 * 60;

/** 用截止时刻计算，弹窗隐藏、后台节流、休眠不会累积 interval 误差。 */
export function remainingSeconds(deadline: number | null, remaining: number, now: number): number {
  return deadline === null ? remaining : Math.max(0, Math.ceil((deadline - now) / 1000));
}
export function countdownLabel(seconds: number): string {
  return `${String(Math.floor(seconds / 60)).padStart(2, "0")}:${String(seconds % 60).padStart(2, "0")}`;
}
