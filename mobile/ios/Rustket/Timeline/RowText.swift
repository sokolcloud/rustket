import RustketKit
import SwiftUI

extension EnvironmentValues {
    /// What holds the text takes each tap on it, a covered row or a quote that leads to its message: no text there
    /// can be selected.
    var takesTaps: Bool {
        get { self[TakesTapsKey.self] }
        set { self[TakesTapsKey.self] = newValue }
    }
}

private struct TakesTapsKey: EnvironmentKey {
    static let defaultValue = false
}

/// The blocks of a text below each other, a text on screen for each.
struct BlocksView: View, Unprinted {
    let blocks: [RichBlock]

    private static let spacing: CGFloat = 4
    /// Selection doubles the work of a text on screen: hundreds of them would hold up the scrolling.
    private static let mostSelectable = 60

    @Environment(\.takesTaps) private var takesTaps

    /// A text that can be selected takes every tap for itself: a link in it would lead nowhere.
    static func isSelectable(_ block: RichBlock, of count: Int, takesTaps: Bool) -> Bool {
        count <= mostSelectable && !takesTaps && !block.runs.contains { $0.link != nil }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(blocks.indices, id: \.self) { index in
                let block = blocks[index]
                BlockView(block: block, isSelectable: Self.isSelectable(block, of: blocks.count, takesTaps: takesTaps))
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
    let isSelectable: Bool

    /// The least width of what stands before an item, so that the texts of a list begin below each other.
    @ScaledMetric(relativeTo: .body) private var marker: CGFloat = 24

    var body: some View {
        switch block.kind {
        case .paragraph where block.runs.isEmpty:
            Color.clear.frame(height: 8)
        case .paragraph:
            words
        case .heading(let level):
            words.font(Self.heading(level).bold())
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
            words.font(.largeTitle)
        case .rule:
            Rectangle()
                .fill(Color(.secondaryText).opacity(0.5))
                .frame(height: 1)
                .padding(.vertical, 6)
        }
    }

    @ViewBuilder private var words: some View {
        let text = Text(RunDrawing.text(block.runs)).multilineTextAlignment(.leading)
        if isSelectable {
            text.textSelection(.enabled).comesAtOnce()
        } else {
            text.comesAtOnce()
        }
    }

    private static func heading(_ level: Int) -> Font {
        switch level {
        case 1: return .title2
        case 2: return .title3
        case 3: return .headline
        default: return .subheadline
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
        var attributes = run.link.map(attributes(to:)) ?? AttributeContainer()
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
