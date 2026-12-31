import EventKit
import Foundation

// store 和事件对象留在同一串行队列，只将所需字段通过本机命令返回。
private let calendarQueue = DispatchQueue(label: "dev.quotanest.desktop.calendar")
private let calendarStore = EKEventStore()
typealias CalendarReply = @convention(c) (UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void

private func accessName() -> String {
    switch EKEventStore.authorizationStatus(for: .event) {
    case .notDetermined: return "notDetermined"
    case .fullAccess: return "authorized"
    case .denied: return "denied"
    case .restricted: return "restricted"
    case .writeOnly: return "writeOnly"
    @unknown default: return "restricted"
    }
}

private func calendarResult(start: Double, end: Double, error: String? = nil) -> String {
    let access = accessName()
    var rows: [[String: Any]] = []
    var truncated = false
    if access == "authorized" && error == nil {
        let predicate = calendarStore.predicateForEvents(
            withStart: Date(timeIntervalSince1970: start / 1000),
            end: Date(timeIntervalSince1970: end / 1000), calendars: nil)
        let events = calendarStore.events(matching: predicate).sorted { $0.startDate < $1.startDate }
        truncated = events.count > 2000
        let civil = DateFormatter()
        civil.calendar = Calendar(identifier: .gregorian)
        civil.locale = Locale(identifier: "en_US_POSIX")
        civil.dateFormat = "yyyy-MM-dd"
        for event in events.prefix(2000) {
            civil.timeZone = event.timeZone ?? TimeZone.current
            rows.append([
                "id": event.eventIdentifier ?? UUID().uuidString,
                "title": String((event.title ?? "未命名日程").prefix(512)),
                "calendar": String(event.calendar.title.prefix(128)),
                "location": String((event.location ?? "").prefix(256)),
                "start": event.startDate.timeIntervalSince1970 * 1000,
                "end": event.endDate.timeIntervalSince1970 * 1000,
                "allDay": event.isAllDay,
                "startDay": civil.string(from: event.startDate),
                "endDay": civil.string(from: event.endDate),
            ])
        }
    }
    let result: [String: Any] = ["access": access, "events": rows,
                               "error": error.map { $0 as Any } ?? NSNull(), "truncated": truncated]
    guard let data = try? JSONSerialization.data(withJSONObject: result),
          let json = String(data: data, encoding: .utf8) else {
        return "{\"access\":\"restricted\",\"events\":[],\"error\":\"无法读取日程\",\"truncated\":false}"
    }
    return json
}

@_cdecl("quotanest_calendar_read")
func quotanestCalendarRead(_ start: Double, _ end: Double, _ requestAccess: Bool,
                         _ reply: CalendarReply, _ context: UnsafeMutableRawPointer?) {
    calendarQueue.async {
        let finish = { (error: String?) in
            let json = calendarResult(start: start, end: end, error: error)
            // Rust 在回调期间复制 JSON，指针不跨过回调生存期。
            json.withCString { reply($0, context) }
        }
        if requestAccess && ["notDetermined", "writeOnly"].contains(accessName()) {
            calendarStore.requestFullAccessToEvents { _, error in
                calendarQueue.async { finish(error == nil ? nil : "日历授权失败，请重试") }
            }
        } else {
            finish(nil)
        }
    }
}
