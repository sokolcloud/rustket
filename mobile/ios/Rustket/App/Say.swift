import RustketCore
import RustketKit
import SwiftUI

/// Everything the app tells VoiceOver by itself; no other file posts a notification. What is said
/// is not logged: it may name a server.
@MainActor
enum Say {
    #if DEBUG
        /// For a test: nobody else can hear a notification.
        static var heard: ((UIView) -> Void)?
        /// The sentences.
        static var said: ((LocalizedText) -> Void)?
        /// What was made of several texts.
        static var told: ((String) -> Void)?
    #endif

    /// Another screen has taken the place of the last one, without a navigation push that VoiceOver
    /// would notice: it goes to the first element, the screen's title.
    static func newScreen() {
        AccessibilityNotification.ScreenChanged().post()
    }

    /// What VoiceOver stands on has changed under its double tap, or the list has gone to it: VoiceOver stands there
    /// and reads it.
    static func changed(_ place: UIView) {
        #if DEBUG
            heard?(place)
        #endif
        AccessibilityNotification.LayoutChanged(place).post()
    }

    /// Announces a sentence once, with the voice of the language the app shows.
    static func sentence(_ text: LocalizedText, in texts: Texts) {
        guard let sentence = SpokenRules.said(texts.resolve(text)) else { return }
        #if DEBUG
            said?(text)
        #endif
        announce(sentence, in: texts)
    }

    /// The same for words that were made of several texts, as why a message did not go out.
    static func words(_ words: String, in texts: Texts) {
        guard let words = SpokenRules.said(words) else { return }
        #if DEBUG
            told?(words)
        #endif
        announce(words, in: texts)
    }

    private static func announce(_ sentence: String, in texts: Texts) {
        let spoken = NSAttributedString(
            string: sentence,
            attributes: [
                .accessibilitySpeechLanguage: SpokenRules.voice(texts.language),
                // Not lost behind the name of the button that was tapped.
                .accessibilitySpeechAnnouncementPriority: UIAccessibilityPriority.high.rawValue,
            ])
        AccessibilityNotification.Announcement(spoken).post()
    }
}
