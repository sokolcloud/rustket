package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Rocket.Chat's letter avatars (SVG) read for their colours and letter; anything else is not one. */
class LetterAvatarTest {
    // What the dev server (Rocket.Chat 8.9.1) returns for /avatar/alice.
    private val alice = """
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200">
        <rect width="100%" height="100%" fill="#6C727A"/>
        <text x="50%" y="50%" dy="0.36em" text-anchor="middle" pointer-events="none" fill="#ffffff" font-family="'Helvetica', 'Arial', 'Lucida Grande', 'sans-serif'" font-size="125">
        A
        </text>
        </svg>
    """.trimIndent()

    private fun parse(s: String) = LetterAvatars.parse(s.toByteArray())

    @Test
    fun theServersLetterAvatarGivesItsColoursAndLetter() {
        assertEquals(LetterAvatar(0xFF6C727AL, 0xFFFFFFFFL, "A"), parse(alice))
        assertEquals(LetterAvatar(0xFF7F1B9FL, 0xFFFFFFFFL, "G"), parse(alice.replace("#6C727A", "#7F1B9F").replace(">\nA\n<", ">\nG\n<")))
        assertEquals("Ж", parse(alice.replace(">\nA\n<", ">Ж<"))?.text)
        assertEquals("AB", parse(alice.replace(">\nA\n<", ">AB<"))?.text)
        // Without a text colour the letter is white.
        assertEquals(0xFFFFFFFFL, parse(alice.replace("fill=\"#ffffff\" ", ""))?.foreground)
    }

    @Test
    fun anythingElseIsNoLetterAvatar() {
        assertNull(LetterAvatars.parse(ByteArray(0)))
        assertNull(LetterAvatars.parse(byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte())))
        // Another element, a script, an image, a second text, a picture's size.
        assertNull(parse(alice.replace("</svg>", "<circle r=\"5\"/></svg>")))
        assertNull(parse(alice.replace("</svg>", "<script>x</script></svg>")))
        assertNull(parse(alice.replace("</svg>", "<image href=\"x\"/></svg>")))
        assertNull(parse(alice.replace("</svg>", "<text>B</text></svg>")))
        assertNull(LetterAvatars.parse((alice + " ".repeat(4096)).toByteArray()))
        // Only #rrggbb colours and up to three letters or digits.
        assertNull(parse(alice.replace("#6C727A", "url(#g)")))
        assertNull(parse(alice.replace(">\nA\n<", ">ABCD<")))
        assertNull(parse(alice.replace(">\nA\n<", "><")))
        assertNull(parse(alice.replace(">\nA\n<", ">&amp;<")))
        assertNull(parse(alice.replace(">\nA\n<", ">‮A<")))
    }
}
