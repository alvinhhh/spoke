package org.spoke.mail

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextDecoration
import org.junit.Assert.*
import org.junit.Test

class ComposerBodyTest {
    @Test fun an_action_uses_only_the_settled_word_on_the_screen() {
        val draft = Draft("reply", "work", body = "金曜日", revision = 7)
        val input = TextFieldValue(draft.body, TextRange(3), TextRange(0, 3))
        assertFalse(input.matchesDraft(draft, draft))
        val committed = input.copy(composition = null)
        assertTrue(committed.matchesDraft(draft, draft))
        assertEquals(input.selection, committed.selection)
        assertFalse(committed.copy(text = "金曜日に").matchesDraft(draft, draft))
        assertFalse(committed.matchesDraft(draft, draft.copy(revision = 8)))
        assertFalse(committed.matchesDraft(draft, draft.copy(accountId = "personal")))
        assertFalse(committed.matchesDraft(draft, draft.copy(to = "other@example.test")))
    }

    private val quiet = Color.Gray
    private val style = bodyStyle(quiet)

    private fun checkBody(message: String, suffix: String = "") {
        val input = AnnotatedString(message + suffix)
        val result = style.filter(input)
        assertEquals(input.text, result.text.text)
        for (offset in 0..input.length) {
            assertEquals(offset, result.offsetMapping.originalToTransformed(offset))
            assertEquals(offset, result.offsetMapping.transformedToOriginal(offset))
        }
        if (suffix.isEmpty()) assertSame(input, result.text)
        else {
            val range = result.text.spanStyles.single()
            assertEquals(message.length, range.start)
            assertEquals(input.length, range.end)
            assertEquals(SpanStyle(color = quiet), range.item)
        }
    }

    @Test fun comparisonKeepsBothEditableValuesAndNeverMarksASignatureOrAStaleEdit() {
        val original = "You quoted USD 800."
        val suggestion = "You quoted USD 650."
        val suffix = "\n\n-- \nAlex\n-----Original Message-----\nUSD 800."
        val change = changes(original, suggestion)
        val mark = SpanStyle(background = Color.Yellow)
        for ((value, style) in listOf(
            original + suffix to bodyStyle(quiet, change.draft, mark),
            suggestion to bodyStyle(null, change.suggestion, mark)
        )) {
            val output = style.filter(AnnotatedString(value))
            assertEquals(value, output.text.text)
            for (index in 0..value.length) {
                assertEquals(index, output.offsetMapping.originalToTransformed(index))
                assertEquals(index, output.offsetMapping.transformedToOriginal(index))
            }
            val span = output.text.spanStyles.single { it.item == mark }
            assertEquals("You quoted USD ".length, span.start)
            assertEquals(original.length, span.end)
            if (value.endsWith(suffix)) assertEquals(original.length, output.text.spanStyles.single { it.item.color == quiet }.start)
            assertTrue(style.filter(AnnotatedString("You quoted USD 900.")).text.spanStyles.isEmpty())
            assertTrue(style.filter(AnnotatedString("")).text.spanStyles.isEmpty())
        }
    }

    @Test fun plainAndEmptyBodiesKeepTheirOriginalStyle() {
        checkBody("")
        checkBody("Hi Alex,\n\nPlease go ahead -- thanks.\n")
        checkBody("Cafe\u0301 ☕ 🌱")
    }

    @Test fun longWhitespaceInAPasteDoesNotTurnPlainTextIntoASignature() {
        val gap = " ".repeat(32_768)
        val body = "Hi$gap\nMaya"
        assertEquals(body.length, BodyParts.messageEnd(body))
        assertEquals(body.length, BodyParts.messageEnd(body + gap + "\n\n-- \nAlex"))
        assertEquals("Hi", BodyParts("Hi\n\n-- \nAlex").message)
    }

    @Test fun signatureColorBeginsAtTheEditableBoundary() {
        checkBody("", "\n\n-- \nAlex")
        checkBody("", "--\nAlex")
        checkBody("Cafe\u0301 🌱", "\r\n\r\n-- \r\nAndre\u0301")
        checkBody("Go ahead.", "\n\n—\nAlex")
    }

    @Test fun forwardedTextAndAnyPrecedingSignatureShareOneRange() {
        val forward = "\n\n---------- Forwarded message ----------\nFrom: Maya\n\nQuote 🌻"
        checkBody("See below.", forward)
        checkBody("See below.", "\n\n-- \nAlex$forward")
        checkBody("", "-----Original Message-----\nFrom: Maya")
    }

    @Test fun existingSpansSurviveAcrossTheBoundary() {
        val input = buildAnnotatedString {
            append("Hi\n\n-- \nAlex")
            addStyle(SpanStyle(textDecoration = TextDecoration.Underline), 1, length)
        }
        val display = style.filter(input).text
        assertEquals(input.text, display.text)
        assertEquals(input.spanStyles.single(), display.spanStyles.first())
        assertEquals(2, display.spanStyles.last().start)
        assertEquals(quiet, display.spanStyles.last().item.color)
    }
}
