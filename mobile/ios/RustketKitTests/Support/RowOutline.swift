@testable import RustketKit

/// What a row is made of, in words of our own: nothing of the message is in it, so that a failure may show it.
extension RowFace {
    var outline: String {
        parts.map { part in
            switch part {
            case .text(let text): return "text(\(text.blocks.map(\.outline).joined(separator: " ")))"
            case .attachments(let nodes): return "attachments(\(nodes.outline))"
            default: return part.name
            }
        }.joined(separator: ", ")
    }
}

extension RichBlock {
    fileprivate var outline: String {
        let word: String
        switch kind {
        case .paragraph: word = "p"
        case .heading(let level): word = "h\(level)"
        case .code: word = "code"
        case .item(let marker, _): word = marker == RichRules.bullet ? "item" : "number"
        case .task(let done, _): word = done ? "done" : "open"
        case .bigEmoji: word = "emoji"
        case .rule: word = "rule"
        }
        return String(repeating: ">", count: quoteDepth) + word
    }
}

extension [AttachmentNode] {
    /// The same one several times over is "card*32".
    fileprivate var outline: String {
        let words = map(\.outline)
        guard let first = words.first, words.count > 1, Set(words).count == 1 else {
            return words.joined(separator: " ")
        }
        return "\(first)*\(words.count)"
    }
}

extension AttachmentNode {
    fileprivate var outline: String {
        let word: String
        switch look {
        case .file(let file)?: word = "\(file.symbol)"
        case .quote?: word = "quote"
        case .card?: word = "card"
        case .removed?: word = "removed"
        case nil: word = "nothing"
        }
        return children.isEmpty ? word : "\(word)[\(children.outline)]"
    }
}
