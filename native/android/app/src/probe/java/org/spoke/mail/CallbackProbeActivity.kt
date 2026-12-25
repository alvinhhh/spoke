package org.spoke.mail

import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import java.net.URI
import java.net.URLDecoder
import java.nio.file.Files
import java.security.SecureRandom
import java.util.Base64
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

class CallbackProbeActivity : ComponentActivity() {
    private var test by mutableStateOf<Job?>(null)
    private var message by mutableStateOf("Return here after the browser opens the local test page.")

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme {
                Column(
                    Modifier.fillMaxSize().safeDrawingPadding().padding(24.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp)
                ) {
                    Text("Spoke Callback", style = MaterialTheme.typography.headlineMedium)
                    Text(message)
                    val running = test
                    if (running == null) {
                        Button(onClick = ::startTest) { Text("Test browser return") }
                    } else {
                        Button(onClick = { running.cancel() }) { Text("Cancel") }
                    }
                }
            }
        }
    }

    private fun startTest() {
        if (test != null) return
        message = "Starting local listener…"
        test = lifecycleScope.launch {
            try {
                message = withContext(Dispatchers.IO) { runTest() }
            } catch (e: CancellationException) {
                message = "Test canceled."
                throw e
            } catch (_: ActivityNotFoundException) {
                message = "No browser available."
            } catch (_: LinkageError) {
                message = "Callback library unavailable."
            } catch (_: Exception) {
                message = "Callback test failed."
            } finally {
                test = null
            }
        }
    }

    private suspend fun runTest(): String {
        val directory = Files.createTempDirectory(cacheDir.toPath(), "callback-").toFile()
        try {
            val bytes = ByteArray(32).also { SecureRandom().nextBytes(it) }
            val handle = try {
                Native.open(directory.absolutePath, Base64.getEncoder().encodeToString(bytes))
            } finally {
                bytes.fill(0)
            }
            check(handle != 0L)
            var id = 0L
            fun request(action: String): JSONObject {
                val json = JSONObject().put("op", "callbackProbe").put("action", action)
                val reply = JSONObject(Native.call(handle, ++id, json.toString()))
                check(reply.getBoolean("ok"))
                return reply.getJSONObject("data")
            }
            try {
                val start = request("start")
                check(start.getString("status") == "waiting")
                val callback = validateCallback(start.getString("url"))
                return withContext(Dispatchers.Main.immediate) {
                    observeReturn(callback) { request("status").getString("status") }
                }
            } finally {
                try { request("cancel") } finally { Native.close(handle) }
            }
        } finally {
            directory.deleteRecursively()
        }
    }

    private suspend fun observeReturn(callback: Uri, status: () -> String): String {
        val states = lifecycle.currentStateFlow
        check(states.value == Lifecycle.State.RESUMED)
        message = "Return here to check the callback."
        startActivity(Intent(Intent.ACTION_VIEW, callback).addCategory(Intent.CATEGORY_BROWSABLE))
        states.first { it != Lifecycle.State.RESUMED }
        var firstCheck = true
        while (true) {
            states.first { it == Lifecycle.State.RESUMED }
            when (withContext(Dispatchers.IO) { status() }) {
                "passed" -> return if (firstCheck) "Already received at first check after return." else "Received after return."
                "expired" -> return "Listener expired. Try again."
                "failed" -> return "Callback failed."
                "idle" -> return "Listener stopped."
                "waiting" -> message = "Waiting for the browser callback…"
                else -> error("Unexpected listener status")
            }
            firstCheck = false
            delay(300)
        }
    }
}

private fun validateCallback(value: String): Uri {
    val uri = URI(value)
    require(uri.scheme == "http" && uri.port in 1024..65535 && uri.rawAuthority == "127.0.0.1:${uri.port}")
    require(uri.rawPath == "/auth/callback" && uri.rawFragment == null)
    val values = mutableMapOf<String, String>()
    for (parameter in requireNotNull(uri.rawQuery).split('&')) {
        val name = parameter.substringBefore('=')
        require(name in setOf("state", "code", "client_id") && name !in values)
        values[name] = URLDecoder.decode(parameter.substringAfter('=', ""), "UTF-8")
    }
    require(values["code"] == "synthetic-probe-code" && values["client_id"] == "synthetic-probe-client")
    require(!values["state"].isNullOrBlank())
    return Uri.parse(value)
}
