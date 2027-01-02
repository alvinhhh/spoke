package org.spoke.mail

import java.nio.file.Files
import kotlinx.serialization.json.Json
import org.junit.Assert.*
import org.junit.Test

class AppUpdatesTest {
    @Test fun aClockChangeCannotPreventChecksIndefinitely() {
        val now = 50_000_000L
        assertTrue(checkDue(now, 0))
        assertFalse(checkDue(now, now))
        assertFalse(checkDue(now, now - 6 * 3600_000 + 1))
        assertTrue(checkDue(now, now - 6 * 3600_000))
        assertTrue(checkDue(now, now + 1))
    }

    @Test fun requireTheSameAppAndSignerAndAHigherVersionCode() {
        val id = "org.spoke.mail"
        val key = listOf(byteArrayOf(1, 2))
        fun matches(name: String = id, code: Long = 10003, version: String = "1.0.3",
                    before: List<ByteArray> = key, after: List<ByteArray> = key) =
            sameApp(id, name, 10002, code, version, "1.0.3", before, after)
        assertTrue(matches(after = listOf(key.single().copyOf())))
        assertFalse(matches(name = "org.spoke.mail.preview"))
        assertFalse(matches(code = 10002))
        assertFalse(matches(code = 9999))
        assertFalse(matches(version = "1.0.4"))
        assertFalse(matches(before = emptyList()))
        assertFalse(matches(after = emptyList()))
        assertFalse(matches(after = key + key))
        assertFalse(matches(after = listOf(byteArrayOf(1, 3))))
        assertFalse(matches(before = listOf(byteArrayOf()), after = listOf(byteArrayOf())))
    }

    @Test fun reuseOnlyRecheckedApksForTheCurrentOffer() {
        val root = Files.createTempDirectory("spoke-update-test").toFile()
        try {
            val folder = root.resolve("spoke-one").apply { mkdir() }
            val apk = Apk("Spoke-1.0.3-android-arm64.apk", 4, "a".repeat(64))
            val offer = UpdateReply("available", "1.0.3", apk = apk)
            root.resolve("other").apply { mkdir() }.resolve(apk.name).writeText("keep")
            folder.resolve("download.part").writeText("data")
            assertNull(cachedApk(root, offer) { true })
            val file = folder.resolve(apk.name).apply { writeText("data") }
            assertEquals(file, cachedApk(root, offer) { it.readText() == "data" })
            file.writeText("fake")
            assertNull(cachedApk(root, offer) { it.readText() == "data" })
            assertNull(cachedApk(root, offer.copy(version = "1.0.4")) { true })
            assertNull(cachedApk(root, offer.copy(status = "current")) { true })
            assertNull(cachedApk(root, offer.copy(apk = apk.copy(name = "../something.apk"))) { true })
            assertEquals("keep", root.resolve("other").resolve(apk.name).readText())
        } finally { root.deleteRecursively() }
    }

    @Test fun releaseHistoryAndTheInstallerAreSeparate() {
        val reply = Json.decodeFromString<UpdateReply>("""{"status":"history","releases":[
            {"version":"1.0.2","date":"2026-12-30","changes":["Read mail."]}]}""")
        assertEquals("1.0.2", reply.releases.single().version)
        assertNull(reply.apk)
        val offer = Json.decodeFromString<UpdateReply>("""{"status":"available","version":"1.0.3",
            "changes":["Update Spoke."],"package":{"name":"Spoke-1.0.3-android-arm64.apk","size":12,
            "sha256":"${"ab".repeat(32)}"}}""")
        assertEquals("Spoke-1.0.3-android-arm64.apk", offer.apk?.name)
        assertTrue(offer.releases.isEmpty())
        assertTrue(UpdateReply("error", error = "changed").message.contains("Check again"))
    }
}
