import RustketCore
import RustketKit
import SwiftUI

/// What stands at the lower edge of the screens on top.
@MainActor
@Observable
final class LowerBars {
    /// The upper edge of the system's bar in the window, by the screen's id. While one screen takes another's
    /// place there are two.
    fileprivate(set) var tops: [String: CGFloat] = [:]
    /// The height of the short message above such a bar; 0: there is none.
    fileprivate(set) var message: CGFloat = 0
}

extension View {
    /// The screen may have a bar of the system at its lower edge: the short messages stand above it, over the
    /// screen, which makes room for `LowerBars.message` itself.
    func hasLowerBar(_ id: String) -> some View { modifier(WatchLowerBar(id: id)) }
}

private struct WatchLowerBar: ViewModifier {
    let id: String

    @Environment(LowerBars.self) private var bars: LowerBars?
    @State private var top: CGFloat?
    @State private var isOnTop = false

    func body(content: Content) -> some View {
        content
            .onGeometryChange(for: CGFloat.self) {
                $0.frame(in: .global).maxY
            } action: {
                top = $0
            }
            .onChange(of: isOnTop ? top : nil) { _, top in bars?.tops[id] = top }
            .onAppear { isOnTop = true }
            .onDisappear {
                isOnTop = false
                bars?.tops[id] = nil
            }
    }
}

/// The short messages, one at a time, above the bottom edge and the keyboard. The screen gets less room, so
/// that they lie over no button. A bar of the system would not move for that: over a screen with one they lie
/// above the bar.
struct MessageBar: ViewModifier {
    let messages: Messages
    /// The sign-in window lies over the app, or the page "Select text…".
    let covered: Bool

    @Environment(\.texts) private var texts
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.scenePhase) private var phase
    @Environment(\.showsMessage) private var show
    @State private var height = CGFloat.infinity
    @State private var lowerBars = LowerBars()
    /// The newest message that was announced.
    @State private var said: Int?

    /// The time begins anew with each message, when the app comes back to the front, when what
    /// covered it is gone, and with VoiceOver when another message comes to wait. A second one that waits
    /// changes nothing.
    private struct Time: Hashable {
        let id: Int?
        let stays: Duration?
    }

    func body(content: Content) -> some View {
        let message = messages.current
        let isSeen = phase == .active && !covered
        let time = Time(id: message?.id, stays: messages.stays(voiceOver: voiceOver, inFront: isSeen))
        content
            .environment(lowerBars)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let message, lowerBars.tops.isEmpty { card(message) }
            }
            .overlay {
                if let message, let top = lowerBars.tops.values.min() {
                    GeometryReader { area in
                        card(message)
                            .onGeometryChange(for: CGFloat.self) {
                                $0.size.height
                            } action: {
                                lowerBars.message = $0
                            }
                            .onDisappear { lowerBars.message = 0 }
                            .padding(.bottom, max(0, area.frame(in: .global).maxY - top))
                            .frame(maxHeight: .infinity, alignment: .bottom)
                            .accessibilitySortPriority(-1)
                    }
                }
            }
            .onGeometryChange(for: CGFloat.self) {
                $0.size.height
            } action: {
                height = $0
            }
            .onChange(of: isSeen ? message?.id : nil, initial: true) {
                guard isSeen, let message, message.id != said else { return }
                said = message.id
                Say.sentence(message.text, in: texts)
            }
            .task(id: time) {
                guard let message, let stays = time.stays else { return }
                do { try await Task.sleep(for: stays) } catch { return }
                messages.close(message.id)
            }
    }

    private func card(_ message: ShownMessage) -> some View {
        AtMost(height: height / 2) {
            MessageCard(message: message) {
                show(message)
            } close: {
                messages.close(message.id)
            }
        }
    }
}

extension EnvironmentValues {
    /// Goes where the button of a short message leads.
    var showsMessage: @MainActor (ShownMessage) -> Void {
        get { self[ShowsMessageKey.self] }
        set { self[ShowsMessageKey.self] = newValue }
    }
}

private struct ShowsMessageKey: EnvironmentKey {
    static let defaultValue: @MainActor (ShownMessage) -> Void = { _ in }
}

private struct MessageCard: View {
    let message: ShownMessage
    let show: () -> Void
    let close: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        ViewThatFits(in: .vertical) {
            words
            ScrollView { words }
        }
        .background(Color(.secondarySystemGroupedBackground), in: .rect(cornerRadius: 20))
        .clipShape(.rect(cornerRadius: 20))
        .shadow(color: .black.opacity(0.2), radius: 8, y: 2)
        .frame(maxWidth: 560)
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity)
        .accessibilityElement(children: .contain)
    }

    private var words: some View {
        let layout =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
            : AnyLayout(HStackLayout(spacing: 12))
        return layout {
            Text(verbatim: texts.resolve(message.text))
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 8)
                // Before "Close", whichever stands higher.
                .accessibilitySortPriority(1)
                .accessibilityIdentifier("message.text")
            if let words = message.button { button(words, act: show).accessibilityIdentifier("message.show") }
            button(L10n.app_close, act: close).accessibilityIdentifier("message.close")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 4)
    }

    private func button(_ words: LocalizedText, act: @escaping () -> Void) -> some View {
        Button(action: act) {
            Text(verbatim: texts.resolve(words))
                .fontWeight(.semibold)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
    }
}

/// Offers its one view at most this height, and is as high as the view wants to be within it. A frame
/// with a largest height would take all of it.
private struct AtMost: Layout {
    let height: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let offered = ProposedViewSize(width: proposal.width, height: min(proposal.height ?? height, height))
        return subviews.first?.sizeThatFits(offered) ?? .zero
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}
