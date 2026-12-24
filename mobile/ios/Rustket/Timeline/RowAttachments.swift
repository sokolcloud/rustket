import RustketKit
import SwiftUI

/// The attachments of a message below each other, those of a quote or card inside it.
struct AttachmentsView: View, Unprinted {
    let nodes: [AttachmentNode]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(nodes.indices, id: \.self) { AttachmentView(node: nodes[$0]) }
        }
    }
}

private struct AttachmentView: View, Unprinted {
    let node: AttachmentNode

    var body: some View {
        switch node.look {
        case .file(let file)?:
            VStack(alignment: .leading, spacing: 4) {
                FileLine(file: file)
                if !file.caption.isEmpty { BlocksView(blocks: file.caption) }
                children
            }
        case .quote(let quote)?:
            VStack(alignment: .leading, spacing: 4) {
                if quote.author != nil || quote.time != nil {
                    FlowLayout(rowSpacing: 0) {
                        if let author = quote.author {
                            Text(verbatim: author.name()).font(.subheadline.bold())
                        }
                        if let time = quote.time {
                            Text(verbatim: time).font(.footnote).foregroundStyle(Color(.secondaryText))
                        }
                    }
                }
                if !quote.text.isEmpty { BlocksView(blocks: quote.text) }
                children
            }
            .bars(1)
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

    @ViewBuilder private var children: some View {
        if !node.children.isEmpty { AttachmentsView(nodes: node.children) }
    }
}

/// A picture or another file: it cannot be opened yet, and nothing here looks as if it could.
private struct FileLine: View, Unprinted {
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
                    }
                    Text(verbatim: file.title.name()).fontWeight(.medium).whole()
                }
                if let details = file.details {
                    Text(verbatim: details)
                        .font(.footnote)
                        .foregroundStyle(Color(.secondaryText))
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
            }
            if let address = card.address { quiet(address) }
            if let source = card.source { quiet(source.name()) }
            if !card.text.isEmpty { BlocksView(blocks: card.text) }
            children
        }
        .multilineTextAlignment(.leading)
    }

    private func quiet(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.footnote)
            .foregroundStyle(Color(.secondaryText))
    }
}

extension FileSymbol {
    fileprivate var symbol: String {
        switch self {
        case .picture: return "photo"
        case .audio: return "waveform"
        case .video: return "play.rectangle"
        case .other: return "doc"
        }
    }
}
