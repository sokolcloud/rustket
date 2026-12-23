import RustketCore
import RustketKit
import SwiftUI

/// The picture of a room or a person: a letter of its name on a calm ground, or the symbol of its kind.
/// It does not grow with the text, and says nothing to VoiceOver: whoever shows it says the name.
struct Avatar: View, Unprinted {
    let name: String
    let kind: KindIcon
    /// Nil: no dot.
    var presence: PresenceStatus?
    var side: CGFloat = 44

    var body: some View {
        ZStack {
            if let letter = AvatarRules.letter(name) {
                Text(verbatim: letter)
            } else {
                Image(systemName: kind.symbol)
            }
        }
        .font(letterFont(side))
        .foregroundStyle(.white)
        .frame(width: side, height: side)
        .background(Color(rgb: AvatarRules.ground(name)), in: .rect(cornerRadius: side / 5))
        .overlay(alignment: .bottomTrailing) {
            if let presence {
                Circle()
                    .fill(Color(rgb: AvatarRules.dot(presence)))
                    .frame(width: side / 3.5, height: side / 3.5)
                    .padding(2)
                    .background(Color(.systemBackground), in: .circle)
                    .offset(x: 4, y: 4)
            }
        }
        .accessibilityHidden(true)
    }
}

/// It fills a picture of a fixed size.
private func letterFont(_ side: CGFloat) -> Font {
    .system(size: side * 0.45, weight: .medium)
}

extension Color {
    /// 0xRRGGBB, as the Kit gives colours.
    init(rgb: UInt32) {
        self.init(
            .sRGB, red: Double(rgb >> 16 & 0xFF) / 255, green: Double(rgb >> 8 & 0xFF) / 255,
            blue: Double(rgb & 0xFF) / 255)
    }
}

extension KindIcon {
    var symbol: String {
        switch self {
        case .channel: return "number"
        case .privateGroup: return "lock"
        case .direct: return "at"
        case .groupDirect, .team: return "person.2"
        case .privateTeam: return "person.2.badge.key"
        case .discussion: return "bubble.left.and.bubble.right"
        case .omnichannel: return "headphones"
        }
    }
}

extension RowMark {
    var symbol: String {
        switch self {
        case .favorite: return "star"
        case .muted: return "bell.slash"
        case .draft: return "pencil"
        case .encrypted: return "key"
        case .invited: return "envelope"
        }
    }
}
