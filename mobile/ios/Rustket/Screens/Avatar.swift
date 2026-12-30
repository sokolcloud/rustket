import RustketCore
import RustketKit
import SwiftUI

/// The picture of a room or a person. Until the server's is there, and without one, a letter of its name on
/// a calm ground, or the symbol of its kind.
/// It does not grow with the text, and says nothing to VoiceOver: whoever shows it says the name.
struct Avatar: View, Unprinted {
    let name: String
    let kind: KindIcon
    /// On the server of the environment's `avatars`; empty: there is no picture.
    let address: String
    /// Nil: no dot.
    var presence: PresenceStatus?
    var side = Self.side

    /// In the rows. The pictures are fetched for it, so that all places share them.
    static let side: CGFloat = 44

    @Environment(\.avatars) private var avatars

    var body: some View {
        Group {
            if let avatars {
                ServerAvatar(source: avatars, address: address, side: side) { ownLetter }
            } else {
                ownLetter
            }
        }
        .frame(width: side, height: side)
        .clipShape(.rect(cornerRadius: side / 5))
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

    private var ownLetter: some View {
        ZStack {
            Color(rgb: AvatarRules.ground(name))
            Group {
                if let letter = AvatarRules.letter(name) {
                    Text(verbatim: letter)
                } else {
                    Image(systemName: kind.symbol)
                }
            }
            .font(letterFont(side * 0.45))
            .foregroundStyle(.white)
        }
    }
}

/// The picture of somebody whose name is not known: until it is there only the ground.
struct NamelessFace: View, Unprinted {
    let address: String
    let ground: UInt32
    let side: CGFloat

    @Environment(\.avatars) private var avatars

    var body: some View {
        Group {
            if let avatars {
                ServerAvatar(source: avatars, address: address, side: side) { Color(rgb: ground) }
            } else {
                Color(rgb: ground)
            }
        }
        .frame(width: side, height: side)
        .clipShape(.rect(cornerRadius: side / 5))
        .accessibilityHidden(true)
    }
}

/// What the loader has for the address, and `letter` until then. It alone is drawn again when a picture comes.
private struct ServerAvatar<Letter: View>: View, Unprinted {
    let source: AvatarSource
    let address: String
    let side: CGFloat
    @ViewBuilder let letter: Letter

    @Environment(\.displayScale) private var scale
    @State private var viewer = AvatarViewer()

    var body: some View {
        // Asked at each drawing: a cell that shows another room now has no picture of the last one.
        let _ = source.loader.changes
        ZStack {
            switch ask() {
            case .picture(let image)?:
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
                    .accessibilityIgnoresInvertColors()
                    // A picture may be clear in places.
                    .background(Color(.secondarySystemBackground))
                    .comesAtOnce()
            case .letter(let letter)?:
                ZStack {
                    Color(rgb: letter.background)
                    Text(verbatim: letter.text)
                        .font(letterFont(side * (letter.text.count > 1 ? 0.36 : 0.5)))
                        .foregroundStyle(Color(rgb: letter.foreground))
                        .fixedSize()
                }
                .comesAtOnce()
            case nil:
                letter.comesAtOnce()
            }
        }
        .onAppear { _ = ask() }
        .onDisappear { viewer.leave() }
    }

    private func ask() -> AvatarLoader.Shown? {
        viewer.ask(source, address, pixels: Int(Avatar.side * scale))
    }
}

/// One place on screen that shows an avatar, as the loader knows it. A cell can be made and thrown away
/// without having been on screen: then its end is the end of this.
@MainActor
private final class AvatarViewer {
    private let id = UUID()
    private weak var loader: AvatarLoader?

    func ask(_ source: AvatarSource, _ address: String, pixels: Int) -> AvatarLoader.Shown? {
        loader = source.loader
        return source.loader.ask(server: source.server, address: address, pixels: pixels, for: id)
    }

    func leave() {
        loader?.leave(id)
        loader = nil
    }

    deinit {
        guard let loader else { return }
        Task { @MainActor [id] in loader.leave(id) }
    }
}

/// It fills a picture of a fixed size.
private func letterFont(_ height: CGFloat) -> Font {
    .system(size: height, weight: .medium)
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
        case .notSent: return "exclamationmark.circle"
        case .waiting: return "clock"
        case .draft: return "pencil"
        case .encrypted: return "key"
        case .invited: return "envelope"
        }
    }
}
