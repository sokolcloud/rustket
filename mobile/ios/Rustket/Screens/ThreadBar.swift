import RustketCore
import RustketKit
import SwiftUI

/// What the bar says of a thread: its title, and how many replies it has.
struct ThreadTitle: View, Unprinted {
    let thread: ThreadFace

    @Environment(\.texts) private var texts

    var body: some View {
        let (title, replies) = (texts.resolve(thread.title), texts.resolve(thread.replies))
        VStack(spacing: 0) {
            Text(verbatim: title)
                .font(.headline)
                .lineLimit(2)
                .multilineTextAlignment(.center)
            Text(verbatim: replies)
                .font(.caption)
                .foregroundStyle(Color(.secondaryText))
                .whole()
                .layoutPriority(1)
        }
        // As a room's title: a long one gives way to the line below it.
        .frame(maxHeight: 44)
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: title))
        .accessibilityValue(Text(verbatim: replies))
        .accessibilityAddTraits(.isHeader)
        .accessibilityIdentifier("thread.bar")
    }
}

/// Whether the person follows the thread, and the way to change it.
struct ThreadBellButton: View, Unprinted {
    let model: RoomModel
    /// Of the thread's first message. Held here: the model finds the same one only as long as somebody has it.
    let state: MessageState

    @Environment(\.texts) private var texts

    var body: some View {
        if let bell = model.bell {
            let words = [bell.label, bell.isBusy ? L10n.mobile_details_busy : nil].compactMap(\.self)
            choices(bell)
                .disabled(bell.isBusy)
                .accessibilityLabel(Text(verbatim: texts.resolve(L10n.mobile_thread_follow_bell)))
                .accessibilityValue(Text(verbatim: words.map(texts.resolve).joined(separator: ", ")))
                .accessibilityIdentifier("thread.bell")
        }
    }

    @ViewBuilder private func choices(_ bell: ThreadBell) -> some View {
        if bell.offers.count == 1, let only = bell.offers.first {
            Button {
                model.ring(only)
            } label: {
                Image(systemName: only == .unfollow ? "bell.fill" : "bell.slash")
            }
        } else {
            Menu {
                ForEach(bell.offers, id: \.self) { entry in
                    Button {
                        model.ring(entry)
                    } label: {
                        Label {
                            Text(verbatim: texts.resolve(entry.name))
                        } icon: {
                            Image(systemName: entry.symbol)
                        }
                    }
                }
            } label: {
                Image(systemName: "bell")
            }
        }
    }
}
