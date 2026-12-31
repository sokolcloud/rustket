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

    var body: some View {
        HStack(alignment: .top, spacing: 4) {
            ViewerButton(symbol: "xmark", name: look.close, id: "viewer.close", act: close)
            if scrolls {
                ScrollView { words }.scrollBounceBehavior(.basedOnSize)
            } else {
                words
            }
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
            FlowLayout(rowSpacing: 0) {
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
    /// The words scroll where all of them have no room; the buttons stay.
    let scrolls: Bool
    let retry: () -> Void
    let retryOlder: () -> Void

    /// On a turned phone the button stands beside its words.
    @Environment(\.verticalSizeClass) private var height

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let older = look.older { part(older, "viewer.older", "viewer.older.retry", retryOlder) }
            if let picture = look.picture { part(picture, "viewer.said", "viewer.retry", retry) }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .foregroundStyle(.white)
    }

    private func part(
        _ line: ViewerSaidLook.Line, _ id: String, _ buttonID: String, _ retry: @escaping () -> Void
    ) -> some View {
        let layout =
            height == .compact
            ? AnyLayout(HStackLayout(alignment: .center, spacing: 16))
            : AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
        return layout {
            if scrolls {
                ScrollView { words(line, id) }.scrollBounceBehavior(.basedOnSize)
            } else {
                words(line, id)
            }
            if let name = line.retry {
                Button(action: retry) {
                    Text(verbatim: name)
                        .fontWeight(.semibold)
                        .whole()
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier(buttonID)
            }
        }
        .font(.subheadline)
    }

    private func words(_ line: ViewerSaidLook.Line, _ id: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            switch line.sign {
            case .ring: ProgressView().tint(.white).accessibilityHidden(true)
            case .part: EmptyView()
            case .error: Image(systemName: "exclamationmark.triangle").accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 6) {
                Text(verbatim: line.words).whole().accessibilityIdentifier(id)
                if case .part(let part) = line.sign {
                    ProgressView(value: part).tint(.white).accessibilityHidden(true)
                }
            }
        }
        .multilineTextAlignment(.leading)
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
