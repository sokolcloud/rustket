import Foundation

#if canImport(CoreGraphics)
    // As in `AnchorRules`.
    import CoreGraphics
#endif

/// How the field for a message grows, and what becomes of its text when the app writes into it.
public enum FieldRules {
    /// So many lines it shows at most.
    public static let mostLines = 5
    /// So much of what is left above the keyboard it takes at most.
    static let share: CGFloat = 0.4
    /// A text with more UTF-16 units than this is not measured: it has more lines than are shown.
    public static let measured = 4000

    /// `content`: the height of the whole text with its edges; nil: too long to be measured. `line`: of one line.
    /// `edges`: above and below the text. `room`: what is left between the upper bar and the keyboard. One whole
    /// line is always shown.
    public static func height(content: CGFloat?, line: CGFloat, edges: CGFloat, room: CGFloat) -> CGFloat {
        let most = min(line * CGFloat(mostLines) + edges, max(line + edges, room * share))
        return min(most, max(line + edges, content ?? most))
    }

    /// So many UTF-16 units a person can put into the field, all together. A text that the app writes may be longer. With
    /// 32,000, what the core keeps of a draft, a key in one long word took up to 80 ms, with 20,000 about 60.
    public static let most = 20_000

    /// What the field, `length` long, takes of `new` in place of `old` units of its text, in whole characters; nil: all.
    /// Something not longer than what it replaces always goes in.
    public static func cut(_ new: String, replacing old: Int = 0, in length: Int) -> String? {
        let room = max(old, most - (length - old))
        return new.utf16.count > room ? begin(of: new, room) : nil
    }

    /// The text of the field when what came into it could not be cut before, as a word that was composed. `old`: all that
    /// stood there before it came. `place`: what of that it stands in place of; nil: nobody knows. All in UTF-16 units.
    /// `end`: behind what went in. Nil: there is room for it.
    ///
    /// Only what replaces nothing is cut. All else goes in whole or not at all, and what stood there is there again.
    public static func cut(_ now: String, from old: String, at place: Range<Int>?) -> (text: String, end: Int?)? {
        let length = old.utf16.count
        guard now.utf16.count > max(most, length) else { return nil }
        guard let place, place.isEmpty, let came = String(now.utf16.dropLast(length - place.upperBound)),
            let rest = String(old.utf16.dropFirst(place.upperBound))
        else { return (old, place?.upperBound) }
        let left = begin(of: came, place.lowerBound + max(0, most - length))
        let end = left.utf16.count
        return end > place.lowerBound ? (left + rest, end) : (old, place.upperBound)
    }

    /// So many UTF-16 units of it at most, in whole characters.
    private static func begin(of text: String, _ count: Int) -> String {
        guard text.utf16.count > count else { return text }
        var end = text.utf16.index(text.startIndex, offsetBy: count)
        if String.Index(end, within: text.unicodeScalars) == nil { end = text.utf16.index(before: end) }
        // What Foundation takes for one character is less: it parts a Thai vowel from its letter.
        return String(String.Index(end, within: text) == nil ? text[..<end].dropLast() : text[..<end])
    }

    public static func isBlank(_ text: String) -> Bool { text.unicodeScalars.allSatisfy(blanks.contains) }

    /// Without the white space at its ends.
    static func trimmed(_ text: String) -> String {
        let all = text.unicodeScalars
        guard let first = all.firstIndex(where: { !$0.properties.isWhitespace }),
            let last = all.lastIndex(where: { !$0.properties.isWhitespace })
        else { return "" }
        return String(all[first...last])
    }

    private static let blanks = CharacterSet.whitespacesAndNewlines

    /// The text after a write that had to wait until a word was composed. `told`: what the app knew of the field when
    /// it wrote, without the word; `now`: what the field shows. What was written stands whole; behind it, or in its
    /// place in what the app knew, stands what came since.
    public static func merged(write: String, told: String, now: String) -> String {
        let (write, told) = (Array(write.unicodeScalars), Array(told.unicodeScalars))
        let new = Array(now.unicodeScalars)
        // Something was put in front of what was known: what was typed since is an edit of the rest.
        if write.count >= told.count, write.suffix(told.count).elementsEqual(told) {
            return string(write.dropLast(told.count)) + now
        }
        return string(write[...]) + string(inserted(told, new))
    }

    private static func string(_ scalars: ArraySlice<Unicode.Scalar>) -> String {
        var text = String.UnicodeScalarView()
        text.append(contentsOf: scalars)
        return String(text)
    }

    /// What of `new` was not there in `old`.
    private static func inserted(_ old: [Unicode.Scalar], _ new: [Unicode.Scalar]) -> ArraySlice<Unicode.Scalar> {
        let most = min(old.count, new.count)
        var front = 0
        while front < most, old[front] == new[front] { front += 1 }
        var back = 0
        while back < most - front, old[old.count - 1 - back] == new[new.count - 1 - back] { back += 1 }
        return new[front..<new.count - back]
    }

    /// The cursor, or what is selected, keeps its distance from the end. All in UTF-16 units.
    public static func selection(_ old: Range<Int>, length: Int, newLength: Int) -> Range<Int> {
        let upper = max(0, newLength - max(0, length - old.upperBound))
        return max(0, min(upper, newLength - (length - old.lowerBound)))..<upper
    }
}
