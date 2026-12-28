import SwiftUI

extension View {
    /// Blur for floating layers, or a solid fill when Reduce Transparency is on.
    func floatingSurface<S: Shape>(_ shape: S, scheme: ColorScheme) -> some View {
        modifier(FloatingSurface(shape: shape, scheme: scheme))
    }
}

private struct FloatingSurface<S: Shape>: ViewModifier {
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    let shape: S
    let scheme: ColorScheme

    func body(content: Content) -> some View {
        content.background {
            if reduceTransparency {
                shape.fill(UniSyncTokens.color("surface.raised", scheme))
            } else {
                shape.fill(.regularMaterial)
            }
        }
    }
}

extension View {
    /// The theme's page and row colors for a plain form or list.
    func themedForm() -> some View { modifier(ThemedForm()) }

    /// Keeps long pages comfortable to read on iPad.
    func readableWidth() -> some View {
        frame(maxWidth: 720).frame(maxWidth: .infinity)
    }
}

private struct ThemedForm: ViewModifier {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    func body(content: Content) -> some View {
        content
            .scrollContentBackground(.hidden)
            .readableWidth()
            .background(UniSyncTokens.color("surface.canvas", appearance.effectiveScheme(for: scheme)))
    }
}

/// A section whose heading uses the theme's secondary text. The system's heading gray is too light on our page color.
struct TitledSection<Content: View>: View {
    let title: String
    @ViewBuilder let content: Content

    init(_ title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        Section { content } header: { Text(title).foregroundStyle(.secondaryText) }
    }
}

/// Row values, such as a version number, in the theme's secondary text instead of the system's lighter gray.
struct ThemedLabeledContentStyle: LabeledContentStyle {
    func makeBody(configuration: Configuration) -> some View {
        LabeledContent {
            configuration.content.foregroundStyle(.secondaryText)
        } label: {
            configuration.label
        }
    }
}
