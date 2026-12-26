import RustketCore
import RustketKit
import SwiftUI

/// Over the messages of a room with unread ones, one quiet line: its words jump to the first of them, the ticks mark
/// the room as read. Where it cannot jump the words are no button.
struct UnreadLine: View, Unprinted {
    let bar: UnreadBar
    /// Older pages are loaded on the way to the first unread message.
    let isJumping: Bool
    let jump: () -> Void
    let read: () -> Void

    @Environment(\.texts) private var texts
    @ScaledMetric(relativeTo: .footnote) private var ring: CGFloat = 13
    @ScaledMetric(relativeTo: .footnote) private var ticks: CGFloat = 20
    /// The marks over a Thai letter stand out of the text's own line.
    @ScaledMetric(relativeTo: .footnote) private var marks: CGFloat = 2.5
    /// As the system draws it, which grows with the text by steps of its own.
    @State private var drawnRing: CGFloat = 37

    var body: some View {
        let spoken = SpokenRules.unreadBar(texts.resolve(bar.title), texts.resolve(bar.words))
        let wait = isJumping ? texts.resolve(L10n.room_timeline_loading) : String()
        HStack(spacing: 0) {
            if bar.canJump {
                Button(action: jump) { line }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(Text(verbatim: spoken))
                    // By voice it is called what it shows, or what it does.
                    .accessibilityInputLabels(
                        [bar.words, bar.jumpLabel].compactMap { $0.map { Text(verbatim: texts.resolve($0)) } }
                    )
                    .accessibilityValue(Text(verbatim: wait))
                    .accessibilityHint(Text(verbatim: bar.jumpLabel.map(texts.resolve) ?? String()))
                    .accessibilityIdentifier("bar.jump")
                    .comesAtOnce()
            } else {
                line
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("bar.words")
                    .comesAtOnce()
            }
            Button(action: read) {
                Ticks()
                    .frame(width: ticks, height: ticks * Ticks.height)
                    .padding(.leading, 4)
                    .padding(.trailing, 12)
                    .frame(minWidth: 44, minHeight: 44, maxHeight: .infinity, alignment: .trailing)
                    .contentShape(.rect)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(Text(verbatim: texts.resolve(L10n.room_timeline_mark_read)))
            .accessibilityIdentifier("bar.read")
            .comesAtOnce()
            // The ticks end where the messages do.
            .padding(.trailing, 4)
        }
        // The ticks are as high to a finger as the words.
        .whole()
        .foregroundStyle(Color(.secondaryText))
        .background(Color(.secondarySystemBackground), ignoresSafeAreaEdges: .horizontal)
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("bar.unread")
    }

    private var line: some View {
        // The arrow stands at the height of the first line.
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if bar.canJump {
                Image(systemName: "arrow.up")
                    .fontWeight(.semibold)
                    .foregroundStyle(.tint)
                    .opacity(isJumping ? 0 : 1)
                    .overlay {
                        // In its place and of its size: nothing moves.
                        if isJumping {
                            ProgressView()
                                .controlSize(.large)
                                .fixedSize()
                                .onGeometryChange(for: CGFloat.self) {
                                    $0.size.height
                                } action: {
                                    if $0 > 0 { drawnRing = $0 }
                                }
                                .scaleEffect(ring / drawnRing)
                                .frame(width: ring, height: ring)
                                .comesAtOnce()
                        }
                    }
                    .accessibilityHidden(true)
                    .comesAtOnce()
            }
            Text(verbatim: texts.resolve(bar.words))
                // Only so are long words broken with a hyphen.
                .typesettingLanguage(Locale.Language(identifier: SpokenRules.voice(texts.language)))
                .multilineTextAlignment(.leading)
                .whole()
        }
        .font(.footnote)
        .foregroundStyle(Color(.secondaryText))
        .padding(.top, marks)
        .padding(.bottom, 3.5)
        .padding(.leading, 16)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .contentShape(.rect)
    }
}

/// Two check marks side by side, the second one's short leg behind the first. No symbol of the system's shows them.
private struct Ticks: Shape {
    /// Of a width of 1.
    static let height: CGFloat = 0.6

    func path(in rect: CGRect) -> Path {
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + x / 20 * rect.width, y: rect.minY + y / 20 * rect.width)
        }
        var path = Path()
        path.addLines([point(1, 6.6), point(5, 10.8), point(13, 1.2)])
        path.addLines([point(9.6, 9.3), point(11, 10.8), point(19, 1.2)])
        return path.strokedPath(StrokeStyle(lineWidth: rect.width / 20 * 1.8, lineCap: .round, lineJoin: .round))
    }
}

/// The way to the newest message, over the messages. On a ground of its own: they can have any colour.
struct NewestLook: View, Unprinted {
    let label: String
    /// How many wait there; 0: none that is new.
    let count: Int
    let act: () -> Void

    var body: some View {
        Button(action: act) {
            HStack(spacing: 6) {
                Image(systemName: "arrow.down")
                if count > 0 { Text(verbatim: String(count)).monospacedDigit() }
            }
            .font(.body.weight(.semibold))
            .foregroundStyle(Color(.label))
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(minWidth: 44, minHeight: 44)
            .background(Color(.systemBackground), in: .capsule)
            .overlay { Capsule().strokeBorder(Color(.separator)) }
            .contentShape(.capsule)
            .shadow(color: .black.opacity(0.2), radius: 4, y: 1)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier("button.newest")
    }
}
