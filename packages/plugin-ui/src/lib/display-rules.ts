import type { AccountInfo } from "$protocol/AccountInfo";
import type { DisplayRule } from "$protocol/DisplayRule";
import type { DesktopPreferences } from "$protocol/DesktopPreferences";

export function currentRule(preferences: DesktopPreferences, accounts: AccountInfo[], vendor: string): DisplayRule | undefined {
  const key = accounts.find(account => account.vendor === vendor && account.isCurrent)?.key ?? null;
  return preferences.displayRules.find(rule => rule.vendor === vendor && rule.accountKey === key);
}

export function ruleThresholds(preferences: DesktopPreferences | null | undefined, accounts: AccountInfo[], vendor: string, fallback: readonly number[]): number[] {
  if (!preferences) return [...fallback];
  const rule = currentRule(preferences, accounts, vendor);
  return rule ? rule.textWarning ? [rule.warningPercent, 0] : [0] : [...fallback];
}

export type RuleAccount = { vendor: string; key: string; email: string | null };

/**
 * 规则页的账号列表：报告里的当前账号 ∪ 已保存规则里的账号，按 (vendor, key) 去重。
 * 仓库不记录用量的账号归属，没配过规则的历史账号不在其中；邮箱优先取报告，报告没有时用规则里存的。
 */
export function ruleAccounts(reportAccounts: readonly AccountInfo[], rules: readonly DisplayRule[]): RuleAccount[] {
  const found = new Map<string, RuleAccount>();
  for (const rule of rules) {
    if (rule.accountKey !== null) found.set(JSON.stringify([rule.vendor, rule.accountKey]), { vendor: rule.vendor, key: rule.accountKey, email: rule.email });
  }
  for (const account of reportAccounts) {
    if (!account.isCurrent) continue;
    const id = JSON.stringify([account.vendor, account.key]);
    found.set(id, { vendor: account.vendor, key: account.key, email: account.email ?? found.get(id)?.email ?? null });
  }
  return [...found.values()].sort((a, b) => a.vendor.localeCompare(b.vendor) || a.key.localeCompare(b.key));
}

/** 账号显示名：邮箱，没有邮箱时取 key 前 8 位。 */
export function ruleAccountName(account: { email: string | null; key: string }): string {
  return account.email ?? account.key.slice(0, 8);
}

export type RuleRowKey = { vendor: string; accountKey: string | null };

/**
 * 规则页要展示的 (vendor, accountKey) 组合：`accounts`（报告当前账号 ∪ 已保存规则的
 * 账号）里的每一个，再加上「探测到但报告里没有当前账号」的厂商各补一行
 * `accountKey: null`。
 *
 * 后一条不能拿 `accounts` 里有没有该厂商的条目来判断——`accounts` 混了历史账号，
 * 一个厂商曾经配过规则、但报告里当前没有它的账号时，`accounts` 仍然「有」这个
 * 厂商，会漏掉「当前账号未知」这一行，用户看不出现在该套用哪条规则。
 * 判断依据必须是报告自己的 `isCurrent` 标记，与 `accounts` 混没混历史账号无关。
 */
export function ruleRowKeys(
  vendors: readonly string[],
  accounts: readonly RuleAccount[],
  reportAccounts: readonly AccountInfo[],
): RuleRowKey[] {
  const currentVendors = new Set(reportAccounts.filter(account => account.isCurrent).map(account => account.vendor));
  const keys: RuleRowKey[] = accounts.map(account => ({ vendor: account.vendor, accountKey: account.key }));
  for (const vendor of vendors) {
    if (!currentVendors.has(vendor)) keys.push({ vendor, accountKey: null });
  }
  return keys;
}
