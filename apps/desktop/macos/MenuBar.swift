import AppKit
import WidgetKit

struct MonitorContent: Decodable {
    let values: [String]
    let order: [Int]?
    let mask: UInt16
    let levels: UInt16
    let spacing: UInt8
    let networkLengths: [UInt8]
}

// 非末列保持原内容区，间距独立调整；网速固定预留最长合法文本的宽度。
struct MonitorColumn {
    let index: Int
    let x: CGFloat
    let width: CGFloat
}
private let monitorHeadings = ["Codex", "Claude", "今日 Token", "Fable 周", "CPU", "GPU", "RAM", "上传", "下载", "Antigravity", "DISK"]
private let monitorLabelFont = NSFont.systemFont(ofSize: 8.5)
private let monitorValueFont = NSFont.monospacedDigitSystemFont(ofSize: 13.5, weight: .semibold)
private let monitorNetworkFont = NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .medium)
private func monitorNetworkWidth(lengths: [UInt8]) -> CGFloat {
    let digits = String(repeating: "8", count: Int(min(8, max(3, lengths.max() ?? 3))))
    return 11 + ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"].map {
        ("\(digits) \($0)" as NSString).size(withAttributes: [.font: monitorNetworkFont]).width
    }.max()!
}

func monitorLayout(values: [String], mask: UInt16, spacing: UInt8 = 12, networkLengths: [UInt8] = [3, 3], order: [Int]? = nil) -> [MonitorColumn] {
    let indices = (order ?? [0, 1, 3, 9, 2, 4, 5, 6, 10, 7]).filter {
        mask & ($0 == 7 ? 384 : (1 << $0)) != 0
    }
    var x: CGFloat = 2
    return indices.enumerated().map { position, index in
        let width: CGFloat
        if index == 7 {
            width = monitorNetworkWidth(lengths: networkLengths)
        } else {
            width = max(
                (monitorHeadings[index] as NSString).size(withAttributes: [.font: monitorLabelFont]).width,
                (values[index] as NSString).size(withAttributes: [.font: monitorValueFont]).width
            )
        }
        let column = MonitorColumn(index: index, x: x, width: width)
        x += position == indices.count - 1 ? width : max(width, index < 4 || index == 9 ? 54 : 40) + CGFloat(spacing)
        return column
    }
}

func monitorWidth(values: [String], mask: UInt16, spacing: UInt8 = 12, networkLengths: [UInt8] = [3, 3], order: [Int]? = nil) -> CGFloat {
    guard let last = monitorLayout(values: values, mask: mask, spacing: spacing, networkLengths: networkLengths, order: order).last else { return 0 }
    return last.x + last.width + 2
}

func monitorImage(values: [String], mask: UInt16, levels: UInt16, spacing: UInt8 = 12, networkLengths: [UInt8] = [3, 3], order: [Int]? = nil) -> NSImage {
    let scale = 18.0 / 22.0
    let columns = monitorLayout(values: values, mask: mask, spacing: spacing, networkLengths: networkLengths, order: order)
    let image = NSImage(size: NSSize(width: monitorWidth(values: values, mask: mask, spacing: spacing, networkLengths: networkLengths, order: order) * scale, height: 18), flipped: false) { _ in
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current?.cgContext.scaleBy(x: scale, y: scale)
        for column in columns {
            let index = column.index
            let x = column.x
            if index == 7 {
                for direction in 7...8 where mask & (1 << direction) != 0 {
                    let y: CGFloat = direction == 7 ? 11 : -1
                    (direction == 7 ? NSColor.systemRed : NSColor.systemBlue).setFill()
                    NSBezierPath(ovalIn: NSRect(x: x, y: y + 4, width: 5, height: 5)).fill()
                    (values[direction] as NSString).draw(at: NSPoint(x: x + 11, y: y), withAttributes: [
                        .font: monitorNetworkFont, .foregroundColor: NSColor.labelColor
                    ])
                }
            } else {
                let level = index == 9 ? (levels >> 8) & 3 : index < 4 ? (levels >> (index * 2)) & 3 : 0
                let color: NSColor = level == 1 ? .systemOrange : level == 2 ? .systemRed : .labelColor
                (monitorHeadings[index] as NSString).draw(at: NSPoint(x: x, y: 13), withAttributes: [
                    .font: monitorLabelFont, .foregroundColor: NSColor.labelColor
                ])
                (values[index] as NSString).draw(at: NSPoint(x: x, y: -1), withAttributes: [
                    .font: monitorValueFont, .foregroundColor: color
                ])
            }
        }
        NSGraphicsContext.restoreGraphicsState()
        return true
    }
    image.isTemplate = false
    image.cacheMode = .never
    return image
}

@_cdecl("quotanest_set_monitor")
public func setMonitor(_ statusItem: UnsafeRawPointer, _ json: UnsafePointer<CChar>) -> Bool {
    guard let data = String(cString: json).data(using: .utf8),
          let content = try? JSONDecoder().decode(MonitorContent.self, from: data),
          content.values.count == monitorHeadings.count, content.mask > 0,
          content.mask < (1 << monitorHeadings.count), content.spacing <= 24,
          content.networkLengths.count == 2, content.networkLengths.allSatisfy({ (3...8).contains($0) }) else { return false }
    let item = Unmanaged<NSStatusItem>.fromOpaque(statusItem).takeUnretainedValue()
    guard let button = item.button else { return false }
    item.length = NSStatusItem.variableLength
    button.image = monitorImage(values: content.values, mask: content.mask, levels: content.levels, spacing: content.spacing, networkLengths: content.networkLengths, order: content.order)
    return true
}

// 每列两位等级来自 core：0 正常、1 偏低、2 用尽；不在绘制层比较额度阈值。
private func drawSummary(values: [String], mask: UInt8, levels: UInt8) {
    let headings = ["Codex", "Claude", "今日 Token", "Fable 周"]
    let columns = [0, 1, 3, 2].filter { mask & (1 << $0) != 0 }
    for (position, index) in columns.enumerated() {
        let x = CGFloat(position * 66 + 2)
        let level = (levels >> (index * 2)) & 3
        let color: NSColor = level == 1 ? .systemOrange : level == 2 ? .systemRed : .labelColor
        (headings[index] as NSString).draw(at: NSPoint(x: x, y: 13), withAttributes: [
            .font: NSFont.systemFont(ofSize: 8.5), .foregroundColor: NSColor.labelColor
        ])
        (values[index] as NSString).draw(at: NSPoint(x: x, y: -1), withAttributes: [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 13.5, weight: .semibold), .foregroundColor: color
        ])
    }
}

// 延迟到菜单栏实际绘制时解析语义颜色，跟随按钮外观而非主窗口主题。
func summaryImage(values: [String], mask: UInt8, levels: UInt8) -> NSImage {
    let columns = [0, 1, 3, 2].filter { mask & (1 << $0) != 0 }
    let scale = 18.0 / 22.0
    let image = NSImage(size: NSSize(width: Double(columns.count * 66) * scale, height: 18), flipped: false) { _ in
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current?.cgContext.scaleBy(x: scale, y: scale)
        drawSummary(values: values, mask: mask, levels: levels)
        NSGraphicsContext.restoreGraphicsState()
        return true
    }
    image.isTemplate = false
    image.cacheMode = .never
    return image
}

@_cdecl("quotanest_set_summary")
public func setSummary(
    _ statusItem: UnsafeRawPointer,
    _ codex: UnsafePointer<CChar>, _ claude: UnsafePointer<CChar>,
    _ tokens: UnsafePointer<CChar>, _ fable: UnsafePointer<CChar>,
    _ mask: UInt8, _ levels: UInt8
) -> Bool {
    guard mask > 0, mask <= 15 else { return false }
    let item = Unmanaged<NSStatusItem>.fromOpaque(statusItem).takeUnretainedValue()
    guard let button = item.button else { return false }
    let values = [String(cString: codex), String(cString: claude), String(cString: tokens), String(cString: fable)]
    button.image = summaryImage(values: values, mask: mask, levels: levels)
    return true
}

// 原生验证使用同一张动态图片，按三倍位图检查颜色、列顺序与边界。
func renderSummary(
    _ output: UnsafeMutablePointer<UInt8>,
    _ codex: UnsafePointer<CChar>, _ claude: UnsafePointer<CChar>,
    _ tokens: UnsafePointer<CChar>, _ fable: UnsafePointer<CChar>,
    _ mask: UInt8, _ levels: UInt8 = 0
) -> Bool {
    guard mask > 0, mask <= 15 else { return false }
    let width = mask.nonzeroBitCount * 198
    guard let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: 66,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: width * 4, bitsPerPixel: 32
    ), let context = NSGraphicsContext(bitmapImageRep: bitmap), let bytes = bitmap.bitmapData else { return false }
    memset(bytes, 0, width * 66 * 4)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = context
    let values = [String(cString: codex), String(cString: claude), String(cString: tokens), String(cString: fable)]
    summaryImage(values: values, mask: mask, levels: levels).draw(in: NSRect(x: 0, y: 0, width: width, height: 66))
    NSGraphicsContext.restoreGraphicsState()
    output.update(from: bytes, count: width * 66 * 4)
    return true
}

@_cdecl("quotanest_reload_widget")
public func reloadWidget() {
    WidgetCenter.shared.reloadAllTimelines()
}
