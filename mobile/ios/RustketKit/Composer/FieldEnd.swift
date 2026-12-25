import RustketCore

/// When somebody who may be writing is told that the field has gone, and why: once each time.
public struct FieldEnd: Unprinted {
    private var hadField = false

    public init() {}

    /// To be told of each line that stands at the room's end. `isSeen`: the page is before the person's eyes. Nil: there
    /// is nothing to say. A question says its own words, and what comes after it without a field is the end.
    public mutating func next(_ line: ComposerLine, isSeen: Bool) -> LocalizedText? {
        switch line {
        case .field:
            hadField = true
        case .question, .unknown:
            break
        case .closed(let reason):
            defer { hadField = false }
            if hadField, isSeen { return reason }
        }
        return nil
    }
}
