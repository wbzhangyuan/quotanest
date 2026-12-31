import type { DisplayRule } from "$protocol/DisplayRule";
import type { DesktopSettings } from "$protocol/DesktopSettings";

type Patch = Partial<Pick<DisplayRule, "textWarning" | "messagePush" | "warningPercent" | "messagePushIntervalMinutes" | "quotaFetchIntervalSeconds">>;
type Edit = { fallback: DisplayRule; patch: Patch; resolve: (saved: boolean) => void };

/** 按字段排队，后续操作基于最近成功值合并，失败项不会被下一次保存带回。 */
export function ruleSaveQueue(options: {
  read: () => DisplayRule[];
  write: (rules: DisplayRule[]) => Promise<DesktopSettings>;
  saved: (settings: DesktopSettings) => void;
  changed: (draft: DisplayRule[] | null) => void;
  failed: (cause: unknown) => void;
}) {
  const pending: Edit[] = [];
  let confirmed: DisplayRule[] = [];
  let running = false;
  function apply(rules: DisplayRule[], edit: Edit): DisplayRule[] {
    const matches = (rule: DisplayRule) => rule.vendor === edit.fallback.vendor && rule.accountKey === edit.fallback.accountKey;
    const current = rules.find(matches) ?? edit.fallback;
    return [...rules.filter(rule => !matches(rule)), { ...current, email: edit.fallback.email, ...edit.patch }];
  }
  const publish = () => options.changed(pending.length ? pending.reduce(apply, confirmed) : null);
  async function drain() {
    running = true;
    while (pending.length) {
      const edit = pending[0];
      let success = false;
      try {
        const result = await options.write(apply(confirmed, edit));
        confirmed = result.preferences.displayRules;
        options.saved(result);
        success = true;
      } catch (cause) { options.failed(cause); }
      pending.shift();
      publish();
      edit.resolve(success);
    }
    running = false;
  }
  return {
    enqueue(fallback: DisplayRule, patch: Patch): Promise<boolean> {
      if (!running) confirmed = options.read();
      const result = new Promise<boolean>(resolve => pending.push({ fallback, patch, resolve }));
      publish();
      if (!running) void drain();
      return result;
    },
  };
}
