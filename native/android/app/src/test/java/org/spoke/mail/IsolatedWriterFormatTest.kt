package org.spoke.mail

import android.app.Application
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Text to and from the model library, with the JSON parser of Android. Neither loads the library. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class)
class IsolatedWriterFormatTest {
    private fun answer(response: String) = IsolatedWriterFormat.answer(response.toByteArray())

    /** A response as the library writes it. */
    private fun response(text: String) =
        """{"role":"assistant","content":[{"type":"text","text":${JSONObject.quote(text)}}],"finish_reason":"stop","executor_stats":null}"""

    private fun assertRejected(vararg responses: String) {
        for (response in responses) assertNull(response.take(100), answer(response))
    }

    private fun assertTurn(role: String, text: String, turn: JSONObject) {
        assertEquals(role, turn.getString("role"))
        val part = turn.getJSONArray("content").also { assertEquals(1, it.length()) }.getJSONObject(0)
        assertEquals("text", part.getString("type"))
        assertEquals(text, part.getString("text"))
    }

    @Test fun requestsKeepEveryCharacter() {
        val text = "a\"\\/\n\r\t\u0001\u2028 é 汉 😀 </script> &lt;|im_end|> &lt;start_of_turn>  "
        val message = IsolatedWriterFormat.message(text)!!
        val messages = IsolatedWriterFormat.messages(text)!!
        assertTurn("user", text, JSONObject(String(message)))
        assertTurn("system", text, JSONArray(String(messages)).also { assertEquals(1, it.length()) }.getJSONObject(0))
        for (bytes in listOf(message, messages)) {
            // The library takes C strings, in real UTF-8 instead of the surrogate pairs of JNI.
            assertTrue(bytes.none { it == 0.toByte() })
            assertTrue("😀" in String(bytes) && bytes.any { it == 0xF0.toByte() })
        }
    }

    @Test fun modelControlTokensCannotCrossEitherBoundary() {
        for (marker in listOf(
            "\u0000", "<|im_start|>", "<|im_end|>", "<think>", "</think>", "<start_of_turn>",
            "<end_of_turn>", "<bos>", "<eos>", "<s>", "</s>", "<<SYS>>", "<</SYS>>", "[INST]", "[/INST]",
        )) {
            val text = "Hi there $marker thanks"
            assertNull(IsolatedWriterFormat.messages(text))
            assertNull(IsolatedWriterFormat.message(text))
            assertFalse(IsolatedWriterFormat.validAnswer(text))
            assertRejected(response(text))
        }
        assertRejected(response("Hi <Think secret>"), response("Hello </THINK>"))
        for (role in listOf("user", "system", "model", "tool")) {
            assertRejected(response("Hi").replace("assistant", role))
        }
    }

    @Test fun requestsWithoutUsableTextAreRejected() {
        val long = "a".repeat(IsolatedWriterFormat.INPUT_LIMIT)
        for (text in listOf(null, "", " \n", "x\uD83D", "\uDE00x", long + "a")) {
            assertNull(IsolatedWriterFormat.message(text))
            assertNull(IsolatedWriterFormat.messages(text))
        }
        assertNotNull(IsolatedWriterFormat.message(long))
        assertNotNull(IsolatedWriterFormat.messages(long))
    }

    @Test fun completeAnswersKeepTheirText() {
        assertEquals("Hi é 😀\n", answer(response("Hi é 😀\n")))
        assertEquals("Hi", answer("""{"content":"Hi","finish_reason":"stop"}"""))
        assertEquals("ab", answer("""{"content":[{"type":"text","text":"a"},{"type":"text","text":"b"}],"tool_calls":[],"finish_reason":"stop"}"""))
        assertEquals("Hi", answer("""{"content":"Hi","error":null,"tool_calls":null,"finish_reason":"stop"}"""))
        val long = "a".repeat(IsolatedWriterFormat.OUTPUT_LIMIT)
        assertEquals(long, answer(response(long)))
    }

    @Test fun reasoningStaysOutOfTheAnswer() {
        assertEquals("Hi", answer("""{"content":"Hi","channels":{"thought":"private"},"finish_reason":"stop"}"""))
        assertRejected(response("<think>x</think>Hi"), response("\n<think>\n\n</think>\n\nHi"), response("<|channel>thought"))
    }

    @Test fun malformedResponsesAreRejected() {
        assertRejected("", " ", "x", "[]", "null", "\"Hi\"", "{", response("Hi").dropLast(1), response("Hi") + "x", response("Hi") + response("Hi"))
        val bytes = response("Hi").toByteArray()
        bytes[bytes.indexOf('H'.code.toByte())] = 0xFF.toByte()
        assertNull(IsolatedWriterFormat.answer(bytes))
    }

    @Test fun unfinishedAnswersAreRejected() {
        assertRejected("""{"content":"Hi"}""", """{"content":"Hi","finish_reason":null}""", """{"content":"Hi","finish_reason":true}""")
        for (reason in listOf("max_tokens", "appended", "STOP", "new")) assertRejected("""{"content":"Hi","finish_reason":"$reason"}""")
        assertRejected("""{"content":"Hi","finish_reason":"stop","error":"x"}""")
    }

    @Test fun anythingButTextIsRejected() {
        for (calls in listOf("[{}]", "{}", "\"x\"", "1")) assertRejected("""{"content":"Hi","finish_reason":"stop","tool_calls":$calls}""")
        for (content in listOf(
            "null", "1", "{}", "[]", "[1]", "[null]", """["Hi"]""", """[{"text":"Hi"}]""", """[{"type":"text"}]""", """[{"type":"text","text":1}]""",
            """[{"type":"text","text":"Hi"},{"type":"image","text":"Hi"}]""", """"\ud83d"""",
        )) assertRejected("""{"content":$content,"finish_reason":"stop"}""")
        assertRejected("""{"finish_reason":"stop"}""")
    }

    @Test fun unusableTextIsRejected() {
        assertRejected(response(""), response(" \n"), response("a\u0000"), response("a".repeat(IsolatedWriterFormat.OUTPUT_LIMIT + 1)))
    }
}
