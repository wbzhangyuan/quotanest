import AppKit
import SwiftUI

// 有界原生验证工具，使用真实渲染组件生成深浅色检查图，不随应用打包。
@main
struct NativeChecks {
    @MainActor static func main() async throws {
        if CommandLine.arguments.contains("--fetch") {
            let result = await WidgetClient.fetch()
            print("offline=\(result.offline), quota=\(result.snapshot.codex.short?.percentage ?? result.snapshot.codex.weekly?.percentage ?? "unknown")")
            if result.offline { exit(1) }
            return
        }
        // Rust、TypeScript 与 Swift 共用一份四舍五入边界夹具。
        let fixture = try Data(contentsOf: URL(fileURLWithPath: "protocol/fixtures/compact-tokens.json"))
        let cases = try JSONSerialization.jsonObject(with: fixture) as! [[Any]]
        precondition(tokenLabel(nil) == "—")
        for row in cases {
            let value = (row[0] as! NSNumber).uint64Value
            precondition(tokenLabel(value) == row[1] as! String, "Token 缩写不一致：\(value)")
        }
        if CommandLine.arguments.contains("--tokens") { print("compact tokens: \(cases.count) passed"); return }
        let output = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        // 快照里的时间是整数秒，夹具的「现在」也取整，边界断言才严格。
        let now = Date(timeIntervalSince1970: floor(Date.now.timeIntervalSince1970))
        let data = Data("""
        {"codex":{"short":{"remainingPct":72.5,"remainingPctInt":73,"level":"ok","observedAt":\(Int64(now.timeIntervalSince1970)),"resetAt":\(Int64(now.timeIntervalSince1970)+7200),"stale":false},"weekly":{"remainingPct":38,"remainingPctInt":38,"level":"ok","observedAt":\(Int64(now.timeIntervalSince1970)),"resetAt":null,"stale":false}},"staleAfterSeconds":900}
        """.utf8)
        var snapshot = try WidgetSnapshot.decode(data)
        precondition(snapshot.timeZone == nil)
        var zoned = snapshot
        zoned.timeZone = "Asia/Shanghai"
        precondition(zoned.timeLabel(0, includeDate: true) == "1970/1/1 08:00")
        zoned.timeZone = "America/New_York"
        precondition(zoned.timeLabel(0, includeDate: true) == "1969/12/31 19:00")
        let restored = try WidgetSnapshot.decode(JSONEncoder().encode(zoned))
        precondition(restored.timeZone == "America/New_York")
        // 展示整数、等级与过期阈值只来自 Rust 给的字段，Swift 不重新判定。
        precondition(snapshot.codex.short?.percentage == "73%")
        precondition(snapshot.codex.short?.level == "ok")
        precondition(snapshot.codex.short?.isStale(at: now.addingTimeInterval(900), after: snapshot.staleAfterSeconds) == false)
        precondition(snapshot.codex.short?.isStale(at: now.addingTimeInterval(901), after: snapshot.staleAfterSeconds) == true)
        let badLevel = Data(String(decoding: data, as: UTF8.self).replacingOccurrences(of: "\"level\":\"ok\"", with: "\"level\":\"critical\"").utf8)
        precondition((try? WidgetSnapshot.decode(badLevel)) == nil)
        let invalid = Data(String(decoding: data, as: UTF8.self).replacingOccurrences(of: "\"remainingPct\":72", with: "\"remainingPct\":172").utf8)
        precondition((try? WidgetSnapshot.decode(invalid)) == nil)

        let dayStart = Int64(Calendar.current.startOfDay(for: now).timeIntervalSince1970)
        let tokens = TokenTotals(input: 2_220_432, output: 188_247, cacheRead: 48_191_616, cacheWrite: 0, total: 50_600_295)
        let configured = ConfiguredWidget(vendor: "codex", accountLabel: "当前账号", quotaModel: nil, tokenModel: nil,
            dayStart: dayStart, short: snapshot.codex.short, weekly: snapshot.codex.weekly, tokens: tokens)
        snapshot.widgets = Dictionary(uniqueKeysWithValues: ["quota", "tokens", "overview", "details"].map { ($0, configured) })
        let tomorrow = Calendar.current.date(byAdding: .day, value: 1, to: now)!
        precondition(QuotaEntry(date: tomorrow, snapshot: snapshot, offline: true, kind: "tokens").tokens == nil)
        precondition(QuotaEntry(date: now, snapshot: snapshot, offline: false, kind: "tokens").tokens?.total == tokens.total)

        for (name, scheme) in [("light", ColorScheme.light), ("dark", ColorScheme.dark)] {
          for (kind, width, height): (String, CGFloat, CGFloat) in [("quota", 170, 170), ("tokens", 170, 170), ("overview", 364, 170), ("details", 364, 382)] {
            let view = ConfiguredWidgetView(entry: QuotaEntry(date: now, snapshot: snapshot, offline: false, kind: kind))
                .padding(16).frame(width: width, height: height)
                .background(scheme == .light ? Color.white : Color(red: 0.12, green: 0.13, blue: 0.15))
                .environment(\.colorScheme, scheme)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            guard let image = renderer.cgImage else { fatalError("组件绘制失败") }
            let bitmap = NSBitmapImageRep(cgImage: image)
            try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("widget-\(kind)-\(name).png"))
          }
        }
        var pixels = [UInt8](repeating: 0, count: 792 * 66 * 4)
        let rendered = "72%".withCString { codex in "38%".withCString { claude in "1.28M".withCString { tokens in "16%".withCString { fable in
            renderSummary(&pixels, codex, claude, tokens, fable, 15)
        } } } }
        precondition(rendered && pixels.contains(where: { $0 != 0 }))
        // 每种选择都应连续排列，且不得写越界；零列交由宿主恢复 Q 图标。
        for mask: UInt8 in 0...15 {
            let selected = [0, 1, 3, 2].filter { mask & (1 << $0) != 0 }
            let width = selected.count * 198
            let count = width * 66 * 4
            var compact = [UInt8](repeating: 0xAB, count: count + 16)
            let result = "72%".withCString { codex in "38%".withCString { claude in "1.28M".withCString { tokens in "16%".withCString { fable in
                renderSummary(&compact, codex, claude, tokens, fable, mask)
            } } } }
            precondition(result == (mask != 0))
            precondition(compact.suffix(16).allSatisfy { $0 == 0xAB })
            for y in 0..<66 {
                for (position, source) in selected.enumerated() {
                    let from = (y * 792 + [0, 1, 3, 2].firstIndex(of: source)! * 198) * 4
                    let to = (y * width + position * 198) * 4
                    precondition(Array(compact[to..<to + 198 * 4]) == Array(pixels[from..<from + 198 * 4]))
                }
            }
        }
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 792, pixelsHigh: 66,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 792 * 4, bitsPerPixel: 32)!
        pixels.withUnsafeBufferPointer { bitmap.bitmapData!.update(from: $0.baseAddress!, count: pixels.count) }
        try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("menubar.png"))
        // 浅底检查图便于检查字形与裁切。
        let preview = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 792, pixelsHigh: 66,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 792 * 4, bitsPerPixel: 32)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: preview)
        NSColor.white.setFill()
        let rect = NSRect(x: 0, y: 0, width: 792, height: 66)
        rect.fill()
        let template = NSImage(size: rect.size)
        template.addRepresentation(bitmap)
        template.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1)
        NSGraphicsContext.restoreGraphicsState()
        try preview.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("menubar-light.png"))
        // 同一图片跨浅深色重复绘制，验证非模板颜色与正常文字的外观适配。
        let warningImage = summaryImage(values: ["18%", "0%", "78.3M", "20%"], mask: 15, levels: 1 | (2 << 2) | (1 << 6))
        precondition(!warningImage.isTemplate)
        for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            let rendered = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 792, pixelsHigh: 66,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 792 * 4, bitsPerPixel: 32)!
            NSAppearance(named: appearance)!.performAsCurrentDrawingAppearance {
                NSGraphicsContext.saveGraphicsState()
                NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rendered)
                (name == "light" ? NSColor.white : NSColor.black).setFill()
                NSRect(x: 0, y: 0, width: 792, height: 66).fill()
                warningImage.draw(in: NSRect(x: 0, y: 0, width: 792, height: 66))
                NSGraphicsContext.restoreGraphicsState()
            }
            var orange = [0, 0, 0, 0], red = [0, 0, 0, 0], neutral = [0, 0, 0, 0]
            for y in 0..<66 {
                for x in 0..<792 {
                    let c = rendered.colorAt(x: x, y: y)!.usingColorSpace(.deviceRGB)!
                    let r = c.redComponent, g = c.greenComponent, b = c.blueComponent
                    if r > 0.6 && g > 0.25 && g < r * 0.85 && b < 0.2 { orange[x / 198] += 1 }
                    if r > 0.6 && g < 0.4 && b < 0.4 { red[x / 198] += 1 }
                    if abs(r - g) < 0.03 && abs(g - b) < 0.03 && (name == "light" ? r < 0.3 : r > 0.7) { neutral[x / 198] += 1 }
                }
            }
            precondition(orange[0] > 50 && red[1] > 50 && orange[2] > 50)
            precondition(orange[3] == 0 && red[3] == 0 && neutral.allSatisfy { $0 > 50 })
            try rendered.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("menubar-warning-\(name).png"))
        }
        let systemValues = ["72%", "38%", "1.28M", "16%", "18%", "14%", "71%", "22 KB/s", "71 KB/s", "18%*", "60%"]
        let reordered = monitorLayout(values: systemValues, mask: 273, order: [7, 4, 0, 1])
        precondition(reordered.map { $0.index } == [7, 4, 0])
        precondition(monitorLayout(values: systemValues, mask: 385, order: [7, 0]).map { $0.index } == [7, 0])
        // 所有选择组合下，只有相邻列间距改变宽度；末列右边距固定为 2。
        for mask: UInt16 in 1...2047 {
            let columns = monitorLayout(values: systemValues, mask: mask)
            let compactWidth = monitorWidth(values: systemValues, mask: mask, spacing: 0)
            for spacing: UInt8 in [0, 12, 24] {
                let layout = monitorLayout(values: systemValues, mask: mask, spacing: spacing)
                let width = monitorWidth(values: systemValues, mask: mask, spacing: spacing)
                precondition(abs(width - compactWidth - CGFloat(columns.count - 1) * CGFloat(spacing)) < 0.01)
                precondition(abs(width - layout.last!.x - layout.last!.width - 2) < 0.01)
                for pair in zip(layout, layout.dropFirst()) {
                    precondition(pair.1.x >= pair.0.x + pair.0.width + CGFloat(spacing))
                }
            }
        }
        precondition(monitorLayout(values: systemValues, mask: 2047).map { $0.index } == [0, 1, 3, 9, 2, 4, 5, 6, 10, 7])
        precondition(monitorLayout(values: systemValues, mask: 1024).map { $0.index } == [10])
        let allColumns = monitorLayout(values: systemValues, mask: 511)
        precondition(allColumns.map { $0.x } == [2, 68, 134, 200, 266, 318, 370, 422])
        precondition(monitorWidth(values: systemValues, mask: 511) < 528)
        var longerValues = systemValues
        longerValues[8] = "999 MB/s"
        // 零值、缺失、小数及跨单位刷新均保持固定空间，单向和双向宽度一致。
        let networkWidth = monitorWidth(values: systemValues, mask: 384)
        let networkFont = NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .medium)
        var previousWidth = networkWidth
        for length: UInt8 in 3...8 {
            let lengths = [UInt8(3), length]
            let width = monitorWidth(values: systemValues, mask: 384, networkLengths: lengths)
            precondition(length == 3 ? width == previousWidth : width > previousWidth)
            previousWidth = width
            for mask: UInt16 in [128, 256, 384, 511] {
                for unit in ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"] {
                    for number in ["0", "—", String(repeating: "8", count: Int(length)), "1." + String(repeating: "8", count: Int(length) - 2)] {
                        var values = systemValues
                        values[7] = "\(number) \(unit)"
                        values[8] = values[7]
                        let column = monitorLayout(values: values, mask: mask, networkLengths: lengths).last!
                        precondition(column.width >= 11 + (values[7] as NSString).size(withAttributes: [.font: networkFont]).width)
                        precondition(monitorWidth(values: values, mask: mask, networkLengths: lengths) == monitorWidth(values: systemValues, mask: mask, networkLengths: lengths))
                        precondition(monitorWidth(values: values, mask: mask, networkLengths: lengths) == monitorWidth(values: values, mask: mask, networkLengths: Array(lengths.reversed())))
                    }
                }
            }
            let image = monitorImage(values: systemValues, mask: 511, levels: 0, networkLengths: lengths)
            precondition(abs(image.size.width - monitorWidth(values: systemValues, mask: 511, networkLengths: lengths) * 18 / 22) < 0.01)
            precondition(monitorLayout(values: systemValues, mask: 511, networkLengths: lengths).map { $0.x } == allColumns.map { $0.x })
        }
        for unit in ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"] {
            for number in ["0", "9", "42", "352", "999", "0.0", "1.0", "9.9", "—"] {
                var values = systemValues
                values[7] = number == "—" ? number : "\(number) \(unit)"
                values[8] = values[7]
                for mask: UInt16 in [128, 256, 384, 511] {
                    for spacing: UInt8 in [0, 12, 24] {
                        precondition(monitorWidth(values: values, mask: mask, spacing: spacing) == monitorWidth(values: systemValues, mask: mask, spacing: spacing))
                        let column = monitorLayout(values: values, mask: mask, spacing: spacing).last!
                        precondition(column.width >= 11 + (values[7] as NSString).size(withAttributes: [.font: networkFont]).width)
                    }
                }
            }
        }
        precondition(networkWidth == monitorWidth(values: longerValues, mask: 128))
        let systemMask: UInt16 = 496 | 1024
        let systemImage = monitorImage(values: systemValues, mask: systemMask, levels: 0)
        precondition(!systemImage.isTemplate)
        for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            let width = Int(ceil(monitorWidth(values: systemValues, mask: systemMask))) * 3
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: 66,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: width * 4, bitsPerPixel: 32)!
            NSAppearance(named: appearance)!.performAsCurrentDrawingAppearance {
                NSGraphicsContext.saveGraphicsState()
                NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
                (name == "light" ? NSColor.white : NSColor(calibratedRed: 0.08, green: 0.12, blue: 0.23, alpha: 1)).setFill()
                NSRect(x: 0, y: 0, width: width, height: 66).fill()
                systemImage.draw(in: NSRect(x: 0, y: 0, width: width, height: 66))
                NSGraphicsContext.restoreGraphicsState()
            }
            var red = 0, blue = 0, text = [0, 0, 0, 0]
            for y in 0..<66 {
                for x in 0..<width {
                    let c = bitmap.colorAt(x: x, y: y)!.usingColorSpace(.deviceRGB)!
                    if x < 624 && abs(c.redComponent - c.greenComponent) < 0.04 && abs(c.greenComponent - c.blueComponent) < 0.04 && (name == "light" ? c.redComponent < 0.3 : c.redComponent > 0.7) { text[x / 156] += 1 }
                    if x >= 624 && c.redComponent > 0.6 && c.greenComponent < 0.5 && c.blueComponent < 0.5 { red += 1 }
                    if x >= 624 && c.blueComponent > 0.7 && c.redComponent < 0.3 { blue += 1 }
                }
            }
            precondition(text.allSatisfy { $0 > 50 } && red > 50 && blue > 50)
            try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("menubar-system-\(name).png"))
        }
        // 使用实际菜单栏绘制路径检查三档间距和末尾留白，图片数值为夹具。
        for spacing: UInt8 in [0, 12, 24] {
            for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
                let mask: UInt16 = 1013
                let image = monitorImage(values: longerValues, mask: mask, levels: 0, spacing: spacing)
                let width = Int(ceil(monitorWidth(values: longerValues, mask: mask, spacing: spacing))) * 3
                let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: 66,
                    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                    colorSpaceName: .deviceRGB, bytesPerRow: width * 4, bitsPerPixel: 32)!
                NSAppearance(named: appearance)!.performAsCurrentDrawingAppearance {
                    NSGraphicsContext.saveGraphicsState()
                    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
                    (name == "light" ? NSColor.white : NSColor(calibratedRed: 0.08, green: 0.12, blue: 0.23, alpha: 1)).setFill()
                    NSRect(x: 0, y: 0, width: width, height: 66).fill()
                    image.draw(in: NSRect(x: 0, y: 0, width: width, height: 66))
                    NSGraphicsContext.restoreGraphicsState()
                }
                var lastInk = 0
                for y in 0..<66 {
                    for x in 0..<width {
                        let c = bitmap.colorAt(x: x, y: y)!.usingColorSpace(.deviceRGB)!
                        if abs(c.redComponent - c.greenComponent) < 0.04 && abs(c.greenComponent - c.blueComponent) < 0.04 && (name == "light" ? c.redComponent < 0.3 : c.redComponent > 0.7) { lastInk = max(lastInk, x) }
                    }
                }
                precondition(width - lastInk < 18 && lastInk < width - 3)
                try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("menubar-spacing-\(spacing)-\(name).png"))
            }
        }
        var disabled = snapshot
        disabled.quotaFetchEnabled = false
        let disabledEntry = QuotaEntry(date: now, snapshot: disabled, offline: true, kind: "quota")
        precondition(QuotaPanel(entry: disabledEntry).quota == nil)
        precondition(QuotaPanel(entry: disabledEntry).status == "已关闭获取套餐余额")
        precondition(QuotaEntry(date: now, snapshot: disabled, offline: false, kind: "tokens").tokens?.total == tokens.total)
        if CommandLine.arguments.count > 2 {
            let payload = try JSONDecoder().decode(QuotaMenuCheck.self, from: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[2])))
            precondition(payload.mask == 4 && payload.levels == 0)
            precondition(monitorLayout(values: payload.values, mask: payload.mask).map { $0.index } == [2])
            let image = monitorImage(values: payload.values, mask: payload.mask, levels: payload.levels,
                spacing: payload.spacing, networkLengths: payload.networkLengths)
            let width = Int(ceil(image.size.width * 3))
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: 54,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: width * 4, bitsPerPixel: 32)!
            NSAppearance(named: .aqua)!.performAsCurrentDrawingAppearance {
                NSGraphicsContext.saveGraphicsState()
                NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
                let rect = NSRect(x: 0, y: 0, width: width, height: 54)
                NSColor.white.setFill()
                rect.fill()
                image.draw(in: rect)
                NSGraphicsContext.restoreGraphicsState()
            }
            precondition((0..<width).contains { x in
                (0..<54).contains { y in bitmap.colorAt(x: x, y: y)!.redComponent < 0.5 }
            })
            try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("menubar-quota-off.png"))
        }
        print("原生模型校验、深浅色组件及菜单栏绘制通过（含六项系统指标）")
    }
}


private struct QuotaMenuCheck: Decodable {
    let values: [String]
    let mask: UInt16
    let levels: UInt16
    let spacing: UInt8
    let networkLengths: [UInt8]
}
