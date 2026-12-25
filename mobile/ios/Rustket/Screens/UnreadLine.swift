import RustketCore
import RustketKit
import SwiftUI

/// Over the messages of a room with unread ones.
struct UnreadLine: View, Unprinted {
    let bar: UnreadBar
    /// Older pages are loaded on the way to the first unread message.
    let isJumping: Bool
    let jump: () -> Void
    let read: () -> Void

    @Environment(\.texts) private var texts
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        Group {
            if textSize.isAccessibilitySize {
                stacked
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 16) {
                        words
                        Spacer(minLength: 0)
                        buttons
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        words.padding(.top, 6)
                        HStack(spacing: 16) { buttons }
                    }
                    stacked
                }
            }
        }
        .font(.subheadline)
        .padding(.horizontal, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(.secondarySystemBackground), ignoresSafeAreaEdges: .horizontal)
        .overlay(alignment: .bottom) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("bar.unread")
    }

    private var stacked: some View {
        VStack(alignment: .leading, spacing: 0) {
            words.padding(.top, 6)
            buttons
        }
    }

    private var words: some View {
        HStack(spacing: 8) {
            Text(verbatim: texts.resolve(bar.text)).whole()
            if isJumping {
                ProgressView()
                    .accessibilityHidden(true)
                    .comesAtOnce()
            }
        }
    }

    @ViewBuilder private var buttons: some View {
        if bar.canJump {
            button(L10n.room_timeline_jump_first_unread, jump)
                .accessibilityValue(Text(verbatim: isJumping ? texts.resolve(L10n.room_timeline_loading) : String()))
                .accessibilityIdentifier("bar.jump")
        }
        button(L10n.room_timeline_mark_read, read)
            .accessibilityIdentifier("bar.read")
    }

    private func button(_ text: LocalizedText, _ act: @escaping () -> Void) -> some View {
        Button(action: act) {
            Text(verbatim: texts.resolve(text))
                .fontWeight(.semibold)
                .multilineTextAlignment(.leading)
                .whole()
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .comesAtOnce()
    }
}

/// The way to the newest message, over the messages. On a ground of its own: they can have any colour.
struct NewestButton: View, Unprinted {
    let words: LocalizedText
    /// How many wait there; 0: none that is new.
    let count: Int
    let act: () -> Void

    @Environment(\.texts) private var texts

    var body: some View { NewestLook(label: texts.resolve(words), count: count, act: act) }
}

struct NewestLook: View, Unprinted {
    let label: String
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
