import RustketCore
import RustketKit
import SwiftUI

/// The short messages, one at a time, above the bottom edge and the keyboard. The screen gives them
/// room, so that they lie over no button.
struct MessageBar: ViewModifier {
    let messages: Messages
    /// The sign-in window lies over the app.
    let covered: Bool

    @Environment(\.texts) private var texts
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.scenePhase) private var phase
    @State private var height = CGFloat.infinity
    /// The newest message that was announced.
    @State private var said: Int?

    /// The time begins anew with each message, when the app comes back to the front, when the sign-in
    /// window is gone, and with VoiceOver when another message comes to wait. A second one that waits
    /// changes nothing.
    private struct Time: Hashable {
        let id: Int?
        let stays: Duration?
    }

    func body(content: Content) -> some View {
        let message = messages.current
        let time = Time(
            id: message?.id, stays: messages.stays(voiceOver: voiceOver, inFront: phase == .active && !covered))
        content
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if let message {
                    AtMost(height: height / 2) {
                        MessageCard(text: message.text) { messages.close(message.id) }
                    }
                }
            }
            .onGeometryChange(for: CGFloat.self) {
                $0.size.height
            } action: {
                height = $0
            }
            .onChange(of: covered ? nil : message?.id, initial: true) {
                guard !covered, let message, message.id != said else { return }
                said = message.id
                Say.sentence(message.text, in: texts)
            }
            .task(id: time) {
                guard let message, let stays = time.stays else { return }
                do { try await Task.sleep(for: stays) } catch { return }
                messages.close(message.id)
            }
    }
}

private struct MessageCard: View {
    let text: LocalizedText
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
            Text(verbatim: texts.resolve(text))
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 8)
                // Before "Close", whichever stands higher.
                .accessibilitySortPriority(1)
                .accessibilityIdentifier("message.text")
            Button(action: close) {
                Text(verbatim: texts.resolve(L10n.app_close))
                    .fontWeight(.semibold)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(.rect)
            }
            .accessibilityIdentifier("message.close")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 4)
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
