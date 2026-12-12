import AppKit
import ApplicationServices
import Carbon.HIToolbox
import CoreGraphics
import CoreText
import Darwin
import Foundation
import ImageIO
import ObjectiveC
import Security
import UniformTypeIdentifiers
import Vision

// MARK: - Secure Zeroization & Memory Buffer Helpers

@inline(never)
private func zeroizeRawMemory(_ ptr: UnsafeMutableRawPointer?, _ count: Int) {
    guard let ptr, count > 0 else { return }
    _ = memset_s(ptr, count, 0, count)
}

@inline(never)
private func zeroizeData(_ data: inout Data) {
    let count = data.count
    guard count > 0 else { return }
    data.withUnsafeMutableBytes { rawBuf in
        zeroizeRawMemory(rawBuf.baseAddress, rawBuf.count)
    }
}

private func allocateCBytes(
    from data: Data,
    outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    outLen: UnsafeMutablePointer<Int>?
) -> Bool {
    guard let outPtr, let outLen else { return false }
    let count = data.count
    if count == 0 {
        outPtr.pointee = nil
        outLen.pointee = 0
        return true
    }
    guard let raw = Darwin.malloc(count) else {
        outPtr.pointee = nil
        outLen.pointee = 0
        return false
    }
    let typed = raw.assumingMemoryBound(to: UInt8.self)
    data.copyBytes(to: typed, count: count)
    outPtr.pointee = typed
    outLen.pointee = count
    return true
}

private func allocateCString(
    _ text: String,
    outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    outLen: UnsafeMutablePointer<Int>?
) {
    let data = Data(text.utf8)
    _ = allocateCBytes(from: data, outPtr: outPtr, outLen: outLen)
}

private func stringFromBytes(_ ptr: UnsafePointer<UInt8>?, _ len: Int) -> String? {
    guard let ptr, len > 0 else { return nil }
    let data = Data(bytes: ptr, count: len)
    return String(data: data, encoding: .utf8)
}

private func dataFromBytes(_ ptr: UnsafePointer<UInt8>?, _ len: Int) -> Data? {
    guard let ptr, len >= 0 else { return nil }
    if len == 0 { return Data() }
    return Data(bytes: ptr, count: len)
}

@_cdecl("unisync_macos_free_buffer")
public func unisync_macos_free_buffer(_ ptr: UnsafeMutablePointer<UInt8>?, _ len: Int) {
    guard let ptr else { return }
    if len > 0 {
        zeroizeRawMemory(ptr, len)
    }
    Darwin.free(ptr)
}

// MARK: - Main-Thread / Headless Runloop Safety Helpers

/// Returns `true` only when AppKit's `NSApp` singleton has been instantiated AND its main runloop
/// is actively running. Avoids touching `NSApplication.shared` off the main thread and prevents
/// `DispatchQueue.main.sync` deadlocks in headless `cargo test` processes.
private func isAppKitRunLoopActive() -> Bool {
    guard let sym = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "NSApp") else {
        return false
    }
    guard let appPtr = sym.load(as: UnsafeRawPointer?.self) else {
        return false
    }
    let obj = Unmanaged<AnyObject>.fromOpaque(appPtr).takeUnretainedValue()
    guard let nsObj = obj as? NSObject else { return false }
    let sel = NSSelectorFromString("isRunning")
    guard nsObj.responds(to: sel), let imp = nsObj.method(for: sel) else {
        return false
    }
    typealias IsRunningFn = @convention(c) (AnyObject, Selector) -> ObjCBool
    let fn = unsafeBitCast(imp, to: IsRunningFn.self)
    return fn(nsObj, sel).boolValue
}

/// Runs `work` on the Main Thread when `NSApp` is actively running its Cocoa runloop (as in a GUI
/// Tauri app), or directly on the caller thread in headless tests where no main runloop exists.
private func runOnMainIfAppRunning<T: Sendable>(_ work: @Sendable () -> T) -> T {
    if Thread.isMainThread {
        return work()
    }
    if isAppKitRunLoopActive() {
        return DispatchQueue.main.sync(execute: work)
    }
    return work()
}

/// Runs a `@MainActor`-isolated closure on the Main Thread (never deadlocking if called on main).
private func runOnMainActor<T: Sendable>(_ work: @MainActor @Sendable () -> T) -> T {
    if Thread.isMainThread {
        return MainActor.assumeIsolated(work)
    }
    return DispatchQueue.main.sync {
        MainActor.assumeIsolated(work)
    }
}

// MARK: - Binary Serialization Helpers (Little-Endian)

private func appendUInt8(_ buf: inout Data, _ v: UInt8) {
    buf.append(v)
}

private func appendUInt32LE(_ buf: inout Data, _ v: UInt32) {
    var le = v.littleEndian
    withUnsafeBytes(of: &le) { buf.append(contentsOf: $0) }
}

private func appendInt64LE(_ buf: inout Data, _ v: Int64) {
    var le = v.littleEndian
    withUnsafeBytes(of: &le) { buf.append(contentsOf: $0) }
}

@discardableResult
private func appendOptionalField(_ buf: inout Data, _ data: Data?) -> Bool {
    guard let data else {
        appendUInt32LE(&buf, UInt32.max)
        return true
    }
    // `UInt32.max` is the `None` sentinel, so valid field lengths must be strictly `< UInt32.max`.
    guard data.count < Int(UInt32.max) else {
        return false
    }
    appendUInt32LE(&buf, UInt32(data.count))
    buf.append(data)
    return true
}

// MARK: - NSPasteboard Metadata & Attribution Helpers

private let originPasteboardType = NSPasteboard.PasteboardType("com.unisync.origin")
private let transientPasteboardType = NSPasteboard.PasteboardType("org.nspasteboard.TransientType")
private let autoGeneratedPasteboardType = NSPasteboard.PasteboardType("org.nspasteboard.AutoGeneratedType")
private let sourceAppPasteboardType = NSPasteboard.PasteboardType("org.nspasteboard.source")
private let pngPasteboardType = NSPasteboard.PasteboardType("public.png")
private let jpegPasteboardType = NSPasteboard.PasteboardType("public.jpeg")
private let tiffPasteboardType = NSPasteboard.PasteboardType("public.tiff")
private let bmpPasteboardType = NSPasteboard.PasteboardType("com.microsoft.bmp")
private let legacyBmpPasteboardType = NSPasteboard.PasteboardType("public.bmp")
private let heicPasteboardType = NSPasteboard.PasteboardType("public.heic")
private let heifPasteboardType = NSPasteboard.PasteboardType("public.heif")
private let webpPasteboardType = NSPasteboard.PasteboardType("org.webmproject.webp")
private let gifPasteboardType = NSPasteboard.PasteboardType("com.compuserve.gif")
private let htmlPasteboardType = NSPasteboard.PasteboardType("public.html")
private let rtfPasteboardType = NSPasteboard.PasteboardType("public.rtf")
private let utf8TextPasteboardType = NSPasteboard.PasteboardType("public.utf8-plain-text")
private let plainTextPasteboardType = NSPasteboard.PasteboardType("public.plain-text")
private let utf16PlainTextPasteboardType = NSPasteboard.PasteboardType("public.utf16-plain-text")
private let utf16ExternalPlainTextPasteboardType = NSPasteboard.PasteboardType("public.utf16-external-plain-text")
private let urlPasteboardType = NSPasteboard.PasteboardType("public.url")
private let fileURLPasteboardType = NSPasteboard.PasteboardType("public.file-url")

private func collectAdvertisedTypes(_ pb: NSPasteboard) -> [String] {
    var seen = Set<String>()
    var ordered: [String] = []

    if let topTypes = pb.types {
        for t in topTypes where seen.insert(t.rawValue).inserted {
            ordered.append(t.rawValue)
        }
    }
    if let items = pb.pasteboardItems {
        for item in items {
            for t in item.types where seen.insert(t.rawValue).inserted {
                ordered.append(t.rawValue)
            }
        }
    }
    return ordered
}

private func resolveSourceApp(_ pb: NSPasteboard) -> (bundleId: String?, appName: String?) {
    let frontmost = NSWorkspace.shared.frontmostApplication

    if let explicitBundleId = pb.string(forType: sourceAppPasteboardType), !explicitBundleId.isEmpty {
        if let frontmost, frontmost.bundleIdentifier == explicitBundleId {
            return (explicitBundleId, frontmost.localizedName)
        }
        if let running = NSRunningApplication.runningApplications(withBundleIdentifier: explicitBundleId).first {
            return (explicitBundleId, running.localizedName)
        }
        if let appUrl = NSWorkspace.shared.urlForApplication(withBundleIdentifier: explicitBundleId) {
            let name = FileManager.default.displayName(atPath: appUrl.path)
            return (explicitBundleId, name)
        }
        return (explicitBundleId, nil)
    }

    return (frontmost?.bundleIdentifier, frontmost?.localizedName)
}

private func decodePlainTextFallback(_ pb: NSPasteboard) -> String? {
    let directTypes: [NSPasteboard.PasteboardType] = [
        utf8TextPasteboardType,
        .string,
        plainTextPasteboardType,
        utf16PlainTextPasteboardType,
        utf16ExternalPlainTextPasteboardType,
    ]
    for type in directTypes {
        if let s = pb.string(forType: type), !s.isEmpty {
            return s
        }
    }

    // Raw UTF-16 / plain-text Data fallback for apps that populate raw bytes without NSString bridging.
    for type in [utf16PlainTextPasteboardType, utf16ExternalPlainTextPasteboardType] {
        if let raw = pb.data(forType: type), !raw.isEmpty {
            if let s = String(data: raw, encoding: .utf16), !s.isEmpty {
                return s
            }
            if let s = String(data: raw, encoding: .utf16LittleEndian), !s.isEmpty {
                return s
            }
            if let s = String(data: raw, encoding: .utf16BigEndian), !s.isEmpty {
                return s
            }
        }
    }
    if let raw = pb.data(forType: plainTextPasteboardType), !raw.isEmpty {
        if let s = String(data: raw, encoding: .utf8), !s.isEmpty {
            return s
        }
        if let s = String(data: raw, encoding: .utf16), !s.isEmpty {
            return s
        }
    }

    if let urlString = pb.string(forType: urlPasteboardType), !urlString.isEmpty {
        return urlString
    }
    return nil
}

private func canonicalMimeAndUti(for cgSourceType: String) -> (mime: String, uti: String)? {
    switch cgSourceType.lowercased() {
    case "public.png":
        return ("image/png", "public.png")
    case "public.jpeg", "public.jpg":
        return ("image/jpeg", "public.jpeg")
    case "public.tiff":
        return ("image/tiff", "public.tiff")
    case "com.microsoft.bmp", "public.bmp":
        return ("image/bmp", "com.microsoft.bmp")
    default:
        return nil
    }
}

private func isTranscodableImageSourceType(_ cgSourceType: String) -> Bool {
    switch cgSourceType.lowercased() {
    case "public.heic", "public.heif", "org.webmproject.webp", "com.compuserve.gif":
        return true
    default:
        return false
    }
}

private func encodeCGImageAsPNG(_ image: CGImage) -> Data? {
    let mutableData = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(
        mutableData as CFMutableData,
        UTType.png.identifier as CFString,
        1,
        nil
    ) else {
        return nil
    }
    CGImageDestinationAddImage(dest, image, nil)
    guard CGImageDestinationFinalize(dest) else {
        return nil
    }
    let out = mutableData as Data
    return out.isEmpty ? nil : out
}

private func extractSnapshotImage(
    _ data: Data
) -> (bytes: Data, mime: String, uti: String, width: UInt32, height: UInt32)? {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil),
          CGImageSourceGetCount(src) > 0,
          let sourceType = CGImageSourceGetType(src) as String? else {
        return nil
    }

    if let mapped = canonicalMimeAndUti(for: sourceType),
       let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any] {
        let width = (props[kCGImagePropertyPixelWidth] as? NSNumber)?.uint32Value ?? 0
        let height = (props[kCGImagePropertyPixelHeight] as? NSNumber)?.uint32Value ?? 0
        guard width > 0, height > 0 else { return nil }
        return (data, mapped.mime, mapped.uti, width, height)
    }

    // Transcode HEIC / HEIF / WebP / GIF into lossless PNG for universal cross-platform sync.
    if isTranscodableImageSourceType(sourceType),
       let cgImage = CGImageSourceCreateImageAtIndex(src, 0, nil),
       cgImage.width > 0,
       cgImage.height > 0,
       let pngBytes = encodeCGImageAsPNG(cgImage) {
        return (pngBytes, "image/png", "public.png", UInt32(cgImage.width), UInt32(cgImage.height))
    }

    return nil
}

private func decodeImageForWrite(_ data: Data) -> (cgImage: CGImage, mime: String, uti: String)? {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil),
          CGImageSourceGetCount(src) > 0,
          let sourceType = CGImageSourceGetType(src) as String?,
          let mapped = canonicalMimeAndUti(for: sourceType),
          let cgImage = CGImageSourceCreateImageAtIndex(src, 0, nil),
          cgImage.width > 0,
          cgImage.height > 0 else {
        return nil
    }
    return (cgImage, mapped.mime, mapped.uti)
}

private func collectLocalFilePaths(_ pb: NSPasteboard) -> [String] {
    var paths: [String] = []
    var seen = Set<String>()

    if let items = pb.pasteboardItems {
        for item in items {
            if let urlStr = item.string(forType: .fileURL) ?? item.string(forType: fileURLPasteboardType),
               let url = URL(string: urlStr),
               url.isFileURL {
                let resolved = url.standardizedFileURL.path
                if !resolved.isEmpty && seen.insert(resolved).inserted {
                    paths.append(resolved)
                }
            }
        }
    }

    if paths.isEmpty {
        let legacyType = NSPasteboard.PasteboardType("NSFilenamesPboardType")
        if let list = pb.propertyList(forType: legacyType) as? [String] {
            for p in list where !p.isEmpty && seen.insert(p).inserted {
                paths.append(p)
            }
        }
    }

    return paths
}

// MARK: - NSPasteboard Probe & Snapshot FFI

@_cdecl("unisync_macos_pb_change_count")
public func unisync_macos_pb_change_count() -> Int64 {
    return Int64(NSPasteboard.general.changeCount)
}

/// Probes only pasteboard metadata (changeCount, advertised UTIs, source app) with
/// before/after changeCount torn-read verification and WITHOUT reading sensitive payload bytes.
@_cdecl("unisync_macos_pb_probe")
public func unisync_macos_pb_probe(
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    let result: (before: Int64, after: Int64, types: [String], bundleId: String?, appName: String?) =
        runOnMainIfAppRunning {
            let pb = NSPasteboard.general
            let beforeCount = Int64(pb.changeCount)
            let types = collectAdvertisedTypes(pb)
            let (bundleId, appName) = resolveSourceApp(pb)
            let afterCount = Int64(pb.changeCount)
            return (beforeCount, afterCount, types, bundleId, appName)
        }

    let tornRead = (result.before != result.after)
    var payload: [String: Any] = [
        "before_change_count": result.before,
        "after_change_count": result.after,
        "torn_read": tornRead,
        "advertised_formats": result.types,
    ]
    if let bundleId = result.bundleId {
        payload["source_app_id"] = bundleId
    }
    if let appName = result.appName {
        payload["source_app_name"] = appName
    }

    guard let jsonData = try? JSONSerialization.data(withJSONObject: payload, options: []) else {
        allocateCString("failed to serialize pasteboard probe", outPtr: outPtr, outLen: outLen)
        return -1
    }
    return allocateCBytes(from: jsonData, outPtr: outPtr, outLen: outLen) ? 0 : -1
}

private struct RawPasteboardRead: Sendable {
    let beforeCount: Int64
    let afterCount: Int64
    let types: [String]
    let bundleId: String?
    let appName: String?
    let plainTextData: Data?
    let htmlData: Data?
    let rtfData: Data?
    let candidateImageBlobs: [Data]
    let filePaths: [String]
}

/// Reads full multi-representation snapshot with before/after changeCount torn-read verification.
/// Preserves raw PNG/JPEG/TIFF/BMP bytes (144 DPI HiDPI screenshots) without NSImage downscaling,
/// and transcodes HEIC/HEIF/WebP/GIF images to lossless PNG off the main thread.
@_cdecl("unisync_macos_pb_read_snapshot")
public func unisync_macos_pb_read_snapshot(
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    // Perform fast AppKit pasteboard reads on Main Thread when NSApp is active, then run ImageIO
    // inspection/transcoding on the caller's worker thread so the UI never blocks.
    let raw: RawPasteboardRead = runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        let beforeCount = Int64(pb.changeCount)
        let types = collectAdvertisedTypes(pb)
        let (bundleId, appName) = resolveSourceApp(pb)

        let plainTextData = decodePlainTextFallback(pb).map { Data($0.utf8) }

        let htmlData: Data? = {
            if let s = pb.string(forType: htmlPasteboardType) ?? pb.string(forType: .html), !s.isEmpty {
                return Data(s.utf8)
            }
            return pb.data(forType: htmlPasteboardType) ?? pb.data(forType: .html)
        }()
        let rtfData: Data? = pb.data(forType: rtfPasteboardType) ?? pb.data(forType: .rtf)

        // Deduplicated image UTIs in fidelity priority order (PNG -> JPEG -> TIFF -> BMP -> HEIC/HEIF/WebP/GIF).
        let imageCandidates: [NSPasteboard.PasteboardType] = [
            pngPasteboardType,
            jpegPasteboardType,
            tiffPasteboardType,
            bmpPasteboardType,
            legacyBmpPasteboardType,
            heicPasteboardType,
            heifPasteboardType,
            webpPasteboardType,
            gifPasteboardType,
        ]
        var blobs: [Data] = []
        for candidateType in imageCandidates {
            if let candidate = pb.data(forType: candidateType), !candidate.isEmpty {
                blobs.append(candidate)
            }
        }

        let filePaths = collectLocalFilePaths(pb)
        let afterCount = Int64(pb.changeCount)
        return RawPasteboardRead(
            beforeCount: beforeCount,
            afterCount: afterCount,
            types: types,
            bundleId: bundleId,
            appName: appName,
            plainTextData: plainTextData,
            htmlData: htmlData,
            rtfData: rtfData,
            candidateImageBlobs: blobs,
            filePaths: filePaths
        )
    }

    var imageData: Data? = nil
    var imageMime: Data? = nil
    var imageWidth: UInt32 = 0
    var imageHeight: UInt32 = 0

    for candidate in raw.candidateImageBlobs {
        if let extracted = extractSnapshotImage(candidate) {
            imageData = extracted.bytes
            imageMime = Data(extracted.mime.utf8)
            imageWidth = extracted.width
            imageHeight = extracted.height
            break
        }
    }

    let tornRead: UInt8 = (raw.beforeCount != raw.afterCount) ? 1 : 0
    let typesJson = (try? JSONSerialization.data(withJSONObject: raw.types, options: [])) ?? Data("[]".utf8)
    let filesJson = (try? JSONSerialization.data(withJSONObject: raw.filePaths, options: [])) ?? Data("[]".utf8)

    var buf = Data()
    appendInt64LE(&buf, raw.beforeCount)
    appendInt64LE(&buf, raw.afterCount)
    appendUInt8(&buf, tornRead)
    appendUInt8(&buf, 0) // reserved flags
    appendUInt32LE(&buf, imageWidth)
    appendUInt32LE(&buf, imageHeight)

    let ok = appendOptionalField(&buf, typesJson)
        && appendOptionalField(&buf, raw.bundleId.map { Data($0.utf8) })
        && appendOptionalField(&buf, raw.appName.map { Data($0.utf8) })
        && appendOptionalField(&buf, raw.plainTextData)
        && appendOptionalField(&buf, raw.htmlData)
        && appendOptionalField(&buf, raw.rtfData)
        && appendOptionalField(&buf, imageData)
        && appendOptionalField(&buf, imageMime)
        && appendOptionalField(&buf, filesJson)

    guard ok else {
        allocateCString("pasteboard field exceeded maximum 4 GiB frame size", outPtr: outPtr, outLen: outLen)
        return -2
    }

    return allocateCBytes(from: buf, outPtr: outPtr, outLen: outLen) ? 0 : -1
}

/// Writes multi-representation text/HTML/RTF atomically with `com.unisync.origin` marker.
/// Never clears `NSPasteboard.general` when no non-empty payload is provided.
@_cdecl("unisync_macos_pb_write_text")
public func unisync_macos_pb_write_text(
    _ originPtr: UnsafePointer<UInt8>?,
    _ originLen: Int,
    _ plainPtr: UnsafePointer<UInt8>?,
    _ plainLen: Int,
    _ htmlPtr: UnsafePointer<UInt8>?,
    _ htmlLen: Int,
    _ rtfPtr: UnsafePointer<UInt8>?,
    _ rtfLen: Int
) -> Int64 {
    return unisync_macos_pb_write_text_with_url(
        originPtr,
        originLen,
        plainPtr,
        plainLen,
        nil,
        0,
        htmlPtr,
        htmlLen,
        rtfPtr,
        rtfLen
    )
}

/// Writes multi-representation text/URL/HTML/RTF atomically with `com.unisync.origin` marker.
@_cdecl("unisync_macos_pb_write_text_with_url")
public func unisync_macos_pb_write_text_with_url(
    _ originPtr: UnsafePointer<UInt8>?,
    _ originLen: Int,
    _ plainPtr: UnsafePointer<UInt8>?,
    _ plainLen: Int,
    _ urlPtr: UnsafePointer<UInt8>?,
    _ urlLen: Int,
    _ htmlPtr: UnsafePointer<UInt8>?,
    _ htmlLen: Int,
    _ rtfPtr: UnsafePointer<UInt8>?,
    _ rtfLen: Int
) -> Int64 {
    let plain = dataFromBytes(plainPtr, plainLen).flatMap { $0.isEmpty ? nil : $0 }
    let urlData = dataFromBytes(urlPtr, urlLen).flatMap { $0.isEmpty ? nil : $0 }
    let html = dataFromBytes(htmlPtr, htmlLen).flatMap { $0.isEmpty ? nil : $0 }
    let rtf = dataFromBytes(rtfPtr, rtfLen).flatMap { $0.isEmpty ? nil : $0 }
    guard plain != nil || urlData != nil || html != nil || rtf != nil else {
        return -1
    }

    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)

    return runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        let item = NSPasteboardItem()

        item.setData(originData, forType: originPasteboardType)

        if let plain {
            item.setData(plain, forType: utf8TextPasteboardType)
        }
        if let urlData {
            item.setData(urlData, forType: urlPasteboardType)
        }
        if let html {
            item.setData(html, forType: htmlPasteboardType)
        }
        if let rtf {
            item.setData(rtf, forType: rtfPasteboardType)
        }

        pb.clearContents()
        let ok = pb.writeObjects([item])
        return ok ? Int64(pb.changeCount) : -1
    }
}

/// Writes an ephemeral OTP code to `NSPasteboard.general` tagged with `com.unisync.origin`,
/// `org.nspasteboard.TransientType`, and `org.nspasteboard.AutoGeneratedType` so `Cmd+V`
/// works immediately while third-party clipboard managers ignore the transient 2FA code and
/// UniSync avoids echo loops.
@_cdecl("unisync_macos_pb_write_otp")
public func unisync_macos_pb_write_otp(
    _ originPtr: UnsafePointer<UInt8>?,
    _ originLen: Int,
    _ codePtr: UnsafePointer<UInt8>?,
    _ codeLen: Int
) -> Int64 {
    guard let codeData = dataFromBytes(codePtr, codeLen), !codeData.isEmpty else {
        return -1
    }
    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync-otp".utf8)
    let emptyMarker = Data()

    return runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        let item = NSPasteboardItem()
        item.setData(originData, forType: originPasteboardType)
        item.setData(emptyMarker, forType: transientPasteboardType)
        item.setData(emptyMarker, forType: autoGeneratedPasteboardType)
        item.setData(codeData, forType: utf8TextPasteboardType)

        pb.clearContents()
        let ok = pb.writeObjects([item])
        return ok ? Int64(pb.changeCount) : -1
    }
}

/// Clears `NSPasteboard.general` ONLY if its current plain-text content (trimmed) matches
/// `expectedCode` (trimmed). Returns `1` when cleared, `0` when unchanged, `-1` on invalid input.
@_cdecl("unisync_macos_pb_clear_if_matches")
public func unisync_macos_pb_clear_if_matches(
    _ codePtr: UnsafePointer<UInt8>?,
    _ codeLen: Int
) -> Int32 {
    guard let expectedRaw = stringFromBytes(codePtr, codeLen) else {
        return -1
    }
    let expected = expectedRaw.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !expected.isEmpty else {
        return 0
    }

    return runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        guard let currentRaw = decodePlainTextFallback(pb) else {
            return 0
        }
        let current = currentRaw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard current == expected else {
            return 0
        }
        pb.clearContents()
        return 1
    }
}

/// Decodes a macOS Messages `attributedBody` archive (`NSKeyedArchiver` or legacy `NSUnarchiver`)
/// into its plain UTF-8 string without persisting or logging the message body.
@_cdecl("unisync_macos_decode_attributed_body")
public func unisync_macos_decode_attributed_body(
    _ dataPtr: UnsafePointer<UInt8>?,
    _ dataLen: Int,
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let raw = dataFromBytes(dataPtr, dataLen), !raw.isEmpty else {
        return -1
    }
    if let attr = try? NSKeyedUnarchiver.unarchivedObject(ofClass: NSAttributedString.self, from: raw) {
        let text = attr.string
        if !text.isEmpty {
            allocateCString(text, outPtr: outPtr, outLen: outLen)
            return 0
        }
    }
    return 1
}

/// Writes verified, MIME-correct image bytes (BMP/PNG/TIFF/JPEG) atomically with `com.unisync.origin`.
/// Decodes via ImageIO on the caller thread BEFORE touching `NSPasteboard.general`.
@_cdecl("unisync_macos_pb_write_image")
public func unisync_macos_pb_write_image(
    _ originPtr: UnsafePointer<UInt8>?,
    _ originLen: Int,
    _ bytesPtr: UnsafePointer<UInt8>?,
    _ bytesLen: Int,
    _ utiPtr: UnsafePointer<UInt8>?,
    _ utiLen: Int
) -> Int64 {
    guard let imageData = dataFromBytes(bytesPtr, bytesLen), !imageData.isEmpty else {
        return -1
    }
    // Decode and identify true format off the main thread BEFORE touching NSPasteboard.general.
    guard let decoded = decodeImageForWrite(imageData) else {
        return -1
    }
    let _ = stringFromBytes(utiPtr, utiLen)

    // For BMP payloads (e.g. from Windows CF_DIB), transcode a companion PNG slot off the main thread
    // so Chromium/Electron/Notes apps on macOS can paste while BMP-aware apps receive exact BMP.
    let companionPng: Data? = (decoded.uti == "com.microsoft.bmp") ? encodeCGImageAsPNG(decoded.cgImage) : nil
    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)
    let targetUti = decoded.uti

    return runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        let item = NSPasteboardItem()
        item.setData(originData, forType: originPasteboardType)
        item.setData(imageData, forType: NSPasteboard.PasteboardType(targetUti))
        if let companionPng {
            item.setData(companionPng, forType: pngPasteboardType)
        }

        pb.clearContents()
        let ok = pb.writeObjects([item])
        return ok ? Int64(pb.changeCount) : -1
    }
}

// MARK: - Lazy Remote File Provisioning (NSPasteboardItemDataProvider)

public typealias UnisyncLazyFileProvideFn = @convention(c) (
    UInt64,
    UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    UnsafeMutablePointer<Int>?
) -> Int32

public typealias UnisyncLazyFileFreePathFn = @convention(c) (
    UnsafeMutablePointer<UInt8>?,
    Int
) -> Void

public typealias UnisyncLazyFileReleaseFn = @convention(c) (UInt64) -> Void

private final class LazyProviderRegistry: @unchecked Sendable {
    static let shared = LazyProviderRegistry()
    private let lock = NSLock()
    private var providers: [UInt64: UniSyncLazyFileProvider] = [:]
    private var fulfilledURLs: [UInt64: String] = [:]
    private var fulfilledOrder: [UInt64] = []
    private static let maxFulfilledCache = 64

    func insert(_ list: [UniSyncLazyFileProvider]) {
        lock.lock()
        for p in list {
            providers[p.token] = p
        }
        lock.unlock()
    }

    func get(_ token: UInt64) -> UniSyncLazyFileProvider? {
        lock.lock()
        defer { lock.unlock() }
        return providers[token]
    }

    func recordFulfilled(_ token: UInt64, url: String) {
        lock.lock()
        if fulfilledURLs[token] == nil {
            fulfilledOrder.append(token)
        }
        fulfilledURLs[token] = url
        while fulfilledOrder.count > Self.maxFulfilledCache {
            let evicted = fulfilledOrder.removeFirst()
            fulfilledURLs.removeValue(forKey: evicted)
        }
        lock.unlock()
    }

    func fulfilledURL(_ token: UInt64) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return fulfilledURLs[token]
    }

    func remove(_ token: UInt64) {
        lock.lock()
        providers.removeValue(forKey: token)
        lock.unlock()
    }
}

private final class UniSyncLazyFileProvider: NSObject, NSPasteboardItemDataProvider, @unchecked Sendable {
    let token: UInt64
    let provideFn: UnisyncLazyFileProvideFn
    let freePathFn: UnisyncLazyFileFreePathFn
    let releaseFn: UnisyncLazyFileReleaseFn?

    private let stateLock = NSLock()
    private let fulfillLock = NSLock()
    private weak var _pasteboardItem: NSPasteboardItem?
    private var _released = false
    private var _lastFulfilledFileURL: String? = nil

    var pasteboardItem: NSPasteboardItem? {
        stateLock.lock()
        defer { stateLock.unlock() }
        return _pasteboardItem
    }

    var lastFulfilledFileURL: String? {
        stateLock.lock()
        defer { stateLock.unlock() }
        return _lastFulfilledFileURL
    }

    init(
        token: UInt64,
        pasteboardItem: NSPasteboardItem,
        provideFn: @escaping UnisyncLazyFileProvideFn,
        freePathFn: @escaping UnisyncLazyFileFreePathFn,
        releaseFn: UnisyncLazyFileReleaseFn?
    ) {
        self.token = token
        self._pasteboardItem = pasteboardItem
        self.provideFn = provideFn
        self.freePathFn = freePathFn
        self.releaseFn = releaseFn
        super.init()
    }

    func pasteboard(_ pasteboard: NSPasteboard?, item: NSPasteboardItem, provideDataForType type: NSPasteboard.PasteboardType) {
        guard type == .fileURL || type == fileURLPasteboardType else {
            return
        }
        let newlyResolvedURL: String? = {
            fulfillLock.lock()
            defer { fulfillLock.unlock() }
            if lastFulfilledFileURL != nil {
                return nil
            }
            var pathPtr: UnsafeMutablePointer<UInt8>? = nil
            var pathLen: Int = 0
            let status = provideFn(token, &pathPtr, &pathLen)
            guard status == 0, let validPtr = pathPtr, pathLen > 0 else {
                if let p = pathPtr {
                    freePathFn(p, pathLen)
                }
                return nil
            }
            let pathData = Data(bytes: validPtr, count: pathLen)
            freePathFn(validPtr, pathLen)

            guard let stagedPath = String(data: pathData, encoding: .utf8), !stagedPath.isEmpty else {
                return nil
            }
            let urlStr = URL(fileURLWithPath: stagedPath).absoluteString
            stateLock.lock()
            _lastFulfilledFileURL = urlStr
            stateLock.unlock()
            LazyProviderRegistry.shared.recordFulfilled(token, url: urlStr)
            return urlStr
        }()

        // Call `item.setString` once outside `fulfillLock`: AppKit may synchronously invoke
        // `pasteboardFinishedWithDataProvider` -> `releaseOnce()` once all promised types
        // are fulfilled.
        if let urlStr = newlyResolvedURL {
            item.setString(urlStr, forType: .fileURL)
        }
    }

    func pasteboardFinishedWithDataProvider(_ pasteboard: NSPasteboard) {
        releaseOnce()
    }

    func releaseOnce() {
        stateLock.lock()
        let shouldRelease = !_released
        _released = true
        stateLock.unlock()

        LazyProviderRegistry.shared.remove(token)

        if shouldRelease {
            releaseFn?(token)
        }
    }
}

/// Registers lazy remote file promises on `NSPasteboard.general` with `com.unisync.origin`.
/// Zero file bytes are transferred until a target app requests `.fileURL` on Cmd+V.
@_cdecl("unisync_macos_pb_write_lazy_files")
public func unisync_macos_pb_write_lazy_files(
    _ originPtr: UnsafePointer<UInt8>?,
    _ originLen: Int,
    _ tokensPtr: UnsafePointer<UInt64>?,
    _ tokenCount: Int,
    _ provideFn: UnisyncLazyFileProvideFn?,
    _ freePathFn: UnisyncLazyFileFreePathFn?,
    _ releaseFn: UnisyncLazyFileReleaseFn?
) -> Int64 {
    guard let tokensPtr,
          tokenCount > 0,
          let provideFn,
          let freePathFn else {
        return -1
    }

    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)
    let tokens = Array(UnsafeBufferPointer(start: tokensPtr, count: tokenCount))

    return runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        var items: [NSPasteboardItem] = []
        var newProviders: [UniSyncLazyFileProvider] = []
        items.reserveCapacity(tokens.count)
        newProviders.reserveCapacity(tokens.count)

        for token in tokens {
            let item = NSPasteboardItem()
            item.setData(originData, forType: originPasteboardType)

            let provider = UniSyncLazyFileProvider(
                token: token,
                pasteboardItem: item,
                provideFn: provideFn,
                freePathFn: freePathFn,
                releaseFn: releaseFn
            )
            item.setDataProvider(provider, forTypes: [.fileURL])
            items.append(item)
            newProviders.append(provider)
        }

        LazyProviderRegistry.shared.insert(newProviders)

        pb.clearContents()
        let ok = pb.writeObjects(items)
        if !ok {
            for p in newProviders {
                p.releaseOnce()
            }
            return -1
        }
        return Int64(pb.changeCount)
    }
}

/// Directly invokes `NSPasteboardItemDataProvider.pasteboard(_:item:provideDataForType:)` for
/// a registered lazy token — allowing headless tests without a Cocoa `NSApplication` main
/// runloop to verify full Swift -> Rust lazy pull & staging end-to-end.
@_cdecl("unisync_macos_pb_fulfill_lazy_token")
public func unisync_macos_pb_fulfill_lazy_token(
    _ token: UInt64,
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    if let provider = LazyProviderRegistry.shared.get(token) {
        let item = provider.pasteboardItem ?? NSPasteboardItem()
        provider.pasteboard(NSPasteboard.general, item: item, provideDataForType: .fileURL)

        guard let urlStr = provider.lastFulfilledFileURL else {
            allocateCString("lazy provider did not fulfill fileURL", outPtr: outPtr, outLen: outLen)
            return -2
        }
        let data = Data(urlStr.utf8)
        return allocateCBytes(from: data, outPtr: outPtr, outLen: outLen) ? 0 : -3
    }
    if let cachedURL = LazyProviderRegistry.shared.fulfilledURL(token) {
        let data = Data(cachedURL.utf8)
        return allocateCBytes(from: data, outPtr: outPtr, outLen: outLen) ? 0 : -3
    }
    allocateCString("lazy file provider token not found", outPtr: outPtr, outLen: outLen)
    return -1
}

// MARK: - Pasteboard Save / Restore (Polite Test Isolation)

private final class SavedPasteboardSnapshot: @unchecked Sendable {
    let items: [[NSPasteboard.PasteboardType: Data]]
    init(items: [[NSPasteboard.PasteboardType: Data]]) {
        self.items = items
    }
}

@_cdecl("unisync_macos_pb_backup")
public func unisync_macos_pb_backup() -> UnsafeMutableRawPointer? {
    let snap: SavedPasteboardSnapshot = runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        var savedItems: [[NSPasteboard.PasteboardType: Data]] = []
        if let items = pb.pasteboardItems {
            for item in items {
                var dict: [NSPasteboard.PasteboardType: Data] = [:]
                for t in item.types {
                    if let d = item.data(forType: t) {
                        dict[t] = d
                    }
                }
                if !dict.isEmpty {
                    savedItems.append(dict)
                }
            }
        }
        return SavedPasteboardSnapshot(items: savedItems)
    }
    return Unmanaged.passRetained(snap).toOpaque()
}

@_cdecl("unisync_macos_pb_restore")
public func unisync_macos_pb_restore(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let snap = Unmanaged<SavedPasteboardSnapshot>.fromOpaque(handle).takeRetainedValue()
    runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        pb.clearContents()
        if snap.items.isEmpty {
            return
        }
        var restored: [NSPasteboardItem] = []
        for dict in snap.items {
            let item = NSPasteboardItem()
            for (t, d) in dict {
                item.setData(d, forType: t)
            }
            restored.append(item)
        }
        _ = pb.writeObjects(restored)
    }
}

// MARK: - Non-Activating Floating Window, Previous-App Focus & Auto-Paste

private final class PreviousAppTracker: @unchecked Sendable {
    static let shared = PreviousAppTracker()
    private let lock = NSLock()
    private var previousAppPID: pid_t? = nil

    func remember(_ pid: pid_t) {
        lock.lock()
        previousAppPID = pid
        lock.unlock()
    }

    func getPID() -> pid_t? {
        lock.lock()
        defer { lock.unlock() }
        return previousAppPID
    }
}

private struct SendableWindowPointer: @unchecked Sendable {
    let raw: UnsafeMutableRawPointer
}

@_cdecl("unisync_macos_make_window_non_activating")
public func unisync_macos_make_window_non_activating(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        window.styleMask.insert(.nonactivatingPanel)
        window.level = .floating
        window.hidesOnDeactivate = false
        window.collectionBehavior.insert([
            .canJoinAllSpaces,
            .fullScreenAuxiliary,
            .transient,
            .ignoresCycle,
        ])

        if let panel = window as? NSPanel {
            panel.isFloatingPanel = true
            panel.becomesKeyOnlyIfNeeded = true
        }
    }
    return 0
}

@_cdecl("unisync_macos_configure_non_activating_floating_panel")
public func unisync_macos_configure_non_activating_floating_panel(
    _ windowPtr: UnsafeMutableRawPointer?
) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        window.styleMask.insert(.nonactivatingPanel)
        window.level = .floating
        window.hidesOnDeactivate = false
        window.collectionBehavior.insert([
            .canJoinAllSpaces,
            .fullScreenAuxiliary,
            .transient,
            .ignoresCycle,
        ])

        if let panel = window as? NSPanel {
            panel.isFloatingPanel = true
            panel.becomesKeyOnlyIfNeeded = true
            panel.worksWhenModal = true
        }
    }
    return 0
}

@_cdecl("unisync_macos_get_cursor_pos")
public func unisync_macos_get_cursor_pos(
    _ outX: UnsafeMutablePointer<Double>?,
    _ outY: UnsafeMutablePointer<Double>?
) -> Int32 {
    guard let outX, let outY else { return -1 }
    if let ev = CGEvent(source: nil) {
        let loc = ev.location
        outX.pointee = Double(loc.x)
        outY.pointee = Double(loc.y)
        return 0
    }
    // NSEvent.mouseLocation uses bottom-left origin; convert to CoreGraphics top-left display origin.
    let pt = NSEvent.mouseLocation
    let primaryHeight = Double(CGDisplayBounds(CGMainDisplayID()).height)
    outX.pointee = Double(pt.x)
    outY.pointee = primaryHeight - Double(pt.y)
    return 0
}

@_cdecl("unisync_macos_is_accessibility_trusted")
public func unisync_macos_is_accessibility_trusted(_ prompt: Bool) -> Bool {
    // Use the stable documented CFString value of `kAXTrustedCheckOptionPrompt` to stay Swift 6 safe.
    let options = ["AXTrustedCheckOptionPrompt": prompt] as CFDictionary
    return AXIsProcessTrustedWithOptions(options)
}

/// Remembers the currently frontmost external application so auto-paste can restore focus before Cmd+V.
@_cdecl("unisync_macos_remember_frontmost_app")
public func unisync_macos_remember_frontmost_app() -> Int32 {
    let selfPID = ProcessInfo.processInfo.processIdentifier
    let remembered: Bool = runOnMainIfAppRunning {
        guard let frontmost = NSWorkspace.shared.frontmostApplication,
              frontmost.processIdentifier != selfPID else {
            return false
        }
        PreviousAppTracker.shared.remember(frontmost.processIdentifier)
        return true
    }
    return remembered ? 0 : 1
}

/// Deactivates UniSync (or reactivates the previously focused application) so a synthesized `Cmd+V`
/// lands cleanly in the user's target application instead of UniSync itself.
@_cdecl("unisync_macos_deactivate_and_activate_previous")
public func unisync_macos_deactivate_and_activate_previous() -> Int32 {
    let selfPID = ProcessInfo.processInfo.processIdentifier
    let previousPID = PreviousAppTracker.shared.getPID()

    if !isAppKitRunLoopActive() {
        if let pid = previousPID,
           pid != selfPID,
           let target = NSRunningApplication(processIdentifier: pid),
           !target.isTerminated {
            _ = target.activate(options: [])
            return 0
        }
        return 1
    }

    let restored: Bool = runOnMainActor {
        if let pid = previousPID,
           pid != selfPID,
           let target = NSRunningApplication(processIdentifier: pid),
           !target.isTerminated {
            _ = target.activate(options: [])
            return true
        }
        if let app = NSApp, app.isActive {
            app.hide(nil)
            return true
        }
        return false
    }
    return restored ? 0 : 1
}

private func lookupVirtualKeyCode(
    for targetLower: String,
    layoutPtr: UnsafePointer<UCKeyboardLayout>,
    modifierKeyState: UInt32
) -> CGKeyCode? {
    let kbdType = UInt32(LMGetKbdType())
    for keyCode in 0..<128 {
        var deadKeyState: UInt32 = 0
        var chars: [UniChar] = [0, 0, 0, 0]
        var actualLength: Int = 0
        let status = UCKeyTranslate(
            layoutPtr,
            UInt16(keyCode),
            UInt16(kUCKeyActionDown),
            modifierKeyState,
            kbdType,
            OptionBits(kUCKeyTranslateNoDeadKeysBit),
            &deadKeyState,
            chars.count,
            &actualLength,
            &chars
        )
        if status == noErr && actualLength > 0 {
            let translated = String(utf16CodeUnits: chars, count: actualLength).lowercased()
            if translated == targetLower {
                return CGKeyCode(keyCode)
            }
        }
    }
    return nil
}

/// Dynamically resolves the hardware virtual keycode for `"v"` under the active macOS keyboard
/// layout (supporting QWERTY, Dvorak, Dvorak-QWERTY ⌘, Colemak, AZERTY, etc.), falling back to
/// `kVK_ANSI_V`.
private func resolveVirtualKeyCodeForV() -> CGKeyCode {
    let fallback = CGKeyCode(kVK_ANSI_V)
    return runOnMainIfAppRunning {
        guard let sourceRef = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let rawLayoutProp = TISGetInputSourceProperty(sourceRef, kTISPropertyUnicodeKeyLayoutData) else {
            return fallback
        }
        let layoutData = Unmanaged<CFData>.fromOpaque(rawLayoutProp).takeUnretainedValue() as Data
        guard !layoutData.isEmpty else {
            return fallback
        }
        return layoutData.withUnsafeBytes { rawBuf -> CGKeyCode in
            guard let layoutPtr = rawBuf.baseAddress?.assumingMemoryBound(to: UCKeyboardLayout.self) else {
                return fallback
            }
            // Prefer Command-modified translation first so hybrid layouts like Dvorak-QWERTY ⌘
            // resolve to their Command+V keycode, then fall back to unshifted layout mapping.
            let cmdModState = UInt32((cmdKey >> 8) & 0xFF)
            if let cmdMatch = lookupVirtualKeyCode(for: "v", layoutPtr: layoutPtr, modifierKeyState: cmdModState) {
                return cmdMatch
            }
            if let plainMatch = lookupVirtualKeyCode(for: "v", layoutPtr: layoutPtr, modifierKeyState: 0) {
                return plainMatch
            }
            return fallback
        }
    }
}

@_cdecl("unisync_macos_resolve_paste_keycode")
public func unisync_macos_resolve_paste_keycode() -> UInt16 {
    return UInt16(resolveVirtualKeyCodeForV())
}

/// Synthesizes Cmd+V using `CGEventSource(.combinedSessionState)` with ONLY `CGEventFlags.maskCommand`
/// on the dynamically resolved `"v"` virtual keycode — never injecting synthetic Command key down/up events.
/// If UniSync is currently frontmost, deactivates UniSync / reactivates the previous app first.
@_cdecl("unisync_macos_simulate_paste_cmd_v")
public func unisync_macos_simulate_paste_cmd_v() -> Int32 {
    if !AXIsProcessTrusted() {
        return 1
    }

    let selfPID = ProcessInfo.processInfo.processIdentifier
    let isSelfFrontmost: Bool = runOnMainIfAppRunning {
        NSWorkspace.shared.frontmostApplication?.processIdentifier == selfPID
    }
    if isSelfFrontmost {
        if unisync_macos_deactivate_and_activate_previous() == 0 {
            usleep(35_000)
        }
    }

    guard let source = CGEventSource(stateID: .combinedSessionState) else {
        return -1
    }
    let vKeyCode: CGKeyCode = resolveVirtualKeyCodeForV()
    guard let keyDown = CGEvent(keyboardEventSource: source, virtualKey: vKeyCode, keyDown: true),
          let keyUp = CGEvent(keyboardEventSource: source, virtualKey: vKeyCode, keyDown: false) else {
        return -1
    }

    keyDown.flags = .maskCommand
    keyUp.flags = .maskCommand

    keyDown.post(tap: .cghidEventTap)
    keyUp.post(tap: .cghidEventTap)
    return 0
}

// MARK: - App Nap Prevention & Sleep/Wake Observer

private final class ActivityTokenBox: @unchecked Sendable {
    let token: NSObjectProtocol
    init(token: NSObjectProtocol) {
        self.token = token
    }
}

@_cdecl("unisync_macos_begin_background_activity")
public func unisync_macos_begin_background_activity(
    _ reasonPtr: UnsafePointer<UInt8>?,
    _ reasonLen: Int
) -> UnsafeMutableRawPointer? {
    let reason = stringFromBytes(reasonPtr, reasonLen) ?? "UniSync background clipboard sync"
    let token = ProcessInfo.processInfo.beginActivity(
        options: .userInitiatedAllowingIdleSystemSleep,
        reason: reason
    )
    let box = ActivityTokenBox(token: token)
    return Unmanaged.passRetained(box).toOpaque()
}

@_cdecl("unisync_macos_end_background_activity")
public func unisync_macos_end_background_activity(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let box = Unmanaged<ActivityTokenBox>.fromOpaque(handle).takeRetainedValue()
    ProcessInfo.processInfo.endActivity(box.token)
}

public typealias UnisyncWakeCallbackFn = @convention(c) (UnsafeMutableRawPointer?) -> Void

private final class WakeObserverBox: @unchecked Sendable {
    let observer: NSObjectProtocol
    let center: NotificationCenter
    init(observer: NSObjectProtocol, center: NotificationCenter) {
        self.observer = observer
        self.center = center
    }
}

private struct SendableRawContext: @unchecked Sendable {
    let ptr: UnsafeMutableRawPointer?
}

@_cdecl("unisync_macos_register_wake_observer")
public func unisync_macos_register_wake_observer(
    _ callback: UnisyncWakeCallbackFn?,
    _ context: UnsafeMutableRawPointer?
) -> UnsafeMutableRawPointer? {
    guard let callback else { return nil }
    let ctx = SendableRawContext(ptr: context)
    let box: WakeObserverBox = runOnMainIfAppRunning {
        let center = NSWorkspace.shared.notificationCenter
        let obs = center.addObserver(
            forName: NSWorkspace.didWakeNotification,
            object: nil,
            queue: nil
        ) { _ in
            callback(ctx.ptr)
        }
        return WakeObserverBox(observer: obs, center: center)
    }
    return Unmanaged.passRetained(box).toOpaque()
}

@_cdecl("unisync_macos_unregister_wake_observer")
public func unisync_macos_unregister_wake_observer(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let box = Unmanaged<WakeObserverBox>.fromOpaque(handle).takeRetainedValue()
    runOnMainIfAppRunning {
        box.center.removeObserver(box.observer)
    }
}

// MARK: - Apple Keychain Vault (Security Framework)

@_cdecl("unisync_macos_keychain_set")
public func unisync_macos_keychain_set(
    _ servicePtr: UnsafePointer<UInt8>?,
    _ serviceLen: Int,
    _ accountPtr: UnsafePointer<UInt8>?,
    _ accountLen: Int,
    _ dataPtr: UnsafePointer<UInt8>?,
    _ dataLen: Int
) -> Int32 {
    guard let service = stringFromBytes(servicePtr, serviceLen),
          let account = stringFromBytes(accountPtr, accountLen),
          var data = dataFromBytes(dataPtr, dataLen) else {
        return errSecParam
    }
    defer { zeroizeData(&data) }

    let addQuery: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: account,
        kSecValueData as String: data,
        kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    ]

    let status = SecItemAdd(addQuery as CFDictionary, nil)
    if status == errSecDuplicateItem {
        let searchQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        let updateAttrs: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        ]
        return SecItemUpdate(searchQuery as CFDictionary, updateAttrs as CFDictionary)
    }
    return status
}

@_cdecl("unisync_macos_keychain_get")
public func unisync_macos_keychain_get(
    _ servicePtr: UnsafePointer<UInt8>?,
    _ serviceLen: Int,
    _ accountPtr: UnsafePointer<UInt8>?,
    _ accountLen: Int,
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let service = stringFromBytes(servicePtr, serviceLen),
          let account = stringFromBytes(accountPtr, accountLen) else {
        return errSecParam
    }

    let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: account,
        kSecReturnData as String: true,
        kSecMatchLimit as String: kSecMatchLimitOne,
    ]

    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    if status != errSecSuccess {
        return status
    }
    guard var data = item as? Data else {
        return errSecInternalError
    }
    defer { zeroizeData(&data) }
    return allocateCBytes(from: data, outPtr: outPtr, outLen: outLen) ? errSecSuccess : errSecAllocate
}

@_cdecl("unisync_macos_keychain_delete")
public func unisync_macos_keychain_delete(
    _ servicePtr: UnsafePointer<UInt8>?,
    _ serviceLen: Int,
    _ accountPtr: UnsafePointer<UInt8>?,
    _ accountLen: Int
) -> Int32 {
    guard let service = stringFromBytes(servicePtr, serviceLen),
          let account = stringFromBytes(accountPtr, accountLen) else {
        return errSecParam
    }

    let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: account,
    ]
    let status = SecItemDelete(query as CFDictionary)
    if status == errSecItemNotFound {
        return errSecSuccess
    }
    return status
}

// MARK: - Native Apple Vision OCR (VNRecognizeTextRequest)

@_cdecl("unisync_macos_vision_ocr")
public func unisync_macos_vision_ocr(
    _ imagePtr: UnsafePointer<UInt8>?,
    _ imageLen: Int,
    _ thorough: Bool,
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let imageData = dataFromBytes(imagePtr, imageLen), !imageData.isEmpty else {
        allocateCString("empty image bytes", outPtr: outPtr, outLen: outLen)
        return -1
    }

    let request = VNRecognizeTextRequest()
    request.recognitionLevel = thorough ? .accurate : .fast
    request.usesLanguageCorrection = thorough
    if thorough, #available(macOS 13.0, *) {
        request.automaticallyDetectsLanguage = true
    }

    let handler = VNImageRequestHandler(data: imageData, options: [:])
    do {
        try handler.perform([request])
    } catch {
        allocateCString("Vision OCR failed: \(error.localizedDescription)", outPtr: outPtr, outLen: outLen)
        return -2
    }

    var recognizedLines: [String] = []
    if let observations = request.results {
        for obs in observations {
            if let candidate = obs.topCandidates(1).first {
                recognizedLines.append(candidate.string)
            }
        }
    }

    let joined = recognizedLines.joined(separator: "\n")
    let outData = Data(joined.utf8)
    return allocateCBytes(from: outData, outPtr: outPtr, outLen: outLen) ? 0 : -4
}

/// Programmatically renders high-contrast black text on a white background into raw PNG bytes
/// via CoreGraphics + CoreText (headless, zero AppKit window-server needed).
@_cdecl("unisync_macos_render_text_png")
public func unisync_macos_render_text_png(
    _ textPtr: UnsafePointer<UInt8>?,
    _ textLen: Int,
    _ width: Int32,
    _ height: Int32,
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let text = stringFromBytes(textPtr, textLen),
          width > 0,
          height > 0 else {
        allocateCString("invalid text or dimensions", outPtr: outPtr, outLen: outLen)
        return -1
    }

    let w = Int(width)
    let h = Int(height)
    let colorSpace = CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGImageAlphaInfo.premultipliedLast.rawValue

    guard let ctx = CGContext(
        data: nil,
        width: w,
        height: h,
        bitsPerComponent: 8,
        bytesPerRow: w * 4,
        space: colorSpace,
        bitmapInfo: bitmapInfo
    ) else {
        allocateCString("failed to create CGContext", outPtr: outPtr, outLen: outLen)
        return -2
    }

    // Crisp white background
    ctx.setFillColor(CGColor(red: 1.0, green: 1.0, blue: 1.0, alpha: 1.0))
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))

    // High-contrast black CoreText line centered vertically
    let font = CTFontCreateWithName("Helvetica-Bold" as CFString, 48.0, nil)
    let attrs: [CFString: Any] = [
        kCTFontAttributeName: font,
        kCTForegroundColorAttributeName: CGColor(red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0),
    ]
    let attrStr = CFAttributedStringCreate(kCFAllocatorDefault, text as CFString, attrs as CFDictionary)!
    let line = CTLineCreateWithAttributedString(attrStr)
    let bounds = CTLineGetBoundsWithOptions(line, [])
    let tx = max(24.0, (Double(w) - Double(bounds.width)) / 2.0)
    let ty = max(24.0, (Double(h) - Double(bounds.height)) / 2.0)

    ctx.textMatrix = .identity
    ctx.textPosition = CGPoint(x: tx, y: ty)
    CTLineDraw(line, ctx)

    guard let cgImage = ctx.makeImage() else {
        allocateCString("failed to create CGImage", outPtr: outPtr, outLen: outLen)
        return -3
    }

    guard let pngData = encodeCGImageAsPNG(cgImage) else {
        allocateCString("failed to finalize PNG image", outPtr: outPtr, outLen: outLen)
        return -5
    }
    return allocateCBytes(from: pngData, outPtr: outPtr, outLen: outLen) ? 0 : -6
}

// MARK: - Native Sparkle 2 (Sparkle.framework) Dynamic Runtime Bridge

private final class SparkleBridgeHolder: @unchecked Sendable {
    static let shared = SparkleBridgeHolder()
    private let lock = NSLock()
    private var frameworkLoaded = false
    private var updaterController: AnyObject? = nil

    private func hasConfiguredEd25519Key() -> Bool {
        guard let rawKey = Bundle.main.object(forInfoDictionaryKey: "SUPublicEDKey") as? String else {
            return false
        }
        return !rawKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func loadFrameworkIfPresent() -> Bool {
        lock.lock()
        if frameworkLoaded {
            lock.unlock()
            return true
        }
        lock.unlock()

        let candidateURLs: [URL] = [
            Bundle.main.privateFrameworksURL?.appendingPathComponent("Sparkle.framework"),
            Bundle.main.bundleURL.appendingPathComponent("Contents/Frameworks/Sparkle.framework"),
        ].compactMap { $0 }

        for url in candidateURLs {
            if FileManager.default.fileExists(atPath: url.path) {
                if let bundle = Bundle(url: url), bundle.load() {
                    lock.lock()
                    frameworkLoaded = true
                    lock.unlock()
                    return true
                }
            }
        }
        return false
    }

    func isAvailable() -> Bool {
        guard hasConfiguredEd25519Key(), loadFrameworkIfPresent() else { return false }
        return NSClassFromString("SPUStandardUpdaterController") != nil
    }

    func ensureStarted() -> Bool {
        lock.lock()
        if updaterController != nil {
            lock.unlock()
            return true
        }
        lock.unlock()

        guard hasConfiguredEd25519Key(),
              loadFrameworkIfPresent(),
              let cls = NSClassFromString("SPUStandardUpdaterController") as? NSObject.Type else {
            return false
        }

        let created: Bool = runOnMainIfAppRunning {
            self.lock.lock()
            if self.updaterController != nil {
                self.lock.unlock()
                return true
            }
            self.lock.unlock()

            let allocSel = NSSelectorFromString("alloc")
            let initSel = NSSelectorFromString("initWithStartingUpdater:updaterDelegate:userDriverDelegate:")
            guard let allocMethod = class_getClassMethod(cls, allocSel),
                  let initMethod = class_getInstanceMethod(cls, initSel) else {
                return false
            }
            typealias AllocFn = @convention(c) (AnyClass, Selector) -> Unmanaged<AnyObject>?
            typealias InitFn = @convention(c) (Unmanaged<AnyObject>, Selector, ObjCBool, AnyObject?, AnyObject?) -> Unmanaged<AnyObject>?
            let allocImp = unsafeBitCast(method_getImplementation(allocMethod), to: AllocFn.self)
            let initImp = unsafeBitCast(method_getImplementation(initMethod), to: InitFn.self)
            guard let allocated = allocImp(cls, allocSel),
                  let initialized = initImp(allocated, initSel, ObjCBool(true), nil, nil) else {
                return false
            }
            let obj = initialized.takeRetainedValue()
            self.lock.lock()
            self.updaterController = obj
            self.lock.unlock()
            return true
        }
        return created
    }

    func checkForUpdatesInteractive() -> Bool {
        guard ensureStarted() else { return false }
        lock.lock()
        let controller = updaterController
        lock.unlock()
        guard let controller else { return false }

        let sel = NSSelectorFromString("checkForUpdates:")
        guard controller.responds(to: sel) else { return false }

        if Thread.isMainThread {
            _ = controller.perform(sel, with: nil)
        } else if isAppKitRunLoopActive() {
            let box = SendableAnyObject(obj: controller)
            DispatchQueue.main.async {
                _ = box.obj.perform(sel, with: nil)
            }
        } else {
            _ = controller.perform(sel, with: nil)
        }
        return true
    }
}

private struct SendableAnyObject: @unchecked Sendable {
    let obj: AnyObject
}

@_cdecl("unisync_macos_sparkle_is_available")
public func unisync_macos_sparkle_is_available() -> Bool {
    return SparkleBridgeHolder.shared.isAvailable()
}

@_cdecl("unisync_macos_sparkle_start")
public func unisync_macos_sparkle_start() -> Int32 {
    return SparkleBridgeHolder.shared.ensureStarted() ? 0 : -1
}

@_cdecl("unisync_macos_sparkle_check_updates")
public func unisync_macos_sparkle_check_updates() -> Int32 {
    return SparkleBridgeHolder.shared.checkForUpdatesInteractive() ? 0 : -1
}
