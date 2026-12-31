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
            // The bar of iOS 26 gives a button 36 points of height, and to a finger only what its label has: the bell
            // is narrower than that. With more it would draw no circle.
            BellChoices(bell: bell, side: 36) { model.ring($0) }
                .disabled(bell.isBusy)
                .accessibilityLabel(Text(verbatim: texts.resolve(L10n.mobile_thread_follow_bell)))
                .accessibilityValue(Text(verbatim: bell.spoken(texts)))
                .accessibilityIdentifier("thread.bell")
        }
    }
}

extension ThreadBell {
    fileprivate func spoken(_ texts: Texts) -> String {
        [label, isBusy ? L10n.mobile_details_busy : nil].compactMap(\.self).map(texts.resolve).joined(separator: ", ")
    }
}

/// One offer is a tap, two are a menu.
struct BellChoices: View, Unprinted {
    let bell: ThreadBell
    /// The least that takes a finger; nil: whoever holds the button gives it room.
    var side: CGFloat?
    let ring: @MainActor (MenuEntry) -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        if bell.offers.count == 1, let only = bell.offers.first {
            Button {
                ring(only)
            } label: {
                BellSymbol(bell: bell, side: side)
            }
        } else {
            Menu {
                ForEach(bell.offers, id: \.self) { entry in
                    Button {
                        ring(entry)
                    } label: {
                        Label {
                            Text(verbatim: texts.resolve(entry.name))
                        } icon: {
                            Image(systemName: entry.symbol)
                        }
                    }
                }
            } label: {
                BellSymbol(bell: bell, side: side)
            }
        }
    }
}

/// By what it offers.
struct BellSymbol: View, Unprinted {
    let bell: ThreadBell
    var side: CGFloat?

    var body: some View {
        Image(systemName: bell.offers.count != 1 ? "bell" : bell.offers == [.unfollow] ? "bell.fill" : "bell.slash")
            .frame(minWidth: side, minHeight: side)
            .contentShape(.rect)
    }
}

/// What the button to the list of threads shows.
struct ThreadListMarks: View {
    let button: ThreadsButton

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: "bubble.left.and.bubble.right")
            if let mark = button.mark {
                Image(systemName: mark.symbol)
                    .imageScale(.small)
                    .foregroundStyle(Color(.secondaryText))
            }
            if let badge = button.badge {
                Pill(badge: badge)
            } else if let tone = button.dot {
                Dot(tone: tone)
            }
        }
        .fixedSize()
        .frame(minWidth: 44, minHeight: 44)
        // The bar does not grow.
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
    }
}

/// As wide as what stands in it, and no wider than this.
struct NoWider: Layout {
    private let width: CGFloat

    init(than width: CGFloat) { self.width = width }

    private func size(_ proposal: ProposedViewSize, _ view: LayoutSubview) -> CGSize {
        view.sizeThatFits(ProposedViewSize(width: min(proposal.width ?? .infinity, width), height: proposal.height))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        subviews.first.map { size(proposal, $0) } ?? .zero
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// The way to the list of the room's threads, in the room's bar.
struct ThreadListButton: View {
    static let id = "room.threads"

    let button: ThreadsButton
    let open: @MainActor () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        let spoken = button.spoken(texts)
        Button(action: open) {
            ThreadListMarks(button: button).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: spoken.label))
        .accessibilityValue(Text(verbatim: spoken.value))
        .accessibilityShowsLargeContentViewer { Label(spoken.label, systemImage: "bubble.left.and.bubble.right") }
        .accessibilityIdentifier(Self.id)
    }
}
