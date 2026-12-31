/** 事件优先于初始快照；迟到的成功、失败和卸载后的结果都不得覆盖界面。 */
export function initialSnapshot<T>(apply: (value: T) => void) {
  let version = 0;
  let disposed = false;
  return {
    accept(value: T) {
      if (disposed) return;
      version++;
      apply(value);
    },
    async load(read: () => Promise<T>, fail?: (cause: unknown) => void) {
      if (disposed || version !== 0) return;
      const request = ++version;
      try {
        const value = await read();
        if (!disposed && version === request) apply(value);
      } catch (cause) {
        if (!disposed && version === request) fail?.(cause);
      }
    },
    dispose() { disposed = true; },
  };
}
