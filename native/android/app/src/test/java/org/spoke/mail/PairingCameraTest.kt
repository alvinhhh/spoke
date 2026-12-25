package org.spoke.mail

import androidx.compose.ui.unit.IntSize
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import java.nio.ByteBuffer
import kotlin.random.Random
import org.junit.Assert.*
import org.junit.Test

/** Codes drawn for these tests and handed over the way a camera does it. No camera is opened. */
class PairingCameraTest {
    private val reader = CodeReader()

    /** The brightness of each point. Rows begin [stride] bytes apart, and the last one ends with the picture. */
    private fun picture(size: IntSize, stride: Int, dark: (x: Int, y: Int) -> Boolean): ByteBuffer {
        val light = ByteBuffer.allocateDirect(stride * (size.height - 1) + size.width)
        for (at in 0 until light.capacity()) {
            val x = at % stride
            // The padding between two rows can hold anything.
            light.put(at, (if (x >= size.width) at else if (dark(x, at / stride)) 40 else 210).toByte())
        }
        return light
    }
    private fun code(text: String, size: IntSize) = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, size.width, size.height)

    @Test fun codeIsReadFromPaddedRows() {
        val size = IntSize(640, 480)
        val code = code(INVITATION, size)
        assertEquals(INVITATION, reader.read(picture(size, 704) { x, y -> code[x, y] }, 704, size.width, size.height))
    }

    @Test fun codeIsReadWhileThePhoneIsUpright() {
        // Most sensors lie on their side, so the code does, too.
        val size = IntSize(480, 480)
        val code = code(INVITATION, size)
        assertEquals(INVITATION, reader.read(picture(size, 480) { x, y -> code[y, size.width - 1 - x] }, 480, size.width, size.height))
    }

    @Test fun picturesWithoutACodeAreSkipped() {
        val size = IntSize(640, 480)
        val random = Random(7)
        assertNull(reader.read(picture(size, 640) { _, _ -> false }, 640, size.width, size.height))
        assertNull(reader.read(picture(size, 640) { _, _ -> random.nextBoolean() }, 640, size.width, size.height))
        // The next picture can have another size, and what was read before leaves no trace.
        val small = IntSize(320, 320)
        val code = code(INVITATION, small)
        assertEquals(INVITATION, reader.read(picture(small, 320) { x, y -> code[x, y] }, 320, small.width, small.height))
        reader.clear()
        assertNull(reader.read(picture(small, 320) { _, _ -> false }, 320, small.width, small.height))
    }

    @Test fun onlyPairingCodesGoAnyFurther() {
        assertTrue(isPairingCode(INVITATION))
        for (text in listOf("", "https://example.org/spoke-pair-1", "WIFI:S:Home;T:WPA;P:example;;", " $INVITATION", INVITATION.padEnd(257, '0')))
            assertFalse(text, isPairingCode(text))
    }

    @Test fun pictureIsAsLargeAsCanBeReadQuickly() {
        val large = IntSize(4000, 3000)
        val wide = IntSize(1920, 1080)
        assertEquals(IntSize(1280, 960), codeSize(listOf(large, wide, IntSize(1280, 720), IntSize(1280, 960), IntSize(640, 480))))
        assertEquals(wide, codeSize(listOf(large, wide)))
        assertNull(codeSize(emptyList()))
    }
}
