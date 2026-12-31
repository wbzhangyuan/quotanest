// `display-rules.ts` 的单测：规则页账号列表的来源与显示名、当前账号取规则与阈值。

import { describe, expect, it } from "vitest";

import type { AccountInfo } from "$protocol/AccountInfo";
import type { DesktopPreferences } from "$protocol/DesktopPreferences";
import type { DisplayRule } from "$protocol/DisplayRule";

import { ruleAccountName, ruleAccounts, ruleRowKeys, ruleThresholds } from "./display-rules";

function account(vendor: string, key: string, email: string | null): AccountInfo {
  return { vendor, key, plan: null, email, observedAt: "2026-09-23T00:00:00.000000Z", isCurrent: true };
}

function rule(vendor: string, accountKey: string | null, email: string | null, extra: Partial<DisplayRule> = {}): DisplayRule {
  return { vendor, accountKey, email, menuBar: true, popover: true, textWarning: true, messagePush: false, warningPercent: 20, messagePushIntervalMinutes: null, quotaFetchIntervalSeconds: null, ...extra };
}

describe("ruleAccounts", () => {
  it("账号列表 = 当前账号 ∪ 已保存规则的账号，去重且历史账号显示邮箱", () => {
    const current = [account("codex", "k-current", "now@example.com"), account("claude", "k-both", "both-new@example.com")];
    const rules = [
      rule("codex", "k-history", "old@example.com"),
      rule("claude", "k-both", "both-old@example.com"),
      rule("claude", "abcdef0123456789", null),
      rule("codex", null, null),
    ];
    const list = ruleAccounts(current, rules);
    expect(list.map(item => [item.vendor, item.key, ruleAccountName(item)])).toEqual([
      ["claude", "abcdef0123456789", "abcdef01"],
      ["claude", "k-both", "both-new@example.com"],
      ["codex", "k-current", "now@example.com"],
      ["codex", "k-history", "old@example.com"],
    ]);
  });

  it("报告里的当前账号没有邮箱时沿用规则里存下的邮箱", () => {
    const list = ruleAccounts([account("codex", "k1", null)], [rule("codex", "k1", "saved@example.com")]);
    expect(list).toEqual([{ vendor: "codex", key: "k1", email: "saved@example.com" }]);
  });
});

describe("ruleRowKeys", () => {
  it("厂商有历史规则账号，但报告里没有它的当前账号时，仍然补一行 accountKey=null", () => {
    const reportAccounts: AccountInfo[] = [account("codex", "k-current", null)];
    // claude 曾经配过规则（k-history），但这次报告里它没有当前账号。
    const accounts = ruleAccounts(reportAccounts, [rule("claude", "k-history", "old@example.com")]);
    const keys = ruleRowKeys(["codex", "claude"], accounts, reportAccounts);
    expect(keys).toEqual([
      { vendor: "claude", accountKey: "k-history" },
      { vendor: "codex", accountKey: "k-current" },
      { vendor: "claude", accountKey: null },
    ]);
  });

  it("厂商有当前账号时不补 accountKey=null 那一行", () => {
    const reportAccounts: AccountInfo[] = [account("codex", "k-current", null)];
    const keys = ruleRowKeys(["codex"], ruleAccounts(reportAccounts, []), reportAccounts);
    expect(keys).toEqual([{ vendor: "codex", accountKey: "k-current" }]);
  });
});

describe("ruleThresholds", () => {
  const preferences = { displayRules: [rule("codex", "k1", null, { warningPercent: 35 }), rule("claude", "k2", null, { textWarning: false })] } as unknown as DesktopPreferences;
  it("当前账号有规则用规则阈值，关闭文字预警只剩 0%，没有规则用全局阈值", () => {
    const accounts = [account("codex", "k1", null), account("claude", "k2", null)];
    expect(ruleThresholds(preferences, accounts, "codex", [20, 0])).toEqual([35, 0]);
    expect(ruleThresholds(preferences, accounts, "claude", [20, 0])).toEqual([0]);
    expect(ruleThresholds(preferences, [account("codex", "other", null)], "codex", [20, 0])).toEqual([20, 0]);
  });
});

import thresholdCases from "../../../../protocol/fixtures/warning-thresholds.json";
it("与 Rust 共用账号预警阈值契约", () => {
  for (const item of thresholdCases) {
    const preferences = { displayRules: item.rule ? [rule("codex", null, null, {
      textWarning: item.rule.enabled, warningPercent: item.rule.percent,
    })] : [] } as unknown as DesktopPreferences;
    expect(ruleThresholds(preferences, [], "codex", item.fallback)).toEqual(item.expected);
  }
});
