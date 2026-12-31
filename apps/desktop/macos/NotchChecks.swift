// 编译时与 Notch.swift 一起传入；只测试模式选择和只读状态，不切换系统显示模式。
import Foundation

private var receivedNotchStatus: String?
private func receiveNotchStatus(_ raw: UnsafePointer<CChar>?, _ context: UnsafeMutableRawPointer?) {
    receivedNotchStatus = raw.map { String(cString: $0) }
}

@main
struct NotchChecks {
    static func main() throws {
        let full = NotchMode(id: 6, width: 1440, height: 932, pixelWidth: 2880, pixelHeight: 1864, refresh: 60)
        let hidden = NotchMode(id: 5, width: 1440, height: 900, pixelWidth: 2880, pixelHeight: 1800, refresh: 60)
        let lowDPI = NotchMode(id: 7, width: 1440, height: 900, pixelWidth: 1440, pixelHeight: 900, refresh: 60)
        let changedRefresh = NotchMode(id: 8, width: 1440, height: 900, pixelWidth: 2880, pixelHeight: 1800, refresh: 120)
        let changedWidth = NotchMode(id: 9, width: 1280, height: 800, pixelWidth: 2560, pixelHeight: 1600, refresh: 60)
        let modes = [changedWidth, changedRefresh, lowDPI, hidden, full]
        precondition(notchPartner(full, modes: modes, hidden: true) == hidden)
        precondition(notchPartner(hidden, modes: modes, hidden: false) == full)
        precondition(notchPartner(full, modes: [lowDPI], hidden: true) == nil)
        precondition(notchPartner(full, modes: [changedRefresh], hidden: true) == nil)
        precondition(notchPartner(full, modes: [changedWidth], hidden: true) == nil)
        precondition(notchPartner(hidden, modes: modes, hidden: true) == nil)
        precondition(notchPartner(full, modes: modes, hidden: false) == nil)
        let rounded = NotchMode(id: 10, width: 1710, height: 1068, pixelWidth: 3420, pixelHeight: 2136, refresh: 60)
        precondition(rounded.hidden)
        print("8 项模式匹配检查通过；保持宽度、HiDPI、刷新率并允许整数高度舍入")
        "{\"operation\":\"status\"}".withCString { quotanestNotchCommand($0, receiveNotchStatus, nil) }
        let deadline = Date().addingTimeInterval(5)
        while receivedNotchStatus == nil && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
        guard let text = receivedNotchStatus, let data = text.data(using: .utf8),
              let body = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let status = body["status"] as? [String: Any], status["platformSupported"] as? Bool == true else {
            throw NSError(domain: "NotchChecks", code: 1, userInfo: [NSLocalizedDescriptionKey: "只读状态桥接失败"])
        }
        print("本机只读桥接：", text)
    }
}
