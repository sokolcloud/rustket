/// How a block of the third-party notices follows the one before it.
public enum NoticeJoint: Sendable {
    /// A new paragraph: a blank line. Runs of blank lines count as one.
    case paragraph
    /// The same paragraph, cut at a line end.
    case line
    /// The same line, cut because it alone is longer than the limit.
    case none
}

public struct NoticeBlock: Equatable, Sendable {
    public let text: String
    public let joint: NoticeJoint
    /// The words of a title, without the lines that the file draws around them.
    public let title: String?

    init(_ text: String, _ joint: NoticeJoint, title: String? = nil) {
        self.text = text
        self.joint = joint
        self.title = title
    }
}

/// The third-party notices, about half a megabyte, in blocks that a lazy list can show one by one: cut at blank lines,
/// a block over the limit at line ends, and a single longer line within the line. As on Android (`Notices.kt`).
enum NoticeBlocks {
    /// In UTF-16 units, as Android counts.
    static let most = 4_000

    /// No block is longer than `most` but one of a single character that is.
    static func split(_ text: String, most: Int = most) -> [NoticeBlock] {
        var blocks: [NoticeBlock] = []
        var (current, length) = ("", 0)
        var joint = NoticeJoint.paragraph
        var isAfterBlank = false

        func flush(_ next: NoticeJoint) {
            guard !current.isEmpty else { return }
            blocks.append(NoticeBlock(current, joint, title: title(current, joint, isFirst: blocks.isEmpty)))
            (current, length, joint) = ("", 0, next)
        }

        // Not `isNewline`: a form feed within a licence ends no line.
        for line in text.split(omittingEmptySubsequences: false, whereSeparator: { ["\n", "\r\n", "\r"].contains($0) })
        {
            if line.isEmpty {
                isAfterBlank = true
                continue
            }
            if isAfterBlank { flush(.paragraph) }
            isAfterBlank = false
            var (rest, left) = (line, line.utf16.count)
            if length + (current.isEmpty ? 0 : 1) + left > most { flush(.line) }
            while left > most, let (part, count) = beginning(of: rest, most: most) {
                current = String(part)
                flush(.none)
                rest = rest[part.endIndex...]
                left -= count
            }
            if !current.isEmpty {
                current += "\n"
                length += 1
            }
            current += rest
            length += left
        }
        flush(.paragraph)
        return blocks
    }

    /// As many whole characters as fit, at least one; nil: there is only one.
    private static func beginning(of line: Substring, most: Int) -> (part: Substring, count: Int)? {
        var (end, count) = (line.startIndex, 0)
        while end < line.endIndex {
            let next = line[end].utf16.count
            if count > 0, count + next > most { break }
            count += next
            end = line.index(after: end)
        }
        return end < line.endIndex ? (line[..<end], count) : nil
    }

    /// The forms that `packaging/notices.py` gives its titles, and no other: a paragraph between two equal lines of 78
    /// "-" or "=", and the file's own title at its start, underlined with as many "=".
    private static func title(_ text: String, _ joint: NoticeJoint, isFirst: Bool) -> String? {
        guard joint == .paragraph, let last = text.last, last == "=" || last == "-" else { return nil }
        let lines = text.split(separator: "\n")
        if lines.count > 2, lines[0] == lines[lines.count - 1], lines[0] == String(repeating: last, count: 78) {
            return lines[1..<(lines.count - 1)].joined(separator: "\n")
        }
        if isFirst, lines.count == 2, lines[1] == String(repeating: "=", count: lines[0].count) {
            return String(lines[0])
        }
        return nil
    }
}
