import AppKit
import ApplicationServices
import Carbon.HIToolbox
import CoreGraphics
import CoreText
import Foundation
import ImageIO
import ObjectiveC
import Security
import UniformTypeIdentifiers
import Vision

// MARK: - Memory & Buffer Helpers

private func allocateCBytes(from data: Data, outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, outLen: UnsafeMutablePointer<Int>?) -> Bool {
    guard let outPtr = outPtr, let outLen = outLen else { return false }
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

private func allocateCString(_ text: String, outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?, outLen: UnsafeMutablePointer<Int>?) {
    let data = Data(text.utf8)
    _ = allocateCBytes(from: data, outPtr: outPtr, outLen: outLen)
}

private func stringFromBytes(_ ptr: UnsafePointer<UInt8>?, _ len: Int) -> String? {
    guard let ptr = ptr, len > 0 else { return nil }
    let data = Data(bytes: ptr, count: len)
    return String(data: data, encoding: .utf8)
}

private func dataFromBytes(_ ptr: UnsafePointer<UInt8>?, _ len: Int) -> Data? {
    guard let ptr = ptr, len >= 0 else { return nil }
    if len == 0 { return Data() }
    return Data(bytes: ptr, count: len)
}

@_cdecl("unisync_macos_free_buffer")
public func unisync_macos_free_buffer(_ ptr: UnsafeMutablePointer<UInt8>?, _ len: Int) {
    if let ptr = ptr {
        Darwin.free(ptr)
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

private func appendOptionalField(_ buf: inout Data, _ data: Data?) {
    if let data = data {
        appendUInt32LE(&buf, UInt32(data.count))
        buf.append(data)
    } else {
        appendUInt32LE(&buf, UInt32.max)
    }
}

// MARK: - NSPasteboard Metadata & Attribution Helpers

private let originPasteboardType = NSPasteboard.PasteboardType("com.unisync.origin")
private let sourceAppPasteboardType = NSPasteboard.PasteboardType("org.nspasteboard.source")
private let pngPasteboardType = NSPasteboard.PasteboardType("public.png")
private let jpegPasteboardType = NSPasteboard.PasteboardType("public.jpeg")
private let tiffPasteboardType = NSPasteboard.PasteboardType("public.tiff")
private let bmpPasteboardType = NSPasteboard.PasteboardType("com.microsoft.bmp")
private let legacyBmpPasteboardType = NSPasteboard.PasteboardType("public.bmp")
private let htmlPasteboardType = NSPasteboard.PasteboardType("public.html")
private let rtfPasteboardType = NSPasteboard.PasteboardType("public.rtf")
private let utf8TextPasteboardType = NSPasteboard.PasteboardType("public.utf8-plain-text")
private let urlPasteboardType = NSPasteboard.PasteboardType("public.url")
private let fileURLPasteboardType = NSPasteboard.PasteboardType("public.file-url")

private func collectAdvertisedTypes(_ pb: NSPasteboard) -> [String] {
    var seen = Set<String>()
    var ordered: [String] = []

    if let topTypes = pb.types {
        for t in topTypes {
            if seen.insert(t.rawValue).inserted {
                ordered.append(t.rawValue)
            }
        }
    }
    if let items = pb.pasteboardItems {
        for item in items {
            for t in item.types {
                if seen.insert(t.rawValue).inserted {
                    ordered.append(t.rawValue)
                }
            }
        }
    }
    return ordered
}

private func resolveSourceApp(_ pb: NSPasteboard) -> (bundleId: String?, appName: String?) {
    let frontmost = NSWorkspace.shared.frontmostApplication

    if let explicitBundleId = pb.string(forType: sourceAppPasteboardType), !explicitBundleId.isEmpty {
        if let frontmost = frontmost, frontmost.bundleIdentifier == explicitBundleId {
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

private func inspectImageData(_ data: Data) -> (mime: String, uti: String, width: UInt32, height: UInt32)? {
    guard let src = CGImageSourceCreateWithData(data as CFData, nil),
          CGImageSourceGetCount(src) > 0,
          let sourceType = CGImageSourceGetType(src) as String?,
          let mapped = canonicalMimeAndUti(for: sourceType),
          let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any] else {
        return nil
    }
    let width = (props[kCGImagePropertyPixelWidth] as? NSNumber)?.uint32Value ?? 0
    let height = (props[kCGImagePropertyPixelHeight] as? NSNumber)?.uint32Value ?? 0
    guard width > 0, height > 0 else {
        return nil
    }
    return (mapped.mime, mapped.uti, width, height)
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
    let pb = NSPasteboard.general
    let beforeCount = Int64(pb.changeCount)
    let types = collectAdvertisedTypes(pb)
    let (bundleId, appName) = resolveSourceApp(pb)
    let afterCount = Int64(pb.changeCount)
    let tornRead = (beforeCount != afterCount)

    var payload: [String: Any] = [
        "before_change_count": beforeCount,
        "after_change_count": afterCount,
        "torn_read": tornRead,
        "advertised_formats": types,
    ]
    if let bundleId = bundleId {
        payload["source_app_id"] = bundleId
    }
    if let appName = appName {
        payload["source_app_name"] = appName
    }

    guard let jsonData = try? JSONSerialization.data(withJSONObject: payload, options: []) else {
        allocateCString("failed to serialize pasteboard probe", outPtr: outPtr, outLen: outLen)
        return -1
    }
    return allocateCBytes(from: jsonData, outPtr: outPtr, outLen: outLen) ? 0 : -1
}

/// Reads full multi-representation snapshot with before/after changeCount torn-read verification.
/// Preserves raw PNG/JPEG/TIFF bytes (144 DPI HiDPI screenshots) without NSImage downscaling.
@_cdecl("unisync_macos_pb_read_snapshot")
public func unisync_macos_pb_read_snapshot(
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    let pb = NSPasteboard.general
    let beforeCount = Int64(pb.changeCount)
    let types = collectAdvertisedTypes(pb)
    let (bundleId, appName) = resolveSourceApp(pb)

    let plainTextData: Data? = {
        if let s = pb.string(forType: utf8TextPasteboardType)
            ?? pb.string(forType: .string)
            ?? pb.string(forType: urlPasteboardType),
           !s.isEmpty {
            return Data(s.utf8)
        }
        return nil
    }()

    let htmlData: Data? = {
        if let s = pb.string(forType: htmlPasteboardType) ?? pb.string(forType: .html), !s.isEmpty {
            return Data(s.utf8)
        }
        return pb.data(forType: htmlPasteboardType) ?? pb.data(forType: .html)
    }()
    let rtfData: Data? = pb.data(forType: rtfPasteboardType) ?? pb.data(forType: .rtf)

    // MIME-correct raw image bytes preserving exact HiDPI pixel resolution (PNG -> JPEG -> TIFF -> BMP)
    var imageData: Data? = nil
    var imageMime: Data? = nil
    var imageWidth: UInt32 = 0
    var imageHeight: UInt32 = 0

    let imageCandidates: [NSPasteboard.PasteboardType] = [
        pngPasteboardType,
        .png,
        jpegPasteboardType,
        tiffPasteboardType,
        .tiff,
        bmpPasteboardType,
        legacyBmpPasteboardType,
    ]
    for candidateType in imageCandidates {
        if let candidate = pb.data(forType: candidateType),
           !candidate.isEmpty,
           let info = inspectImageData(candidate) {
            imageData = candidate
            imageMime = Data(info.mime.utf8)
            imageWidth = info.width
            imageHeight = info.height
            break
        }
    }

    let filePaths = collectLocalFilePaths(pb)
    let afterCount = Int64(pb.changeCount)
    let tornRead: UInt8 = (beforeCount != afterCount) ? 1 : 0

    let typesJson = (try? JSONSerialization.data(withJSONObject: types, options: [])) ?? Data("[]".utf8)
    let filesJson = (try? JSONSerialization.data(withJSONObject: filePaths, options: [])) ?? Data("[]".utf8)

    var buf = Data()
    appendInt64LE(&buf, beforeCount)
    appendInt64LE(&buf, afterCount)
    appendUInt8(&buf, tornRead)
    appendUInt8(&buf, 0) // reserved flags
    appendUInt32LE(&buf, imageWidth)
    appendUInt32LE(&buf, imageHeight)

    appendOptionalField(&buf, typesJson)
    appendOptionalField(&buf, bundleId.map { Data($0.utf8) })
    appendOptionalField(&buf, appName.map { Data($0.utf8) })
    appendOptionalField(&buf, plainTextData)
    appendOptionalField(&buf, htmlData)
    appendOptionalField(&buf, rtfData)
    appendOptionalField(&buf, imageData)
    appendOptionalField(&buf, imageMime)
    appendOptionalField(&buf, filesJson)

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
    let plain = dataFromBytes(plainPtr, plainLen).flatMap { $0.isEmpty ? nil : $0 }
    let html = dataFromBytes(htmlPtr, htmlLen).flatMap { $0.isEmpty ? nil : $0 }
    let rtf = dataFromBytes(rtfPtr, rtfLen).flatMap { $0.isEmpty ? nil : $0 }
    guard plain != nil || html != nil || rtf != nil else {
        return -1
    }

    let pb = NSPasteboard.general
    let item = NSPasteboardItem()

    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)
    item.setData(originData, forType: originPasteboardType)

    if let plain = plain {
        item.setData(plain, forType: utf8TextPasteboardType)
    }
    if let html = html {
        item.setData(html, forType: htmlPasteboardType)
    }
    if let rtf = rtf {
        item.setData(rtf, forType: rtfPasteboardType)
    }

    pb.clearContents()
    let ok = pb.writeObjects([item])
    return ok ? Int64(pb.changeCount) : -1
}

/// Writes verified, MIME-correct image bytes (BMP/PNG/TIFF/JPEG) atomically with `com.unisync.origin`.
/// Decodes via ImageIO BEFORE calling `pb.clearContents()` so corrupt bytes never wipe the pasteboard.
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
    // Decode and identify true format BEFORE touching NSPasteboard.general
    guard let decoded = decodeImageForWrite(imageData) else {
        return -1
    }
    let _ = stringFromBytes(utiPtr, utiLen)

    let pb = NSPasteboard.general
    let item = NSPasteboardItem()

    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)
    item.setData(originData, forType: originPasteboardType)
    item.setData(imageData, forType: NSPasteboard.PasteboardType(decoded.uti))

    // For BMP payloads (e.g. from Windows CF_DIB), also provide a valid transcoded PNG slot
    // so Chromium/Electron/Notes apps on macOS can paste while BMP-aware apps receive exact BMP.
    if decoded.uti == "com.microsoft.bmp", let pngBytes = encodeCGImageAsPNG(decoded.cgImage) {
        item.setData(pngBytes, forType: pngPasteboardType)
    }

    pb.clearContents()
    let ok = pb.writeObjects([item])
    return ok ? Int64(pb.changeCount) : -1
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

private let lazyProvidersLock = NSLock()
private var activeLazyProviders: [UInt64: UniSyncLazyFileProvider] = [:]

private final class UniSyncLazyFileProvider: NSObject, NSPasteboardItemDataProvider {
    let token: UInt64
    weak var pasteboardItem: NSPasteboardItem?
    let provideFn: UnisyncLazyFileProvideFn
    let freePathFn: UnisyncLazyFileFreePathFn
    let releaseFn: UnisyncLazyFileReleaseFn?
    private var released = false
    private(set) var lastFulfilledFileURL: String? = nil

    init(
        token: UInt64,
        pasteboardItem: NSPasteboardItem,
        provideFn: @escaping UnisyncLazyFileProvideFn,
        freePathFn: @escaping UnisyncLazyFileFreePathFn,
        releaseFn: UnisyncLazyFileReleaseFn?
    ) {
        self.token = token
        self.pasteboardItem = pasteboardItem
        self.provideFn = provideFn
        self.freePathFn = freePathFn
        self.releaseFn = releaseFn
        super.init()
    }

    func pasteboard(_ pasteboard: NSPasteboard?, item: NSPasteboardItem, provideDataForType type: NSPasteboard.PasteboardType) {
        guard type == .fileURL || type == fileURLPasteboardType else {
            return
        }
        var pathPtr: UnsafeMutablePointer<UInt8>? = nil
        var pathLen: Int = 0
        let status = provideFn(token, &pathPtr, &pathLen)
        guard status == 0, let validPtr = pathPtr, pathLen > 0 else {
            if let p = pathPtr {
                freePathFn(p, pathLen)
            }
            return
        }
        let pathData = Data(bytes: validPtr, count: pathLen)
        freePathFn(validPtr, pathLen)

        guard let stagedPath = String(data: pathData, encoding: .utf8), !stagedPath.isEmpty else {
            return
        }
        let fileUrl = URL(fileURLWithPath: stagedPath)
        let urlStr = fileUrl.absoluteString
        self.lastFulfilledFileURL = urlStr
        item.setString(urlStr, forType: .fileURL)
    }

    func pasteboardFinishedWithDataProvider(_ pasteboard: NSPasteboard) {
        releaseOnce()
    }

    func releaseOnce() {
        lazyProvidersLock.lock()
        let shouldRelease = !released
        released = true
        activeLazyProviders.removeValue(forKey: token)
        lazyProvidersLock.unlock()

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
    guard let tokensPtr = tokensPtr,
          tokenCount > 0,
          let provideFn = provideFn,
          let freePathFn = freePathFn else {
        return -1
    }

    let originData = dataFromBytes(originPtr, originLen) ?? Data("unisync".utf8)
    let pb = NSPasteboard.general

    var items: [NSPasteboardItem] = []
    var newProviders: [UniSyncLazyFileProvider] = []

    for i in 0..<tokenCount {
        let token = tokensPtr[i]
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

    lazyProvidersLock.lock()
    for p in newProviders {
        activeLazyProviders[p.token] = p
    }
    lazyProvidersLock.unlock()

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

/// Directly invokes `NSPasteboardItemDataProvider.pasteboard(_:item:provideDataForType:)` for
/// a registered lazy token — allowing headless tests without a Cocoa `NSApplication` main
/// runloop to verify full Swift -> Rust lazy pull & staging end-to-end.
@_cdecl("unisync_macos_pb_fulfill_lazy_token")
public func unisync_macos_pb_fulfill_lazy_token(
    _ token: UInt64,
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    lazyProvidersLock.lock()
    let provider = activeLazyProviders[token]
    lazyProvidersLock.unlock()

    guard let provider = provider else {
        allocateCString("lazy file provider token not found", outPtr: outPtr, outLen: outLen)
        return -1
    }
    let item = provider.pasteboardItem ?? NSPasteboardItem()
    provider.pasteboard(NSPasteboard.general, item: item, provideDataForType: .fileURL)

    guard let urlStr = provider.lastFulfilledFileURL else {
        allocateCString("lazy provider did not fulfill fileURL", outPtr: outPtr, outLen: outLen)
        return -2
    }
    let data = Data(urlStr.utf8)
    return allocateCBytes(from: data, outPtr: outPtr, outLen: outLen) ? 0 : -3
}

// MARK: - Pasteboard Save / Restore (Polite Test Isolation)

private final class SavedPasteboardSnapshot {
    let items: [[NSPasteboard.PasteboardType: Data]]
    init(items: [[NSPasteboard.PasteboardType: Data]]) {
        self.items = items
    }
}

@_cdecl("unisync_macos_pb_backup")
public func unisync_macos_pb_backup() -> UnsafeMutableRawPointer? {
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
    let snap = SavedPasteboardSnapshot(items: savedItems)
    return Unmanaged.passRetained(snap).toOpaque()
}

@_cdecl("unisync_macos_pb_restore")
public func unisync_macos_pb_restore(_ handle: UnsafeMutableRawPointer?) {
    guard let handle = handle else { return }
    let snap = Unmanaged<SavedPasteboardSnapshot>.fromOpaque(handle).takeRetainedValue()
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

// MARK: - Non-Activating Floating Window & Auto-Paste

@_cdecl("unisync_macos_make_window_non_activating")
public func unisync_macos_make_window_non_activating(_ windowPtr: UnsafeMutableRawPointer?) -> Int32 {
    guard let windowPtr = windowPtr else { return -1 }

    let apply = {
        let window = Unmanaged<NSWindow>.fromOpaque(windowPtr).takeUnretainedValue()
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

        // Safely invoke private AppKit `_setPreventsActivation:` if supported on this macOS version
        let sel = NSSelectorFromString("_setPreventsActivation:")
        if window.responds(to: sel), let imp = window.method(for: sel) {
            typealias SetPreventsActivationFn = @convention(c) (AnyObject, Selector, ObjCBool) -> Void
            let fn = unsafeBitCast(imp, to: SetPreventsActivationFn.self)
            fn(window, sel, ObjCBool(true))
        }
    }

    if Thread.isMainThread {
        apply()
    } else {
        DispatchQueue.main.sync(execute: apply)
    }
    return 0
}

@_cdecl("unisync_macos_get_cursor_pos")
public func unisync_macos_get_cursor_pos(
    _ outX: UnsafeMutablePointer<Double>?,
    _ outY: UnsafeMutablePointer<Double>?
) -> Int32 {
    guard let outX = outX, let outY = outY else { return -1 }
    if let ev = CGEvent(source: nil) {
        let loc = ev.location
        outX.pointee = Double(loc.x)
        outY.pointee = Double(loc.y)
        return 0
    }
    let pt = NSEvent.mouseLocation
    outX.pointee = Double(pt.x)
    outY.pointee = Double(pt.y)
    return 0
}

@_cdecl("unisync_macos_is_accessibility_trusted")
public func unisync_macos_is_accessibility_trusted(_ prompt: Bool) -> Bool {
    let key = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
    let options = [key: prompt] as CFDictionary
    return AXIsProcessTrustedWithOptions(options)
}

/// Synthesizes Cmd+V using `CGEventSource(.combinedSessionState)` with ONLY `CGEventFlags.maskCommand`
/// on virtual keycode `9` (`kVK_ANSI_V`) — never injecting synthetic Command key down/up events.
@_cdecl("unisync_macos_simulate_paste_cmd_v")
public func unisync_macos_simulate_paste_cmd_v() -> Int32 {
    if !AXIsProcessTrusted() {
        return 1
    }
    guard let source = CGEventSource(stateID: .combinedSessionState) else {
        return -1
    }
    let vKeyCode: CGKeyCode = CGKeyCode(kVK_ANSI_V) // 9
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
          let data = dataFromBytes(dataPtr, dataLen) else {
        return errSecParam
    }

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
    guard let data = item as? Data else {
        return errSecInternalError
    }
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

    var recognizedLines: [String] = []
    var requestError: Error? = nil

    let request = VNRecognizeTextRequest { req, err in
        if let err = err {
            requestError = err
            return
        }
        guard let observations = req.results as? [VNRecognizedTextObservation] else {
            return
        }
        for obs in observations {
            if let candidate = obs.topCandidates(1).first {
                recognizedLines.append(candidate.string)
            }
        }
    }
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

    if let err = requestError {
        allocateCString("Vision OCR request error: \(err.localizedDescription)", outPtr: outPtr, outLen: outLen)
        return -3
    }

    let joined = recognizedLines.joined(separator: "\n")
    let outData = Data(joined.utf8)
    return allocateCBytes(from: outData, outPtr: outPtr, outLen: outLen) ? 0 : -4
}

/// Programmatically renders high-contrast black text on a white background into raw PNG bytes
/// using CoreGraphics + CoreText (headless, zero AppKit window-server needed).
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

    let mutableData = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(
        mutableData as CFMutableData,
        UTType.png.identifier as CFString,
        1,
        nil
    ) else {
        allocateCString("failed to create PNG CGImageDestination", outPtr: outPtr, outLen: outLen)
        return -4
    }

    CGImageDestinationAddImage(dest, cgImage, nil)
    guard CGImageDestinationFinalize(dest) else {
        allocateCString("failed to finalize PNG image", outPtr: outPtr, outLen: outLen)
        return -5
    }

    let pngData = mutableData as Data
    return allocateCBytes(from: pngData, outPtr: outPtr, outLen: outLen) ? 0 : -6
}

// MARK: - Native Sparkle 2 (Sparkle.framework) Dynamic Runtime Bridge

private final class SparkleBridgeHolder {
    static let shared = SparkleBridgeHolder()
    private var frameworkLoaded = false
    private var updaterController: AnyObject? = nil

    private func loadFrameworkIfPresent() -> Bool {
        if frameworkLoaded { return true }
        let candidateURLs: [URL] = [
            Bundle.main.privateFrameworksURL?.appendingPathComponent("Sparkle.framework"),
            Bundle.main.bundleURL.appendingPathComponent("Contents/Frameworks/Sparkle.framework"),
        ].compactMap { $0 }

        for url in candidateURLs {
            if FileManager.default.fileExists(atPath: url.path) {
                if let bundle = Bundle(url: url), bundle.load() {
                    frameworkLoaded = true
                    return true
                }
            }
        }
        return false
    }

    func isAvailable() -> Bool {
        guard loadFrameworkIfPresent() else { return false }
        return NSClassFromString("SPUStandardUpdaterController") != nil
    }

    func ensureStarted() -> Bool {
        if updaterController != nil { return true }
        guard loadFrameworkIfPresent(),
              let cls = NSClassFromString("SPUStandardUpdaterController") as? NSObject.Type else {
            return false
        }

        let initBlock = { [weak self] in
            guard let self = self, self.updaterController == nil else { return }
            let allocSel = NSSelectorFromString("alloc")
            let initSel = NSSelectorFromString("initWithStartingUpdater:updaterDelegate:userDriverDelegate:")
            guard let allocMethod = class_getClassMethod(cls, allocSel),
                  let initMethod = class_getInstanceMethod(cls, initSel) else {
                return
            }
            typealias AllocFn = @convention(c) (AnyClass, Selector) -> Unmanaged<AnyObject>?
            typealias InitFn = @convention(c) (Unmanaged<AnyObject>, Selector, ObjCBool, AnyObject?, AnyObject?) -> Unmanaged<AnyObject>?
            let allocImp = unsafeBitCast(method_getImplementation(allocMethod), to: AllocFn.self)
            let initImp = unsafeBitCast(method_getImplementation(initMethod), to: InitFn.self)
            if let allocated = allocImp(cls, allocSel),
               let initialized = initImp(allocated, initSel, ObjCBool(true), nil, nil) {
                self.updaterController = initialized.takeRetainedValue()
            }
        }

        if Thread.isMainThread {
            initBlock()
        } else {
            DispatchQueue.main.sync(execute: initBlock)
        }
        return updaterController != nil
    }

    func checkForUpdatesInteractive() -> Bool {
        guard ensureStarted(), let controller = updaterController else { return false }
        let sel = NSSelectorFromString("checkForUpdates:")
        guard controller.responds(to: sel) else { return false }
        if Thread.isMainThread {
            _ = controller.perform(sel, with: nil)
        } else {
            DispatchQueue.main.async {
                _ = controller.perform(sel, with: nil)
            }
        }
        return true
    }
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
