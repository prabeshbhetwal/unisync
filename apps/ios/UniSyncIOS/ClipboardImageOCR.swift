import Foundation
import ImageIO
import Vision

enum ClipboardImageError: LocalizedError {
    case unreadable
    var errorDescription: String? { "The original image could not be read." }
}

enum ClipboardImageOCR {
    // Use ImageIO to respect orientation and bound decode cost, including for camera originals.
    static func recognise(_ bytes: Data) throws -> String {
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil) else { throw ClipboardImageError.unreadable }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 3072,
            kCGImageSourceShouldCacheImmediately: true
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            throw ClipboardImageError.unreadable
        }
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.automaticallyDetectsLanguage = true
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image).perform([request])
        return (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }.joined(separator: "\n")
    }
}
