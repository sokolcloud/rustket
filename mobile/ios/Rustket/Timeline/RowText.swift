import RustketKit
import SwiftUI

/// The blocks of a text below each other, a text on screen for each.
struct BlocksView: View, Unprinted {
    let blocks: [RichBlock]

    private static let spacing: CGFloat = 4

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(blocks.indices, id: \.self) { index in
                let block = blocks[index]
                BlockView(block: block)
                    .padding(.top, index == 0 ? 0 : Self.spacing)
                    .bars(block.quoteDepth)
            }
            .comesAtOnce()
        }
    }
}

extension String {
    /// The beginning of a name that is longer than any real one: hundreds of letters in the largest text fill
    /// many screens.
    func name(_ most: Int = 100) -> String {
        let short = prefix(most)
        return short.endIndex == endIndex ? self : short + "…"
    }
}

extension View {
    /// As high as its words are. What stands beside something is told a height, shares it out evenly, and a text
    /// that got too little ends in "…".
    func whole() -> some View { fixedSize(horizontal: false, vertical: true) }

    /// A bar for each level of a quote, as high as what stands beside them, whatever that is.
    func bars(_ count: Int) -> some View {
        padding(.leading, CGFloat(count) * Bars.step)
            .background {
                if count > 0 { Bars(count: count).fill(Color(.secondaryText).opacity(0.5)).comesAtOnce() }
            }
    }
}

/// One shape for all of them: a text can have hundreds of blocks with a handful of bars each.
private struct Bars: Shape {
    let count: Int

    static let step: CGFloat = 11

    func path(in rect: CGRect) -> Path {
        var path = Path()
        for index in 0..<count {
            path.addRect(CGRect(x: rect.minX + CGFloat(index) * Self.step, y: rect.minY, width: 3, height: rect.height))
        }
        return path
    }
}

private struct BlockView: View, Unprinted {
    let block: RichBlock

    /// The least width of what stands before an item, so that the texts of a list begin below each other.
    @ScaledMetric(relativeTo: .body) private var marker: CGFloat = 24

    var body: some View {
        switch block.kind {
        case .paragraph where block.runs.isEmpty:
            Color.clear.frame(height: 8)
        case .paragraph:
            words
        case .heading(let level):
            let (style, font) = Self.heading(level)
            words(style).font(font.bold())
        case .code(let language):
            VStack(alignment: .leading, spacing: 4) {
                if let language {
                    Text(verbatim: language)
                        .font(.caption)
                        .foregroundStyle(Color(.secondaryText))
                        .comesAtOnce()
                }
                words.font(.footnote.monospaced())
            }
            .padding(8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 8))
        case .item(let marker, let level):
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text(verbatim: marker)
                    .frame(minWidth: self.marker, alignment: .leading)
                    .whole()
                words.whole()
            }
            .padding(.leading, CGFloat(level) * 16)
        case .task(let done, _):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: done ? "checkmark.square" : "square")
                words.whole()
            }
        case .bigEmoji:
            words(.largeTitle).font(.largeTitle)
        case .rule:
            Rectangle()
                .fill(Color(.secondaryText).opacity(0.5))
                .frame(height: 1)
                .padding(.vertical, 6)
        }
    }

    /// None of it can be selected: that would take the taps on its links, and the long press that opens the menu.
    private var words: some View { words(.body) }

    /// `style`: of the font that is around them.
    private func words(_ style: UIFont.TextStyle) -> some View {
        Group {
            // iOS 17 does not say where a letter stands: there they are words.
            if #available(iOS 18, *), block.runs.contains(where: { $0.emoji != nil }) {
                EmojiWords(block: block, style: style)
            } else {
                Text(RunDrawing.text(block.runs))
            }
        }
        .multilineTextAlignment(.leading)
        .comesAtOnce()
    }

    private static func heading(_ level: Int) -> (UIFont.TextStyle, Font) {
        switch level {
        case 1: return (.title2, .title2)
        case 2: return (.title3, .title3)
        case 3: return (.headline, .headline)
        default: return (.subheadline, .subheadline)
        }
    }
}

/// The looks of the runs. Bold and the like are left to the font of the text around them.
enum RunDrawing {
    private typealias Look = AttributeScopes.SwiftUIAttributes
    private typealias Meaning = AttributeScopes.FoundationAttributes

    static func text(_ runs: [RichRun]) -> AttributedString {
        var text = AttributedString()
        for run in runs { text.append(AttributedString(run.drawn, attributes: attributes(run))) }
        return text
    }

    /// What nobody sees in the place of a picture: as wide as an emoji, no higher than the line, a part of its link.
    static func place(of run: RichRun) -> AttributedString {
        var attributes = AttributeContainer()
        attributes[Look.ForegroundColorAttribute.self] = .clear
        if let link = run.tap {
            attributes[Meaning.LinkAttribute.self] = link
            attributes[Look.UnderlineStyleAttribute.self] = Text.LineStyle(color: .accentColor)
        }
        return AttributedString("\u{1F600}", attributes: attributes)
    }

    /// The colour of the line through it; nil: there is none. Of a picture it is drawn by hand.
    static func strike(of run: RichRun) -> Color? {
        guard run.style.contains(.strike) else { return nil }
        return colours(run).0 ?? (run.tap == nil ? .primary : .accentColor)
    }

    static func link(_ words: String, to link: URL) -> AttributedString {
        AttributedString(words, attributes: attributes(to: link))
    }

    private static func attributes(to link: URL) -> AttributeContainer {
        var attributes = AttributeContainer()
        attributes[Meaning.LinkAttribute.self] = link
        attributes[Look.ForegroundColorAttribute.self] = .accentColor
        // Never told by its colour alone.
        attributes[Look.UnderlineStyleAttribute.self] = .single
        return attributes
    }

    private static func attributes(_ run: RichRun) -> AttributeContainer {
        var attributes = run.tap.map(attributes(to:)) ?? AttributeContainer()
        let intents: [(RunStyle, InlinePresentationIntent)] = [
            (.bold, .stronglyEmphasized), (.italic, .emphasized), (.strike, .strikethrough), (.code, .code),
        ]
        let intent = intents.reduce(into: InlinePresentationIntent()) { all, one in
            if run.style.contains(one.0) { all.insert(one.1) }
        }
        if !intent.isEmpty { attributes[Meaning.InlinePresentationIntentAttribute.self] = intent }
        let (colour, ground) = colours(run)
        if let colour { attributes[Look.ForegroundColorAttribute.self] = colour }
        if let ground { attributes[Look.BackgroundColorAttribute.self] = ground }
        return attributes
    }

    private static func colours(_ run: RichRun) -> (Color?, ground: Color?) {
        let code = run.style.contains(.code) ? Color(.secondarySystemBackground) : nil
        switch run.role {
        case .plain, .mention, .link: return (nil, code)
        case .linkHost: return (Color(.secondaryText), code)
        case .mentionOfMe: return (Color(.onAccent), .accentColor)
        case .mentionOfAll:
            let colours = BadgePalette.of(.groupMention, dark: false)
            return (Color(rgb: colours.content), Color(rgb: colours.background))
        case .covered: return (Color(.secondaryText), Color(.secondaryText))
        }
    }
}
