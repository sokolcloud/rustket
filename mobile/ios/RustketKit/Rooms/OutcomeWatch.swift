import RustketCore

/// What a search brought, to be said. The same words for another text are another outcome.
public struct SearchOutcome: Equatable, Sendable {
    public let id: Int
    public let text: LocalizedText
}

/// When the outcome of a search is said: once for each text the person typed, not for a later list of the
/// same text.
struct OutcomeWatch: Unprinted {
    private var text: String?
    private var isDue = false

    /// `text`: what is searched for, nil without a search; `known`: its list is there. Whether to say it.
    mutating func next(_ text: String?, known: Bool) -> Bool {
        if text != self.text {
            self.text = text
            isDue = text != nil
        }
        guard isDue, known else { return false }
        isDue = false
        return true
    }
}
