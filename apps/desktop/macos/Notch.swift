import AppKit
import CoreGraphics
import ServiceManagement

// 仅选择同宽、同 HiDPI 比例和同刷新率的 16:10 / 刘海模式对。
// 避免把屏幕缩放变化当成“隐藏刘海”，外接和镜像屏幕不参与切换。
struct NotchMode: Equatable {
    let id: Int32
    let width: Int
    let height: Int
    let pixelWidth: Int
    let pixelHeight: Int
    let refresh: Double
    var hidden: Bool { abs(Double(width) / Double(height) - 1.6) < 0.002 }
    var full: Bool { (1.52...1.585).contains(Double(width) / Double(height)) }
}

func notchPartner(_ current: NotchMode, modes: [NotchMode], hidden: Bool) -> NotchMode? {
    guard hidden ? current.full : current.hidden else { return nil }
    return modes.filter {
        $0.width == current.width && $0.pixelWidth == current.pixelWidth &&
        abs($0.refresh - current.refresh) < 0.5 &&
        (hidden ? $0.hidden && $0.height < current.height : $0.full && $0.height > current.height) &&
        abs(Double($0.pixelHeight) / Double($0.height) - Double(current.pixelHeight) / Double(current.height)) < 0.01
    }.min { abs($0.height - current.height) < abs($1.height - current.height) }
}

private func describeMode(_ mode: CGDisplayMode) -> NotchMode {
    NotchMode(id: mode.ioDisplayModeID, width: mode.width, height: mode.height,
              pixelWidth: mode.pixelWidth, pixelHeight: mode.pixelHeight, refresh: mode.refreshRate)
}

private struct NotchDisplay {
    let screen: NSScreen
    let id: CGDirectDisplayID
    let current: CGDisplayMode
    let modes: [CGDisplayMode]
    var description: NotchMode { describeMode(current) }
    var capable: Bool {
        let values = modes.map(describeMode)
        return screen.safeAreaInsets.top > 0 || values.contains { notchPartner($0, modes: values, hidden: true) != nil }
    }
    func partner(hidden: Bool) -> CGDisplayMode? {
        guard let target = notchPartner(description, modes: modes.map(describeMode), hidden: hidden) else { return nil }
        return modes.first { $0.ioDisplayModeID == target.id }
    }
}

private func builtInDisplay() -> NotchDisplay? {
    for screen in NSScreen.screens {
        guard let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID,
              CGDisplayIsBuiltin(id) != 0, let current = CGDisplayCopyDisplayMode(id),
              let modes = CGDisplayCopyAllDisplayModes(id, [kCGDisplayShowDuplicateLowResolutionModes: true] as CFDictionary) as? [CGDisplayMode] else { continue }
        return NotchDisplay(screen: screen, id: id, current: current,
                            modes: modes.filter { $0.isUsableForDesktopGUI() })
    }
    return nil
}

private final class NotchClickView: NSView {
    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 { NotchController.shared.hideFromDoubleClick() }
    }
    override var acceptsFirstResponder: Bool { false }
}

private final class NotchController {
    static let shared = NotchController()
    var alwaysHide = false
    var doubleClickHide = false
    var error: String?
    var remembered: (CGDirectDisplayID, NotchMode)?
    private var panel: NSPanel?
    private var observers: [NSObjectProtocol] = []
    private var workspaceObserver: NSObjectProtocol?
    private var scheduled: DispatchWorkItem?

    func start() {
        guard observers.isEmpty else { return }
        observers.append(NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification,
                                                               object: nil, queue: .main) { [weak self] _ in self?.scheduleRefresh() })
        workspaceObserver = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification,
                                                                              object: nil, queue: .main) { [weak self] _ in self?.scheduleRefresh() }
    }

    func scheduleRefresh() {
        scheduled?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            if self.alwaysHide, let display = builtInDisplay(), display.capable, !display.description.hidden {
                do { try self.setHidden(true) } catch { self.error = error.localizedDescription }
            }
            self.updatePanel()
        }
        scheduled = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: work)
    }

    func setHidden(_ hidden: Bool) throws {
        guard let display = builtInDisplay(), display.capable else {
            throw failure("未检测到支持的 MacBook 内建刘海屏")
        }
        guard CGDisplayIsInMirrorSet(display.id) == 0 else { throw failure("镜像显示期间无法切换刘海，请先关闭屏幕镜像") }
        if display.description.hidden == hidden { error = nil; return }
        let target: CGDisplayMode?
        if !hidden, let saved = remembered, saved.0 == display.id,
           saved.1.width == display.description.width,
           saved.1.pixelWidth == display.description.pixelWidth,
           abs(saved.1.refresh - display.description.refresh) < 0.5 {
            target = display.modes.first { describeMode($0) == saved.1 } ?? display.partner(hidden: false)
        } else { target = display.partner(hidden: hidden) }
        guard let target else { throw failure("当前缩放没有可匹配的显示模式，请在系统显示设置中选择其他缩放后重试") }
        let before = describeMode(display.current)
        let result = CGDisplaySetDisplayMode(display.id, target, nil)
        guard result == .success else { throw failure("切换显示模式失败（\(result.rawValue)），原显示模式已保留") }
        if hidden { remembered = (display.id, before) } else { remembered = nil }
        error = nil
        scheduleRefresh()
    }

    func hideFromDoubleClick() {
        do { try setHidden(true) } catch { self.error = error.localizedDescription }
        updatePanel()
    }

    func updatePanel() {
        panel?.orderOut(nil); panel = nil
        guard doubleClickHide, let display = builtInDisplay(), display.capable, !display.description.hidden,
              CGDisplayIsInMirrorSet(display.id) == 0, display.screen.safeAreaInsets.top > 0,
              let left = display.screen.auxiliaryTopLeftArea, let right = display.screen.auxiliaryTopRightArea else { return }
        // 仅接收黑色刘海区域的点击，不覆盖两侧菜单，不申请全局辅助功能权限。
        let frame = NSRect(x: left.maxX, y: display.screen.frame.maxY - display.screen.safeAreaInsets.top,
                           width: right.minX - left.maxX, height: display.screen.safeAreaInsets.top)
        guard frame.width > 0 else { return }
        let clickPanel = NSPanel(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        clickPanel.level = .screenSaver
        clickPanel.backgroundColor = .clear; clickPanel.isOpaque = false; clickPanel.hasShadow = false
        clickPanel.hidesOnDeactivate = false
        clickPanel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        clickPanel.contentView = NotchClickView(frame: NSRect(origin: .zero, size: frame.size))
        clickPanel.orderFrontRegardless(); panel = clickPanel
    }

    func snapshot() -> [String: Any] {
        let display = builtInDisplay()
        let capable = display?.capable ?? false
        let mirrored = display.map { CGDisplayIsInMirrorSet($0.id) != 0 } ?? false
        let hidden = capable && (display?.description.hidden ?? false)
        let partner = display?.partner(hidden: !hidden)
        let service = SMAppService.mainApp.status
        return ["platformSupported": true, "supported": capable, "hidden": hidden, "canSwitch": capable && !mirrored && partner != nil,
                "displayName": display?.screen.localizedName ?? "未连接内建屏幕",
                "currentMode": display.map { "\($0.current.width) × \($0.current.height)" } ?? "—",
                "targetMode": partner.map { "\($0.width) × \($0.height)" } as Any? ?? NSNull(),
                "launchAtLogin": service == .enabled || service == .requiresApproval,
                "loginRequiresApproval": service == .requiresApproval,
                "error": error as Any? ?? (mirrored ? "镜像显示期间无法切换刘海" : nil) as Any? ?? NSNull()]
    }
}

private func failure(_ message: String) -> NSError { NSError(domain: "QuotaNest.Notch", code: 1, userInfo: [NSLocalizedDescriptionKey: message]) }
typealias NotchReply = @convention(c) (UnsafePointer<CChar>?, UnsafeMutableRawPointer?) -> Void

// Rust 同步复制回调 JSON；登录项仅在明确 apply 动作中写入，屏幕自动隐藏仅沿用已保存的开关。
@_cdecl("quotanest_notch_command")
func quotanestNotchCommand(_ raw: UnsafePointer<CChar>, _ reply: NotchReply, _ context: UnsafeMutableRawPointer?) {
    let input = String(cString: raw)
    DispatchQueue.main.async {
        let controller = NotchController.shared
        var commandError: String?
        do {
            guard let data = input.data(using: .utf8), let body = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw failure("刘海设置格式无效") }
            let operation = body["operation"] as? String ?? "status"
            if operation == "application", let login = body["loginChange"] as? Bool {
                let service = SMAppService.mainApp
                if login && service.status != .enabled && service.status != .requiresApproval { try service.register() }
                if !login && (service.status == .enabled || service.status == .requiresApproval) { try service.unregister() }
            }
            if let options = body["options"] as? [String: Any], operation == "apply" || operation == "start" {
                let previousAlways = controller.alwaysHide
                let previousDoubleClick = controller.doubleClickHide
                controller.alwaysHide = options["alwaysHide"] as? Bool ?? false
                controller.doubleClickHide = options["doubleClickHide"] as? Bool ?? false
                do {
                    if operation == "apply", let hidden = body["hidden"] as? Bool { try controller.setHidden(hidden) }
                    else if operation == "apply", controller.alwaysHide { try controller.setHidden(true) }
                } catch {
                    controller.alwaysHide = previousAlways; controller.doubleClickHide = previousDoubleClick
                    throw error
                }
                controller.start(); controller.updatePanel()
                if operation == "start", controller.alwaysHide { controller.scheduleRefresh() }
            }
        } catch { commandError = error.localizedDescription }
        let result: [String: Any] = ["status": controller.snapshot(), "error": commandError as Any? ?? NSNull()]
        let data = (try? JSONSerialization.data(withJSONObject: result)) ?? Data("{}".utf8)
        String(decoding: data, as: UTF8.self).withCString { reply($0, context) }
    }
}
