import RustketCore
import RustketKit
import SwiftUI
import UIKit

extension MenuEntry {
    var symbol: String {
        switch self {
        case .replyThread: "arrowshape.turn.up.left"
        case .quote: "text.quote"
        case .reactions: "face.smiling"
        case .copyText: "doc.on.doc"
        case .selectText: "selection.pin.in.out"
        case .copyLink: "link"
        case .pin: "pin"
        case .unpin: "pin.slash"
        case .star: "star"
        case .unstar: "star.slash"
        case .edit: "pencil"
        case .markUnread: "envelope.badge"
        case .follow: "bell"
        case .unfollow: "bell.slash"
        case .report, .reportUser: "flag"
        case .delete: "trash"
        }
    }

    /// Of what is no entry of the message: all of its menu, all emoji, and its files.
    static let moreSymbol = "ellipsis.circle"
    static let pickerSymbol = "plus.circle"
    static let shareSymbol = "square.and.arrow.up"
}

extension QuickReaction {
    /// What a tap does, for the ear: it says too whether it is the person's own.
    var spoken: LocalizedText {
        isGiven ? L10n.mobile_room_quick_reaction_given(emoji: emoji) : L10n.mobile_room_quick_reaction(emoji: emoji)
    }
}

/// An emoji as a picture for the system's menu, whose pictures do not grow by themselves.
@MainActor
enum EmojiPicture {
    static let most: CGFloat = 60

    /// 28 points at the default text size.
    static func side(_ traits: UITraitCollection) -> CGFloat {
        min(most, UIFontMetrics(forTextStyle: .body).scaledValue(for: 28, compatibleWith: traits)).rounded()
    }

    static func of(_ emoji: String, _ traits: UITraitCollection) -> UIImage {
        let side = side(traits)
        let font = UIFont.preferredFont(forTextStyle: .body).withSize(side)
        let words = NSAttributedString(string: emoji, attributes: [.font: font])
        let size = words.size()
        let scale = min(1, side / max(size.width, size.height, 1))
        return UIGraphicsImageRenderer(size: CGSize(width: side, height: side)).image { image in
            image.cgContext.translateBy(x: side / 2, y: side / 2)
            image.cgContext.scaleBy(x: scale, y: scale)
            words.draw(at: CGPoint(x: -size.width / 2, y: -size.height / 2))
        }.withRenderingMode(.alwaysOriginal)
    }
}

/// Emoji in as many columns as fit, each as large as a finger at least and growing with the text.
struct EmojiGrid: View, Unprinted {
    let emoji: [QuickReaction]
    /// Of each button, with its number after it.
    let id: String
    let pick: (QuickReaction) -> Void
    /// The button behind them that leads to all emoji; nil: there is none.
    var more: (() -> Void)?

    @Environment(\.texts) private var texts
    @ScaledMetric(relativeTo: .title) private var side: CGFloat = SheetFrame<EmptyView>.finger

    var body: some View {
        let side = max(SheetFrame<EmptyView>.finger, side)
        LazyVGrid(columns: [GridItem(.adaptive(minimum: side), spacing: 0)], spacing: 0) {
            ForEach(emoji.indices, id: \.self) { index in
                let one = emoji[index]
                Button {
                    pick(one)
                } label: {
                    Text(verbatim: one.emoji)
                        .font(.title)
                        .frame(minWidth: side, minHeight: side)
                        .background {
                            if one.isGiven {
                                RoundedRectangle(cornerRadius: 12)
                                    .fill(Color.accentColor.opacity(0.16))
                                    .strokeBorder(Color.accentColor, lineWidth: 1.5)
                            }
                        }
                        .contentShape(.rect)
                }
                .accessibilityLabel(Text(verbatim: texts.resolve(one.spoken)))
                .accessibilityAddTraits(one.isGiven ? .isSelected : [])
                .accessibilityIdentifier("\(id).\(index)")
            }
            if let more {
                Button(action: more) {
                    Image(systemName: MenuEntry.pickerSymbol)
                        .font(.title2)
                        .frame(minWidth: side, minHeight: side)
                        .contentShape(.rect)
                }
                .accessibilityLabel(Text(verbatim: texts.resolve(L10n.room_timeline_act_react)))
                .accessibilityIdentifier("\(id).more")
            }
        }
        .buttonStyle(.plain)
    }
}
