import RustketCore
import RustketKit
import SwiftUI

/// The scrolling column of a screen, at most as wide as a form (Android's 560).
struct ScreenColumn<Content: View>: View {
    var background = Color(.systemBackground)
    @ViewBuilder let content: Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) { content }
                .frame(maxWidth: 560, alignment: .leading)
                .padding(.horizontal, 20)
                .padding(.vertical, 24)
                .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .modifier(ClearStatusBar(ground: background))
        // Also behind the round corners of the keyboard.
        .background { background.ignoresSafeArea() }
    }
}

/// Keeps what is scrolled out of the clock. From iOS 27 on the system blurs it there itself; iOS 26
/// does so only below a bar.
private struct ClearStatusBar: ViewModifier {
    let ground: Color

    func body(content: Content) -> some View {
        if #available(iOS 27, *) {
            content
        } else {
            content.safeAreaInset(edge: .top, spacing: 0) {
                Color.clear
                    .frame(height: 0)
                    .background(ground, ignoresSafeAreaEdges: .top)
            }
        }
    }
}

/// The heading of a screen, by `SpokenRules.title`; its first element, where VoiceOver lands.
struct ScreenTitle: View {
    let title: TextLabel?
    var font = Font.largeTitle.bold()

    @Environment(\.texts) private var texts

    var body: some View {
        if let title {
            Text(verbatim: texts.resolve(title))
                .font(font)
                .accessibilityAddTraits(.isHeader)
        }
    }
}

/// The button a screen is there for, over the whole width. While `busy` it is the same view with
/// another text, not disabled, so that VoiceOver and a keyboard keep their place; a tap does nothing.
struct SubmitButton: View {
    let label: LocalizedText
    var busyLabel: LocalizedText?
    var busy = false
    var enabled = true
    let action: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    private var usable: Bool { enabled || busy }

    var body: some View {
        Button {
            if !busy { action() }
        } label: {
            let layout = textSize.isAccessibilitySize ? AnyLayout(VStackLayout()) : AnyLayout(HStackLayout(spacing: 8))
            layout {
                if busy {
                    // The size of the text: the button keeps its height.
                    ProgressView()
                        .controlSize(.regular)
                        .tint(Color(.onAccent))
                        .accessibilityHidden(true)
                }
                Text(verbatim: texts.resolve(busy ? busyLabel ?? label : label))
                    .fontWeight(.semibold)
            }
            .foregroundStyle(usable ? Color(.onAccent) : Color.secondary)
            .frame(maxWidth: .infinity)
        }
        .buttonStyle(.borderedProminent)
        .wideButton()
        .disabled(!usable)
    }
}

/// The other way out of a screen, under its `SubmitButton`.
struct SecondaryButton: View {
    let label: LocalizedText
    let action: () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        Button(action: action) {
            Text(verbatim: texts.resolve(label))
                .frame(maxWidth: .infinity)
        }
        .buttonStyle(.bordered)
        .wideButton()
    }
}

extension View {
    fileprivate func wideButton() -> some View { modifier(WideButton()) }
}

private struct WideButton: ViewModifier {
    @Environment(\.dynamicTypeSize) private var textSize

    func body(content: Content) -> some View {
        content
            .controlSize(.large)
            // The corners of a capsule cut into a label of several lines.
            .buttonBorderShape(textSize.isAccessibilitySize ? .roundedRectangle(radius: 20) : .automatic)
    }
}

/// The address of a server; alone it would be spelled out to VoiceOver without a word of what it is.
struct AddressText: View {
    let address: String

    @Environment(\.texts) private var texts

    var body: some View {
        Text(verbatim: address)
            .accessibilityLabel(Text(verbatim: texts.resolve(L10n.add_server_url_label)))
            .accessibilityValue(Text(verbatim: address))
    }
}

/// A sentence with a symbol that says what kind it is, for the eye only.
struct SymbolLine: View {
    let symbol: String
    let text: String
    let color: Color

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol)
                .accessibilityHidden(true)
            Text(verbatim: text)
        }
        .foregroundStyle(color)
    }
}

struct ErrorLine: View {
    let sentence: LocalizedText

    @Environment(\.texts) private var texts

    var body: some View {
        SymbolLine(symbol: "exclamationmark.circle.fill", text: texts.resolve(sentence), color: Color(.errorText))
    }
}
