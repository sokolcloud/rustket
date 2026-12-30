import RustketKit
import SwiftUI

extension EnvironmentValues {
    /// Goes to the message of this id, which the row quotes. Nil: a tap on a quote shows what the row covers.
    var goToQuoted: ((String) -> Void)? {
        get { self[GoToQuotedKey.self] }
        set { self[GoToQuotedKey.self] = newValue }
    }
}

private struct GoToQuotedKey: EnvironmentKey {
    static var defaultValue: ((String) -> Void)? { nil }
}

/// The attachments of a message below each other, those of a quote or card inside it.
struct AttachmentsView: View, Unprinted {
    let nodes: [AttachmentNode]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(nodes.indices, id: \.self) { AttachmentView(node: nodes[$0]) }.comesAtOnce()
        }
    }
}

private struct AttachmentView: View, Unprinted {
    let node: AttachmentNode

    @Environment(\.goToQuoted) private var goToQuoted

    var body: some View {
        switch node.look {
        case .file(let file)?:
            VStack(alignment: .leading, spacing: 4) {
                if let picture = file.picture {
                    PictureParts(file: file, picture: picture).comesAtOnce()
                } else {
                    FileLine(file: file).comesAtOnce()
                }
                if !file.caption.isEmpty { BlocksView(blocks: file.caption).comesAtOnce() }
                children
            }
        case .quote(let quote)?:
            if let id = quote.messageId, let goToQuoted {
                QuoteTaps(id: id, go: goToQuoted) {
                    words(quote)
                    children
                }
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    words(quote)
                    children
                }
                .bars(1)
            }
        case .card(let card)?:
            CardLines(card: card) { children }
                .bars(1)
        case .removed(let text)?:
            Text(verbatim: text)
                .font(.subheadline.italic())
                .foregroundStyle(Color(.secondaryText))
            children
        case nil:
            children
        }
    }

    private func words(_ quote: QuoteLook) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if quote.author != nil || quote.time != nil {
                FlowLayout(rowSpacing: 0) {
                    if let author = quote.author {
                        Text(verbatim: author.name()).font(.subheadline.bold()).comesAtOnce()
                    }
                    if let time = quote.time {
                        Text(verbatim: time).font(.footnote).foregroundStyle(Color(.secondaryText)).comesAtOnce()
                    }
                }
                .multilineTextAlignment(.leading)
                .comesAtOnce()
            }
            if let host = quote.linkHost { QuietLines(text: host).comesAtOnce() }
            if !quote.text.isEmpty { BlocksView(blocks: quote.text).comesAtOnce() }
        }
    }

    @ViewBuilder private var children: some View {
        if !node.children.isEmpty { AttachmentsView(nodes: node.children).comesAtOnce() }
    }
}

/// A quote that a tap anywhere on it leads away from, also one on a file or a card in it, but for a link. Of quotes in
/// each other the outermost takes every tap and finds the innermost one under it: a tap or a button within another one
/// would also take what is close above it. The row can move under the finger, so the quote is the one where the finger
/// came down.
private struct QuoteTaps<Content: View>: View, Unprinted {
    let id: String
    let go: (String) -> Void
    @ViewBuilder let content: Content

    @Environment(\.quotePlaces) private var outer
    @State private var own = QuotePlaces()
    @State private var place = QuotePlace()

    var body: some View {
        if let outer {
            quote
                .onGeometryChange(for: CGRect.self) {
                    $0.frame(in: .named(QuotePlaces.space))
                } action: {
                    place.frame = $0
                }
                .onChange(of: id, initial: true) {
                    place.id = id
                    outer.all.add(place)
                }
        } else {
            quote
                .environment(\.quotePlaces, own)
                .environment(\.triesPictures, false)
                .onFinger { own.pressed = $0.map { own.id(at: $0) ?? id } }
                .onTapGesture(coordinateSpace: .named(QuotePlaces.space)) { go(own.pressed ?? own.id(at: $0) ?? id) }
                .coordinateSpace(.named(QuotePlaces.space))
        }
    }

    private var quote: some View {
        VStack(alignment: .leading, spacing: 4) { content }
            .bars(1)
            .frame(minWidth: 44, minHeight: 44, alignment: .leading)
            .contentShape(.rect)
    }
}

/// A quote within another one, as long as its view lives: a row that leaves the screen and comes back tells nothing.
@MainActor
private final class QuotePlace: Unprinted {
    var id = ""
    var frame = CGRect.null
}

/// Where the quotes within a quote lie.
@MainActor
private final class QuotePlaces: Unprinted {
    nonisolated static let space = "quote"

    let all = NSHashTable<QuotePlace>.weakObjects()
    /// The one under the finger that is there, from its coming down until after its tap.
    var pressed: String?

    /// Of the innermost one there, which is the least high.
    func id(at point: CGPoint) -> String? {
        all.allObjects.filter { $0.frame.contains(point) }.min { $0.frame.height < $1.frame.height }?.id
    }
}

private struct QuotePlacesKey: EnvironmentKey {
    static var defaultValue: QuotePlaces? { nil }
}

extension EnvironmentValues {
    fileprivate var quotePlaces: QuotePlaces? {
        get { self[QuotePlacesKey.self] }
        set { self[QuotePlacesKey.self] = newValue }
    }
}

/// Of a picture, or another file: it cannot be opened yet, and nothing here looks as if it could.
struct FileLine: View, Unprinted {
    let file: FileLook

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: file.symbol.symbol)
                .foregroundStyle(Color(.secondaryText))
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    if file.lock != nil {
                        Image(systemName: "lock")
                            .imageScale(.small)
                            .foregroundStyle(Color(.secondaryText))
                            .comesAtOnce()
                    }
                    Text(verbatim: file.title.name()).fontWeight(.medium).whole()
                }
                if let details = file.details {
                    Text(verbatim: details)
                        .font(.footnote)
                        .foregroundStyle(Color(.secondaryText))
                        .comesAtOnce()
                }
            }
            .multilineTextAlignment(.leading)
            .whole()
        }
        .font(.subheadline)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Color(.secondarySystemBackground), in: .rect(cornerRadius: 10))
    }
}

extension CardLook {
    /// A link without an address below it has the address as its title: the Kit has cut that already, and left the
    /// place that it leads to whole.
    var shownTitle: String? { link != nil && address == nil ? title : title?.name(150) }
}

private struct CardLines<Children: View>: View, Unprinted {
    let card: CardLook
    @ViewBuilder let children: Children

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let title = card.shownTitle {
                Group {
                    if let link = card.link {
                        Text(RunDrawing.link(title, to: link))
                    } else {
                        Text(verbatim: title)
                    }
                }
                .font(.subheadline.bold())
                .comesAtOnce()
            }
            if let host = card.linkHost { QuietLines(text: host).comesAtOnce() }
            if let address = card.address { QuietLines(text: address).comesAtOnce() }
            if let source = card.source { QuietLines(text: source.name()).comesAtOnce() }
            if let site = card.site { QuietLines(text: site).comesAtOnce() }
            if !card.text.isEmpty { BlocksView(blocks: card.text).comesAtOnce() }
            children
        }
        .multilineTextAlignment(.leading)
    }
}

/// As many as the words need.
private struct QuietLines: View, Unprinted {
    let text: String

    var body: some View {
        Text(verbatim: text)
            .font(.footnote)
            .foregroundStyle(Color(.secondaryText))
            .multilineTextAlignment(.leading)
            .whole()
    }
}

extension FileSymbol {
    var symbol: String {
        switch self {
        case .picture: return "photo"
        case .audio: return "waveform"
        case .video: return "play.rectangle"
        case .other: return "doc"
        }
    }
}
