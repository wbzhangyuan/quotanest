import '../apps/desktop/src/app.css';
import { mount, unmount } from 'svelte';
import { safeReport } from '../apps/desktop/src/lib/plugin-capabilities';
import type { DesktopStatus } from '../protocol/ts/DesktopStatus';
import { defaultCalendarPreferences } from '../packages/plugin-ui/src/lib/calendar-display';
const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value));
const qa = window as any;
const options = new URLSearchParams(location.search);
const quotaScenario = options.has('quotaScenario');
const quotaKey = 'isolated-quota-fetch-enabled';
const callbacks = new Map<number, Function>();
const listeners = new Map<number, { event: string; handler: number }>();
let counter = 0;
const errors: string[] = [];
window.addEventListener('error', e => errors.push(e.message));
window.addEventListener('unhandledrejection', e => errors.push(String(e.reason)));
const settings = {
  preferences: { quotaFetchEnabled: !quotaScenario || sessionStorage.getItem(quotaKey) !== 'false', messagePushEnabled: false, messagePushIntervalMinutes: 5, warningQuotaPercent: 20,
    displayRules: options.has('rules') ? ['codex', 'antigravity'].map(vendor => ({
      vendor, accountKey: null, email: null, menuBar: false, popover: true, textWarning: true, messagePush: false,
      warningPercent: 20, messagePushIntervalMinutes: null, quotaFetchIntervalSeconds: null,
    })) : [], timeZone: 'Asia/Taipei', menuBarSummary: true, menuBarQuotaPeriod: 'fiveHour', menuBarQuotaPeriods: null,
    menuBarItems: { codex: true, claude: true, claudeFable: true, antigravity: false, todayTokens: true }, menuBarSystemItems: { cpu: true, gpu: true, ram: true, disk: false, upload: true, download: true }, menuBarNetworkLengths: { upload: 3, download: 3 }, menuBarItemSpacing: 12,
    popoverItems: { codex: true, claude: true, claudeFable: true, antigravity: true, todayTokens: true, pomodoro: true, calendar: true },
    dashboardItems: { codex: true, claude: true, antigravity: true }, calendar: clone(defaultCalendarPreferences),
    notch: { alwaysHide: false, doubleClickHide: false, windowAlwaysOnTop: false, showMenuBarIcon: true, showDockIcon: false, launchAtLogin: false, showWindowOnLaunch: false }, widgets: {} },
  menuBarSupported: true, widgetBridgeError: null, preferencesError: null,
};
const nativeStatus = { platformSupported: true, supported: true, hidden: false, canSwitch: true, displayName: '隔离显示器', currentMode: '1512 × 982', targetMode: '1512 × 945', launchAtLogin: false, loginRequiresApproval: false, error: null };
const nowIso = new Date().toISOString();
const demoAgents = [
  { vendor: 'codex', displayName: 'Codex', detected: true },
  { vendor: 'claude', displayName: 'Claude Code', detected: true },
  { vendor: 'antigravity', displayName: 'Antigravity', detected: true },
];
const demoQuotas = [
  { id: 'codex:five_hour', vendor: 'codex', label: '5 小时', remainingPct: 78, observedAt: nowIso, resetAt: new Date(Date.now() + 3 * 3600_000).toISOString(), windowDuration: 18000, accountKey: null, modelFamily: null },
  { id: 'codex:weekly', vendor: 'codex', label: '本周', remainingPct: 64, observedAt: nowIso, resetAt: new Date(Date.now() + 4 * 86400_000).toISOString(), windowDuration: 604800, accountKey: null, modelFamily: null },
  { id: 'claude:five_hour', vendor: 'claude', label: '5 小时', remainingPct: 86, observedAt: nowIso, resetAt: new Date(Date.now() + 4 * 3600_000).toISOString(), windowDuration: 18000, accountKey: null, modelFamily: null },
  { id: 'antigravity:five_hour', vendor: 'antigravity', label: '5 小时', remainingPct: 92, observedAt: nowIso, resetAt: new Date(Date.now() + 4.5 * 3600_000).toISOString(), windowDuration: 18000, accountKey: null, modelFamily: null },
];
const demoUsage = [
  { start: nowIso, vendor: 'codex', model: 'gpt-5', input: 420_000, output: 86_000, cacheRead: 3_180_000, cacheWrite: 120_000 },
  { start: nowIso, vendor: 'claude', model: 'claude-sonnet-4-5-20250929', input: 240_000, output: 52_000, cacheRead: 1_960_000, cacheWrite: 90_000 },
  { start: nowIso, vendor: 'antigravity', model: 'gemini-2.5-pro', input: 180_000, output: 41_000, cacheRead: 1_420_000, cacheWrite: 40_000 },
];
const report = { report: { schemaVersion: '1.0.0', generatedAt: nowIso, accounts: [], quotas: demoQuotas, usage: demoUsage, notices: {}, sessions: [{ title: 'PRIVATE_SESSION', workspace: '/PRIVATE_WORKSPACE' }], turns: [{ content: 'PRIVATE_MESSAGE' }] }, currentQuotas: { codex: demoQuotas.slice(0, 2), claude: demoQuotas.slice(2, 3), antigravity: demoQuotas.slice(3, 4) }, menuBarQuotaOptions: { codex: ['fiveHour', 'weekly'], claude: ['fiveHour'], antigravity: ['fiveHour', 'weekly'] } };
const status: DesktopStatus = { serverName: 'Demo-Workstation', runtime: { started: true, agents: demoAgents, quotaThresholds: [20, 5], staleAfterSeconds: 60 } };
if (quotaScenario) {
  status.runtime.agents = [
    { vendor: 'codex', displayName: 'Codex', detected: true },
    { vendor: 'claude', displayName: 'Claude Code', detected: true },
    { vendor: 'antigravity', displayName: 'Antigravity', detected: true },
  ];
  const windows = status.runtime.agents.map(({ vendor }) => ({
    id: vendor + ':five_hour', vendor, label: '5 小时', remainingPct: 73,
    observedAt: new Date().toISOString(), resetAt: null, windowDuration: null,
    accountKey: null, modelFamily: null,
  }));
  Object.assign(report.report, { quotas: windows, notices: { codex: '余额查询失败（回归夹具）' } });
  report.currentQuotas = Object.fromEntries(windows.map(window => [window.vendor, [window]]));
}
const timer = { phase: 'focus', remainingMs: 1500000, completed: false, active: null, records: [], recordCount: 0 };
const memory = { ram: 68.4, swapUsedBytes: 1.5 * 1024 ** 3, programs: [
  { name: 'Browser', bytes: 2.4 * 1024 ** 3 }, { name: 'Codex', bytes: 1.2 * 1024 ** 3 },
  { name: 'Dev Studio', bytes: 800 * 1024 ** 2 }, { name: 'Terminal', bytes: 420 * 1024 ** 2 },
  { name: 'QuotaNest', bytes: 180 * 1024 ** 2 },
] };
const plugins = await Promise.all(['pomodoro', 'calendar', 'usage', 'system', 'notch', 'skill-usage'].map(async id => ({ id, manifest: await (await fetch(`/qa-bundle/${id}/plugin.json`)).json(), enabled: options.has('allPlugins') ? true : id === 'usage', running: false, error: null, digest: 'qa-' + id })));
function emit(event: string, payload: unknown) { for (const [id, item] of listeners) if (item.event === event) callbacks.get(item.handler)?.({ event, id, payload: clone(payload) }); }
function requirePermission(id: string, permission: string) {
  const plugin = plugins.find(p => p.id === id);
  if (!plugin?.enabled || !plugin.manifest.permissions.includes(permission)) throw Error('插件未声明权限：' + permission);
}
const calls: { id: string; method: string; params: any }[] = [];
let failNext: boolean | string = false;
let failPlugins = options.has('failPlugins');
async function savingDelay() {
  if (options.has('slowSave')) await new Promise(resolve => setTimeout(resolve, 500));
}
async function invoke(command: string, args: any = {}) {
  if (command === 'plugin:event|listen') { const id = ++counter; listeners.set(id, args); return id; }
  if (command === 'plugin:event|unlisten') { listeners.delete(args.eventId); return; }
  if (command === 'desktop_settings') { if (new URLSearchParams(location.search).has('failPreferences') && !qa.preferencesRetried) { qa.preferencesRetried = true; throw Error('隔离偏好读取失败'); } return clone(settings); }
  if (command === 'notch_status') return clone(nativeStatus);
  if (command === 'open_reference_repository') {
    calls.push({ id: 'host', method: command, params: args });
    if (failNext === true || failNext === command) { failNext = false; throw Error('无法打开默认浏览器'); }
    return;
  }
  if (command === 'set_application_behavior') {
    calls.push({ id: 'host', method: command, params: args });
    if (failNext === true || failNext === command) { failNext = false; throw Error('隔离保存失败'); }
    if (!['windowAlwaysOnTop','showMenuBarIcon','showDockIcon','launchAtLogin','showWindowOnLaunch'].includes(args.key)) throw Error('不支持的应用行为设置');
    (settings.preferences.notch as any)[args.key] = args.enabled;
    if (args.key === 'launchAtLogin') nativeStatus.launchAtLogin = args.enabled;
    emit('desktop-settings', settings); return clone(settings);
  }
  if (command === 'status') return status;
  if (command === 'report_snapshot') return report;
  if (command === 'pending_settings_page') return new URLSearchParams(location.search).get('page');
  if (command === 'plugin_list') {
    if (failPlugins) { failPlugins = false; throw Error('隔离插件列表读取失败'); }
    return options.has('emptyPlugins') ? [] : clone(plugins);
  }
  if (command === 'plugin_inspect' || command === 'plugin_install') {
    calls.push({ id: 'host', method: command, params: { name: args.name, trusted: args.trusted } });
    if (failNext === true || failNext === command) { failNext = false; throw Error('插件安装失败，请重试'); }
    if (!args.name.toLowerCase().endsWith('.qn')) throw Error('请选择 .qn 插件安装包');
    // 只接受实际构建包的完整字节；宿主校验与进程事务由 Rust 集成测试覆盖。
    const digest = async (bytes: Uint8Array) => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes as Uint8Array<ArrayBuffer>))).join(',');
    const selected = await digest(new Uint8Array(args.bytes));
    for (const plugin of plugins) {
      const bytes = new Uint8Array(await (await fetch(`/qa-package/${plugin.id}.qn`)).arrayBuffer());
      if (await digest(bytes) !== selected) continue;
      if (command === 'plugin_inspect') return clone(plugin.manifest);
      if (!args.trusted) throw Error('请确认插件来自您信任的开发者');
      plugin.enabled = true; plugin.running = true;
      emit('plugins-changed', null); return clone(plugins);
    }
    throw Error('插件安装包格式无效');
  }
  if (command === 'plugin_assets') return { javascript: await (await fetch(`/qa-bundle/${args.id}/ui/index.js`)).text(), css: await (await fetch(`/qa-bundle/${args.id}/ui/style.css`)).text() };
  if (command === 'plugin_open_directory' || command === 'plugin_load_directory') {
    calls.push({ id: 'host', method: command, params: args });
    return clone(plugins);
  }
  if (command === 'plugin_set_enabled') { plugins.find(p => p.id === args.id)!.enabled = args.enabled; emit('plugins-changed', null); return plugins; }
  if (command === 'plugin_uninstall') { plugins.splice(plugins.findIndex(p => p.id === args.id), 1); emit('plugins-changed', null); return plugins; }
  if (command === 'plugin_authorize_event') { requirePermission(args.id, ['report', 'status'].includes(args.event) ? 'usage.read' : 'preferences.read'); return; }
  if (command === 'plugin_call') {
    if (args.id === 'skill-usage') {
      const qaPaths = [
        { id: 'agents-skills', label: '本地 Skill (~/.agents/skills)', kind: 'skills', path: '/qa-home/.agents/skills', exists: true },
        { id: 'codex-logs', label: 'Codex 对话日志 (~/.codex/sessions)', kind: 'logs', path: '/qa-home/.codex/sessions', exists: true },
      ];
      if (args.method === 'paths') return { paths: qaPaths, dataDirectory: '/qa-data/skill-usage', cachePath: '/qa-data/skill-usage/scan-cache.json', cacheEntries: 2, scanning: false, updatedAt: new Date().toISOString(), lastError: null };
      if (args.method === 'refresh') return { started: true, scanning: false };
      return {
        scanning: false, updatedAt: new Date().toISOString(), cacheEntries: 2, lastError: null, truncatedExtrasCount: 0,
        meta: { range: args.params?.range ?? 'all', totalEnabled: 3, usedEnabled: 2, unusedEnabled: 1, usedRate: 66.7, pluginTotal: 1, pluginUnused: 1, pluginRedundancyRate: 100, scannedSessions: 12, agySessions: 6, codexSessions: 4, claudeSessions: 2, totalCalls: 18, paths: qaPaths },
        groups: [
          { id: 'local', label: '本地 Skills (~/.agents)', total: 2, used: 2, unused: 0, rate: 100, calls: 18 },
          { id: 'gemini-plugin', label: 'Gemini 插件', total: 1, used: 0, unused: 1, rate: 0, calls: 0 },
        ],
        rows: [
          { name: 'custom-seo', groupId: 'local', group: '本地 Skills (~/.agents)', sourceDetail: null, sessions: 8, calls: 14, agy: 4, codex: 3, claude: 1, agyCalls: 7, codexCalls: 5, claudeCalls: 2, maint: 0, lastUsedAt: new Date().toISOString(), status: 'normal' },
          { name: 'custom-git', groupId: 'local', group: '本地 Skills (~/.agents)', sourceDetail: null, sessions: 2, calls: 4, agy: 2, codex: 0, claude: 0, agyCalls: 4, codexCalls: 0, claudeCalls: 0, maint: 1, lastUsedAt: new Date().toISOString(), status: 'low' },
          { name: 'workers', groupId: 'gemini-plugin', group: 'Gemini 插件', sourceDetail: 'cloudflare', sessions: 0, calls: 0, agy: 0, codex: 0, claude: 0, agyCalls: 0, codexCalls: 0, claudeCalls: 0, maint: 0, lastUsedAt: null, status: 'unused' },
        ],
        extras: [],
      };
    }
    return args.method === 'history' ? {records: [], next: 0, total: 0} : clone(timer);
  }
  if (command === 'plugin_capability') {
    const { id, method, params: p } = args;
    calls.push({ id, method, params: p });
    const permission = method.startsWith('calendar.') ? (method.endsWith('events') ? 'calendar.read' : 'calendar.settings') : method.startsWith('notch.') ? (method.endsWith('status') ? 'notch.read' : 'notch.control') : method.startsWith('system.') ? (['system.memory','system.snapshot'].includes(method) ? 'system.read' : 'system.settings') : method === 'preferences.read' || method === 'window.settings' ? 'preferences.read' : ['usage.report','usage.status','usage.history','usage.histogram','usage.speeds','usage.annual','usage.lan-peers','usage.lan-peer-test'].includes(method) ? 'usage.read' : ['usage.export','usage.export-image'].includes(method) ? 'usage.export' : method === 'display.items' ? (id === 'calendar' ? 'calendar.settings' : 'usage.settings') : 'usage.settings';
    requirePermission(id, permission);
    if (failNext === true || failNext === method) { failNext = false; throw Error('隔离保存失败'); }
    if (method === 'preferences.read') return clone(settings);
    if (method === 'usage.report') return safeReport(report);
    if (method === 'usage.status') return status;
    if (method === 'usage.history') {
      if (p.knownRevision === 'qa-1') return { kind: 'unchanged', revision: 'qa-1' };
      const nowMs = Date.now();
      const historyBuckets = [];
      for (let d = 0; d < 28; d++) {
        const base = nowMs - d * 86400_000;
        const scale = d === 0 ? 1 : 0.4 + ((d * 17 + 5) % 9) * 0.14;
        historyBuckets.push(
          { start: new Date(base - 3600_000 * 6).toISOString(), vendor: 'codex', model: 'gpt-5', input: Math.round(320_000 * scale), output: Math.round(64_000 * scale), cacheRead: Math.round(2_400_000 * scale), cacheWrite: Math.round(90_000 * scale) },
          { start: new Date(base - 3600_000 * 4).toISOString(), vendor: 'claude', model: 'claude-sonnet-4-5-20250929', input: Math.round(190_000 * scale), output: Math.round(42_000 * scale), cacheRead: Math.round(1_580_000 * scale), cacheWrite: Math.round(65_000 * scale) },
          { start: new Date(base - 3600_000 * 2).toISOString(), vendor: 'antigravity', model: 'gemini-2.5-pro', input: Math.round(140_000 * scale), output: Math.round(31_000 * scale), cacheRead: Math.round(1_120_000 * scale), cacheWrite: Math.round(35_000 * scale) },
        );
      }
      return { kind: 'changed', revision: 'qa-1', buckets: historyBuckets };
    }
    if (method === 'usage.histogram') return { kind: 'changed', revision: 'qa-1', totals: p.boundaries.slice(1).map(() => 180) };
    if (method === 'usage.speeds') return [];
    if (method === 'usage.annual') {
      if (p.knownRevision === 'qa-annual-1') return { kind: 'unchanged', revision: 'qa-annual-1' };
      const yr = Number(p.year) || 2026;
      const demoDaily = Array.from({ length: 320 }, (_, i) => {
        const dt = new Date(Date.UTC(yr, 1, 4 + i));
        if (dt.getUTCFullYear() !== yr) return null;
        const hash = (i * 37 + 13) % 19;
        if (hash < 4) return null;
        const day = dt.toISOString().slice(0, 10);
        const totalTokens = day === `${yr}-11-18` ? 98_000_000 : (hash * 3_200_000 + ((i % 7) * 1_100_000));
        return { day, totalTokens };
      }).filter((x): x is { day: string; totalTokens: number } => x !== null);
      return {
        kind: 'changed',
        revision: 'qa-annual-1',
        summary: {
          year: yr,
          timeZone: p.timeZone || 'UTC',
          availableYears: [yr],
          firstDay: `${yr}-02-04`,
          lastDay: `${yr}-12-28`,
          input: 128_000_000,
          output: 24_000_000,
          cacheRead: 1_080_000_000,
          cacheWrite: 48_000_000,
          totalTokens: 1_280_000_000,
          activeDays: 246,
          longestStreakDays: 42,
          sessionCount: 1842,
          turnCount: 48620,
          lateNightSharePct: 14.2,
          peakHour: 22,
          hourlyTokens: [42, 31, 18, 9, 4, 2, 3, 8, 22, 46, 68, 74, 52, 64, 82, 91, 88, 72, 61, 79, 94, 112, 128, 86].map(n => n * 1_000_000),
          allNighterCount: 2,
          longestLateNightStreak: 5,
          longestFocusMinutes: 540,
          longestFocusStart: `${yr}-11-18T11:15:00Z`,
          longestFocusEnd: `${yr}-11-18T20:15:00Z`,
          peakDay: `${yr}-11-18`,
          peakDayTokens: 98_000_000,
          vendors: [
            { vendor: 'codex', input: 64_000_000, output: 12_000_000, cacheRead: 540_000_000, cacheWrite: 24_000_000, totalTokens: 640_000_000 },
            { vendor: 'claude', input: 38_000_000, output: 7_000_000, cacheRead: 320_000_000, cacheWrite: 15_000_000, totalTokens: 380_000_000 },
            { vendor: 'antigravity', input: 26_000_000, output: 5_000_000, cacheRead: 220_000_000, cacheWrite: 9_000_000, totalTokens: 260_000_000 },
          ],
          models: [
            { vendor: 'codex', model: 'gpt-5', input: 42_000_000, output: 8_000_000, cacheRead: 360_000_000, cacheWrite: 16_000_000, totalTokens: 426_000_000 },
            { vendor: 'claude', model: 'claude-sonnet-4-5-20250929', input: 26_000_000, output: 5_000_000, cacheRead: 224_000_000, cacheWrite: 11_000_000, totalTokens: 266_000_000 },
            { vendor: 'antigravity', model: 'gemini-2.5-pro', input: 20_000_000, output: 4_000_000, cacheRead: 170_000_000, cacheWrite: 6_000_000, totalTokens: 200_000_000 },
            { vendor: 'codex', model: 'gpt-5-codex', input: 16_000_000, output: 3_000_000, cacheRead: 132_000_000, cacheWrite: 6_000_000, totalTokens: 157_000_000 },
            { vendor: 'claude', model: 'claude-opus-4-6', input: 12_000_000, output: 2_000_000, cacheRead: 96_000_000, cacheWrite: 4_000_000, totalTokens: 114_000_000 },
            { vendor: 'antigravity', model: 'gemini-2.5-flash', input: 6_000_000, output: 1_000_000, cacheRead: 50_000_000, cacheWrite: 3_000_000, totalTokens: 60_000_000 },
            { vendor: 'codex', model: 'gpt-5-mini', input: 6_000_000, output: 1_000_000, cacheRead: 48_000_000, cacheWrite: 2_000_000, totalTokens: 57_000_000 },
          ],
          daily: demoDaily,
          monthlyModels: [
            { month: 2, model: 'gpt-4.1', totalTokens: 28_000_000 },
            { month: 3, model: 'gemini-2.5-flash', totalTokens: 42_000_000 },
            { month: 4, model: 'gemini-2.5-flash', totalTokens: 54_000_000 },
            { month: 4, model: 'gemini-2.5-pro', totalTokens: 26_000_000 },
            { month: 5, model: 'gemini-2.5-pro', totalTokens: 82_000_000 },
            { month: 6, model: 'gemini-2.5-pro', totalTokens: 64_000_000 },
            { month: 6, model: 'claude-sonnet-4-5', totalTokens: 24_000_000 },
            { month: 7, model: 'claude-sonnet-4-5', totalTokens: 88_000_000 },
            { month: 7, model: 'gpt-5-mini', totalTokens: 22_000_000 },
            { month: 8, model: 'claude-sonnet-4-5', totalTokens: 96_000_000 },
            { month: 8, model: 'gemini-2.5-pro', totalTokens: 32_000_000 },
            { month: 9, model: 'gpt-5-codex', totalTokens: 112_000_000 },
            { month: 9, model: 'claude-sonnet-4-5', totalTokens: 48_000_000 },
            { month: 10, model: 'gpt-5-codex', totalTokens: 120_000_000 },
            { month: 10, model: 'gpt-5', totalTokens: 74_000_000 },
            { month: 11, model: 'gpt-5', totalTokens: 168_000_000 },
            { month: 11, model: 'claude-opus-4-6', totalTokens: 62_000_000 },
            { month: 11, model: 'gemini-2.5-pro', totalTokens: 46_000_000 },
            { month: 12, model: 'gpt-5', totalTokens: 184_000_000 },
            { month: 12, model: 'claude-opus-4-6', totalTokens: 52_000_000 },
            { month: 12, model: 'gemini-2.5-pro', totalTokens: 48_000_000 },
          ],
          mergedDeviceCount: 1,
          peerStatuses: [],
          defaultHandle: 'demo-user',
        },
      };
    }
    if (method === 'usage.lan-peers') return [];
    if (method === 'usage.lan-peer-save') return [];
    if (method === 'usage.lan-peer-remove') return [];
    if (method === 'usage.lan-peer-test') return { ok: true, serverName: 'QA Peer', eventCount: 42, message: '连接成功，已读取 42 条年度记录' };
    if (method === 'system.memory') return clone(qa.memorySnapshot ?? memory);
    if (method === 'usage.export') return '隔离导出.csv';
    if (method === 'usage.export-image') return `隔离导出-${p.year ?? 2026}.png`;
    if (method === 'usage.refresh') { emit('plugins-refresh', null); return; }
    if (method === 'calendar.events') return { access: 'authorized', events: [], error: null, truncated: false };
    if (method === 'notch.status') return { platformSupported: true, supported: true, hidden: false, canSwitch: true, displayName: '隔离显示器', currentMode: '1512 × 982', targetMode: '1512 × 945', launchAtLogin: false, loginRequiresApproval: false, error: null };
    const prefs = settings.preferences;
    await savingDelay();
    if (method === 'calendar.settings') prefs.calendar = p.options;
    if (method === 'notch.settings') { if (p.loginChange != null) throw Error('登录时启动请在通用设置中修改'); prefs.notch.alwaysHide = p.options.alwaysHide; prefs.notch.doubleClickHide = p.options.doubleClickHide; }
    if (method === 'system.network-length') prefs.menuBarNetworkLengths[p.direction as 'upload'|'download'] = p.length;
    if (method === 'system.menu') prefs.menuBarSystemItems = p.items;
    if (method === 'usage.quota-fetch') {
      prefs.quotaFetchEnabled = p.enabled;
      if (quotaScenario) sessionStorage.setItem(quotaKey, String(p.enabled));
    }
    if (method === 'usage.menu') prefs.menuBarItems = p.items;
    if (method === 'usage.period') prefs.menuBarQuotaPeriods = { ...(prefs.menuBarQuotaPeriods ?? { codex: 'fiveHour', claude: 'fiveHour' }), [p.vendor]: p.period };
    if (method === 'usage.rules') prefs.displayRules = p.rules;
    if (method === 'usage.dashboard') prefs.dashboardItems = p.items;
    if (method === 'display.items') { for (const key of (id === 'calendar' ? ['calendar'] : ['codex','claude','claudeFable','antigravity','todayTokens'])) prefs.popoverItems[key] = p.items[key]; }
    emit('desktop-settings', settings); return clone(settings);
  }
  if (command.startsWith('set_')) {
    calls.push({ id: 'host', method: command, params: args });
    if (failNext === command) { failNext = false; throw Error('隔离保存失败'); }
    await savingDelay();
    if (command === 'set_popover_items') settings.preferences.popoverItems = args.items;
    if (command === 'set_time_zone') settings.preferences.timeZone = args.timeZone;
    if (command === 'set_menu_bar_summary') settings.preferences.menuBarSummary = args.enabled;
    if (command === 'set_menu_bar_item_spacing') settings.preferences.menuBarItemSpacing = args.spacing;
    emit('desktop-settings', settings);
    return clone(settings);
  }
  if (['open_main','open_settings','refresh'].includes(command)) return;
  throw Error('未模拟的 IPC：' + command);
}
qa.__TAURI_INTERNALS__ = { invoke, transformCallback: (callback: Function) => { const id = ++counter; callbacks.set(id, callback); return id; }, unregisterCallback: (id: number) => callbacks.delete(id), metadata: { currentWindow: { label: 'settings' } } };
qa.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: (_event: string, id: number) => { const item = listeners.get(id); if (item) callbacks.delete(item.handler); } };
const components = { settings: (await import('../apps/desktop/src/Settings.svelte')).default, popover: (await import('../apps/desktop/src/Popover.svelte')).default, dashboard: (await import('../apps/desktop/src/PluginDashboard.svelte')).default };
const view = new URLSearchParams(location.search).get('view') ?? 'settings';
if (view === 'settings') document.documentElement.dataset.window = 'settings';
const app = mount(components[view as keyof typeof components], { target: document.getElementById('app')! });
qa.pluginQA = { settings, calls, errors, emit, failNext: (method?: string) => failNext = method ?? true, disable: (id: string) => invoke('plugin_set_enabled',{ id, enabled: false }), unmount: async () => { await unmount(app); return listeners.size; }, listenerCount: () => listeners.size };
