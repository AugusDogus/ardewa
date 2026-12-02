import AppKit
import CoreMedia
import CoreVideo
import Darwin
import ScreenCaptureKit

struct ProbeError: Error, CustomStringConvertible {
    var description: String
}

func emit(_ row: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: row, options: [.sortedKeys]) else {
        exit(2)
    }
    FileHandle.standardOutput.write(data + Data([10]))
}

func usageSample(_ pid: Int32) throws {
    var usage = rusage_info_v4()
    let status = withUnsafeMutablePointer(to: &usage) { pointer in
        pointer.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
            proc_pid_rusage(pid, RUSAGE_INFO_V4, $0)
        }
    }
    guard status == 0 else { throw ProbeError(description: "cannot read rusage for PID \(pid): \(errno)") }
    emit([
        "wakeups": usage.ri_interrupt_wkups,
        "idleWakeups": usage.ri_pkg_idle_wkups,
        "bytesWritten": usage.ri_diskio_byteswritten,
    ])
}

func attribute(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    return AXUIElementCopyAttributeValue(element, key as CFString, &value) == .success ? value : nil
}

func elementPoint(_ element: AXUIElement) -> CGPoint? {
    guard let value = attribute(element, kAXPositionAttribute), CFGetTypeID(value) == AXValueGetTypeID() else { return nil }
    var point = CGPoint.zero
    return AXValueGetValue(value as! AXValue, .cgPoint, &point) ? point : nil
}

func elementSize(_ element: AXUIElement) -> CGSize? {
    guard let value = attribute(element, kAXSizeAttribute), CFGetTypeID(value) == AXValueGetTypeID() else { return nil }
    var size = CGSize.zero
    return AXValueGetValue(value as! AXValue, .cgSize, &size) ? size : nil
}

func accessibility(_ pid: Int32) throws {
    guard AXIsProcessTrusted() else { throw ProbeError(description: "the runner lacks Accessibility permission") }
    let app = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(app, 2)
    let windows = attribute(app, kAXWindowsAttribute) as? [AXUIElement] ?? []
    let snapshots = windows.map { window -> [String: Any] in
        let origin = elementPoint(window) ?? .zero
        let size = elementSize(window) ?? .zero
        var rows: [[String: Any]] = []
        func visit(_ element: AXUIElement, _ depth: Int) {
            guard depth < 15, rows.count < 800 else { return }
            let role = attribute(element, kAXRoleAttribute) as? String ?? ""
            let title = attribute(element, kAXTitleAttribute) as? String ?? ""
            let label = attribute(element, kAXDescriptionAttribute) as? String ?? ""
            let value = attribute(element, kAXValueAttribute) as? String ?? ""
            let placeholder = attribute(element, kAXPlaceholderValueAttribute) as? String ?? ""
            if let at = elementPoint(element), let size = elementSize(element) {
                rows.append([
                    "role": role, "title": title, "label": label, "value": value, "placeholder": placeholder,
                    "x": at.x - origin.x, "y": at.y - origin.y, "w": size.width, "h": size.height,
                ])
            }
            if role == "AXWebArea" { return }
            for child in attribute(element, kAXChildrenAttribute) as? [AXUIElement] ?? [] {
                visit(child, depth + 1)
            }
        }
        visit(window, 0)
        return ["width": size.width, "height": size.height, "nodes": rows]
    }
    emit(["windows": snapshots])
}

final class Samples: NSObject, SCStreamOutput, Sendable {
    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen,
              let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              let raw = attachments.first?[.status] as? Int,
              let status = SCFrameStatus(rawValue: raw) else { return }
        if status == .blank {
            emit(["blank": "capture returned a blank window frame"])
            return
        }
        guard status == .complete || status == .started, let image = sample.imageBuffer else { return }
        CVPixelBufferLockBaseAddress(image, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(image) else { return }
        let stride = CVPixelBufferGetBytesPerRow(image)
        let width = CVPixelBufferGetWidth(image)
        let height = CVPixelBufferGetHeight(image)
        let pixels = base.assumingMemoryBound(to: UInt8.self)
        var white = 0
        var black = 0
        var transparent = 0
        var total = 0
        var blue = 0
        var green = 0
        var ochre = 0
        for y in Swift.stride(from: height * 28 / 100, to: height * 85 / 100, by: 3) {
            for x in Swift.stride(from: width * 35 / 100, to: width * 88 / 100, by: 3) {
                let index = y * stride + x * 4
                let b = Int(pixels[index])
                let g = Int(pixels[index + 1])
                let r = Int(pixels[index + 2])
                let a = Int(pixels[index + 3])
                let low = min(r, g, b)
                let high = max(r, g, b)
                white += low >= 244 ? 1 : 0
                black += high <= 9 ? 1 : 0
                transparent += a <= 9 ? 1 : 0
                blue += b - g >= 25 && g - r >= 22 ? 1 : 0
                green += g - r >= 28 && g - b >= 22 ? 1 : 0
                ochre += r - g >= 32 && g - b >= 22 ? 1 : 0
                total += 1
            }
        }
        emit(["white": white, "black": black, "transparent": transparent, "total": total, "blue": blue, "green": green, "ochre": ochre])
    }
}

@MainActor
func record(_ pid: Int32) async throws {
    NSApplication.shared.setActivationPolicy(.prohibited)
    guard CGPreflightScreenCaptureAccess() else { throw ProbeError(description: "the runner lacks Screen Recording permission") }
    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
    let windows = content.windows.filter { $0.owningApplication?.processID == pid && $0.frame.width >= 600 && $0.frame.height >= 400 }
    guard let window = windows.max(by: { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height }) else {
        throw ProbeError(description: "ScreenCaptureKit could not find the main window for PID \(pid)")
    }
    let config = SCStreamConfiguration()
    config.width = 640
    config.height = 400
    config.pixelFormat = kCVPixelFormatType_32BGRA
    config.minimumFrameInterval = CMTime(value: 1, timescale: 60)
    config.queueDepth = 5
    config.showsCursor = false
    config.ignoreShadowsSingleWindow = true
    let filter = SCContentFilter(desktopIndependentWindow: window)
    let stream = SCStream(filter: filter, configuration: config, delegate: nil)
    let samples = Samples()
    try stream.addStreamOutput(samples, type: .screen, sampleHandlerQueue: DispatchQueue(label: "ardia-ux-sample"))
    try await stream.startCapture()
    emit(["ready": true])
    _ = await Task.detached { readLine() }.value
    try await stream.stopCapture()
}

@main struct Probe {
    static func main() async {
        do {
            guard CommandLine.arguments.count == 3, let pid = Int32(CommandLine.arguments[2]), pid > 0 else {
                throw ProbeError(description: "usage: gpui-ux-probe [usage|ax|record] PID")
            }
            switch CommandLine.arguments[1] {
            case "usage": try usageSample(pid)
            case "ax": try accessibility(pid)
            case "record": try await record(pid)
            default: throw ProbeError(description: "unknown probe mode")
            }
        } catch {
            FileHandle.standardError.write(Data("\(error)\n".utf8))
            exit(1)
        }
    }
}
