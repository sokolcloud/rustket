import RustketCore
import RustketKit
import SwiftUI

/// Words on a dark ground that goes on to the edges of the screen. The words themselves lie clear of the bars and the
/// round corners: SwiftUI would add those to them.
final class ViewerBar: UIView {
    let words = HostedView()

    init(cornerRadius: CGFloat = 0) {
        super.init(frame: .zero)
        // White on this can be read over a white picture too: more than 7:1.
        backgroundColor = .black.withAlphaComponent(0.7)
        layer.cornerRadius = cornerRadius
        clipsToBounds = true
        addSubview(words)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    func place(_ frame: CGRect, _ insets: UIEdgeInsets = .zero) {
        self.frame = frame
        words.frame = bounds.inset(by: insets)
    }
}

/// Words that have no room and scroll. The last line that is seen fades, so that nobody takes it for the end.
private struct GoesOn<Words: View>: View {
    @ViewBuilder let words: Words

    private static var fade: CGFloat { 20 }

    var body: some View {
        ScrollView { words.padding(.bottom, Self.fade) }
            .scrollBounceBehavior(.basedOnSize)
            .scrollIndicatorsFlash(onAppear: true)
            .mask {
                VStack(spacing: 0) {
                    Rectangle()
                    LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom)
                        .frame(height: Self.fade)
                }
            }
    }
}

/// The upper bar of the viewer: "Close", and what the picture is.
struct ViewerTopLook: Equatable, Unprinted {
    let title: String
    let details: String?
    /// "3 of 12"
    let position: String?
    let close: String
}

struct ViewerTop: View, Unprinted {
    let look: ViewerTopLook
    /// Its words scroll where all of them have no room; "Close" stays.
    let scrolls: Bool
    let close: () -> Void

    /// Two words of one line would run into each other with less.
    @ScaledMetric(relativeTo: .footnote) private var gap: CGFloat = 12

    var body: some View {
        HStack(alignment: .top, spacing: 4) {
            ViewerButton(symbol: "xmark", name: look.close, id: "viewer.close", act: close)
            if scrolls { GoesOn { words } } else { words }
        }
        .padding(.leading, 4)
        .padding(.trailing, 12)
        .padding(.bottom, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: look.title)
                .font(.headline)
                .whole()
                .accessibilityIdentifier("viewer.title")
            FlowLayout(spacing: gap, rowSpacing: 0) {
                if let position = look.position {
                    Text(verbatim: position).accessibilityIdentifier("viewer.position")
                }
                if let details = look.details { Text(verbatim: details) }
            }
            .font(.footnote)
            .whole()
        }
        .foregroundStyle(.white)
        .multilineTextAlignment(.leading)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
    }
}

/// The lower bar: "Share", and for a moving picture "Play" or "Pause".
struct ViewerBottomLook: Equatable, Unprinted {
    /// Nil: it does not move.
    let isPlaying: Bool?
    let play: String
    let share: String
    /// The file is on its way to be shared, and what is said of that.
    let busy: String?
    /// There is a file to share.
    let isOn: Bool
}

struct ViewerBottom: View, Unprinted {
    let look: ViewerBottomLook
    let playOrPause: () -> Void
    let share: () -> Void

    var body: some View {
        HStack(spacing: 4) {
            if let isPlaying = look.isPlaying {
                ViewerButton(
                    symbol: isPlaying ? "pause.fill" : "play.fill", name: look.play, id: "viewer.play",
                    act: playOrPause)
            }
            Spacer(minLength: 0)
            ViewerButton(
                symbol: "square.and.arrow.up", name: look.share, id: "viewer.share", busy: look.busy, isOn: look.isOn,
                act: share)
        }
        .padding(.horizontal, 4)
        .padding(.top, 4)
        .frame(maxWidth: .infinity)
    }
}

private struct ViewerButton: View {
    let symbol: String
    let name: String
    let id: String
    /// Not nil: a ring stands in the symbol's place, and a tap does nothing.
    var busy: String?
    var isOn = true
    let act: () -> Void

    @ScaledMetric(relativeTo: .title3) private var side: CGFloat = 22

    var body: some View {
        Button {
            if busy == nil { act() }
        } label: {
            Image(systemName: symbol)
                .resizable()
                .scaledToFit()
                .foregroundStyle(.white)
                .frame(width: side, height: side)
                .opacity(busy == nil ? 1 : 0)
                .overlay { if busy != nil { ProgressView().tint(.white) } }
                .padding(11)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(!isOn)
        .opacity(isOn ? 1 : 0.4)
        .accessibilityLabel(Text(verbatim: name))
        .accessibilityValue(Text(verbatim: busy ?? String()))
        .accessibilityIdentifier(id)
    }
}

/// Why the picture is not there, or not yet, and the same of the messages before the oldest one.
struct ViewerSaidLook: Equatable, Unprinted {
    struct Line: Equatable, Unprinted {
        enum Sign: Equatable {
            case ring
            /// 0 to 1.
            case part(Double)
            case error
        }

        let words: String
        let sign: Sign
        /// The name of its button.
        var retry: String?
    }

    var picture: Line?
    var older: Line?

    var isEmpty: Bool { picture == nil && older == nil }
}

struct ViewerSaid: View, Unprinted {
    let look: ViewerSaidLook
    /// Not all of it has room. What is said of the picture stands whole then, if it can, and else scrolls; the words of
    /// the older messages stand there only where they have room, too. Each button is a sign, and stays.
    let isShort: Bool
    let retry: () -> Void
    let retryOlder: () -> Void

    /// On a turned phone the button stands beside its words.
    @Environment(\.verticalSizeClass) private var height
    @ScaledMetric(relativeTo: .subheadline) private var middle: CGFloat = 5.5

    private struct Part {
        let line: ViewerSaidLook.Line
        let id, button: String
        /// Of its button where that has no words.
        let symbol: String
        let retry: () -> Void
    }

    private var parts: [Part] {
        let picture = look.picture.map {
            Part(line: $0, id: "viewer.said", button: "viewer.retry", symbol: "arrow.clockwise", retry: retry)
        }
        let older = look.older.map {
            Part(
                line: $0, id: "viewer.older", button: "viewer.older.retry",
                symbol: "exclamationmark.arrow.triangle.2.circlepath", retry: retryOlder)
        }
        return [picture, older].compactMap { $0 }
    }

    var body: some View {
        Group { if isShort { short } else { whole } }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .foregroundStyle(.white)
            .font(.subheadline)
    }

    private var whole: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(parts, id: \.id) { part in
                let layout =
                    height == .compact
                    ? AnyLayout(HStackLayout(alignment: .center, spacing: 16))
                    : AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
                layout {
                    words(part)
                    if let name = part.line.retry {
                        Button(action: part.retry) {
                            Text(verbatim: name)
                                .fontWeight(.semibold)
                                .whole()
                                .frame(minWidth: 44, minHeight: 44)
                                .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier(part.button)
                    }
                }
            }
        }
    }

    private var short: some View {
        let layout =
            height == .compact
            ? AnyLayout(HStackLayout(alignment: .center, spacing: 8))
            : AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
        return layout {
            ViewThatFits(in: .vertical) {
                words(parts)
                words(Array(parts.prefix(1)))
                GoesOn { words(parts) }
            }
            .frame(maxHeight: .infinity)
            HStack(spacing: 8) {
                ForEach(parts, id: \.id) { part in
                    if let name = part.line.retry {
                        // Two of one name would not be told apart.
                        ViewerButton(
                            symbol: part.symbol, name: "\(part.line.words), \(name)", id: part.button, act: part.retry)
                    }
                }
            }
        }
    }

    private func words(_ parts: [Part]) -> some View {
        VStack(alignment: .leading, spacing: 8) { ForEach(parts, id: \.id) { words($0) } }
    }

    private func words(_ part: Part) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            switch part.line.sign {
            case .ring:
                // It has no baseline of its own: its middle stands in that of the first line.
                ProgressView().tint(.white).accessibilityHidden(true)
                    .alignmentGuide(.firstTextBaseline) { [middle] in $0[VerticalAlignment.center] + middle }
            case .part: EmptyView()
            case .error: Image(systemName: "exclamationmark.triangle").accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 6) {
                Text(verbatim: part.line.words).whole().accessibilityIdentifier(part.id)
                if case .part(let done) = part.line.sign {
                    ProgressView(value: done).tint(.white).accessibilityHidden(true)
                }
            }
        }
        .multilineTextAlignment(.leading)
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
