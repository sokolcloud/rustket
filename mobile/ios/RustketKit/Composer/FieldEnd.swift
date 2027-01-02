import RustketCore

/// When somebody who may be writing is told that the field has gone, and why: once each time, also when a message comes
/// back for the same reason.
public struct FieldEnd: Unprinted {
    private var hadField = false
    private var isClosed = false
    /// Why the field has gone, or a message has come back: told last.
    private var told: LocalizedText?

    public init() {}

    /// To be told of each line that stands at the room's end. `isSeen`: the page is before the person's eyes. Nil: there
    /// is nothing to say. A question says its own words, and what comes after it without a field is the end.
    public mutating func next(_ line: ComposerLine, isSeen: Bool) -> LocalizedText? {
        switch line {
        case .field:
            if isClosed { told = nil }
            (hadField, isClosed) = (true, false)
        case .question, .unknown, .held:
            break
        case .closed(let reason):
            defer { (hadField, isClosed) = (false, true) }
            guard hadField, isSeen, reason != told else { return nil }
            told = reason
            return reason
        }
        return nil
    }

    /// A message has come back with `error` before the person's eyes. False: that was just told.
    public mutating func tells(_ error: LocalizedText) -> Bool {
        defer { told = error }
        return !isClosed || error != told
    }
}
