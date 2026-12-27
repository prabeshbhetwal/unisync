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

private func decodeImageForWrite(_ data: Data) -> (uti: String, companionPng: Data?)? {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil),
          CGImageSourceGetCount(src) > 0,
          let sourceType = CGImageSourceGetType(src) as String?,
          let mapped = canonicalMimeAndUti(for: sourceType),
          let cgImage = CGImageSourceCreateImageAtIndex(src, 0, nil),
          cgImage.width > 0,
          cgImage.height > 0 else {
        return nil
    }
    // Keep the exact original. PNG-preferring paste targets also need a bitmap
    // representation. Bound the extra work by decoded pixels, not file size.
    if mapped.uti == "com.microsoft.bmp" {
        return (mapped.uti, encodeCGImageAsPNG(cgImage))
    }
    if mapped.uti == "public.png" || cgImage.width > (16 * 1024 * 1024) / cgImage.height {
        return (mapped.uti, nil)
    }
    let properties = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any]
    let orientation = (properties?[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
    if orientation == 1 {
        return (mapped.uti, encodeCGImageAsPNG(cgImage))
    }
    // Camera JPEGs often store rotation in EXIF. Bake it into the PNG pixels
    // at full resolution without changing the native data or copying metadata.
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: max(cgImage.width, cgImage.height)
    ]
    let upright = CGImageSourceCreateThumbnailAtIndex(src, 0, options as CFDictionary)
    return (mapped.uti, upright.flatMap(encodeCGImageAsPNG))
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
        let maxPayloadBytes = 64 * 1024 * 1024

        func bounded(_ data: Data?) -> Data? {
            guard let data, !data.isEmpty, data.count <= maxPayloadBytes else { return nil }
            return data
        }

        let plainTextData = decodePlainTextFallback(pb).flatMap { text in
            text.utf8.count <= maxPayloadBytes ? Data(text.utf8) : nil
        }

        let htmlData: Data? = {
            if let s = pb.string(forType: htmlPasteboardType) ?? pb.string(forType: .html), !s.isEmpty {
                return s.utf8.count <= maxPayloadBytes ? Data(s.utf8) : nil
            }
            return bounded(pb.data(forType: htmlPasteboardType) ?? pb.data(forType: .html))
        }()
        let rtfData = bounded(pb.data(forType: rtfPasteboardType) ?? pb.data(forType: .rtf))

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
        var remainingImageBytes = maxPayloadBytes
        let advertised = Set(types)
        for candidateType in imageCandidates where advertised.contains(candidateType.rawValue) {
            if let candidate = bounded(pb.data(forType: candidateType)),
               candidate.count <= remainingImageBytes {
                blobs.append(candidate)
                remainingImageBytes -= candidate.count
            }
            if remainingImageBytes == 0 { break }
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
    return unisync_macos_pb_write_text_if_unchanged(
        originPtr, originLen, plainPtr, plainLen, urlPtr, urlLen,
        htmlPtr, htmlLen, rtfPtr, rtfLen, -1
    )
}

// Headless callers can run concurrently. Lock after the main-thread hop and
// keep the revision check and replacement together for all text writers.
private let textCommitLock = NSLock()

func commitPasteboardText(
    expectedChangeCount: Int64,
    currentChangeCount: () -> Int64,
    replace: () -> Int64
) -> Int64 {
    textCommitLock.withLock {
        if expectedChangeCount >= 0 && currentChangeCount() != expectedChangeCount {
            return -2
        }
        return replace()
    }
}

@_cdecl("unisync_macos_pb_write_text_if_unchanged")
public func unisync_macos_pb_write_text_if_unchanged(
    _ originPtr: UnsafePointer<UInt8>?,
    _ originLen: Int,
    _ plainPtr: UnsafePointer<UInt8>?,
    _ plainLen: Int,
    _ urlPtr: UnsafePointer<UInt8>?,
    _ urlLen: Int,
    _ htmlPtr: UnsafePointer<UInt8>?,
    _ htmlLen: Int,
    _ rtfPtr: UnsafePointer<UInt8>?,
    _ rtfLen: Int,
    _ expectedChangeCount: Int64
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

        return commitPasteboardText(
            expectedChangeCount: expectedChangeCount,
            currentChangeCount: { Int64(pb.changeCount) }
        ) {
            if expectedChangeCount >= 0 {
                _ = pb.prepareForNewContents(with: .currentHostOnly)
            } else {
                pb.clearContents()
            }
            let ok = pb.writeObjects([item])
            return ok ? Int64(pb.changeCount) : -1
        }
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

        item.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
        _ = pb.prepareForNewContents(with: .currentHostOnly)
        let ok = pb.writeObjects([item])
        return ok ? Int64(pb.changeCount) : -1
    }
}

/// Clears `NSPasteboard.general` ONLY if its current plain-text content (trimmed) matches
/// `expectedCode` (trimmed). Returns `1` when cleared, `0` when unchanged, `-1` on invalid input.
@_cdecl("unisync_macos_pb_clear_if_matches")
public func unisync_macos_pb_clear_if_matches(
    _ codePtr: UnsafePointer<UInt8>?,
    _ codeLen: Int,
    _ expectedChangeCount: Int64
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
        guard Int64(pb.changeCount) == expectedChangeCount,
              pb.types?.contains(transientPasteboardType) == true,
              let currentRaw = decodePlainTextFallback(pb) else {
            return 0
        }
        let current = currentRaw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard current == expected, Int64(pb.changeCount) == expectedChangeCount else {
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
    _ utiLen: Int,
    _ expectedChangeCount: Int64
) -> Int64 {
    guard let imageData = dataFromBytes(bytesPtr, bytesLen), !imageData.isEmpty else {
        return -1
    }
    // Decode and identify true format off the main thread BEFORE touching NSPasteboard.general.
    guard let decoded = decodeImageForWrite(imageData) else {
        return -1
    }
    let _ = stringFromBytes(utiPtr, utiLen)

    let companionPng = decoded.companionPng
    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)
    let targetUti = decoded.uti

    return runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        let item = NSPasteboardItem()
        guard item.setData(originData, forType: originPasteboardType),
              item.setData(imageData, forType: NSPasteboard.PasteboardType(targetUti)) else {
            return -1
        }
        if let companionPng {
            item.setData(companionPng, forType: pngPasteboardType)
        }

        // A local copy can arrive during ImageIO conversion or the hop to the main thread.
        // Only automatic writes pass an expected revision. Explicit copies use -1.
        if expectedChangeCount >= 0 && Int64(pb.changeCount) != expectedChangeCount {
            return -2
        }
        if expectedChangeCount >= 0 {
            _ = pb.prepareForNewContents(with: .currentHostOnly)
        } else {
            pb.clearContents()
        }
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
    _ releaseFn: UnisyncLazyFileReleaseFn?,
    _ expectedChangeCount: Int64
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
        if expectedChangeCount >= 0 && Int64(pb.changeCount) != expectedChangeCount {
            return -2
        }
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

        if expectedChangeCount >= 0 && Int64(pb.changeCount) != expectedChangeCount {
            for provider in newProviders {
                provider.releaseOnce()
            }
            return -2
        }
        if expectedChangeCount >= 0 {
            _ = pb.prepareForNewContents(with: .currentHostOnly)
        } else {
            pb.clearContents()
        }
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

/// Replaces a delayed offer with hydrated file URLs while it still owns the selection.
@_cdecl("unisync_macos_pb_write_file_urls")
public func unisync_macos_pb_write_file_urls(
    _ originPtr: UnsafePointer<UInt8>?,
    _ originLen: Int,
    _ urlsPtr: UnsafePointer<UInt8>?,
    _ urlsLen: Int,
    _ expectedChangeCount: Int64
) -> Int64 {
    guard let urls = dataFromBytes(urlsPtr, urlsLen), !urls.isEmpty else { return -1 }
    let values = urls.split(separator: 0).compactMap { String(data: Data($0), encoding: .utf8) }
    guard !values.isEmpty else { return -1 }
    let origin = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)
    return runOnMainIfAppRunning {
        let pb = NSPasteboard.general
        guard Int64(pb.changeCount) == expectedChangeCount else { return -2 }
        let items = values.map { value in
            let item = NSPasteboardItem()
            item.setData(origin, forType: originPasteboardType)
            item.setString(value, forType: .fileURL)
            return item
        }
        guard Int64(pb.changeCount) == expectedChangeCount else { return -2 }
        _ = pb.prepareForNewContents(with: .currentHostOnly)
        return pb.writeObjects(items) ? Int64(pb.changeCount) : -1
    }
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

// MARK: - Objective-C Runtime Safety & Non-Activating NSPanel Subclasses (Aether v5.1)
//
// ObjC Runtime / Memory-Layout Proof for upgrading Tauri 2's `TaoWindow` (`NSWindow` subclass)
// into a true `NSPanel` subclass at runtime:
//
// 1. Why upgrading to `NSPanel` is mandatory on macOS:
//    - Tauri 2 (`tao 0.38`) defines `TaoWindow` as a direct `NSWindow` subclass (`#[unsafe(super(NSWindow))]`)
//      with one Rust-managed ivar (`WindowState { focusable: Cell<bool>, maximizable: Cell<bool> }`)
//      and four overridden methods (`setStyleMask:`, `canBecomeMainWindow`, `canBecomeKeyWindow`, `sendEvent:`).
//    - AppKit's `-[NSWindow setStyleMask:]` explicitly checks `isKindOfClass:[NSPanel class]` and
//      SILENTLY STRIPS `.nonactivatingPanel` (bit 7 = 0x80) from any plain `NSWindow` / `TaoWindow`!
//    - Likewise, `window as? NSPanel` silently fails on `TaoWindow`, skipping `isFloatingPanel`,
//      `becomesKeyOnlyIfNeeded`, and `worksWhenModal`.
//
// 2. Why `NSPanel` layout is 100% binary-compatible with `NSWindow` and `TaoWindow`:
//    - Empirically verified at compile & runtime on macOS 64-bit:
//        `class_getInstanceSize(NSWindow.self) == class_getInstanceSize(NSPanel.self)` (528 == 528 bytes)
//        `directIvarCount(NSPanel.self) == 0`
//    - All `NSPanel`-specific flags (`floatingPanel`, `limitedBecomeKey` / `becomesKeyOnlyIfNeeded`,
//      `worksWhenModal`, `avoidsActivation`, `hidesOnDeactivate`) already reside inside `NSWindow`'s
//      existing `_wFlags` bitfield; `NSPanel` adds only methods (21 direct methods, 0 ivars).
//    - Both `UniSyncKeyOnlyPanel` and `UniSyncPassiveHudPanel` declare ZERO stored properties, so
//      `class_getInstanceSize(UniSyncKeyOnlyPanel.self) == class_getInstanceSize(UniSyncPassiveHudPanel.self)
//       == class_getInstanceSize(NSWindow.self)` and `directIvarCount == 0`.
//    - Therefore any `NSWindow` subclass (such as `TaoWindow` at 536 B, or a Swift subclass with
//      custom stored properties) places all of its subclass ivars strictly at byte offsets
//      `>= class_getInstanceSize(NSWindow.self)`, completely untouched by `NSPanel` / `UniSync*Panel`.
//    - `verifyPanelUpgradeMemorySafety(origClass:targetBase:)` enforces all four invariants dynamically
//      at runtime before any `object_setClass` occurs — refusing to mutate the ISA if a future macOS
//      SDK ever alters `NSPanel` instance size or ivars.
//
// 3. Dynamic Runtime Bridge (preserving subclass selectors, ivars, `dealloc`, and KVO):
//    - Modern macOS `NSWindow.init` registers an internal `_KVOForwarder` observer on
//      `_windowLayerContext` keyed against the window's initial class, and Tauri attaches `WKWebView`
//      (which registers `WKWindowVisibilityObserver` KVO observers and swizzles ISA to
//      `NSKVONotifying_TaoWindow`) BEFORE Rust receives the `WebviewWindow`.
//    - A naive `object_setClass(win, UniSyncKeyOnlyPanel.self)` would:
//      (a) lose `TaoWindow.sendEvent:` (breaking `movable_by_window_background` dragging) and
//          `TaoWindow.setStyleMask:`,
//      (b) skip custom subclass `dealloc` / `.cxx_destruct` (leaking ARC ivars on Swift/ObjC subclasses), and
//      (c) crash with `NSRangeException` on `WKWebView` detach or `-[NSWindow dealloc]` because
//          Foundation KVO checks `[self class]` against the class active at `addObserver:` time!
//    - Instead, `PanelBridgeRegistry` dynamically creates a per-`(mode, origLogicalClass)` runtime
//      subclass `UniSync<Mode>Bridge_<OrigLogicalClass>` whose superclass is `UniSyncKeyOnlyPanel`
//      or `UniSyncPassiveHudPanel` (`-> NSPanel -> NSWindow`), copying all non-panel methods from
//      `origLogicalClass` (excluding KVO synthetic `NSKVONotifying_*` setters and panel-owned
//      selectors such as `canBecomeKeyWindow` / `canBecomeMainWindow`), while hooking
//      `addObserver:forKeyPath:options:context:`, `removeObserver:forKeyPath:context:`,
//      `removeObserver:forKeyPath:`, and a zero-retain `@convention(c)` `dealloc` that dispatches
//      `origLogicalClass`'s `dealloc` while routing every pre-upgrade and post-upgrade KVO removal
//      to its exact registration ISA.

@_silgen_name("object_setClass")
private func unisync_raw_object_setClass(
    _ obj: UnsafeMutableRawPointer,
    _ cls: AnyClass
) -> AnyClass?

@_silgen_name("object_getClass")
private func unisync_raw_object_getClass(_ obj: UnsafeMutableRawPointer) -> AnyClass?

/// Canonical window level for Aether v5.1 floating overlays.
/// Empirically verified on macOS: `NSWindow.Level.popUpMenu.rawValue == 101 == Int(CGWindowLevelForKey(.popUpMenuWindow))`.
private let uniSyncOverlayPanelLevel: NSWindow.Level = .popUpMenu

/// Canonical cross-Space, fullscreen-safe, non-cycling collection behavior for Aether v5.1 overlays.
private let uniSyncOverlayCollectionBehavior: NSWindow.CollectionBehavior = [
    .canJoinAllSpaces,
    .fullScreenAuxiliary,
    .transient,
    .ignoresCycle,
    .stationary,
]

@MainActor
private func applyBorderlessNonActivatingStyleMask(_ window: NSWindow) {
    // Note: `NSWindow.StyleMask.borderless` has rawValue 0, so inserting `.borderless` alone does
    // not clear `.titled`. Explicitly remove chrome flags before inserting `.nonactivatingPanel`.
    var mask = window.styleMask
    mask.remove([.titled, .closable, .miniaturizable])
    mask.insert([.borderless, .nonactivatingPanel])
    window.styleMask = mask
}

@MainActor
private func applyKeyOnlyPanelProperties(_ panel: NSPanel) {
    applyBorderlessNonActivatingStyleMask(panel)
    panel.isFloatingPanel = true
    panel.becomesKeyOnlyIfNeeded = false
    panel.worksWhenModal = false
    panel.level = uniSyncOverlayPanelLevel
    panel.collectionBehavior = uniSyncOverlayCollectionBehavior
    panel.hidesOnDeactivate = false
    panel.canHide = false
    panel.isOpaque = false
    panel.backgroundColor = .clear
}

@MainActor
private func applyPassiveHudPanelProperties(_ panel: NSPanel) {
    applyBorderlessNonActivatingStyleMask(panel)
    panel.isFloatingPanel = true
    panel.becomesKeyOnlyIfNeeded = true
    panel.worksWhenModal = true
    panel.level = uniSyncOverlayPanelLevel
    panel.collectionBehavior = uniSyncOverlayCollectionBehavior
    panel.hidesOnDeactivate = false
    panel.canHide = false
    panel.isOpaque = false
    panel.backgroundColor = .clear
}

/// Non-activating key-capable `NSPanel` for the unified pre-warmed `"quick-overlay"` hosting
/// Quick Copied Stack & Quick Shelf. Accepts keyboard input (`1-9`, arrows, `Tab`, `Space`, `Esc`,
/// and IME search-as-you-type) while NEVER activating the owning app or switching Spaces.
///
/// Declares ZERO stored properties so `class_getInstanceSize == class_getInstanceSize(NSWindow.self)`.
@objc(UniSyncKeyOnlyPanel)
public final class UniSyncKeyOnlyPanel: NSPanel {
    public override var canBecomeKey: Bool { true }
    public override var canBecomeMain: Bool { false }

    public override init(
        contentRect: NSRect,
        styleMask style: NSWindow.StyleMask,
        backing backingStoreType: NSWindow.BackingStoreType,
        defer flag: Bool
    ) {
        var panelStyle = style
        panelStyle.remove([.titled, .closable, .miniaturizable])
        panelStyle.insert([.borderless, .nonactivatingPanel])
        super.init(
            contentRect: contentRect,
            styleMask: panelStyle,
            backing: backingStoreType,
            defer: flag
        )
        applyKeyOnlyPanelProperties(self)
    }

    /// Brings the key-only panel to the front and makes it key for keyboard navigation/IME
    /// WITHOUT EVER calling `NSApp.activate(ignoringOtherApps:)` (prevents full-screen Space
    /// swipes and preserves the user's active editor menu bar).
    @objc public func summonKeyOnly() {
        self.orderFrontRegardless()
        self.makeKey()
    }

    /// Orders the panel out so key focus immediately returns to the underlying editor before
    /// `simulate_paste_cmd_v()`.
    @objc public func dismissPanel() {
        self.orderOut(nil)
    }
}

/// Strictly passive non-activating `NSPanel` for the lazy `"ambient-hud"` hosting the OTP Pill,
/// FIFO Queue Pill, and Team Arrival Blade. Never steals key or main window status even when clicked.
///
/// Declares ZERO stored properties so `class_getInstanceSize == class_getInstanceSize(NSWindow.self)`.
@objc(UniSyncPassiveHudPanel)
public final class UniSyncPassiveHudPanel: NSPanel {
    public override var canBecomeKey: Bool { false }
    public override var canBecomeMain: Bool { false }

    public override init(
        contentRect: NSRect,
        styleMask style: NSWindow.StyleMask,
        backing backingStoreType: NSWindow.BackingStoreType,
        defer flag: Bool
    ) {
        var panelStyle = style
        panelStyle.remove([.titled, .closable, .miniaturizable])
        panelStyle.insert([.borderless, .nonactivatingPanel])
        super.init(
            contentRect: contentRect,
            styleMask: panelStyle,
            backing: backingStoreType,
            defer: flag
        )
        applyPassiveHudPanelProperties(self)
    }

    /// Shows the passive HUD above active and full-screen windows WITHOUT `makeKey()` and
    /// WITHOUT `NSApp.activate(ignoringOtherApps:)`.
    @objc public func summonPassiveHud() {
        self.orderFrontRegardless()
    }

    /// Orders the passive HUD out cleanly.
    @objc public func dismissPanel() {
        self.orderOut(nil)
    }
}

private func directIvarCount(_ cls: AnyClass) -> UInt32 {
    var count: UInt32 = 0
    if let list = class_copyIvarList(cls, &count) {
        Darwin.free(list)
    }
    return count
}

private func isClassSubclass(_ candidate: AnyClass, of ancestor: AnyClass) -> Bool {
    var cursor: AnyClass? = candidate
    while let cur: AnyClass = cursor {
        if cur == ancestor {
            return true
        }
        cursor = class_getSuperclass(cur)
    }
    return false
}

private func isKVOSyntheticClass(_ cls: AnyClass) -> Bool {
    String(cString: class_getName(cls)).hasPrefix("NSKVONotifying_")
}

/// Runtime ABI safety gate that verifies `origClass` can be bridged to `targetBase` (`NSPanel`
/// subclass) with zero risk of heap overrun or ivar corruption.
private func verifyPanelUpgradeMemorySafety(
    origClass: AnyClass,
    targetBase: AnyClass
) -> Bool {
    guard isClassSubclass(origClass, of: NSWindow.self) else { return false }
    guard isClassSubclass(targetBase, of: NSPanel.self) else { return false }

    let nsWindowSize = class_getInstanceSize(NSWindow.self)
    let nsPanelSize = class_getInstanceSize(NSPanel.self)
    let targetSize = class_getInstanceSize(targetBase)
    let origSize = class_getInstanceSize(origClass)

    guard nsWindowSize > 0 else { return false }
    guard nsWindowSize == nsPanelSize else { return false }
    guard directIvarCount(NSPanel.self) == 0 else { return false }
    guard targetSize == nsWindowSize else { return false }
    guard directIvarCount(targetBase) == 0 else { return false }
    guard origSize >= targetSize else { return false }
    return true
}

private struct PostUpgradeKVOEntry {
    let observerBits: UInt
    let keyPath: String
    let contextBits: UInt?
    let registeredIsa: AnyClass
}

private struct BridgedWindowRecord {
    let origIsa: AnyClass
    let origLogicalClass: AnyClass
    var postUpgradeKVO: [PostUpgradeKVOEntry] = []
    var removeDepth: Int = 0
    var isDeallocating: Bool = false
}

private final class PanelBridgeRegistry: @unchecked Sendable {
    static let shared = PanelBridgeRegistry()
    private let lock = NSLock()
    private var recordsByWindow: [UInt: BridgedWindowRecord] = [:]
    private var origLogicalByBridge: [ObjectIdentifier: AnyClass] = [:]

    func existingOrigLogical(rawPtr: UnsafeMutableRawPointer) -> AnyClass? {
        let key = UInt(bitPattern: rawPtr)
        lock.lock()
        defer { lock.unlock() }
        return recordsByWindow[key]?.origLogicalClass
    }

    func ensureRecord(
        rawPtr: UnsafeMutableRawPointer,
        origIsa: AnyClass,
        origLogicalClass: AnyClass
    ) {
        let key = UInt(bitPattern: rawPtr)
        lock.lock()
        if recordsByWindow[key] == nil {
            recordsByWindow[key] = BridgedWindowRecord(
                origIsa: origIsa,
                origLogicalClass: origLogicalClass
            )
        }
        lock.unlock()
    }

    func recordPostUpgradeKVO(
        rawPtr: UnsafeMutableRawPointer,
        observerBits: UInt,
        keyPath: String,
        contextBits: UInt?,
        registeredIsa: AnyClass
    ) {
        let key = UInt(bitPattern: rawPtr)
        lock.lock()
        if var rec = recordsByWindow[key] {
            rec.postUpgradeKVO.append(
                PostUpgradeKVOEntry(
                    observerBits: observerBits,
                    keyPath: keyPath,
                    contextBits: contextBits,
                    registeredIsa: registeredIsa
                )
            )
            recordsByWindow[key] = rec
        }
        lock.unlock()
    }

    func beginRemoveObserver(
        rawPtr: UnsafeMutableRawPointer,
        observerBits: UInt,
        keyPath: String,
        contextBits: UInt?,
        matchContext: Bool
    ) -> (isOuter: Bool, targetIsa: AnyClass?, hasRemainingPostUpgradeKVO: Bool) {
        let key = UInt(bitPattern: rawPtr)
        lock.lock()
        defer { lock.unlock() }
        guard var rec = recordsByWindow[key] else {
            return (false, nil, false)
        }
        rec.removeDepth += 1
        if rec.removeDepth > 1 {
            recordsByWindow[key] = rec
            return (false, nil, !rec.postUpgradeKVO.isEmpty)
        }
        let targetIsa: AnyClass
        if let idx = rec.postUpgradeKVO.lastIndex(where: { entry in
            entry.observerBits == observerBits &&
            entry.keyPath == keyPath &&
            (!matchContext || entry.contextBits == contextBits)
        }) {
            targetIsa = rec.postUpgradeKVO.remove(at: idx).registeredIsa
        } else {
            targetIsa = rec.origIsa
        }
        let hasRemaining = !rec.postUpgradeKVO.isEmpty
        recordsByWindow[key] = rec
        return (true, targetIsa, hasRemaining)
    }

    func endRemoveObserver(rawPtr: UnsafeMutableRawPointer) {
        let key = UInt(bitPattern: rawPtr)
        lock.lock()
        if var rec = recordsByWindow[key], rec.removeDepth > 0 {
            rec.removeDepth -= 1
            recordsByWindow[key] = rec
        }
        lock.unlock()
    }

    func beginDealloc(rawPtr: UnsafeMutableRawPointer) -> (origIsa: AnyClass, origLogical: AnyClass)? {
        let key = UInt(bitPattern: rawPtr)
        lock.lock()
        defer { lock.unlock() }
        guard var rec = recordsByWindow[key], !rec.isDeallocating else {
            return nil
        }
        rec.isDeallocating = true
        recordsByWindow[key] = rec
        return (rec.origIsa, rec.origLogicalClass)
    }

    func finishDealloc(rawPtr: UnsafeMutableRawPointer) {
        let key = UInt(bitPattern: rawPtr)
        lock.lock()
        recordsByWindow.removeValue(forKey: key)
        lock.unlock()
    }

    func activeRecordCount() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return recordsByWindow.count
    }

    func origLogical(for bridgeClass: AnyClass) -> AnyClass? {
        lock.lock()
        defer { lock.unlock() }
        return origLogicalByBridge[ObjectIdentifier(bridgeClass)]
    }

    /// Thread-safely returns or allocates the dynamic bridge class `UniSync<modeTag>Bridge_<origName>`
    /// whose superclass is `targetBase` (`UniSyncKeyOnlyPanel` or `UniSyncPassiveHudPanel`).
    func getOrCreateBridgeClass(
        origLogical: AnyClass,
        targetBase: AnyClass,
        modeTag: String
    ) -> AnyClass? {
        let origName = String(cString: class_getName(origLogical))
        let bridgeName = "UniSync\(modeTag)Bridge_\(origName)"

        lock.lock()
        defer { lock.unlock() }

        if let existing: AnyClass = NSClassFromString(bridgeName) {
            if origLogicalByBridge[ObjectIdentifier(existing)] == nil {
                origLogicalByBridge[ObjectIdentifier(existing)] = origLogical
            }
            return existing
        }

        guard let cls: AnyClass = objc_allocateClassPair(targetBase, bridgeName, 0) else {
            return nil
        }

        let blockedSelectors: Set<Selector> = [
            NSSelectorFromString("canBecomeKeyWindow"),
            NSSelectorFromString("canBecomeMainWindow"),
            NSSelectorFromString("isFloatingPanel"),
            NSSelectorFromString("setFloatingPanel:"),
            NSSelectorFromString("becomesKeyOnlyIfNeeded"),
            NSSelectorFromString("setBecomesKeyOnlyIfNeeded:"),
            NSSelectorFromString("worksWhenModal"),
            NSSelectorFromString("setWorksWhenModal:"),
            NSSelectorFromString("dealloc"),
            NSSelectorFromString("class"),
            NSSelectorFromString("_isKVOA"),
            NSSelectorFromString("addObserver:forKeyPath:options:context:"),
            NSSelectorFromString("removeObserver:forKeyPath:context:"),
            NSSelectorFromString("removeObserver:forKeyPath:"),
        ]

        // Collect custom subclass ancestors from `origLogical` up to (excluding) `NSWindow` / `NSPanel`.
        var chain: [AnyClass] = []
        var cursor: AnyClass? = origLogical
        while let cur: AnyClass = cursor {
            if cur == NSWindow.self
                || cur == NSPanel.self
                || cur == UniSyncKeyOnlyPanel.self
                || cur == UniSyncPassiveHudPanel.self {
                break
            }
            if !isKVOSyntheticClass(cur) {
                chain.append(cur)
            }
            cursor = class_getSuperclass(cur)
        }

        // Preserve custom subclass selectors (e.g. `TaoWindow.sendEvent:`, `TaoWindow.setStyleMask:`,
        // custom ObjC methods, `.cxx_destruct`). `class_addMethod` keeps the most-derived override.
        for ancestor: AnyClass in chain {
            var count: UInt32 = 0
            if let methods = class_copyMethodList(ancestor, &count) {
                for idx in 0..<Int(count) {
                    let method = methods[idx]
                    let sel = method_getName(method)
                    if blockedSelectors.contains(sel) { continue }
                    _ = class_addMethod(
                        cls,
                        sel,
                        method_getImplementation(method),
                        method_getTypeEncoding(method)
                    )
                }
                Darwin.free(methods)
            }
        }

        _ = class_addMethod(
            cls,
            NSSelectorFromString("addObserver:forKeyPath:options:context:"),
            makePanelBridgeAddObserverIMP(),
            "v48@0:8@16@24Q32^v40"
        )
        _ = class_addMethod(
            cls,
            NSSelectorFromString("removeObserver:forKeyPath:context:"),
            makePanelBridgeRemoveObserverWithContextIMP(),
            "v40@0:8@16@24^v32"
        )
        _ = class_addMethod(
            cls,
            NSSelectorFromString("removeObserver:forKeyPath:"),
            makePanelBridgeRemoveObserverIMP(),
            "v32@0:8@16@24"
        )
        _ = class_addMethod(
            cls,
            NSSelectorFromString("dealloc"),
            makePanelBridgeDeallocIMP(),
            "v16@0:8"
        )

        objc_registerClassPair(cls)
        origLogicalByBridge[ObjectIdentifier(cls)] = origLogical
        return cls
    }
}

private func makePanelBridgeAddObserverIMP() -> IMP {
    let fn: @convention(c) (
        UnsafeMutableRawPointer,
        Selector,
        UnsafeMutableRawPointer,
        UnsafeMutableRawPointer,
        UInt,
        UnsafeMutableRawPointer?
    ) -> Void = { rawSelf, sel, rawObserver, rawKeyPath, options, context in
        if let superImp = class_getMethodImplementation(NSWindow.self, sel) {
            typealias AddObsFn = @convention(c) (
                UnsafeMutableRawPointer,
                Selector,
                UnsafeMutableRawPointer,
                UnsafeMutableRawPointer,
                UInt,
                UnsafeMutableRawPointer?
            ) -> Void
            unsafeBitCast(superImp, to: AddObsFn.self)(
                rawSelf,
                sel,
                rawObserver,
                rawKeyPath,
                options,
                context
            )
        }
        if let postIsa: AnyClass = unisync_raw_object_getClass(rawSelf) {
            let keyPath = Unmanaged<NSString>.fromOpaque(rawKeyPath).takeUnretainedValue() as String
            PanelBridgeRegistry.shared.recordPostUpgradeKVO(
                rawPtr: rawSelf,
                observerBits: UInt(bitPattern: rawObserver),
                keyPath: keyPath,
                contextBits: context.map { UInt(bitPattern: $0) },
                registeredIsa: postIsa
            )
        }
    }
    return unsafeBitCast(fn, to: IMP.self)
}

/// Resolves the ISA to restore after a `removeObserver` call completes.
/// Unwraps a `NSKVONotifying_<Bridge>` ISA back to `<Bridge>` whenever either:
/// 1. Foundation uninstalled KVO during `callImp` (`targetIsa` was `NSKVONotifying_*` and
///    `postCallIsa` is no longer `NSKVONotifying_*`), OR
/// 2. No post-upgrade KVO observers remain registered on this bridged window
///    (`!hasRemainingPostUpgradeKVO`).
/// This guarantees we never leave a stale `NSKVONotifying_*` ISA with 0 post-upgrade observers,
/// while keeping KVO active whenever any post-upgrade observer is still attached.
private func resolvePostRemoveRestoreIsa(
    currentIsa: AnyClass,
    targetIsa: AnyClass?,
    postCallIsa: AnyClass?,
    hasRemainingPostUpgradeKVO: Bool
) -> AnyClass {
    let targetWasKVO = targetIsa.map(isKVOSyntheticClass) ?? false
    let postCallIsKVO = postCallIsa.map(isKVOSyntheticClass) ?? false
    let kvoUninstalled = targetWasKVO && !postCallIsKVO
    if isKVOSyntheticClass(currentIsa) && (kvoUninstalled || !hasRemainingPostUpgradeKVO) {
        if let superCls: AnyClass = class_getSuperclass(currentIsa),
           PanelBridgeRegistry.shared.origLogical(for: superCls) != nil {
            return superCls
        }
    }
    return currentIsa
}

private func makePanelBridgeRemoveObserverWithContextIMP() -> IMP {
    let fn: @convention(c) (
        UnsafeMutableRawPointer,
        Selector,
        UnsafeMutableRawPointer,
        UnsafeMutableRawPointer,
        UnsafeMutableRawPointer?
    ) -> Void = { rawSelf, sel, rawObserver, rawKeyPath, context in
        let keyPath = Unmanaged<NSString>.fromOpaque(rawKeyPath).takeUnretainedValue() as String
        let begin = PanelBridgeRegistry.shared.beginRemoveObserver(
            rawPtr: rawSelf,
            observerBits: UInt(bitPattern: rawObserver),
            keyPath: keyPath,
            contextBits: context.map { UInt(bitPattern: $0) },
            matchContext: true
        )
        defer { PanelBridgeRegistry.shared.endRemoveObserver(rawPtr: rawSelf) }

        let currentIsa: AnyClass? = unisync_raw_object_getClass(rawSelf)
        let targetIsa: AnyClass? = begin.targetIsa
        let switched = begin.isOuter && targetIsa != nil && currentIsa != nil && (targetIsa! != currentIsa!)
        if switched, let target: AnyClass = targetIsa {
            _ = unisync_raw_object_setClass(rawSelf, target)
        }
        if let callImp = class_getMethodImplementation(NSWindow.self, sel) {
            typealias RemObsCtxFn = @convention(c) (
                UnsafeMutableRawPointer,
                Selector,
                UnsafeMutableRawPointer,
                UnsafeMutableRawPointer,
                UnsafeMutableRawPointer?
            ) -> Void
            unsafeBitCast(callImp, to: RemObsCtxFn.self)(
                rawSelf,
                sel,
                rawObserver,
                rawKeyPath,
                context
            )
        }
        if begin.isOuter, let current: AnyClass = currentIsa {
            let postCallIsa: AnyClass? = unisync_raw_object_getClass(rawSelf)
            let restoreIsa: AnyClass = resolvePostRemoveRestoreIsa(
                currentIsa: current,
                targetIsa: targetIsa,
                postCallIsa: postCallIsa,
                hasRemainingPostUpgradeKVO: begin.hasRemainingPostUpgradeKVO
            )
            if switched || restoreIsa != current {
                _ = unisync_raw_object_setClass(rawSelf, restoreIsa)
            }
        }
    }
    return unsafeBitCast(fn, to: IMP.self)
}

private func makePanelBridgeRemoveObserverIMP() -> IMP {
    let fn: @convention(c) (
        UnsafeMutableRawPointer,
        Selector,
        UnsafeMutableRawPointer,
        UnsafeMutableRawPointer
    ) -> Void = { rawSelf, sel, rawObserver, rawKeyPath in
        let keyPath = Unmanaged<NSString>.fromOpaque(rawKeyPath).takeUnretainedValue() as String
        let begin = PanelBridgeRegistry.shared.beginRemoveObserver(
            rawPtr: rawSelf,
            observerBits: UInt(bitPattern: rawObserver),
            keyPath: keyPath,
            contextBits: nil,
            matchContext: false
        )
        defer { PanelBridgeRegistry.shared.endRemoveObserver(rawPtr: rawSelf) }

        let currentIsa: AnyClass? = unisync_raw_object_getClass(rawSelf)
        let targetIsa: AnyClass? = begin.targetIsa
        let switched = begin.isOuter && targetIsa != nil && currentIsa != nil && (targetIsa! != currentIsa!)
        if switched, let target: AnyClass = targetIsa {
            _ = unisync_raw_object_setClass(rawSelf, target)
        }
        if let callImp = class_getMethodImplementation(NSWindow.self, sel) {
            typealias RemObsFn = @convention(c) (
                UnsafeMutableRawPointer,
                Selector,
                UnsafeMutableRawPointer,
                UnsafeMutableRawPointer
            ) -> Void
            unsafeBitCast(callImp, to: RemObsFn.self)(rawSelf, sel, rawObserver, rawKeyPath)
        }
        if begin.isOuter, let current: AnyClass = currentIsa {
            let postCallIsa: AnyClass? = unisync_raw_object_getClass(rawSelf)
            let restoreIsa: AnyClass = resolvePostRemoveRestoreIsa(
                currentIsa: current,
                targetIsa: targetIsa,
                postCallIsa: postCallIsa,
                hasRemainingPostUpgradeKVO: begin.hasRemainingPostUpgradeKVO
            )
            if switched || restoreIsa != current {
                _ = unisync_raw_object_setClass(rawSelf, restoreIsa)
            }
        }
    }
    return unsafeBitCast(fn, to: IMP.self)
}

private func makePanelBridgeDeallocIMP() -> IMP {
    // Strictly zero-retain C-ABI `dealloc`: never bridges `rawSelf` into Swift `AnyObject`
    // (which would retain an object whose refcount is already 0).
    let fn: @convention(c) (UnsafeMutableRawPointer, Selector) -> Void = { rawSelf, sel in
        if let info = PanelBridgeRegistry.shared.beginDealloc(rawPtr: rawSelf) {
            defer { PanelBridgeRegistry.shared.finishDealloc(rawPtr: rawSelf) }
            if let origImp = class_getMethodImplementation(info.origLogical, sel) {
                typealias DeallocFn = @convention(c) (UnsafeMutableRawPointer, Selector) -> Void
                unsafeBitCast(origImp, to: DeallocFn.self)(rawSelf, sel)
            }
            return
        }
        if let currentIsa: AnyClass = unisync_raw_object_getClass(rawSelf) {
            let lookupCls: AnyClass = isKVOSyntheticClass(currentIsa)
                ? (class_getSuperclass(currentIsa) ?? currentIsa)
                : currentIsa
            if let origBase: AnyClass = PanelBridgeRegistry.shared.origLogical(for: lookupCls) {
                _ = unisync_raw_object_setClass(rawSelf, origBase)
                if let origImp = class_getMethodImplementation(origBase, sel) {
                    typealias DeallocFn = @convention(c) (UnsafeMutableRawPointer, Selector) -> Void
                    unsafeBitCast(origImp, to: DeallocFn.self)(rawSelf, sel)
                }
            }
        }
    }
    return unsafeBitCast(fn, to: IMP.self)
}

/// Safely upgrades `window` (including Tauri 2 `TaoWindow` or plain `NSWindow`) into an
/// `NSPanel` subclass whose superclass is `targetBase` (`UniSyncKeyOnlyPanel` or
/// `UniSyncPassiveHudPanel`), preserving subclass ivars, selectors, KVO observers, and `dealloc`.
@MainActor
private func upgradeWindowToPanel(
    _ window: NSWindow,
    targetBase: AnyClass,
    modeTag: String
) -> NSPanel? {
    let rawPtr = Unmanaged.passUnretained(window).toOpaque()
    guard let currentIsa: AnyClass = unisync_raw_object_getClass(rawPtr) else {
        return nil
    }

    // Fast path: already a native instance of `targetBase` (or KVO wrapper directly over it).
    if currentIsa == targetBase
        || (isKVOSyntheticClass(currentIsa) && class_getSuperclass(currentIsa) == targetBase) {
        return window as? NSPanel
    }

    let currentLogical: AnyClass = type(of: window)
    let origLogical: AnyClass = PanelBridgeRegistry.shared.existingOrigLogical(rawPtr: rawPtr) ?? currentLogical

    guard verifyPanelUpgradeMemorySafety(origClass: origLogical, targetBase: targetBase) else {
        return nil
    }

    guard let bridgeClass: AnyClass = PanelBridgeRegistry.shared.getOrCreateBridgeClass(
        origLogical: origLogical,
        targetBase: targetBase,
        modeTag: modeTag
    ) else {
        return nil
    }

    PanelBridgeRegistry.shared.ensureRecord(
        rawPtr: rawPtr,
        origIsa: currentIsa,
        origLogicalClass: origLogical
    )

    // Idempotent fast path: already on `bridgeClass` (or KVO wrapper directly over `bridgeClass`).
    if currentIsa != bridgeClass
        && !(isKVOSyntheticClass(currentIsa) && class_getSuperclass(currentIsa) == bridgeClass) {
        _ = unisync_raw_object_setClass(rawPtr, bridgeClass)
    }

    return window as? NSPanel
}

@_cdecl("unisync_macos_make_window_non_activating")
public func unisync_macos_make_window_non_activating(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    return runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        let panel: NSPanel
        if let existing = window as? NSPanel {
            panel = existing
        } else if let upgraded = upgradeWindowToPanel(
            window,
            targetBase: UniSyncPassiveHudPanel.self,
            modeTag: "PassiveHud"
        ) {
            panel = upgraded
        } else {
            return -2
        }

        panel.styleMask.insert(.nonactivatingPanel)
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.collectionBehavior.insert([
            .canJoinAllSpaces,
            .fullScreenAuxiliary,
            .transient,
            .ignoresCycle,
        ])
        panel.isFloatingPanel = true
        panel.becomesKeyOnlyIfNeeded = true
        return panel.styleMask.contains(.nonactivatingPanel) ? 0 : -3
    }
}

@_cdecl("unisync_macos_configure_non_activating_floating_panel")
public func unisync_macos_configure_non_activating_floating_panel(
    _ windowPtr: UnsafeMutableRawPointer?
) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    return runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        let panel: NSPanel
        if let existing = window as? NSPanel {
            panel = existing
        } else if let upgraded = upgradeWindowToPanel(
            window,
            targetBase: UniSyncPassiveHudPanel.self,
            modeTag: "PassiveHud"
        ) {
            panel = upgraded
        } else {
            return -2
        }

        panel.styleMask.insert(.nonactivatingPanel)
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.collectionBehavior.insert([
            .canJoinAllSpaces,
            .fullScreenAuxiliary,
            .transient,
            .ignoresCycle,
        ])
        panel.isFloatingPanel = true
        panel.becomesKeyOnlyIfNeeded = true
        panel.worksWhenModal = true
        return panel.styleMask.contains(.nonactivatingPanel) ? 0 : -3
    }
}

@_cdecl("unisync_macos_configure_key_only_panel")
public func unisync_macos_configure_key_only_panel(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    return runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        guard let panel = upgradeWindowToPanel(
            window,
            targetBase: UniSyncKeyOnlyPanel.self,
            modeTag: "KeyOnly"
        ) else {
            return -2
        }

        applyKeyOnlyPanelProperties(panel)
        let ok = panel.styleMask.contains(.nonactivatingPanel)
            && !panel.styleMask.contains(.titled)
            && panel.canBecomeKey
            && !panel.canBecomeMain
            && panel.isFloatingPanel
            && !panel.becomesKeyOnlyIfNeeded
        return ok ? 0 : -3
    }
}

@_cdecl("unisync_macos_configure_passive_hud_panel")
public func unisync_macos_configure_passive_hud_panel(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    return runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        guard let panel = upgradeWindowToPanel(
            window,
            targetBase: UniSyncPassiveHudPanel.self,
            modeTag: "PassiveHud"
        ) else {
            return -2
        }

        applyPassiveHudPanelProperties(panel)
        let ok = panel.styleMask.contains(.nonactivatingPanel)
            && !panel.styleMask.contains(.titled)
            && !panel.canBecomeKey
            && !panel.canBecomeMain
            && panel.isFloatingPanel
            && panel.becomesKeyOnlyIfNeeded
            && panel.worksWhenModal
        return ok ? 0 : -3
    }
}

@_cdecl("unisync_macos_summon_key_only_panel")
public func unisync_macos_summon_key_only_panel(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        if let panel = window as? UniSyncKeyOnlyPanel {
            panel.summonKeyOnly()
        } else {
            // Strictly non-activating summon: orderFrontRegardless + makeKey, NEVER NSApp.activate.
            window.orderFrontRegardless()
            window.makeKey()
        }
    }
    return 0
}

@_cdecl("unisync_macos_summon_passive_hud_panel")
public func unisync_macos_summon_passive_hud_panel(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        if let panel = window as? UniSyncPassiveHudPanel {
            panel.summonPassiveHud()
        } else {
            // Strictly passive summon: orderFrontRegardless ONLY (NO makeKey, NO NSApp.activate).
            window.orderFrontRegardless()
        }
    }
    return 0
}

@_cdecl("unisync_macos_dismiss_panel")
public func unisync_macos_dismiss_panel(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr else { return -1 }
    let ptr = SendableWindowPointer(raw: windowPtr)

    runOnMainActor {
        let window = Unmanaged<NSWindow>.fromOpaque(ptr.raw).takeUnretainedValue()
        if let panel = window as? UniSyncKeyOnlyPanel {
            panel.dismissPanel()
        } else if let panel = window as? UniSyncPassiveHudPanel {
            panel.dismissPanel()
        } else {
            window.orderOut(nil)
        }
    }
    return 0
}

// MARK: - Panel Self-Test & Diagnostic Harness (Callable from Rust Unit / Main-Thread Tests)

private final class PanelSelfTestDeinitCounter: @unchecked Sendable {
    var windowDeinitCount: Int = 0
    var fieldDeinitCount: Int = 0
    var kvoAddedCount: Int = 0
    var kvoRemovedCount: Int = 0
    var kvoObservedCount: Int = 0
}

private final class PanelSelfTestIvarBox: @unchecked Sendable {
    let counter: PanelSelfTestDeinitCounter
    let label: String
    init(counter: PanelSelfTestDeinitCounter, label: String) {
        self.counter = counter
        self.label = label
    }
    deinit {
        counter.fieldDeinitCount += 1
    }
}

/// Mock `NSWindow` subclass mirroring Tauri 2's `TaoWindow` structure (custom stored ivars,
/// overridden `styleMask`/`canBecomeKey`/`canBecomeMain`, custom `@objc` selector, and `deinit`).
@objc(UniSyncMockTaoWindow)
private class UniSyncMockTaoWindow: NSWindow {
    var focusableFlag: Bool = false
    var magicNumber: Int = 0x51A7_E705
    var ivarBox: PanelSelfTestIvarBox?
    var styleMaskMutationCount: Int = 0

    override var styleMask: NSWindow.StyleMask {
        get { super.styleMask }
        set {
            styleMaskMutationCount += 1
            super.styleMask = newValue
        }
    }

    override var canBecomeKey: Bool { focusableFlag }
    override var canBecomeMain: Bool { !focusableFlag }

    @objc dynamic func readMagicNumber() -> Int {
        magicNumber
    }

    deinit {
        ivarBox?.counter.windowDeinitCount += 1
    }
}

private final class PanelSelfTestKVOView: NSView {
    private unowned(unsafe) var observedWindow: NSWindow?
    private let counter: PanelSelfTestDeinitCounter

    init(frame: NSRect, counter: PanelSelfTestDeinitCounter) {
        self.counter = counter
        super.init(frame: frame)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        super.viewWillMove(toWindow: newWindow)
        if let old = observedWindow {
            old.removeObserver(self, forKeyPath: "title")
            counter.kvoRemovedCount += 1
            observedWindow = nil
        }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let w = self.window {
            w.addObserver(self, forKeyPath: "title", options: [.new], context: nil)
            counter.kvoAddedCount += 1
            observedWindow = w
        }
    }

    override func observeValue(
        forKeyPath keyPath: String?,
        of object: Any?,
        change: [NSKeyValueChangeKey: Any]?,
        context: UnsafeMutableRawPointer?
    ) {
        counter.kvoObservedCount += 1
    }
}

private struct PanelSelfTestReportDTO: Codable, Sendable {
    var ns_window_instance_size: Int
    var ns_panel_instance_size: Int
    var key_only_panel_instance_size: Int
    var passive_hud_panel_instance_size: Int
    var mock_tao_window_instance_size: Int
    var ns_panel_direct_ivars: UInt32
    var key_only_panel_direct_ivars: UInt32
    var passive_hud_panel_direct_ivars: UInt32
    var popup_menu_level: Int
    var cg_popup_menu_level: Int
    var objc_runtime_verified: Bool
    var live_appkit_verified: Bool
    var session_key_focus_available: Bool
    var key_window_acquired: Bool
    var active_bridge_records_after: Int
    var mock_deinit_count: Int
    var mock_field_deinit_count: Int
    var mock_kvo_removed_count: Int
    var error: String?
}

/// Returns `true` only when macOS WindowServer is in an unlocked, on-console interactive GUI
/// session where non-loginwindow processes are permitted to acquire key-window status.
/// Returns `false` under lock screen (`CGSSessionScreenIsLocked == 1`), `loginwindow`, off-console
/// headless CI runners, or Secure Event Input (`IsSecureEventInputEnabled()`).
@MainActor
private func isInteractiveSessionKeyFocusAvailable() -> Bool {
    guard let sessionDict = CGSessionCopyCurrentDictionary() as? [String: Any] else {
        return false
    }
    if (sessionDict["CGSSessionScreenIsLocked"] as? NSNumber)?.boolValue == true {
        return false
    }
    if let onConsole = (sessionDict["kCGSSessionOnConsoleKey"] as? NSNumber)?.boolValue, !onConsole {
        return false
    }
    if let loginDone = (sessionDict["kCGSessionLoginDoneKey"] as? NSNumber)?.boolValue, !loginDone {
        return false
    }
    if NSWorkspace.shared.frontmostApplication?.bundleIdentifier == "com.apple.loginwindow" {
        return false
    }
    if IsSecureEventInputEnabled() {
        return false
    }
    return true
}

@MainActor
private func runLiveAppKitPanelSelfTest(_ report: inout PanelSelfTestReportDTO) -> String? {
    _ = NSApplication.shared

    let selfPID = ProcessInfo.processInfo.processIdentifier
    let expectedBehavior = uniSyncOverlayCollectionBehavior
    let expectedLevel = uniSyncOverlayPanelLevel
    let counter = PanelSelfTestDeinitCounter()
    var sessionKeyFocusAvailable = isInteractiveSessionKeyFocusAvailable()
    var nativeKeyAcquired = false
    var upgradedKeyAcquired = false

    // 1. Direct `UniSyncKeyOnlyPanel` instantiation, properties, summon/dismiss non-activating invariants
    var err: String? = nil
    autoreleasepool {
        let panel = UniSyncKeyOnlyPanel(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 200),
            styleMask: [.titled],
            backing: .buffered,
            defer: true
        )
        panel.isReleasedWhenClosed = false
        if panel.styleMask.contains(.titled) { err = "KeyOnlyPanel kept .titled"; return }
        if !panel.styleMask.contains(.nonactivatingPanel) { err = "KeyOnlyPanel missing .nonactivatingPanel"; return }
        if !panel.canBecomeKey { err = "KeyOnlyPanel.canBecomeKey must be true"; return }
        if panel.canBecomeMain { err = "KeyOnlyPanel.canBecomeMain must be false"; return }
        if !panel.isFloatingPanel { err = "KeyOnlyPanel.isFloatingPanel must be true"; return }
        if panel.becomesKeyOnlyIfNeeded { err = "KeyOnlyPanel.becomesKeyOnlyIfNeeded must be false"; return }
        if panel.level != expectedLevel { err = "KeyOnlyPanel.level != .popUpMenu"; return }
        if panel.collectionBehavior != expectedBehavior { err = "KeyOnlyPanel.collectionBehavior mismatch"; return }
        if panel.hidesOnDeactivate { err = "KeyOnlyPanel.hidesOnDeactivate must be false"; return }
        if panel.canHide { err = "KeyOnlyPanel.canHide must be false"; return }
        if panel.isOpaque { err = "KeyOnlyPanel.isOpaque must be false"; return }
        if panel.backgroundColor != .clear { err = "KeyOnlyPanel.backgroundColor must be .clear"; return }

        let frontBefore = NSWorkspace.shared.frontmostApplication?.processIdentifier
        panel.summonKeyOnly()
        let frontAfter = NSWorkspace.shared.frontmostApplication?.processIdentifier
        if !panel.isVisible { err = "KeyOnlyPanel.summonKeyOnly did not show panel"; return }
        nativeKeyAcquired = panel.isKeyWindow
        if !nativeKeyAcquired && sessionKeyFocusAvailable {
            // Re-check session state in case macOS locked or entered Secure Event Input mid-test.
            sessionKeyFocusAvailable = isInteractiveSessionKeyFocusAvailable()
            if sessionKeyFocusAvailable {
                err = "KeyOnlyPanel.summonKeyOnly did not become key window"; return
            }
        }
        if panel.isMainWindow { err = "KeyOnlyPanel.summonKeyOnly must never become main window"; return }
        if frontAfter == selfPID && frontBefore != selfPID {
            err = "KeyOnlyPanel.summonKeyOnly unexpectedly stole frontmostApplication"; return
        }
        panel.dismissPanel()
        if panel.isVisible { err = "KeyOnlyPanel.dismissPanel did not orderOut panel"; return }
        if panel.isKeyWindow { err = "KeyOnlyPanel.dismissPanel did not resign key window"; return }
        panel.close()
    }
    if let err { return err }

    // 2. Direct `UniSyncPassiveHudPanel` instantiation, properties, passive summon/dismiss invariants
    autoreleasepool {
        let panel = UniSyncPassiveHudPanel(
            contentRect: NSRect(x: 0, y: 0, width: 280, height: 64),
            styleMask: [.titled],
            backing: .buffered,
            defer: true
        )
        panel.isReleasedWhenClosed = false
        if panel.styleMask.contains(.titled) { err = "PassiveHudPanel kept .titled"; return }
        if !panel.styleMask.contains(.nonactivatingPanel) { err = "PassiveHudPanel missing .nonactivatingPanel"; return }
        if panel.canBecomeKey { err = "PassiveHudPanel.canBecomeKey must be false"; return }
        if panel.canBecomeMain { err = "PassiveHudPanel.canBecomeMain must be false"; return }
        if !panel.isFloatingPanel { err = "PassiveHudPanel.isFloatingPanel must be true"; return }
        if !panel.becomesKeyOnlyIfNeeded { err = "PassiveHudPanel.becomesKeyOnlyIfNeeded must be true"; return }
        if !panel.worksWhenModal { err = "PassiveHudPanel.worksWhenModal must be true"; return }
        if panel.level != expectedLevel { err = "PassiveHudPanel.level != .popUpMenu"; return }
        if panel.collectionBehavior != expectedBehavior { err = "PassiveHudPanel.collectionBehavior mismatch"; return }
        if panel.hidesOnDeactivate { err = "PassiveHudPanel.hidesOnDeactivate must be false"; return }
        if panel.canHide { err = "PassiveHudPanel.canHide must be false"; return }
        if panel.isOpaque { err = "PassiveHudPanel.isOpaque must be false"; return }
        if panel.backgroundColor != .clear { err = "PassiveHudPanel.backgroundColor must be .clear"; return }

        let frontBefore = NSWorkspace.shared.frontmostApplication?.processIdentifier
        panel.summonPassiveHud()
        let frontAfter = NSWorkspace.shared.frontmostApplication?.processIdentifier
        if !panel.isVisible { err = "PassiveHudPanel.summonPassiveHud did not show panel"; return }
        if panel.isKeyWindow { err = "PassiveHudPanel.summonPassiveHud stole key status"; return }
        if panel.isMainWindow { err = "PassiveHudPanel.summonPassiveHud stole main status"; return }
        if frontAfter == selfPID && frontBefore != selfPID {
            err = "PassiveHudPanel.summonPassiveHud unexpectedly stole frontmostApplication"; return
        }
        panel.dismissPanel()
        if panel.isVisible { err = "PassiveHudPanel.dismissPanel did not orderOut panel"; return }
        panel.close()
    }
    if let err { return err }

    // 3. Mock `TaoWindow`-like `NSWindow` subclass with custom ivars + pre/post-upgrade KVO + mode switch + dealloc
    autoreleasepool {
        let mock = UniSyncMockTaoWindow(
            contentRect: NSRect(x: 0, y: 0, width: 360, height: 240),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: true
        )
        mock.isReleasedWhenClosed = false
        mock.ivarBox = PanelSelfTestIvarBox(counter: counter, label: "tao-ivar-integrity")
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 360, height: 240))
        mock.contentView = root
        let preKVO = PanelSelfTestKVOView(frame: NSRect(x: 0, y: 0, width: 180, height: 240), counter: counter)
        root.addSubview(preKVO)

        let rawPtr = Unmanaged.passUnretained(mock).toOpaque()
        if unisync_macos_configure_key_only_panel(rawPtr) != 0 {
            err = "configure_key_only_panel failed on UniSyncMockTaoWindow"; return
        }
        guard let upgradedKeyPanel = (mock as NSWindow) as? NSPanel else {
            err = "UniSyncMockTaoWindow did not upgrade to NSPanel"; return
        }
        if !((mock as NSWindow) is UniSyncKeyOnlyPanel) {
            err = "upgraded mock window is not kind of UniSyncKeyOnlyPanel"; return
        }
        if !mock.styleMask.contains(.nonactivatingPanel) || mock.styleMask.contains(.titled) {
            err = "upgraded KeyOnly mock window styleMask invalid"; return
        }
        if !mock.canBecomeKey || mock.canBecomeMain {
            err = "upgraded KeyOnly mock window key/main flags invalid"; return
        }
        if !upgradedKeyPanel.isFloatingPanel || upgradedKeyPanel.becomesKeyOnlyIfNeeded {
            err = "upgraded KeyOnly mock panel flags invalid"; return
        }
        if mock.magicNumber != 0x51A7_E705 || mock.ivarBox?.label != "tao-ivar-integrity" {
            err = "custom subclass ivars corrupted after KeyOnly upgrade"; return
        }
        if mock.styleMaskMutationCount < 1 {
            err = "custom subclass styleMask override was not preserved"; return
        }
        if !mock.responds(to: NSSelectorFromString("readMagicNumber")) {
            err = "custom subclass selector was not preserved"; return
        }

        // Attach a SECOND KVO observer AFTER upgrade, verify notifications & idempotent re-configure.
        let postKVO = PanelSelfTestKVOView(frame: NSRect(x: 180, y: 0, width: 180, height: 240), counter: counter)
        root.addSubview(postKVO)
        let observedBefore = counter.kvoObservedCount
        mock.title = "KeyOnlyUpdated"
        if counter.kvoObservedCount <= observedBefore {
            err = "post-upgrade KVO observer did not receive change notification"; return
        }
        if unisync_macos_configure_key_only_panel(rawPtr) != 0 {
            err = "idempotent second configure_key_only_panel failed"; return
        }

        // Summon & dismiss KeyOnly via C-ABI
        let frontBeforeKey = NSWorkspace.shared.frontmostApplication?.processIdentifier
        if unisync_macos_summon_key_only_panel(rawPtr) != 0
            || !mock.isVisible
            || mock.isMainWindow
            || (NSWorkspace.shared.frontmostApplication?.processIdentifier == selfPID && frontBeforeKey != selfPID) {
            err = "summon_key_only_panel violated visibility, main-window, or non-activating invariant"; return
        }
        upgradedKeyAcquired = mock.isKeyWindow
        if !upgradedKeyAcquired && sessionKeyFocusAvailable {
            sessionKeyFocusAvailable = isInteractiveSessionKeyFocusAvailable()
            if sessionKeyFocusAvailable {
                err = "summon_key_only_panel did not acquire key window in unlocked interactive session"; return
            }
        }
        if unisync_macos_dismiss_panel(rawPtr) != 0 || mock.isVisible || mock.isKeyWindow {
            err = "dismiss_panel failed on upgraded KeyOnly mock window"; return
        }

        // Live mode switch: KeyOnly -> PassiveHud on the SAME window with active KVO views!
        if unisync_macos_configure_passive_hud_panel(rawPtr) != 0 {
            err = "configure_passive_hud_panel mode switch failed"; return
        }
        if !((mock as NSWindow) is UniSyncPassiveHudPanel) {
            err = "mode-switched mock window is not kind of UniSyncPassiveHudPanel"; return
        }
        if mock.canBecomeKey || mock.canBecomeMain {
            err = "mode-switched PassiveHud mock window key/main flags invalid"; return
        }
        if !upgradedKeyPanel.becomesKeyOnlyIfNeeded || !upgradedKeyPanel.worksWhenModal {
            err = "mode-switched PassiveHud panel flags invalid"; return
        }
        if mock.magicNumber != 0x51A7_E705 || mock.ivarBox?.label != "tao-ivar-integrity" {
            err = "custom subclass ivars corrupted after PassiveHud mode switch"; return
        }
        let frontBeforePassive = NSWorkspace.shared.frontmostApplication?.processIdentifier
        if unisync_macos_summon_passive_hud_panel(rawPtr) != 0
            || !mock.isVisible
            || mock.isKeyWindow
            || mock.isMainWindow
            || (NSWorkspace.shared.frontmostApplication?.processIdentifier == selfPID && frontBeforePassive != selfPID) {
            err = "summon_passive_hud_panel violated passive/non-activating invariant"; return
        }
        if unisync_macos_dismiss_panel(rawPtr) != 0 || mock.isVisible {
            err = "dismiss_panel failed on PassiveHud mock window"; return
        }
        // Intentionally drop WITHOUT clearing `contentView` to prove dealloc tears down both
        // pre-upgrade and post-upgrade KVO observers cleanly with zero NSRangeException!
    }
    if let err { return err }

    // 4. Backward-compatible legacy APIs on fresh `UniSyncMockTaoWindow` instances
    autoreleasepool {
        let legacy1 = UniSyncMockTaoWindow(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 100),
            styleMask: [.borderless],
            backing: .buffered,
            defer: true
        )
        legacy1.isReleasedWhenClosed = false
        legacy1.ivarBox = PanelSelfTestIvarBox(counter: counter, label: "legacy-1")
        let ptr1 = Unmanaged.passUnretained(legacy1).toOpaque()
        if unisync_macos_make_window_non_activating(ptr1) != 0 {
            err = "legacy make_window_non_activating failed on mock TaoWindow"; return
        }
        guard let p1 = (legacy1 as NSWindow) as? NSPanel else {
            err = "legacy make_window_non_activating did not upgrade mock TaoWindow to NSPanel"; return
        }
        if !p1.styleMask.contains(.nonactivatingPanel) || !p1.isFloatingPanel || !p1.becomesKeyOnlyIfNeeded || p1.level != .floating {
            err = "legacy make_window_non_activating properties invalid"; return
        }
        legacy1.close()

        let legacy2 = UniSyncMockTaoWindow(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 100),
            styleMask: [.borderless],
            backing: .buffered,
            defer: true
        )
        legacy2.isReleasedWhenClosed = false
        legacy2.ivarBox = PanelSelfTestIvarBox(counter: counter, label: "legacy-2")
        let ptr2 = Unmanaged.passUnretained(legacy2).toOpaque()
        if unisync_macos_configure_non_activating_floating_panel(ptr2) != 0 {
            err = "legacy configure_non_activating_floating_panel failed on mock TaoWindow"; return
        }
        guard let p2 = (legacy2 as NSWindow) as? NSPanel else {
            err = "legacy configure_non_activating_floating_panel did not upgrade mock TaoWindow to NSPanel"; return
        }
        if !p2.styleMask.contains(.nonactivatingPanel) || !p2.isFloatingPanel || !p2.becomesKeyOnlyIfNeeded || !p2.worksWhenModal || p2.level != .floating {
            err = "legacy configure_non_activating_floating_panel properties invalid"; return
        }
        legacy2.close()
    }
    if let err { return err }

    // 5. Scrambled multi-KVO removal hardening: removing post-upgrade observer O2 first, then
    //    pre-upgrade observer O1 (whose origIsa is NSKVONotifying_UniSyncMockTaoWindow) must not
    //    leave a stale NSKVONotifying_* ISA when Foundation uninstalls KVO!
    autoreleasepool {
        final class PlainKVOObserver: NSObject {
            var count = 0
            override func observeValue(
                forKeyPath keyPath: String?,
                of object: Any?,
                change: [NSKeyValueChangeKey: Any]?,
                context: UnsafeMutableRawPointer?
            ) {
                count += 1
            }
        }
        let obs1 = PlainKVOObserver()
        let obs2 = PlainKVOObserver()
        let obs3 = PlainKVOObserver()
        let scrambled = UniSyncMockTaoWindow(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 100),
            styleMask: [.borderless],
            backing: .buffered,
            defer: true
        )
        scrambled.isReleasedWhenClosed = false
        scrambled.ivarBox = PanelSelfTestIvarBox(counter: counter, label: "scrambled-kvo")
        scrambled.addObserver(obs1, forKeyPath: "title", options: [.new], context: nil)
        let rawPtr = Unmanaged.passUnretained(scrambled).toOpaque()
        if unisync_macos_configure_key_only_panel(rawPtr) != 0 {
            err = "configure_key_only_panel failed on scrambled KVO mock window"; return
        }
        scrambled.addObserver(obs2, forKeyPath: "title", options: [.new], context: nil)
        scrambled.removeObserver(obs2, forKeyPath: "title")
        scrambled.removeObserver(obs1, forKeyPath: "title")

        if let postIsa: AnyClass = unisync_raw_object_getClass(rawPtr), isKVOSyntheticClass(postIsa) {
            err = "stale NSKVONotifying_* ISA remained after removing last pre-upgrade KVO observer: \(String(cString: class_getName(postIsa)))"; return
        }
        if !((scrambled as NSWindow) is UniSyncKeyOnlyPanel) {
            err = "scrambled KVO mock window lost UniSyncKeyOnlyPanel class after KVO unwrap"; return
        }

        // Verify re-attaching a new KVO observer O3 after unwrap still fires and cleans up cleanly!
        scrambled.addObserver(obs3, forKeyPath: "title", options: [.new], context: nil)
        scrambled.title = "ReattachedKVO"
        if obs3.count < 1 {
            err = "re-attached KVO observer O3 did not receive notification after KVO unwrap"; return
        }
        scrambled.removeObserver(obs3, forKeyPath: "title")
        if let postIsa3: AnyClass = unisync_raw_object_getClass(rawPtr), isKVOSyntheticClass(postIsa3) {
            err = "stale NSKVONotifying_* ISA remained after removing re-attached observer O3"; return
        }
        scrambled.close()
    }
    if let err { return err }

    report.session_key_focus_available = sessionKeyFocusAvailable
    report.key_window_acquired = nativeKeyAcquired && upgradedKeyAcquired
    report.mock_deinit_count = counter.windowDeinitCount
    report.mock_field_deinit_count = counter.fieldDeinitCount
    report.mock_kvo_removed_count = counter.kvoRemovedCount
    report.active_bridge_records_after = PanelBridgeRegistry.shared.activeRecordCount()

    if counter.windowDeinitCount != 4 {
        return "expected 4 mock window deinits, got \(counter.windowDeinitCount)"
    }
    if counter.fieldDeinitCount != 4 {
        return "expected 4 mock ivar box deinits (leak check), got \(counter.fieldDeinitCount)"
    }
    if counter.kvoAddedCount < 2 || counter.kvoRemovedCount != counter.kvoAddedCount {
        return "unbalanced KVO observer lifecycle: added=\(counter.kvoAddedCount), removed=\(counter.kvoRemovedCount)"
    }
    if report.active_bridge_records_after != 0 {
        return "expected 0 leaked PanelBridgeRegistry records after dealloc, got \(report.active_bridge_records_after)"
    }

    report.live_appkit_verified = true
    return nil
}

/// Runs Objective-C runtime layout/bridge verification (safe on any thread) and, when invoked on
/// the main thread or with an active AppKit runloop, full live AppKit `UniSyncKeyOnlyPanel`,
/// `UniSyncPassiveHudPanel`, and `UniSyncMockTaoWindow` lifecycle + deallocation verification.
@_cdecl("unisync_macos_panel_self_test")
public func unisync_macos_panel_self_test(
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let outPtr, let outLen else { return -1 }

    let nsWindowSize = class_getInstanceSize(NSWindow.self)
    let nsPanelSize = class_getInstanceSize(NSPanel.self)
    let keyOnlySize = class_getInstanceSize(UniSyncKeyOnlyPanel.self)
    let passiveHudSize = class_getInstanceSize(UniSyncPassiveHudPanel.self)
    let mockTaoSize = class_getInstanceSize(UniSyncMockTaoWindow.self)

    let nsPanelIvars = directIvarCount(NSPanel.self)
    let keyOnlyIvars = directIvarCount(UniSyncKeyOnlyPanel.self)
    let passiveHudIvars = directIvarCount(UniSyncPassiveHudPanel.self)

    let popUpLevel = uniSyncOverlayPanelLevel.rawValue
    let cgPopUpLevel = Int(CGWindowLevelForKey(.popUpMenuWindow))

    var report = PanelSelfTestReportDTO(
        ns_window_instance_size: nsWindowSize,
        ns_panel_instance_size: nsPanelSize,
        key_only_panel_instance_size: keyOnlySize,
        passive_hud_panel_instance_size: passiveHudSize,
        mock_tao_window_instance_size: mockTaoSize,
        ns_panel_direct_ivars: nsPanelIvars,
        key_only_panel_direct_ivars: keyOnlyIvars,
        passive_hud_panel_direct_ivars: passiveHudIvars,
        popup_menu_level: popUpLevel,
        cg_popup_menu_level: cgPopUpLevel,
        objc_runtime_verified: false,
        live_appkit_verified: false,
        session_key_focus_available: false,
        key_window_acquired: false,
        active_bridge_records_after: PanelBridgeRegistry.shared.activeRecordCount(),
        mock_deinit_count: 0,
        mock_field_deinit_count: 0,
        mock_kvo_removed_count: 0,
        error: nil
    )

    // 1. Thread-safe ObjC runtime ABI & dynamic bridge invariants
    var failure: String? = nil
    if !verifyPanelUpgradeMemorySafety(origClass: NSWindow.self, targetBase: UniSyncKeyOnlyPanel.self) {
        failure = "ObjC safety gate failed for NSWindow -> UniSyncKeyOnlyPanel"
    } else if !verifyPanelUpgradeMemorySafety(origClass: UniSyncMockTaoWindow.self, targetBase: UniSyncKeyOnlyPanel.self) {
        failure = "ObjC safety gate failed for UniSyncMockTaoWindow -> UniSyncKeyOnlyPanel"
    } else if !verifyPanelUpgradeMemorySafety(origClass: UniSyncMockTaoWindow.self, targetBase: UniSyncPassiveHudPanel.self) {
        failure = "ObjC safety gate failed for UniSyncMockTaoWindow -> UniSyncPassiveHudPanel"
    } else if mockTaoSize <= nsWindowSize {
        failure = "expected UniSyncMockTaoWindow (\(mockTaoSize) B) > NSWindow (\(nsWindowSize) B)"
    } else if popUpLevel != cgPopUpLevel {
        failure = "NSWindow.Level.popUpMenu (\(popUpLevel)) != CGWindowLevelForKey(.popUpMenuWindow) (\(cgPopUpLevel))"
    } else if let keyBridge: AnyClass = PanelBridgeRegistry.shared.getOrCreateBridgeClass(
        origLogical: UniSyncMockTaoWindow.self,
        targetBase: UniSyncKeyOnlyPanel.self,
        modeTag: "KeyOnly"
    ), let passiveBridge: AnyClass = PanelBridgeRegistry.shared.getOrCreateBridgeClass(
        origLogical: UniSyncMockTaoWindow.self,
        targetBase: UniSyncPassiveHudPanel.self,
        modeTag: "PassiveHud"
    ) {
        if !isClassSubclass(keyBridge, of: UniSyncKeyOnlyPanel.self)
            || !isClassSubclass(keyBridge, of: NSPanel.self) {
            failure = "KeyOnly bridge class hierarchy does not descend from UniSyncKeyOnlyPanel/NSPanel"
        } else if !isClassSubclass(passiveBridge, of: UniSyncPassiveHudPanel.self)
            || !isClassSubclass(passiveBridge, of: NSPanel.self) {
            failure = "PassiveHud bridge class hierarchy does not descend from UniSyncPassiveHudPanel/NSPanel"
        } else if !class_respondsToSelector(keyBridge, NSSelectorFromString("readMagicNumber")) {
            failure = "KeyOnly bridge did not preserve custom subclass selector"
        } else {
            report.objc_runtime_verified = true
        }
    } else {
        failure = "failed to allocate dynamic bridge classes"
    }

    // 2. Full live AppKit instantiation & lifecycle checks when on main thread or active AppKit runloop
    if failure == nil && (Thread.isMainThread || isAppKitRunLoopActive()) {
        let initialReport = report
        let (updatedReport, liveErr): (PanelSelfTestReportDTO, String?) = runOnMainActor {
            var copy = initialReport
            let err = runLiveAppKitPanelSelfTest(&copy)
            return (copy, err)
        }
        report = updatedReport
        if let liveErr {
            failure = liveErr
        }
    }

    report.error = failure

    let encoded: Data
    do {
        encoded = try JSONEncoder().encode(report)
    } catch {
        allocateCString("failed to encode PanelSelfTestReportDTO: \(error)", outPtr: outPtr, outLen: outLen)
        return -2
    }

    guard allocateCBytes(from: encoded, outPtr: outPtr, outLen: outLen) else {
        return -3
    }
    return failure == nil ? 0 : 1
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
    guard let targetPID = PreviousAppTracker.shared.getPID(), targetPID != selfPID else {
        return 2
    }
    func frontmostPID() -> pid_t? {
        runOnMainIfAppRunning { NSWorkspace.shared.frontmostApplication?.processIdentifier }
    }
    if frontmostPID() == selfPID {
        guard unisync_macos_deactivate_and_activate_previous() == 0 else { return 2 }
        // AppKit must get a chance to activate the target. Main-thread callers
        // can only proceed if activation has already taken effect.
        if !Thread.isMainThread {
            for _ in 0..<12 {
                if frontmostPID() == targetPID { break }
                usleep(15_000)
            }
        }
    }
    guard frontmostPID() == targetPID else { return 2 }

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

    guard frontmostPID() == targetPID else { return 2 }
    keyDown.post(tap: .cghidEventTap)
    keyUp.post(tap: .cghidEventTap)
    return 0
}

// MARK: - App Nap Prevention & Sleep/Wake Observer

private final class BackgroundActivityRegistry: @unchecked Sendable {
    static let shared = BackgroundActivityRegistry()
    static let defaultReason = "UniSync continuous background sync"

    private let lock = NSLock()
    private var nextHandle: UInt64 = 1
    private var activeTokens: [UInt64: NSObjectProtocol] = [:]

    func begin(reason: String) -> UInt64 {
        let trimmed = reason.trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveReason = trimmed.isEmpty ? Self.defaultReason : String(trimmed.prefix(512))
        let options: ProcessInfo.ActivityOptions = [.userInitiatedAllowingIdleSystemSleep]
        let token = ProcessInfo.processInfo.beginActivity(
            options: options,
            reason: effectiveReason
        )
        lock.lock()
        defer { lock.unlock() }
        while nextHandle == 0 || activeTokens[nextHandle] != nil {
            nextHandle &+= 1
        }
        let handle = nextHandle
        nextHandle &+= 1
        activeTokens[handle] = token
        return handle
    }

    @discardableResult
    func end(handle: UInt64) -> Bool {
        guard handle != 0 else { return false }
        let token: NSObjectProtocol? = {
            lock.lock()
            defer { lock.unlock() }
            return activeTokens.removeValue(forKey: handle)
        }()
        guard let token else { return false }
        ProcessInfo.processInfo.endActivity(token)
        return true
    }

    func activeCount() -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        return UInt64(activeTokens.count)
    }
}

private func decodeActivityReason(_ ptr: UnsafePointer<UInt8>?, _ len: Int) -> String {
    guard let raw = stringFromBytes(ptr, len) else {
        return BackgroundActivityRegistry.defaultReason
    }
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    return trimmed.isEmpty ? BackgroundActivityRegistry.defaultReason : String(trimmed.prefix(512))
}

@_cdecl("unisync_macos_begin_background_activity")
public func unisync_macos_begin_background_activity(
    _ reasonPtr: UnsafePointer<UInt8>?,
    _ reasonLen: Int
) -> UInt64 {
    let reason = decodeActivityReason(reasonPtr, reasonLen)
    return BackgroundActivityRegistry.shared.begin(reason: reason)
}

@_cdecl("unisync_macos_end_background_activity")
public func unisync_macos_end_background_activity(_ handle: UInt64) -> Bool {
    return BackgroundActivityRegistry.shared.end(handle: handle)
}

@_cdecl("unisync_macos_background_activity_active_count")
public func unisync_macos_background_activity_active_count() -> UInt64 {
    return BackgroundActivityRegistry.shared.activeCount()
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
    var addQuery: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: account,
        kSecValueData as String: data,
        kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    ]
    defer {
        addQuery.removeValue(forKey: kSecValueData as String)
        zeroizeData(&data)
    }

    let status = SecItemAdd(addQuery as CFDictionary, nil)
    if status == errSecDuplicateItem {
        let searchQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        var updateAttrs: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        ]
        defer { updateAttrs.removeValue(forKey: kSecValueData as String) }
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
    item = nil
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

// MARK: - Aether v5.1 AX Caret, Frontmost App & Screen Visible Frame

private let unisyncMaxValidCaretHeight: Double = 200.0
private let unisyncMaxValidCaretWidth: Double = 16_384.0
private let unisyncCaretWindowTolerance: Double = 8.0

private struct ScreenGeometrySnapshot: Sendable {
    let frame: CGRect
    let visibleFrame: CGRect
}

private struct FrontmostAppInfoPayload: Encodable {
    let bundle_id: String?
    let localized_name: String?
    let ax_trusted: Bool
}

private func asAXUIElement(_ value: CFTypeRef?) -> AXUIElement? {
    guard let value, CFGetTypeID(value) == AXUIElementGetTypeID() else {
        return nil
    }
    return (value as! AXUIElement)
}

private func asAXValue(_ value: CFTypeRef?) -> AXValue? {
    guard let value, CFGetTypeID(value) == AXValueGetTypeID() else {
        return nil
    }
    return (value as! AXValue)
}

private func nonEmptyString(_ value: String?) -> String? {
    guard let value, !value.isEmpty else { return nil }
    return value
}

private func collectScreenGeometrySnapshots() -> [ScreenGeometrySnapshot] {
    return runOnMainIfAppRunning {
        NSScreen.screens.map { screen in
            ScreenGeometrySnapshot(frame: screen.frame, visibleFrame: screen.visibleFrame)
        }
    }
}

private func primaryHeightFromSnapshots(_ snapshots: [ScreenGeometrySnapshot]) -> Double {
    if let primary = snapshots.first(where: {
        abs(Double($0.frame.origin.x)) < 1e-6 && abs(Double($0.frame.origin.y)) < 1e-6
    }) ?? snapshots.first {
        let h = Double(primary.frame.size.height)
        if h.isFinite && h > 0 {
            return h
        }
    }
    let cgHeight = Double(CGDisplayBounds(CGMainDisplayID()).height)
    return (cgHeight.isFinite && cgHeight > 0) ? cgHeight : 0.0
}

private func appKitRectToCGLogical(_ rect: CGRect, primaryHeight: Double) -> CGRect {
    return CGRect(
        x: Double(rect.origin.x),
        y: primaryHeight - Double(rect.maxY),
        width: Double(rect.size.width),
        height: Double(rect.size.height)
    )
}

private func squaredDistanceToRect(x: Double, y: Double, rect: CGRect) -> Double {
    let minX = Double(rect.minX)
    let maxX = Double(rect.maxX)
    let minY = Double(rect.minY)
    let maxY = Double(rect.maxY)
    var dx = 0.0
    if x < minX {
        dx = minX - x
    } else if x > maxX {
        dx = x - maxX
    }
    var dy = 0.0
    if y < minY {
        dy = minY - y
    } else if y > maxY {
        dy = y - maxY
    }
    return dx * dx + dy * dy
}

private func resolveCGVisibleFrame(
    cgX: Double,
    cgY: Double,
    snapshots: [ScreenGeometrySnapshot]
) -> CGRect? {
    guard cgX.isFinite, cgY.isFinite else { return nil }

    if snapshots.isEmpty {
        let mainBounds = CGDisplayBounds(CGMainDisplayID())
        let w = Double(mainBounds.size.width)
        let h = Double(mainBounds.size.height)
        if Double(mainBounds.origin.x).isFinite,
           Double(mainBounds.origin.y).isFinite,
           w.isFinite, h.isFinite, w > 0, h > 0 {
            return mainBounds
        }
        return nil
    }

    let primaryHeight = primaryHeightFromSnapshots(snapshots)
    guard primaryHeight.isFinite, primaryHeight > 0 else { return nil }

    let converted: [(cgFrame: CGRect, cgVisible: CGRect)] = snapshots.compactMap { s in
        let cgFrame = appKitRectToCGLogical(s.frame, primaryHeight: primaryHeight)
        let cgVisible = appKitRectToCGLogical(s.visibleFrame, primaryHeight: primaryHeight)
        guard Double(cgFrame.origin.x).isFinite,
              Double(cgFrame.origin.y).isFinite,
              Double(cgFrame.size.width).isFinite,
              Double(cgFrame.size.height).isFinite,
              cgFrame.size.width > 0,
              cgFrame.size.height > 0,
              Double(cgVisible.origin.x).isFinite,
              Double(cgVisible.origin.y).isFinite,
              Double(cgVisible.size.width).isFinite,
              Double(cgVisible.size.height).isFinite,
              cgVisible.size.width > 0,
              cgVisible.size.height > 0 else {
            return nil
        }
        return (cgFrame, cgVisible)
    }

    guard !converted.isEmpty else { return nil }

    // Pass 1: half-open [minX, maxX) x [minY, maxY) in CoreGraphics top-left logical coordinates
    // so shared display seams resolve deterministically (e.g. (0, 0) always selects primary).
    for entry in converted {
        let f = entry.cgFrame
        if cgX >= Double(f.minX), cgX < Double(f.maxX),
           cgY >= Double(f.minY), cgY < Double(f.maxY) {
            return entry.cgVisible
        }
    }

    // Pass 2: inclusive [minX, maxX] x [minY, maxY] to handle outer rightmost/bottommost edges.
    for entry in converted {
        let f = entry.cgFrame
        if cgX >= Double(f.minX), cgX <= Double(f.maxX),
           cgY >= Double(f.minY), cgY <= Double(f.maxY) {
            return entry.cgVisible
        }
    }

    // Pass 3: off-screen point fallback -> nearest screen by squared Euclidean distance.
    var bestVisible = converted[0].cgVisible
    var bestDistSq = squaredDistanceToRect(x: cgX, y: cgY, rect: converted[0].cgFrame)
    for entry in converted.dropFirst() {
        let distSq = squaredDistanceToRect(x: cgX, y: cgY, rect: entry.cgFrame)
        if distSq < bestDistSq {
            bestDistSq = distSq
            bestVisible = entry.cgVisible
        }
    }
    return bestVisible
}

private func isValidCaretRect(_ rect: CGRect, windowBounds: CGRect?) -> Bool {
    let x = Double(rect.origin.x)
    let y = Double(rect.origin.y)
    let w = Double(rect.size.width)
    let h = Double(rect.size.height)

    guard x.isFinite, y.isFinite, w.isFinite, h.isFinite else {
        return false
    }
    guard w >= 0.0, w <= unisyncMaxValidCaretWidth else {
        return false
    }
    guard h > 0.0, h <= unisyncMaxValidCaretHeight else {
        return false
    }
    // Reject degenerate (0, 0) origin commonly returned by Electron/Chromium/Java apps
    // when AXBoundsForRange is unsupported or uninitialized.
    if abs(x) < 1e-6 && abs(y) < 1e-6 {
        return false
    }
    guard (x + w).isFinite, (y + h).isFinite else {
        return false
    }

    if let win = windowBounds {
        let wx = Double(win.origin.x)
        let wy = Double(win.origin.y)
        let ww = Double(win.size.width)
        let wh = Double(win.size.height)
        guard wx.isFinite, wy.isFinite, ww.isFinite, wh.isFinite, ww > 0.0, wh > 0.0 else {
            return false
        }
        let minX = wx - unisyncCaretWindowTolerance
        let maxX = wx + ww + unisyncCaretWindowTolerance
        let minY = wy - unisyncCaretWindowTolerance
        let maxY = wy + wh + unisyncCaretWindowTolerance
        if x < minX || x > maxX || y < minY || y > maxY {
            return false
        }
    }

    return true
}

private func isPointNearAnyDisplay(x: Double, y: Double) -> Bool {
    let snapshots = collectScreenGeometrySnapshots()
    if snapshots.isEmpty {
        let mainBounds = CGDisplayBounds(CGMainDisplayID())
        guard mainBounds.size.width > 0, mainBounds.size.height > 0 else {
            return false
        }
        let minX = Double(mainBounds.minX) - unisyncCaretWindowTolerance
        let maxX = Double(mainBounds.maxX) + unisyncCaretWindowTolerance
        let minY = Double(mainBounds.minY) - unisyncCaretWindowTolerance
        let maxY = Double(mainBounds.maxY) + unisyncCaretWindowTolerance
        return x >= minX && x <= maxX && y >= minY && y <= maxY
    }

    let primaryHeight = primaryHeightFromSnapshots(snapshots)
    guard primaryHeight.isFinite, primaryHeight > 0 else { return false }

    for snapshot in snapshots {
        let cgFrame = appKitRectToCGLogical(snapshot.frame, primaryHeight: primaryHeight)
        let minX = Double(cgFrame.minX) - unisyncCaretWindowTolerance
        let maxX = Double(cgFrame.maxX) + unisyncCaretWindowTolerance
        let minY = Double(cgFrame.minY) - unisyncCaretWindowTolerance
        let maxY = Double(cgFrame.maxY) + unisyncCaretWindowTolerance
        if x >= minX && x <= maxX && y >= minY && y <= maxY {
            return true
        }
    }
    return false
}

private func readAXElementFrame(_ element: AXUIElement) -> CGRect? {
    AXUIElementSetMessagingTimeout(element, 0.08)
    var posRaw: CFTypeRef?
    var sizeRaw: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, kAXPositionAttribute as CFString, &posRaw) == .success,
          AXUIElementCopyAttributeValue(element, kAXSizeAttribute as CFString, &sizeRaw) == .success,
          let posVal = asAXValue(posRaw),
          let sizeVal = asAXValue(sizeRaw),
          AXValueGetType(posVal) == .cgPoint,
          AXValueGetType(sizeVal) == .cgSize else {
        return nil
    }
    var origin = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(posVal, .cgPoint, &origin),
          AXValueGetValue(sizeVal, .cgSize, &size) else {
        return nil
    }
    let rect = CGRect(origin: origin, size: size)
    guard Double(rect.origin.x).isFinite,
          Double(rect.origin.y).isFinite,
          Double(rect.size.width).isFinite,
          Double(rect.size.height).isFinite,
          rect.size.width > 0,
          rect.size.height > 0 else {
        return nil
    }
    return rect
}

private func readFocusedWindowBounds(
    systemWide: AXUIElement,
    focusedElement: AXUIElement
) -> CGRect? {
    var winRaw: CFTypeRef?
    if AXUIElementCopyAttributeValue(focusedElement, kAXWindowAttribute as CFString, &winRaw) == .success,
       let winEl = asAXUIElement(winRaw),
       let bounds = readAXElementFrame(winEl) {
        return bounds
    }

    var appRaw: CFTypeRef?
    if AXUIElementCopyAttributeValue(systemWide, kAXFocusedApplicationAttribute as CFString, &appRaw) == .success,
       let appEl = asAXUIElement(appRaw) {
        AXUIElementSetMessagingTimeout(appEl, 0.08)
        var focusedWinRaw: CFTypeRef?
        if AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute as CFString, &focusedWinRaw) == .success,
           let winEl = asAXUIElement(focusedWinRaw),
           let bounds = readAXElementFrame(winEl) {
            return bounds
        }
    }

    var pid: pid_t = 0
    if AXUIElementGetPid(focusedElement, &pid) == .success, pid > 0 {
        let appEl = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(appEl, 0.08)
        var focusedWinRaw: CFTypeRef?
        if AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute as CFString, &focusedWinRaw) == .success,
           let winEl = asAXUIElement(focusedWinRaw),
           let bounds = readAXElementFrame(winEl) {
            return bounds
        }
    }

    return nil
}

private func readBoundsForRange(
    focusedElement: AXUIElement,
    rangeValue: AXValue
) -> CGRect? {
    var boundsRaw: CFTypeRef?
    let err = AXUIElementCopyParameterizedAttributeValue(
        focusedElement,
        kAXBoundsForRangeParameterizedAttribute as CFString,
        rangeValue,
        &boundsRaw
    )
    guard err == .success,
          let boundsVal = asAXValue(boundsRaw),
          AXValueGetType(boundsVal) == .cgRect else {
        return nil
    }
    var rect = CGRect.zero
    guard AXValueGetValue(boundsVal, .cgRect, &rect) else {
        return nil
    }
    return rect
}

private func isValidLiveAXCaretRect(_ rect: CGRect, windowBounds: CGRect?) -> Bool {
    guard isValidCaretRect(rect, windowBounds: windowBounds) else {
        return false
    }
    if windowBounds == nil {
        return isPointNearAnyDisplay(x: Double(rect.origin.x), y: Double(rect.origin.y))
    }
    return true
}

private func queryAXCaretRect() -> CGRect? {
    // Strictly non-prompting trust check; never trigger Accessibility prompt during hotkey open.
    // Never toggle AXEnhancedUserInterface globally on Chromium/Electron apps.
    guard AXIsProcessTrusted() else {
        return nil
    }

    let systemWide = AXUIElementCreateSystemWide()
    var focusedRaw: CFTypeRef?
    let focusedErr = AXUIElementCopyAttributeValue(
        systemWide,
        kAXFocusedUIElementAttribute as CFString,
        &focusedRaw
    )
    guard focusedErr == .success, let focusedElement = asAXUIElement(focusedRaw) else {
        return nil
    }
    AXUIElementSetMessagingTimeout(focusedElement, 0.08)

    var rangeRaw: CFTypeRef?
    let rangeErr = AXUIElementCopyAttributeValue(
        focusedElement,
        kAXSelectedTextRangeAttribute as CFString,
        &rangeRaw
    )
    guard rangeErr == .success,
          let rangeValue = asAXValue(rangeRaw),
          AXValueGetType(rangeValue) == .cfRange else {
        return nil
    }

    let windowBounds = readFocusedWindowBounds(systemWide: systemWide, focusedElement: focusedElement)

    if let rect = readBoundsForRange(focusedElement: focusedElement, rangeValue: rangeValue),
       isValidLiveAXCaretRect(rect, windowBounds: windowBounds) {
        return rect
    }

    // If a multi-line selection exceeded height bounds, retry once with a zero-length caret range
    // at the start of the selection.
    var cfRange = CFRange(location: 0, length: 0)
    if AXValueGetValue(rangeValue, .cfRange, &cfRange),
       cfRange.length > 0,
       cfRange.location >= 0 {
        var collapsed = CFRange(location: cfRange.location, length: 0)
        if let collapsedValue = AXValueCreate(.cfRange, &collapsed),
           let rect = readBoundsForRange(focusedElement: focusedElement, rangeValue: collapsedValue),
           isValidLiveAXCaretRect(rect, windowBounds: windowBounds) {
            return rect
        }
    }

    return nil
}

private func currentMousePointerCG() -> CGPoint {
    if let ev = CGEvent(source: nil) {
        let loc = ev.location
        if Double(loc.x).isFinite, Double(loc.y).isFinite {
            return loc
        }
    }
    // NSEvent.mouseLocation uses AppKit bottom-left origin; flip via primary display height.
    let pt = NSEvent.mouseLocation
    let cgHeight = Double(CGDisplayBounds(CGMainDisplayID()).height)
    let primaryHeight: Double
    if cgHeight.isFinite && cgHeight > 0 {
        primaryHeight = cgHeight
    } else {
        primaryHeight = primaryHeightFromSnapshots(collectScreenGeometrySnapshots())
    }
    return CGPoint(x: Double(pt.x), y: primaryHeight - Double(pt.y))
}

/// Returns the focused text caret rect (via `AXUIElement` when trusted & valid) or falls back
/// instantly (<0.1ms) to the global mouse pointer in CoreGraphics top-left logical coordinates.
///
/// `outSource`: `0` = `TextCaret`, `1` = `MousePointer`.
@_cdecl("unisync_macos_get_caret_rect")
public func unisync_macos_get_caret_rect(
    _ outX: UnsafeMutablePointer<Double>?,
    _ outY: UnsafeMutablePointer<Double>?,
    _ outWidth: UnsafeMutablePointer<Double>?,
    _ outHeight: UnsafeMutablePointer<Double>?,
    _ outSource: UnsafeMutablePointer<Int32>?
) -> Int32 {
    guard let outX, let outY, let outWidth, let outHeight, let outSource else {
        return -1
    }

    if let caret = queryAXCaretRect() {
        outX.pointee = Double(caret.origin.x)
        outY.pointee = Double(caret.origin.y)
        outWidth.pointee = Double(caret.size.width)
        outHeight.pointee = Double(caret.size.height)
        outSource.pointee = 0
        return 0
    }

    let mouse = currentMousePointerCG()
    outX.pointee = Double(mouse.x)
    outY.pointee = Double(mouse.y)
    outWidth.pointee = 0.0
    outHeight.pointee = 0.0
    outSource.pointee = 1
    return 0
}

/// Returns JSON `{ "bundle_id": ..., "localized_name": ..., "ax_trusted": ... }` for the active
/// external application (falling back to `PreviousAppTracker.shared` when UniSync itself is
/// frontmost, ignoring terminated apps) and non-prompting `AXIsProcessTrusted()`.
///
/// Allocates output via `allocateCBytes`; caller MUST free via `unisync_macos_free_buffer`.
@_cdecl("unisync_macos_get_frontmost_app_info")
public func unisync_macos_get_frontmost_app_info(
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let outPtr, let outLen else {
        return -1
    }

    let axTrusted = AXIsProcessTrusted()
    let selfPID = ProcessInfo.processInfo.processIdentifier

    let appInfo: (bundleId: String?, localizedName: String?) = runOnMainIfAppRunning {
        if let frontmost = NSWorkspace.shared.frontmostApplication,
           frontmost.processIdentifier != selfPID,
           !frontmost.isTerminated {
            PreviousAppTracker.shared.remember(frontmost.processIdentifier)
            return (
                nonEmptyString(frontmost.bundleIdentifier),
                nonEmptyString(frontmost.localizedName)
            )
        }

        if let prevPID = PreviousAppTracker.shared.getPID(),
           prevPID != selfPID,
           let prevApp = NSRunningApplication(processIdentifier: prevPID),
           !prevApp.isTerminated {
            return (
                nonEmptyString(prevApp.bundleIdentifier),
                nonEmptyString(prevApp.localizedName)
            )
        }

        return (nil, nil)
    }

    let payload = FrontmostAppInfoPayload(
        bundle_id: appInfo.bundleId,
        localized_name: appInfo.localizedName,
        ax_trusted: axTrusted
    )
    guard let jsonData = try? JSONEncoder().encode(payload) else {
        allocateCString("failed to encode frontmost app info", outPtr: outPtr, outLen: outLen)
        return -1
    }
    return allocateCBytes(from: jsonData, outPtr: outPtr, outLen: outLen) ? 0 : -1
}

/// Resolves the `NSScreen` containing CoreGraphics top-left logical point `(cgX, cgY)` and
/// returns its `visibleFrame` converted to CoreGraphics top-left logical coordinates.
@_cdecl("unisync_macos_visible_frame_for_point")
public func unisync_macos_visible_frame_for_point(
    _ cgX: Double,
    _ cgY: Double,
    _ outX: UnsafeMutablePointer<Double>?,
    _ outY: UnsafeMutablePointer<Double>?,
    _ outWidth: UnsafeMutablePointer<Double>?,
    _ outHeight: UnsafeMutablePointer<Double>?
) -> Int32 {
    guard let outX, let outY, let outWidth, let outHeight else {
        return -1
    }
    guard cgX.isFinite, cgY.isFinite else {
        return -1
    }

    let snapshots = collectScreenGeometrySnapshots()
    guard let visible = resolveCGVisibleFrame(cgX: cgX, cgY: cgY, snapshots: snapshots) else {
        return -1
    }

    outX.pointee = Double(visible.origin.x)
    outY.pointee = Double(visible.origin.y)
    outWidth.pointee = Double(visible.size.width)
    outHeight.pointee = Double(visible.size.height)
    return 0
}
