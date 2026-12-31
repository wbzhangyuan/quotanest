import SwiftUI
import WidgetKit
import AppIntents

struct QuotaEntry: TimelineEntry {
    let date: Date
    let snapshot: WidgetSnapshot
    let offline: Bool
    var kind: String = "quota"
    var fetchedAt: Date = .now
    var content: ConfiguredWidget? { snapshot.widgets?[kind] }
    var short: QuotaReading? { content?.short ?? (content == nil && kind == "quota" ? snapshot.codex.short : nil) }
    var weekly: QuotaReading? { content?.weekly ?? (content == nil && kind == "quota" ? snapshot.codex.weekly : nil) }
    var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = snapshot.timeZone.flatMap { TimeZone(identifier: $0) } ?? .current
        return calendar
    }
    var tokens: TokenTotals? {
        guard let content, Int64(calendar.startOfDay(for: date).timeIntervalSince1970) == content.dayStart else { return nil }
        return content.tokens
    }
    var agent: String { content?.vendor == "claude" ? "Claude" : "Codex" }
}

struct QuotaProvider: TimelineProvider {
    var kind: String = "quota"
    func placeholder(in context: Context) -> QuotaEntry {
        QuotaEntry(date: .now, snapshot: .empty, offline: false, kind: kind)
    }
    func getSnapshot(in context: Context, completion: @escaping (QuotaEntry) -> Void) {
        Task {
            let result = await WidgetClient.fetch()
            completion(QuotaEntry(date: .now, snapshot: result.snapshot, offline: result.offline, kind: kind))
        }
    }
    func getTimeline(in context: Context, completion: @escaping (Timeline<QuotaEntry>) -> Void) {
        Task {
            let result = await WidgetClient.fetch()
            let now = Date.now
            let entry = QuotaEntry(date: now, snapshot: result.snapshot, offline: result.offline, kind: kind, fetchedAt: now)
            let staleAfter = result.snapshot.staleAfterSeconds > 0 ? result.snapshot.staleAfterSeconds : 900
            // 重绘不修改采样时间；预排过期和跨日状态，防止旧用量冒充今天。
            let agingDates = [entry.short, entry.weekly].compactMap { $0 }.flatMap { reading in
                [Date(timeIntervalSince1970: Double(reading.observedAt) + staleAfter + 1)] +
                (reading.resetAt.map { [Date(timeIntervalSince1970: Double($0))] } ?? [])
            }
            let midnight = entry.calendar.date(byAdding: .day, value: 1, to: entry.calendar.startOfDay(for: now))!
            let dates = [now] + Array(Set((agingDates + [midnight]).filter { $0 > now })).sorted()
            completion(Timeline(entries: dates.map {
                QuotaEntry(date: $0, snapshot: result.snapshot, offline: result.offline, kind: kind, fetchedAt: now)
            }, policy: .after(min(midnight, now.addingTimeInterval(staleAfter)))))
        }
    }
}

struct RefreshWidgetIntent: AppIntent {
    static var title: LocalizedStringResource = "同步小组件"
    static var description = IntentDescription("从正在运行的 QuotaNest 同步最新采集结果。")
    func perform() async throws -> some IntentResult {
        _ = await WidgetClient.fetch()
        WidgetCenter.shared.reloadAllTimelines()
        return .result()
    }
}

func tokenLabel(_ value: UInt64?) -> String {
    guard let value else { return "—" }
    for (divisor, suffix): (Double, String) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if Double(value) >= divisor {
            let rounded = (Double(value) / divisor * 10).rounded(.toNearestOrAwayFromZero) / 10
            return String(format: "%.1f", locale: Locale(identifier: "en_US_POSIX"), rounded).replacingOccurrences(of: ".0", with: "") + suffix
        }
    }
    return String(value)
}

struct WidgetHeader: View {
    let entry: QuotaEntry
    let title: String
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: entry.kind == "quota" ? "terminal" : "chart.bar.fill").foregroundStyle(.blue)
            Text(title).lineLimit(1).minimumScaleFactor(0.8)
            Spacer(minLength: 0)
            Button(intent: RefreshWidgetIntent()) { Image(systemName: "arrow.clockwise").frame(width: 24, height: 24) }
                .buttonStyle(.plain).foregroundStyle(.secondary)
                .accessibilityLabel("同步最新采集结果")
        }.font(.system(size: 12, weight: .semibold))
    }
}

struct QuotaPanel: View {
    let entry: QuotaEntry
    var quota: QuotaReading? { entry.snapshot.quotaFetchEnabled == false ? nil : entry.short ?? entry.weekly }
    var stale: Bool { entry.offline || quota?.isStale(at: entry.date, after: entry.snapshot.staleAfterSeconds) == true }
    var tint: Color {
        guard let quota, !stale else { return .secondary }
        switch quota.level { case "empty": return .red; case "low": return .orange; default: return .blue }
    }
    var status: String {
        if entry.snapshot.quotaFetchEnabled == false { return "已关闭获取套餐余额" }
        if entry.offline { return "应用未连接 · 显示缓存" }
        if quota == nil { return "暂无额度数据" }
        if stale { return "读数待更新" }
        return entry.short == nil ? "每周剩余" : "5 小时剩余"
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(quota?.percentage ?? "—").font(.system(size: 36, weight: .semibold, design: .rounded))
                .monospacedDigit().minimumScaleFactor(0.7).lineLimit(1).foregroundStyle(stale ? .secondary : .primary)
            Text(status).font(.system(size: 10)).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
            GeometryReader { geometry in
                ZStack(alignment: .leading) {
                    Capsule().fill(tint.opacity(0.15))
                    Capsule().fill(tint).frame(width: geometry.size.width * CGFloat(quota?.remainingPct ?? 0) / 100)
                }
            }.frame(height: 4).padding(.vertical, 2)
                .accessibilityLabel(status).accessibilityValue(quota?.percentage ?? "暂无额度数据")
            if entry.snapshot.quotaFetchEnabled != false && entry.short != nil {
                HStack { Text("每周剩余"); Spacer(minLength: 0); Text(entry.weekly?.percentage ?? "未提供") }
                    .font(.system(size: 10)).foregroundStyle(.secondary)
            }
            if let at = quota?.resetAt {
                Text(Double(at) <= entry.date.timeIntervalSince1970 ? "等待重置更新" : "\(entry.snapshot.timeLabel(at, includeDate: true)) 重置")
                    .font(.system(size: 9)).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.7)
            }
        }
    }
}

struct TokenPanel: View {
    let entry: QuotaEntry
    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(tokenLabel(entry.tokens?.total)).font(.system(size: 36, weight: .semibold, design: .rounded))
                .monospacedDigit().lineLimit(1).minimumScaleFactor(0.6)
            Text("今日 Token").font(.system(size: 11)).foregroundStyle(.secondary)
            Text(entry.content?.tokenModel ?? "全部模型").font(.system(size: 10)).foregroundStyle(.secondary).lineLimit(1)
            Spacer(minLength: 0)
            if let tokens = entry.tokens {
                Text(tokens.total.formatted()).font(.system(size: 11, weight: .medium)).monospacedDigit().lineLimit(1).minimumScaleFactor(0.7)
            } else { Text("等待同步今日用量").font(.system(size: 10)).foregroundStyle(.secondary) }
        }
    }
}

struct TokenBreakdown: View {
    let entry: QuotaEntry
    var rows: [(String, UInt64?, Color)] {
        [("输入", entry.tokens?.input, .blue), ("输出", entry.tokens?.output, .orange),
         ("缓存读取", entry.tokens?.cacheRead, .teal), ("缓存写入", entry.tokens?.cacheWrite, .purple)]
    }
    var body: some View {
        VStack(spacing: 12) {
            GeometryReader { geometry in
                HStack(spacing: 1) {
                    ForEach(rows, id: \.0) { row in
                        if let value = row.1, let total = entry.tokens?.total, value > 0 && total > 0 {
                            Rectangle().fill(row.2).frame(width: max(1, (geometry.size.width - 3) * Double(value) / Double(total)))
                        }
                    }
                }
            }.frame(height: 8).clipShape(Capsule()).background(Color.secondary.opacity(0.12), in: Capsule())
            ForEach(rows, id: \.0) { row in
                HStack {
                    Circle().fill(row.2).frame(width: 7, height: 7)
                    Text(row.0)
                    Spacer()
                    Text(row.1?.formatted() ?? "—").monospacedDigit()
                }.font(.system(size: 12))
            }
        }
    }
}

struct ConfiguredWidgetView: View {
    let entry: QuotaEntry
    var body: some View {
        VStack(alignment: .leading, spacing: entry.kind == "details" ? 12 : 4) {
            WidgetHeader(entry: entry, title: entry.agent + (entry.kind == "quota" ? " 额度" : " 用量"))
            if entry.kind == "quota" {
                QuotaPanel(entry: entry)
            } else if entry.kind == "overview" {
                HStack(alignment: .top, spacing: 20) {
                    QuotaPanel(entry: entry).frame(maxWidth: .infinity, alignment: .leading)
                    Divider()
                    TokenPanel(entry: entry).frame(maxWidth: .infinity, alignment: .leading)
                }
            } else {
                TokenPanel(entry: entry)
                if entry.kind == "details" { TokenBreakdown(entry: entry).padding(.vertical, 6) }
            }
            Spacer(minLength: 0)
            HStack {
                Text(entry.offline ? "未连接" : "更新于 \(entry.snapshot.timeLabel(Int64(entry.fetchedAt.timeIntervalSince1970)))")
                Spacer(minLength: 2)
                Image(systemName: "slider.horizontal.3").accessibilityLabel("点击卡片设置")
            }.font(.system(size: 9)).foregroundStyle(.secondary)
        }
        .containerBackground(.background, for: .widget)
        .widgetURL(URL(string: "quotanest://widget/\(entry.kind)"))
    }
}

// 原有原生检查继续通过同一展示视图验证。
struct CodexQuotaView: View {
    let entry: QuotaEntry
    var body: some View { ConfiguredWidgetView(entry: entry) }
}

#if QUOTANEST_WIDGET_EXTENSION
struct QuotaNestWidget: Widget {
    let kind: String
    let title: String
    let family: WidgetFamily
    init() { self.init(kind: "quota", title: "剩余额度", family: .systemSmall) }
    init(kind: String, title: String, family: WidgetFamily) {
        self.kind = kind; self.title = title; self.family = family
    }
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind == "quota" ? "dev.quotanest.desktop.codex" : "dev.quotanest.desktop.\(kind)", provider: QuotaProvider(kind: kind)) { entry in
            ConfiguredWidgetView(entry: entry)
        }
        .configurationDisplayName(title)
        .description("点击卡片选择 Agent、账号或模型，点击刷新图标同步最新采集结果。")
        .supportedFamilies([family])
    }
}

@main
struct QuotaNestWidgets: WidgetBundle {
    var body: some Widget {
        QuotaNestWidget(kind: "quota", title: "剩余额度", family: .systemSmall)
        QuotaNestWidget(kind: "tokens", title: "今日 Token", family: .systemSmall)
        QuotaNestWidget(kind: "overview", title: "额度与用量", family: .systemMedium)
        QuotaNestWidget(kind: "details", title: "今日用量明细", family: .systemLarge)
    }
}
#endif
