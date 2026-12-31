import RustketCore

@testable import RustketKit

// For the tests of texts that quote nothing.

extension Written {
    init(_ text: String) { self.init(text: text, quotes: []) }
}

extension KeptTexts.Draft {
    init(text: String, at: Int64) { self.init(text: text, quotes: [], at: at) }
}

extension KeptTexts.Message {
    init(number: Int = 0, chat: Chat, id: String? = nil, text: String, at: Int64) {
        self.init(number: number, chat: chat, id: id, text: text, quotes: [], at: at)
    }
}

extension TextStore {
    func typed(_ chat: Chat, _ text: String) { typed(chat, Written(text)) }
    func took(_ chat: Chat, _ text: String, rest: String) -> Int? { took(chat, Written(text), rest: Written(rest)) }
    func returned(_ number: Int, _ chat: Chat, _ text: String) { returned(number, chat, Written(text)) }
}

extension ComposerModel {
    /// With the bars of all quotes on the page.
    func send(_ text: String, base: UInt64) { send(text, base: base, seen: quotes.map(\.id)) }
    func returns(_ text: String, isCertain: Bool) { returns(Written(text), isCertain: isCertain) }
    func restore(_ text: String) { restore(Written(text)) }
}

extension FieldLink {
    convenience init(_ model: any FieldOwner, write: @escaping RoomField.Write) {
        self.init(model, replace: write, write: write)
    }

    func sent(_ text: String, base: UInt64) { sent(text, base: base, seen: []) }
}

extension SendCall {
    static func send(_ text: String, on room: any RoomCalls) async throws -> (id: String, after: TimelineSnapshot) {
        try await send(Written(text), as: nil, on: room)
    }
}

extension RowSpoken {
    /// What the row itself offers, without what every message does.
    var ways: [RowAction] {
        actions.filter { action in
            switch action.kind {
            case .author, .shareFile: false
            default: ![.quote, .copy, .selectText, .more].contains(action.kind)
            }
        }
    }
}
