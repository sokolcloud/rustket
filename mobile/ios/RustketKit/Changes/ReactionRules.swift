import RustketCore

/// An emoji of the quick row or the picker.
public struct QuickReaction: Equatable, Sendable, Unprinted {
    public let emoji: String
    /// Nil: the person has not reacted with it. Else the key by which that is taken back.
    let givenKey: String?

    public var isGiven: Bool { givenKey != nil }

    /// What a tap asks.
    var change: MessageChange { .react(key: givenKey ?? emoji, emoji: emoji, on: givenKey == nil) }
}

/// The reactions that a message's menu begins with, as Android has them.
public enum QuickRules {
    static let emoji = ["👏", "👍", "😍", "😀", "🤔", "😃"]

    /// Without the variation selectors: "👍\u{FE0F}" and "👍" are one.
    static func bare(_ emoji: String) -> String {
        String(String.UnicodeScalarView(emoji.unicodeScalars.filter { $0 != "\u{FE0F}" }))
    }

    /// `reactions`: what the message has.
    static func row(_ reactions: [ReactionStub], of emoji: [String] = emoji) -> [QuickReaction] {
        emoji.map { one in
            let given = reactions.first { $0.mine && $0.imageUrl == nil && bare($0.emoji) == bare(one) }
            return QuickReaction(emoji: one, givenKey: given?.key)
        }
    }
}

public struct PickerGroup: Equatable, Sendable {
    public let title: LocalizedText
    public let emoji: [String]
}

/// The small picker, as Android has it: the server knows each of these.
public enum PickerRules {
    public static let groups: [PickerGroup] = [
        group(
            L10n.room_composer_emoji_people,
            """
            😀 😃 😄 😁 😆 😅 😂 🤣 😊 😇 🙂 😉 😍 🥰 😘 😋 😎 🤩 🤔 🤨 😐 😑 😶 🙄 😏 😬 😌 😔 😴 😷 🤯 😕 \
            😟 😮 😲 😳 🥺 😢 😭 😱 😤 😡 👍 👎 👌 ✌️ 🤞 👏 🙌 🙏 💪 👋 🤝 👀
            """),
        group(L10n.room_composer_emoji_nature, "🐶 🐱 🦊 🐻 🐼 🐵 🐧 🦄 🐝 🌸 🌹 🌻 🍀 🔥 ⭐ 🌈 ☀️ ❄️"),
        group(L10n.room_composer_emoji_food, "🍎 🍕 🍔 🍟 🍰 🎂 🍫 🍿 ☕ 🍺 🍷 🥂"),
        group(L10n.room_composer_emoji_activities, "🎉 🎊 🎁 🏆 ⚽ 🎮 🎵 🎯"),
        group(L10n.room_composer_emoji_travel, "🚀 ✈️ 🚗 🏠"),
        group(L10n.room_composer_emoji_objects, "💡 📌 📎 💻 📱 ⏰ 🔔 🔒"),
        group(L10n.room_composer_emoji_symbols, "❤️ 💔 💯 ✅ ❌ ❓ ❗ ⚠️ ✨ 💤"),
    ]

    private static func group(_ title: LocalizedText, _ emoji: String) -> PickerGroup {
        PickerGroup(title: title, emoji: emoji.split(separator: " ").map(String.init))
    }
}
