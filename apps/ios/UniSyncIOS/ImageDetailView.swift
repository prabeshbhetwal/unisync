import SwiftUI
import UIKit

struct ImageDetailView: View {
    let image: UIImage
    @Environment(\.dismiss) private var dismiss
    @State private var zoom = ZoomRequest(actual: false)

    var body: some View {
        NavigationStack {
            ZoomableImage(image: image, request: zoom)
                .background(Checkerboard())
                .navigationTitle("Image").navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { dismiss() }
                            .accessibilityIdentifier("imageViewer.done")
                    }
                    ToolbarItemGroup(placement: .bottomBar) {
                        Button("Fit to screen") { zoom = ZoomRequest(actual: false) }
                        Spacer()
                        Button("Actual size") { zoom = ZoomRequest(actual: true) }
                    }
                }
        }
    }
}

/// Shows which parts of an image are see-through.
private struct Checkerboard: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let colors = appearance.effectiveScheme(for: scheme)
        Canvas { context, size in
            context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(UniSyncTokens.color("surface.canvas", colors)))
            var squares = Path()
            let side: CGFloat = 12
            for row in 0...Int(size.height / side) {
                for column in 0...Int(size.width / side) where (row + column).isMultiple(of: 2) {
                    squares.addRect(CGRect(x: CGFloat(column) * side, y: CGFloat(row) * side, width: side, height: side))
                }
            }
            context.fill(squares, with: .color(UniSyncTokens.color("surface.overlay", colors)))
        }
        .accessibilityHidden(true)
    }
}

private struct ZoomRequest {
    var id = UUID()
    let actual: Bool
}

private struct ZoomableImage: UIViewRepresentable {
    let image: UIImage
    let request: ZoomRequest

    func makeUIView(context: Context) -> ImageScrollView { ImageScrollView(image: image) }
    func updateUIView(_ view: ImageScrollView, context: Context) { view.apply(request) }
}

private final class ImageScrollView: UIScrollView, UIScrollViewDelegate {
    private let photo: UIImageView
    private let pixels: CGSize
    private var viewport = CGSize.zero
    private var lastRequest: ZoomRequest?
    private var fit: CGFloat { min(bounds.width / pixels.width, bounds.height / pixels.height) }
    // The view's unscaled coordinates are source pixels. One source pixel maps to one display pixel here.
    private var actual: CGFloat { 1 / max(1, traitCollection.displayScale) }

    init(image: UIImage) {
        photo = UIImageView(image: image)
        pixels = CGSize(width: max(1, image.size.width * image.scale), height: max(1, image.size.height * image.scale))
        super.init(frame: .zero)
        delegate = self
        contentInsetAdjustmentBehavior = .never
        photo.frame = CGRect(origin: .zero, size: pixels)
        addSubview(photo)
        contentSize = pixels
        photo.isAccessibilityElement = true
        photo.accessibilityLabel = "Clipboard image"
        let doubleTap = UITapGestureRecognizer(target: self, action: #selector(toggleZoom(_:)))
        doubleTap.numberOfTapsRequired = 2
        addGestureRecognizer(doubleTap)
    }

    required init?(coder: NSCoder) { nil }

    func apply(_ request: ZoomRequest) {
        guard request.id != lastRequest?.id else { return }
        lastRequest = request
        guard viewport != .zero else { return }
        setScale(request.actual ? actual : fit)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let size = bounds.size
        guard size.width > 0, size.height > 0 else { return }
        if size != viewport {
            let firstLayout = viewport == .zero
            let oldFit = min(viewport.width / pixels.width, viewport.height / pixels.height)
            let wasFit = !firstLayout && abs(zoomScale - oldFit) < 0.001
            viewport = size
            maximumZoomScale = max(fit, actual * 8)
            minimumZoomScale = min(actual, fit)
            if firstLayout { setScale(lastRequest?.actual == false ? fit : actual) }
            else if wasFit { setScale(fit) }
        }
        centerIfSmaller()
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { photo }
    func scrollViewDidZoom(_ scrollView: UIScrollView) { centerIfSmaller() }

    private func setScale(_ scale: CGFloat) {
        setZoomScale(scale, animated: false)
        centerIfSmaller()
        setContentOffset(CGPoint(x: -contentInset.left, y: -contentInset.top), animated: false)
    }

    private func centerIfSmaller() {
        let x = max(0, (bounds.width - contentSize.width) / 2)
        let y = max(0, (bounds.height - contentSize.height) / 2)
        let insets = UIEdgeInsets(top: y, left: x, bottom: y, right: x)
        if contentInset != insets { contentInset = insets }
    }

    @objc private func toggleZoom(_ recognizer: UITapGestureRecognizer) {
        let zoomTo = abs(zoomScale - fit) < 0.001 ? max(actual, min(maximumZoomScale, fit * 2)) : fit
        let point = recognizer.location(in: photo)
        let size = CGSize(width: bounds.width / zoomTo, height: bounds.height / zoomTo)
        let rect = CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2, width: size.width, height: size.height)
        zoom(to: rect, animated: !UIAccessibility.isReduceMotionEnabled)
    }
}
