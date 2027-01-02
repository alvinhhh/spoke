package org.spoke.mail

import android.app.Application
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import androidx.compose.runtime.*
import androidx.core.content.FileProvider
import androidx.core.content.edit
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.File
import java.nio.file.Files
import java.security.MessageDigest
import kotlinx.coroutines.*
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

class UpdateProvider : FileProvider()

internal val LocalUpdates = staticCompositionLocalOf<AppUpdates?> { null }
private const val Interval = 6 * 60 * 60 * 1000L

@Serializable internal data class ReleaseNote(val version: String, val date: String, val changes: List<String>)
@Serializable internal data class Apk(val name: String, val size: Long, val sha256: String)
@Serializable internal data class UpdateReply(
    val status: String, val version: String = "", val changes: List<String> = emptyList(),
    val releases: List<ReleaseNote> = emptyList(), @SerialName("package") val apk: Apk? = null,
    val name: String? = null, val error: String? = null,
) {
    val message: String get() = when (error) {
        "verification" -> "Spoke couldn’t verify this update. Nothing was installed."
        "storage" -> "Check free space and try again."
        "changed" -> "The available version changed. Check again."
        else -> "Couldn’t reach GitHub. Check your connection and try again."
    }
}

internal fun checkDue(now: Long, checked: Long) = checked <= 0 || checked > now || now - checked >= Interval

internal fun sameApp(
    expected: String, id: String, installed: Long, candidate: Long,
    version: String, offered: String, before: List<ByteArray>, after: List<ByteArray>,
): Boolean = expected == id && installed < candidate && version == offered &&
    before.size == 1 && after.size == 1 && before.single().isNotEmpty() &&
    MessageDigest.isEqual(before.single(), after.single())

// Reuse a download only after a new signed offer and a fresh package check.
internal fun cachedApk(cache: File, offer: UpdateReply, verify: (File) -> Boolean): File? {
    val name = offer.apk?.name ?: return null
    if (offer.status != "available" || name != "Spoke-${offer.version}-android-arm64.apk" ||
        '/' in name || '\\' in name || Files.isSymbolicLink(cache.toPath())) return null
    return cache.listFiles()?.asSequence()?.filter {
        it.name.startsWith("spoke-") && it.isDirectory && !Files.isSymbolicLink(it.toPath())
    }?.map { File(it, name) }?.firstOrNull {
        it.isFile && !Files.isSymbolicLink(it.toPath()) && verify(it)
    }
}

/** The updater has its own cache and preferences. It never opens a mail store. */
internal class AppUpdates(
    private val app: Application,
    val supported: Boolean,
    private val exchange: (String) -> String?,
) : AndroidViewModel(app) {
    constructor(app: Application) : this(
        app, BuildConfig.DIRECT_UPDATES && BuildConfig.BUILD_TYPE == "release" && app.packageName == "org.spoke.mail",
        { Native.updates(it) },
    )

    private val prefs = app.getSharedPreferences("app-updates", Context.MODE_PRIVATE)
    private val cache = File(app.cacheDir, "updates")
    private var later by mutableStateOf<String?>(null)
    private var downloaded: File? = null
    var automatic by mutableStateOf(prefs.getBoolean("automatic", true))
        private set
    var prepare by mutableStateOf(prefs.getBoolean("download", true))
        private set
    var showing by mutableStateOf(false)
        private set
    var busy by mutableStateOf(false)
        private set
    var progress by mutableStateOf<Float?>(null)
        private set
    var issue by mutableStateOf<String?>(null)
        private set
    var checked by mutableLongStateOf(prefs.getLong("checked", 0))
        private set
    var release by mutableStateOf<UpdateReply?>(null)
        private set
    var ready by mutableStateOf(false)
        private set
    var history by mutableStateOf<List<ReleaseNote>>(emptyList())
        private set
    var historyUnavailable by mutableStateOf(false)
        private set
    var newNotes by mutableStateOf(supported && prefs.getString("seen", null) != BuildConfig.VERSION_NAME)
        private set
    val badge: Boolean get() = release != null && release?.version != later
    val label: String get() = when {
        ready -> "Install Spoke ${release?.version}"
        release != null -> "Update to ${release?.version}"
        supported -> "Updates and what’s new"
        else -> "What’s new"
    }

    fun show() {
        showing = true
        viewModelScope.launch {
            if (history.isEmpty()) {
                history = call(buildJsonObject { put("action", "history") }).releases
                historyUnavailable = history.isEmpty()
            }
            if (showing && newNotes && history.any { it.version == BuildConfig.VERSION_NAME }) {
                prefs.edit { putString("seen", BuildConfig.VERSION_NAME) }
                newNotes = false
            }
        }
    }

    fun dismiss() { showing = false }
    fun postpone() { later = release?.version; showing = false }

    fun changeChecks(on: Boolean) {
        automatic = on
        prefs.edit { putBoolean("automatic", on) }
        if (on) check()
    }

    fun changeDownloads(on: Boolean) {
        prepare = on
        prefs.edit { putBoolean("download", on) }
        if (on) prepareIfUnmetered()
    }

    suspend fun foreground() {
        if (!supported) return
        withContext(Dispatchers.IO) {
            val lastDay = System.currentTimeMillis() - 24 * 60 * 60 * 1000L
            cache.listFiles()?.filter { it != downloaded?.parentFile && it.name.startsWith("spoke-") && it.lastModified() < lastDay &&
                !Files.isSymbolicLink(it.toPath()) }?.forEach { it.deleteRecursively() }
        }
        while (currentCoroutineContext().isActive) {
            if (automatic) {
                if (checkDue(System.currentTimeMillis(), checked)) check() else if (issue == null) prepareIfUnmetered()
            }
            delay(15 * 60 * 1000L)
        }
    }

    private suspend fun call(request: JsonObject): UpdateReply = withContext(Dispatchers.IO) {
        try {
            Json.decodeFromString<UpdateReply>(exchange(request.toString()).orEmpty())
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            UpdateReply("error", error = "verification")
        } catch (_: LinkageError) {
            UpdateReply("error", error = "verification")
        }
    }

    private fun request(offer: UpdateReply? = null, folder: File? = null) = buildJsonObject {
        put("platform", "android")
        put("installed", BuildConfig.VERSION_NAME)
        if (offer == null) put("action", "check")
        else {
            put("action", "download")
            put("version", offer.version)
            put("sha256", requireNotNull(offer.apk).sha256)
            put("directory", requireNotNull(folder).absolutePath)
        }
    }

    fun check() {
        if (!supported || busy) return
        busy = true
        issue = null
        viewModelScope.launch {
            val reply = call(request())
            if (reply.status == "current" || reply.status == "available" && reply.apk != null) {
                val current = reply.status == "current"
                downloaded = if (current) null else withContext(Dispatchers.IO) {
                    try {
                        cachedApk(cache, reply) { validPackage(it, reply) }
                    } catch (_: Exception) {
                        null // The cache may be reclaimed. A new download is still possible.
                    }
                }
                ready = downloaded != null
                release = reply.takeUnless { current }
                checked = System.currentTimeMillis()
                // Recheck an outstanding offer after process death instead of trusting data on disk.
                prefs.edit { putLong("checked", if (current) checked else 0L) }
            } else {
                issue = reply.message
            }
            busy = false
            if (issue == null) prepareIfUnmetered()
        }
    }

    private fun prepareIfUnmetered() {
        if (automatic && prepare && badge && !ready && !busy &&
            app.getSystemService(ConnectivityManager::class.java)?.isActiveNetworkMetered == false) download(automaticDownload = true)
    }

    fun download(automaticDownload: Boolean = false) {
        val offer = release ?: return
        val apk = offer.apk ?: return
        if (!supported || busy || ready) return
        busy = true
        issue = null
        progress = 0f
        viewModelScope.launch {
            var folder: File? = null
            try {
                val destination = withContext(Dispatchers.IO) {
                    cache.mkdirs()
                    Files.createTempDirectory(cache.toPath(), "spoke-").toFile()
                }
                folder = destination
                val partial = File(destination, "download.part")
                val watch = launch {
                    while (isActive) {
                        progress = (withContext(Dispatchers.IO) { partial.length() } / apk.size.toFloat()).coerceIn(0f, 1f)
                        delay(350)
                    }
                }
                val reply = try { call(request(offer, destination)) } finally { watch.cancelAndJoin() }
                if (reply.status != "ready" || reply.name != apk.name || apk.name != "Spoke-${offer.version}-android-arm64.apk") {
                    issue = reply.message
                    if (reply.error == "changed") release = null
                    return@launch
                }
                val file = File(destination, apk.name)
                if (!withContext(Dispatchers.IO) { validPackage(file, offer) }) {
                    issue = "The APK does not match this app. Keep using the installed version."
                    return@launch
                }
                if (automaticDownload && !(automatic && prepare)) return@launch
                downloaded = file
                ready = true
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                issue = "Couldn’t save the update. Check free space and try again."
            } finally {
                progress = null
                busy = false
                if (!ready) withContext(NonCancellable + Dispatchers.IO) { folder?.deleteRecursively() }
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun validPackage(file: File, offer: UpdateReply): Boolean {
        val apk = offer.apk ?: return false
        if (!file.isFile || file.length() != apk.size || Files.isSymbolicLink(file.toPath())) return false
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().buffered().use { input ->
            val block = ByteArray(65536)
            while (true) {
                val n = input.read(block)
                if (n < 0) break
                digest.update(block, 0, n)
            }
        }
        if (digest.digest().joinToString("") { "%02x".format(it) } != apk.sha256) return false
        val flags = PackageManager.GET_SIGNING_CERTIFICATES
        val installed = app.packageManager.getPackageInfo(app.packageName, flags)
        val candidate = app.packageManager.getPackageArchiveInfo(file.path, flags) ?: return false
        return sameApp(app.packageName, candidate.packageName, installed.longVersionCode, candidate.longVersionCode,
            candidate.versionName.orEmpty(), offer.version,
            installed.signingInfo?.apkContentsSigners?.map { it.toByteArray() }.orEmpty(),
            candidate.signingInfo?.apkContentsSigners?.map { it.toByteArray() }.orEmpty())
    }

    fun install(context: Context) {
        val file = downloaded ?: return
        val offer = release ?: return
        if (!supported || busy || !ready) return
        issue = null
        busy = true
        viewModelScope.launch {
            try {
                if (!withContext(Dispatchers.IO) { validPackage(file, offer) }) {
                    ready = false
                    downloaded = null
                    issue = "Download the update again. The saved APK is missing or changed."
                    return@launch
                }
                if (!showing) return@launch
                val uri = FileProvider.getUriForFile(app, "${app.packageName}.updates", file)
                context.startActivity(Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
            } catch (_: Exception) {
                issue = "Couldn’t open the installer. Check that Spoke can install apps."
            } finally { busy = false }
        }
    }
}
