package org.spoke.mail

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.provider.Settings as SystemSettings
import android.view.Surface
import android.view.SurfaceHolder
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.AndroidExternalSurface
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.nio.ByteBuffer
import java.util.concurrent.Executor
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

// Reading codes. Pictures stay in memory, and nothing but the text of a pairing code leaves this file.

/** Whether the engine should see a text. Links and other codes stop here. */
internal fun isPairingCode(text: String) = text.length <= 256 && text.startsWith("spoke-pair-")

/** Finds a QR code in the brightness of a picture. It holds one picture, which the next one replaces. */
internal class CodeReader {
    private val reader = QRCodeReader()
    private val hints = mapOf(DecodeHintType.TRY_HARDER to true)
    private var frame = ByteArray(0)

    /** Rows begin [stride] bytes apart, and the last one may end where the picture does. */
    fun read(light: ByteBuffer, stride: Int, width: Int, height: Int): String? {
        if (frame.size != stride * height) frame = ByteArray(stride * height)
        light.get(frame, 0, minOf(light.remaining(), frame.size))
        return try {
            val picture = PlanarYUVLuminanceSource(frame, stride, height, 0, 0, width, height, false)
            reader.decode(BinaryBitmap(HybridBinarizer(picture)), hints).text
        } catch (_: ReaderException) { null } // Most pictures show no code.
        catch (_: RuntimeException) { null } // A damaged code can lead the reader outside its tables.
    }
    fun clear() { frame.fill(0); frame = ByteArray(0) }
}

/** Large enough for a dense code across a desk, and small enough to look at many pictures a second. */
internal fun codeSize(sizes: List<IntSize>): IntSize? {
    val (fit, large) = sizes.partition { it.width * it.height <= 1280 * 960 }
    return fit.maxByOrNull { it.width * it.height } ?: large.minByOrNull { it.width * it.height }
}

/** A camera, and the size of its pictures. [angle] says how far its sensor is turned, in degrees. */
private class CodeLens(val id: String, val size: IntSize, val focuses: Boolean, val angle: Int)

/** Every camera that can show and read the same picture, those on the back first. */
private fun CameraManager.lenses(): List<CodeLens> = try {
    cameraIdList.map { it to getCameraCharacteristics(it) }
        .sortedBy { (_, about) -> if (about[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK) 0 else 1 }
        .mapNotNull { (id, about) ->
            val formats = about[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP] ?: return@mapNotNull null
            val shown = formats.getOutputSizes(SurfaceHolder::class.java).orEmpty().toSet()
            val read = formats.getOutputSizes(ImageFormat.YUV_420_888).orEmpty().filter { it in shown }
            val size = codeSize(read.map { IntSize(it.width, it.height) }) ?: return@mapNotNull null
            val focus = about[CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES]
            CodeLens(id, size, focus != null && CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE in focus,
                about[CameraCharacteristics.SENSOR_ORIENTATION] ?: 90)
        }
} catch (_: CameraAccessException) { emptyList() }
catch (_: IllegalArgumentException) { emptyList() } // It was unplugged just now.

/**
 * One opened camera. It draws on [preview] and looks for codes on a thread of its own, where it also calls [found], once for
 * each text, and [failed].
 */
private class PairingCamera(
    private val manager: CameraManager, private val lens: CodeLens, private val preview: Surface,
    private val found: (String) -> Unit, private val failed: () -> Unit,
) : CameraDevice.StateCallback() {
    private val thread = HandlerThread("pairing camera").apply { start() }
    private val handler = Handler(thread.looper)
    /** Also runs what arrives after the thread has ended, so a camera that opens too late is closed again. */
    private val executor = Executor { if (!handler.post(it)) it.run() }
    private val pictures = ImageReader.newInstance(lens.size.width, lens.size.height, ImageFormat.YUV_420_888, 2)
    private val codes = CodeReader()
    private var last: String? = null
    private var device: CameraDevice? = null
    @Volatile private var closed = false

    fun open() {
        pictures.setOnImageAvailableListener(::look, handler)
        handler.post {
            if (!closed) try { manager.openCamera(lens.id, executor, this) }
            catch (_: SecurityException) { failed() } // The permission is gone.
            catch (_: CameraAccessException) { failed() }
            catch (_: IllegalArgumentException) { failed() }
        }
    }

    private fun look(source: ImageReader) {
        val text = source.acquireLatestImage()?.use { picture ->
            val light = picture.planes[0]
            codes.read(light.buffer, light.rowStride, picture.width, picture.height)
        }
        if (text != null && text != last) { last = text; found(text) }
    }

    /** The camera can go at any time, for example to another app. */
    private fun attempt(action: () -> Unit) {
        try { action() }
        catch (_: CameraAccessException) { failed() }
        catch (_: RuntimeException) { failed() }
    }

    @Synchronized override fun onOpened(camera: CameraDevice) {
        if (closed) { camera.close(); return }
        device = camera
        attempt {
            val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                addTarget(preview)
                addTarget(pictures.surface)
                if (lens.focuses) set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
            }.build()
            val outputs = listOf(OutputConfiguration(preview), OutputConfiguration(pictures.surface))
            camera.createCaptureSession(SessionConfiguration(SessionConfiguration.SESSION_REGULAR, outputs, executor,
                object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(session: CameraCaptureSession) = attempt {
                        session.setSingleRepeatingRequest(request, executor, object : CameraCaptureSession.CaptureCallback() {})
                    }
                    override fun onConfigureFailed(session: CameraCaptureSession) = failed()
                }))
        }
    }
    override fun onDisconnected(camera: CameraDevice) { camera.close(); failed() }
    override fun onError(camera: CameraDevice, error: Int) { camera.close(); failed() }

    /** Lets go of the camera and [preview] before it returns, and then of the last picture. */
    @Synchronized fun close() {
        if (closed) return
        closed = true
        device?.close()
        device = null
        handler.post { pictures.close(); codes.clear(); last = null }
        thread.quitSafely()
    }
}

// On screen

private const val CAMERA = Manifest.permission.CAMERA

/** Shows what the camera sees and calls [found] with the text of a pairing code. It first asks for the camera if it has to. */
@Composable internal fun PairingScanner(modifier: Modifier, found: (String) -> Unit) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    fun granted() = context.checkSelfPermission(CAMERA) == PackageManager.PERMISSION_GRANTED
    var allowed by remember { mutableStateOf(granted()) }
    // Android's question stays open while the device turns. Asking again would put a second one behind it.
    var asked by rememberSaveable { mutableStateOf(false) }
    var refused by rememberSaveable { mutableStateOf(false) }
    val permission = rememberLauncherForActivityResult(RequestPermission()) { allowed = it; refused = !it }
    LaunchedEffect(Unit) { if (!allowed && !asked) { asked = true; permission.launch(CAMERA) } }
    // Someone can also change it in Android's settings and come back.
    LifecycleResumeEffect(Unit) { allowed = granted(); onPauseOrDispose {} }
    if (allowed) CodeCamera(modifier, found)
    else if (refused) Column(modifier) {
        // After a second refusal Android no longer asks, and only its settings help.
        val again = activity?.shouldShowRequestPermissionRationale(CAMERA) == true
        Problem("Spoke needs the camera to read the code. It takes no photos.", action = if (again) "Allow camera" else "Open app settings") {
            if (again) permission.launch(CAMERA)
            else context.startActivity(Intent(SystemSettings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
        }
    }
}

@Composable private fun CodeCamera(modifier: Modifier, found: (String) -> Unit) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val turned = 90 * (LocalView.current.display?.rotation ?: Surface.ROTATION_0)
    val manager = remember(context) { context.getSystemService(CameraManager::class.java) }
    val lenses by produceState<List<CodeLens>?>(null, manager) { value = withContext(Dispatchers.IO) { manager.lenses() } }
    val answer by rememberUpdatedState(found)
    var failed by remember { mutableStateOf(false) }
    var foreign by remember { mutableStateOf(false) }
    val live = Modifier.semantics { liveRegion = LiveRegionMode.Polite }
    val lens = lenses?.firstOrNull()
    Column(modifier, Arrangement.spacedBy(12.dp)) {
        if (lenses == null) Waiting("Opening the camera")
        else if (lens == null) Problem("This device has no camera that can read the code.", live)
        else if (failed) Problem("The camera isn’t available. Another app may be using it.", live, "Try again") { failed = false }
        else {
            if (foreign) Problem("This is not a Spoke pairing code.", live)
            Box(Modifier.weight(1f).fillMaxWidth(), Alignment.Center) {
                // Most sensors lie on their side. Android turns the picture, but only the right shape keeps it from being stretched.
                val upright = (lens.angle - turned) % 180 == 0
                val shape = if (upright) lens.size.width.toFloat() / lens.size.height else lens.size.height.toFloat() / lens.size.width
                AndroidExternalSurface(Modifier.aspectRatio(shape).semantics { contentDescription = "Camera picture" },
                    surfaceSize = lens.size, isSecure = true) {
                    onSurface { surface, _, _ ->
                        var camera: PairingCamera? = null
                        // The camera must not draw on it any more once this returns.
                        surface.onDestroyed { camera?.close() }
                        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                            val opened = PairingCamera(manager, lens, surface,
                                { text -> launch { if (isPairingCode(text)) answer(text) else foreign = true } }, { launch { failed = true } })
                            camera = opened
                            try { opened.open(); awaitCancellation() } finally { opened.close() }
                        }
                    }
                }
            }
        }
    }
}
