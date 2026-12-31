import Foundation
import UserNotifications

// 所有状态查询与投递通过串行队列与系统通知中心交互；非 .app 运行时安全降级。
private let notificationQueue = DispatchQueue(label: "dev.quotanest.desktop.notifications")
typealias NotificationReply = @convention(c) (UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void

private final class ForegroundNotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .list, .sound])
    }
}

private let notificationDelegate = ForegroundNotificationDelegate()
private var delegateInstalled = false

private func isAppBundle() -> Bool {
    guard let identifier = Bundle.main.bundleIdentifier, !identifier.isEmpty else {
        return false
    }
    return Bundle.main.bundleURL.pathExtension == "app"
}

private func notificationCenter() -> UNUserNotificationCenter? {
    guard isAppBundle() else { return nil }
    let center = UNUserNotificationCenter.current()
    if !delegateInstalled {
        center.delegate = notificationDelegate
        delegateInstalled = true
    }
    return center
}

private func accessName(_ status: UNAuthorizationStatus) -> String {
    switch status {
    case .authorized: return "authorized"
    case .notDetermined: return "notDetermined"
    case .denied: return "denied"
    case .provisional: return "provisional"
    @unknown default: return "denied"
    }
}

private func encodeJSON(_ object: [String: Any], fallback: String) -> String {
    guard let data = try? JSONSerialization.data(withJSONObject: object),
          let text = String(data: data, encoding: .utf8) else {
        return fallback
    }
    return text
}

private func statusJSON(supported: Bool, access: String, error: String? = nil) -> String {
    encodeJSON(
        [
            "supported": supported,
            "access": access,
            "error": error.map { $0 as Any } ?? NSNull(),
        ],
        fallback: "{\"supported\":false,\"access\":\"unsupported\",\"error\":\"无法读取系统通知状态\"}"
    )
}

private func sendJSON(sent: Bool, error: String? = nil) -> String {
    encodeJSON(
        [
            "sent": sent,
            "error": error.map { $0 as Any } ?? NSNull(),
        ],
        fallback: "{\"sent\":false,\"error\":\"无法发送系统通知\"}"
    )
}

@_cdecl("quotanest_notification_status")
func quotanestNotificationStatus(
    _ requestAccess: Bool,
    _ reply: NotificationReply,
    _ context: UnsafeMutableRawPointer?
) {
    notificationQueue.async {
        let finish = { (supported: Bool, access: String, error: String?) in
            let json = statusJSON(supported: supported, access: access, error: error)
            json.withCString { reply($0, context) }
        }
        guard let center = notificationCenter() else {
            finish(false, "unsupported", nil)
            return
        }
        center.getNotificationSettings { settings in
            notificationQueue.async {
                let current = accessName(settings.authorizationStatus)
                if requestAccess && settings.authorizationStatus == .notDetermined {
                    center.requestAuthorization(options: [.alert, .sound, .badge]) { _, error in
                        center.getNotificationSettings { updated in
                            notificationQueue.async {
                                let errText = error == nil ? nil : "系统通知授权失败，请检查系统设置"
                                finish(true, accessName(updated.authorizationStatus), errText)
                            }
                        }
                    }
                } else {
                    finish(true, current, nil)
                }
            }
        }
    }
}

@_cdecl("quotanest_notification_send")
func quotanestNotificationSend(
    _ rawTitle: UnsafePointer<CChar>?,
    _ rawBody: UnsafePointer<CChar>?,
    _ rawIdentifier: UnsafePointer<CChar>?,
    _ critical: Bool,
    _ reply: NotificationReply,
    _ context: UnsafeMutableRawPointer?
) {
    // 同步拷贝 C 字符串，避免异步闭包访问已释放指针。
    let title = rawTitle.map { String(cString: $0) } ?? ""
    let body = rawBody.map { String(cString: $0) } ?? ""
    let identifier = rawIdentifier.map { String(cString: $0) } ?? UUID().uuidString

    notificationQueue.async {
        let finish = { (sent: Bool, error: String?) in
            let json = sendJSON(sent: sent, error: error)
            json.withCString { reply($0, context) }
        }
        guard let center = notificationCenter() else {
            finish(false, "需从 QuotaNest.app 运行以发送 macOS 系统通知")
            return
        }
        let deliver = {
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = .default
            content.interruptionLevel = critical ? .timeSensitive : .active
            let request = UNNotificationRequest(
                identifier: identifier.isEmpty ? UUID().uuidString : identifier,
                content: content,
                trigger: nil
            )
            center.add(request) { error in
                notificationQueue.async {
                    if let error {
                        finish(false, "系统通知发送失败：\(error.localizedDescription)")
                    } else {
                        finish(true, nil)
                    }
                }
            }
        }
        center.getNotificationSettings { settings in
            notificationQueue.async {
                switch settings.authorizationStatus {
                case .authorized, .provisional:
                    deliver()
                case .notDetermined:
                    center.requestAuthorization(options: [.alert, .sound, .badge]) { granted, error in
                        notificationQueue.async {
                            if granted {
                                deliver()
                            } else if error != nil {
                                finish(false, "系统通知授权失败，请重试")
                            } else {
                                finish(false, "系统通知权限未开启，请在系统设置中允许 QuotaNest 通知")
                            }
                        }
                    }
                case .denied:
                    finish(false, "系统通知权限已关闭，请在系统设置中允许 QuotaNest 通知")
                @unknown default:
                    finish(false, "系统通知权限不可用")
                }
            }
        }
    }
}
