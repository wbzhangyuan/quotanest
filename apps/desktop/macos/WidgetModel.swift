import Foundation

struct QuotaReading: Codable {
    let remainingPct: Double
    // 取整与等级由 Rust core 统一完成，这里只展示。
    let remainingPctInt: Int
    let level: String
    let observedAt: Int64
    let resetAt: Int64?
    let stale: Bool

    // 过期阈值随快照下发，Swift 不写常量。
    func isStale(at date: Date, after seconds: Double) -> Bool {
        stale || date.timeIntervalSince1970 - Double(observedAt) > seconds
    }
    var percentage: String { "\(remainingPctInt)%" }
}

struct TokenTotals: Codable {
    let input: UInt64
    let output: UInt64
    let cacheRead: UInt64
    let cacheWrite: UInt64
    let total: UInt64
}

struct ConfiguredWidget: Codable {
    let vendor: String
    let accountLabel: String
    let quotaModel: String?
    let tokenModel: String?
    let dayStart: Int64
    let short: QuotaReading?
    let weekly: QuotaReading?
    let tokens: TokenTotals?
}

struct AgentReading: Codable {
    let short: QuotaReading?
    let weekly: QuotaReading?
}

// 与 Rust CompactSummary 对齐，额度组件只解码需要的字段。
struct WidgetSnapshot: Codable {
    let codex: AgentReading
    let staleAfterSeconds: Double
    var quotaFetchEnabled: Bool? = nil
    var timeZone: String? = nil
    var widgets: [String: ConfiguredWidget]? = nil
    static let empty = WidgetSnapshot(codex: AgentReading(short: nil, weekly: nil), staleAfterSeconds: 0)

    // 绝对时间按桌面偏好显示，旧快照缺字段时跟随系统。
    func timeLabel(_ epoch: Int64, includeDate: Bool = false) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "zh_CN")
        formatter.timeZone = timeZone.flatMap { TimeZone(identifier: $0) } ?? .current
        formatter.dateFormat = includeDate ? "yyyy/M/d HH:mm" : "HH:mm"
        return formatter.string(from: Date(timeIntervalSince1970: Double(epoch)))
    }

    static func decode(_ data: Data) throws -> WidgetSnapshot {
        let snapshot = try JSONDecoder().decode(Self.self, from: data)
        let readings = [snapshot.codex.short, snapshot.codex.weekly] + (snapshot.widgets ?? [:]).values.flatMap { [$0.short, $0.weekly] }
        for value in readings.compactMap({ $0 }) {
            guard value.remainingPct.isFinite, (0...100).contains(value.remainingPct),
                  (0...100).contains(value.remainingPctInt),
                  ["ok", "low", "empty"].contains(value.level) else {
                throw CocoaError(.coderReadCorrupt)
            }
        }
        guard snapshot.staleAfterSeconds > 0 else { throw CocoaError(.coderReadCorrupt) }
        return snapshot
    }
}

struct WidgetFetch {
    let snapshot: WidgetSnapshot
    let offline: Bool
}

enum WidgetClient {
    static var cacheURL: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("codex-quota.json")
    }

    static func fetch() async -> WidgetFetch {
        do {
            var request = URLRequest(url: URL(string: "http://127.0.0.1:47832/widget")!)
            request.timeoutInterval = 4
            request.cachePolicy = .reloadIgnoringLocalCacheData
            let (data, response) = try await URLSession.shared.data(for: request)
            guard (response as? HTTPURLResponse)?.statusCode == 200, data.count < 16_384 else {
                throw CocoaError(.coderReadCorrupt)
            }
            let snapshot = try WidgetSnapshot.decode(data)
            // 只保存聚合展示值；缓存位于扩展自己的沙盒，不含邮箱与账号 key。
            try? FileManager.default.createDirectory(at: cacheURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            if let encoded = try? JSONEncoder().encode(snapshot) { try? encoded.write(to: cacheURL, options: .atomic) }
            return WidgetFetch(snapshot: snapshot, offline: false)
        } catch {
            let cached = (try? Data(contentsOf: cacheURL)).flatMap { try? WidgetSnapshot.decode($0) }
            return WidgetFetch(snapshot: cached ?? .empty, offline: true)
        }
    }
}
