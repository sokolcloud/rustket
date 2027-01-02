import RustketKit
import SwiftUI
import UIKit

/// The line of a text beside or in which one of the server's own emoji stands.
struct EmojiLine {
    /// Of the square that a picture has: as high as the line.
    let side: CGFloat
    /// So far it reaches below the letters' feet.
    let below: CGFloat
    /// The line through struck words, above their feet.
    let strike: (middle: CGFloat, height: CGFloat)

    init(_ style: UIFont.TextStyle, _ size: DynamicTypeSize) {
        let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(size))
        let font = UIFont.preferredFont(forTextStyle: style, compatibleWith: traits)
        (side, below) = (font.lineHeight, -font.descender)
        strike = (font.xHeight / 2, max(1, CTFontGetUnderlineThickness(font)))
    }
}

/// What stands in the place of one of the server's own emoji.
private enum EmojiShown {
    case picture(UIImage)
    case empty
    /// It cannot be had.
    case words

    @MainActor
    init(_ emoji: EmojiLook, _ size: DynamicTypeSize, _ pictures: MessagePictures?, _ source: PictureSource?) {
        guard let pictures, let source else {
            self = .words
            return
        }
        let look = pictures.emoji.look(
            emoji, inLargestText: size.isAccessibilitySize, from: source.loader, server: source.server)
        switch look {
        case .there(.picture(let image)): self = .picture(image)
        case .loading: self = .empty
        case .failed, .never, .there(.letter): self = .words
        }
    }
}

/// The words of a block that has some of the server's own emoji, these as pictures in its lines. A picture within a
/// `Text` would make its line higher, and be no part of a link: in its place stands a letter that nobody sees, an
/// ordinary emoji, and the picture lies over it.
@available(iOS 18, *)
struct EmojiWords: View, Unprinted {
    let block: RichBlock
    /// Of the font around it.
    let style: UIFont.TextStyle

    @Environment(\.messagePictures) private var pictures
    @Environment(\.emoji) private var source
    @Environment(\.dynamicTypeSize) private var textSize

    /// By which the letter of a picture is found again.
    private struct Mark: TextAttribute {
        let number: Int
    }

    /// What lies over such a letter.
    private struct Cover {
        let picture: UIImage
        let strike: Color?
    }

    private struct Spot: Identifiable {
        let id: Int
        let cover: Cover
        let middle: CGPoint
        let side: CGFloat
        /// Of the line through it, as long as its letter is wide.
        let strike: CGRect
    }

    var body: some View {
        let (text, covers) = drawn
        text.overlayPreferenceValue(Text.LayoutKey.self) { texts in
            GeometryReader { place in
                ForEach(spots(covers, texts, place)) { spot in
                    Image(uiImage: spot.cover.picture)
                        .resizable()
                        .scaledToFit()
                        .accessibilityIgnoresInvertColors()
                        .frame(width: spot.side, height: spot.side)
                        .position(spot.middle)
                    if let colour = spot.cover.strike {
                        colour
                            .frame(width: spot.strike.width, height: spot.strike.height)
                            .position(x: spot.strike.midX, y: spot.strike.midY)
                            .comesAtOnce()
                    }
                }
                .comesAtOnce()
            }
            // The places of the letters are counted from the left, `position` from where the language begins.
            .environment(\.layoutDirection, .leftToRight)
            .allowsHitTesting(false)
        }
    }

    /// The text, and the pictures of its marked letters by their numbers. Nil: the place is empty.
    private var drawn: (Text, [Cover?]) {
        var (texts, covers): ([Text], [Cover?]) = ([], [])
        var words: [RichRun] = []
        func endWords() {
            if !words.isEmpty { texts.append(Text(RunDrawing.text(words))) }
            words = []
        }
        for run in block.runs {
            let cover: Cover?
            switch block.emoji(run).map({ EmojiShown($0, textSize, pictures, source) }) ?? .words {
            case .words:
                words.append(run)
                continue
            case .picture(let picture): cover = Cover(picture: picture, strike: RunDrawing.strike(of: run))
            case .empty: cover = nil
            }
            endWords()
            texts.append(Text(RunDrawing.place(of: run)).customAttribute(Mark(number: covers.count)))
            covers.append(cover)
        }
        endWords()
        return (Self.joined(texts), covers)
    }

    /// In pairs, and these in pairs: SwiftUI goes down into each sum, and a long row of them would end the app.
    static func joined(_ texts: [Text]) -> Text {
        var texts = texts
        while texts.count > 1 {
            texts = stride(from: 0, to: texts.count, by: 2).map {
                $0 + 1 < texts.count ? texts[$0] + texts[$0 + 1] : texts[$0]
            }
        }
        return texts.first ?? Text(AttributedString())
    }

    private func spots(_ covers: [Cover?], _ texts: Text.LayoutKey.Value, _ place: GeometryProxy) -> [Spot] {
        let line = EmojiLine(style, textSize)
        return texts.flatMap { text in
            let origin = place[text.origin]
            return text.layout.joined().compactMap { run -> Spot? in
                guard let number = run[Mark.self]?.number, covers.indices.contains(number), let cover = covers[number]
                else { return nil }
                let bounds = run.typographicBounds
                // Its own origin is where it stands on the line.
                let middle = CGPoint(
                    x: origin.x + bounds.rect.midX, y: origin.y + bounds.origin.y + line.below - line.side / 2)
                // In the largest sizes a letter is narrower than its line is high: two beside each other do not touch.
                let side = min(line.side, bounds.width)
                let strike = CGRect(
                    x: origin.x + bounds.rect.minX,
                    y: origin.y + bounds.origin.y - line.strike.middle - line.strike.height / 2,
                    width: bounds.width, height: line.strike.height)
                return Spot(id: number, cover: cover, middle: middle, side: side, strike: strike)
            }
        }
    }
}

/// The emoji of a reaction, beside its count: one of the server's own as a picture.
struct ReactionEmoji: View, Unprinted {
    let chip: ReactionChip
    /// Of the font around it.
    let style: UIFont.TextStyle

    var body: some View {
        if let emoji = chip.picture {
            EmojiSquare(emoji: emoji, words: words, style: style).comesAtOnce()
        } else {
            words.comesAtOnce()
        }
    }

    private var words: EmojiName { EmojiName(name: chip.emoji) }
}

private struct EmojiName: View, Unprinted {
    let name: String

    var body: some View {
        Text(verbatim: name.name(40)).multilineTextAlignment(.leading).whole()
    }
}

private struct EmojiSquare: View, Unprinted {
    let emoji: EmojiLook
    let words: EmojiName
    let style: UIFont.TextStyle

    @Environment(\.messagePictures) private var pictures
    @Environment(\.emoji) private var source
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        switch EmojiShown(emoji, textSize, pictures, source) {
        case .picture(let image):
            inPlace(Image(uiImage: image).resizable().scaledToFit().accessibilityIgnoresInvertColors()).comesAtOnce()
        case .empty: inPlace(Color.clear).comesAtOnce()
        case .words: words.comesAtOnce()
        }
    }

    private func inPlace(_ content: some View) -> some View {
        let line = EmojiLine(style, textSize)
        return
            content
            .frame(width: line.side, height: line.side)
            .alignmentGuide(.firstTextBaseline) { $0.height - line.below }
            .alignmentGuide(.lastTextBaseline) { $0.height - line.below }
    }
}

extension View {
    /// Outside a row: the emoji in it are fetched as long as it is on screen.
    func showsEmoji() -> some View { modifier(EmojiKeeper()) }
}

private struct EmojiKeeper: ViewModifier {
    @State private var pictures = MessagePictures()

    func body(content: Content) -> some View {
        content
            .environment(\.messagePictures, pictures)
            .onAppear { pictures.comesBack() }
            .onDisappear { pictures.leave() }
    }
}
