import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Base64
import java.util.UUID
import java.util.zip.ZipFile
plugins {
    id("com.android.application") version "8.13.2"
    id("org.jetbrains.kotlin.android") version "2.2.21"
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.21"
    id("org.jetbrains.kotlin.plugin.serialization") version "2.2.21"
}

val benchmarking = providers.gradleProperty("spoke.benchmark").orNull == "true"
val probing = providers.gradleProperty("spoke.probe").orNull == "true"

val withWriter = providers.gradleProperty("spoke.writer").orNull?.toBooleanStrict() ?: false
require(!withWriter || (!benchmarking && !probing)) { "Use the writer with a normal app build." }

val googleRegistered = providers.gradleProperty("spoke.googleRegistered").orNull == "true"
val msClient = providers.gradleProperty("spoke.microsoftClientId").orNull.orEmpty()
val msSignature = providers.gradleProperty("spoke.microsoftSignature").orNull.orEmpty()
val distribution = providers.gradleProperty("spoke.distribution").orNull?.toBooleanStrict() ?: false
val directTest = providers.gradleProperty("spoke.directTest").orNull?.toBooleanStrict() ?: false
val emulatorTests = providers.gradleProperty("spoke.emulatorTests").orNull?.toBooleanStrict() ?: false
val emulatorAbi = providers.gradleProperty("spoke.emulatorAbi").orNull
require(emulatorAbi == null || emulatorTests && emulatorAbi in setOf("x86_64", "arm64-v8a")) {
    "Use spoke.emulatorAbi only with emulatorTests and an x86_64 or arm64-v8a test device."
}
val engineAbi = emulatorAbi ?: if (emulatorTests) "x86_64" else "arm64-v8a"
if (emulatorTests) {
    require(!distribution && !probing && !benchmarking && !directTest && !withWriter &&
        !googleRegistered && msClient.isEmpty() && msSignature.isEmpty()) {
        "Run emulator tests without provider registrations or other build modes."
    }
    layout.buildDirectory.set(layout.projectDirectory.dir("build/emulator"))
}
if (directTest) {
    require(!distribution && !googleRegistered && msClient.isEmpty() && msSignature.isEmpty() && !probing && !benchmarking) {
        "Use the isolated test package only for IMAP and POP builds without provider registrations."
    }
}
if (probing) {
    require(!benchmarking && !distribution) { "The callback probe requires a separate debug build." }
    require(!googleRegistered && msClient.isEmpty() && msSignature.isEmpty()) {
        "Remove provider registration properties before building the callback probe."
    }
}
if (distribution) {
    require(!benchmarking) { "Distribution cannot include benchmarks." }
    require(googleRegistered && msClient.isNotEmpty()) { "Register Google and Microsoft before preparing a distribution build." }
}
if (msClient.isNotEmpty() || msSignature.isNotEmpty()) {
    val client = runCatching { UUID.fromString(msClient) }.getOrNull()
    require(client != null && client != UUID(0, 0) && client.toString() == msClient.lowercase()) { "Invalid Microsoft public client ID." }
    val signature = runCatching { Base64.getDecoder().decode(msSignature) }.getOrNull()
    require(signature != null && signature.size == 20 && signature.any { it != 0.toByte() }
        && Base64.getEncoder().encodeToString(signature) == msSignature) { "Expected the signing certificate SHA-1 in standard Base64." }
}

android {
    namespace = "org.spoke.mail"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    if (distribution) {
        sourceSets["release"].manifest.srcFile("src/distribution/AndroidManifest.xml")
        sourceSets["release"].res.srcDir("src/distribution/res")
        buildTypes["release"].buildConfigField("boolean", "DIRECT_UPDATES", "true")
    }
    defaultConfig {
        applicationId = when {
            emulatorTests -> "org.spoke.mail.devicecheck"
            directTest -> "org.spoke.mail.imaptest"
            else -> "org.spoke.mail"
        }
        minSdk = 28
        targetSdk = 36
        // Raise the code with every release: major * 10000 + minor * 100 + patch.
        versionCode = 10003
        versionName = "1.0.3"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // The engine is built for this ABI only. Other devices refuse the APK instead of opening it without an engine.
        ndk { abiFilters += engineAbi }
        buildConfigField("boolean", "DIRECT_UPDATES", "false")
        buildConfigField("boolean", "GOOGLE_REGISTERED", "$googleRegistered")
        buildConfigField("String", "MS_CLIENT", "\"$msClient\"")
        buildConfigField("String", "MS_SIGNATURE", "\"$msSignature\"")
        manifestPlaceholders["msPath"] = "/${msSignature.ifEmpty { "disabled" }}"
        buildConfigField("boolean", "WRITER_INCLUDED", withWriter.toString())
        manifestPlaceholders["writerEnabled"] = withWriter
        manifestPlaceholders["msEnabled"] = msClient.isNotEmpty()
    }
    buildFeatures { aidl = true; compose = true; buildConfig = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    packaging.resources.excludes += setOf("META-INF/DEPENDENCIES", "META-INF/INDEX.LIST")
    testOptions.unitTests.isIncludeAndroidResources = true
    if (emulatorTests && engineAbi == "x86_64") {
        testOptions.managedDevices.localDevices.create("pixelApi35") {
            device = "Pixel 2"
            apiLevel = 35
            systemImageSource = "aosp"
        }
    }
    // The same synthetic mailboxes as the Rust tests.
    sourceSets["test"].resources.srcDir(rootProject.file("../../fixtures"))
}

kotlin { jvmToolchain(21); compilerOptions.jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) }

// Check both the original library and the copy that will be loaded. Android
// 15 and later can use 16 KiB pages, including on an arm64-only installation.
fun verifyElf(bytes: ByteArray, name: String) {
    val elf = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
    check(bytes.size >= 64 && elf.getInt(0) == 0x464c457f && bytes[4].toInt() == 2 && bytes[5].toInt() == 1 &&
        elf.getShort(18).toInt() == 183) { "Expected an ARM64 ELF library in $name." }
    val start = elf.getLong(32)
    val size = elf.getShort(54).toInt()
    val count = elf.getShort(56).toInt()
    check(start in 64L..bytes.size.toLong() && size >= 56 && count > 0 && start + size.toLong() * count <= bytes.size) {
        "Invalid program headers in $name."
    }
    val segments = (0 until count).map { start.toInt() + it * size }.filter { elf.getInt(it) == 1 }
    check(segments.isNotEmpty() && segments.all { elf.getLong(it + 48) >= 16384L }) {
        "Rebuild $name with at least 16 KiB alignment."
    }
}

fun verifyLibrary(bytes: ByteArray, variant: String) {
    verifyElf(bytes, "libspoke.so")
    val contents = bytes.toString(Charsets.ISO_8859_1)
    check(contents.contains("spoke.v1.$variant") && contents.contains("Java_org_spoke_mail_Native_buildKind") &&
        contents.contains("Java_org_spoke_mail_Native_updates") &&
        contents.contains("benchmarkSeed") == (variant == "benchmark") &&
        contents.contains("synthetic-probe-client") == (variant == "callback")) {
        "Build the $variant library for this app variant."
    }
}

fun verifyPackage(file: File, variant: String, original: File? = null) {
    val prefix = if (file.extension == "aab") "base/lib/" else "lib/"
    ZipFile(file).use { zip ->
        val entries = zip.entries().asSequence().filter { it.name.startsWith(prefix) && !it.isDirectory }.toList()
        check(entries.all { it.name.startsWith(prefix + "arm64-v8a/") }) { "Found an ABI without a mail engine." }
        val engine = checkNotNull(entries.singleOrNull { it.name == prefix + "arm64-v8a/libspoke.so" }) {
            "Missing or repeated libspoke.so in " + file.name
        }
        val contents = zip.getInputStream(engine).use { it.readBytes() }
        verifyLibrary(contents, variant)
        if (original != null) check(contents.contentEquals(original.readBytes())) {
            "The packaged engine differs from the isolated test library."
        }
        for (name in listOf("liblitert-lm.so", "libisolated_writer.so")) {
            val copies = entries.filter { it.name == prefix + "arm64-v8a/" + name }
            check(copies.size == if (withWriter) 1 else 0) { "Unexpected number of copies of $name" }
        }
        val assets = if (file.extension == "aab") "base/assets/" else "assets/"
        val notice = checkNotNull(zip.entries().asSequence().singleOrNull {
            it.name == assets + "ThirdPartyNotices.txt"
        }) { "Missing or repeated third-party notices" }
        val expected = if (withWriter) layout.buildDirectory.file("generated/isolatedWriter/ThirdPartyNotices.txt").get().asFile
            else rootProject.file("../../notices/android/ThirdPartyNotices.txt")
        check(zip.getInputStream(notice).use { it.readBytes() }.contentEquals(expected.readBytes())) {
            "Packaged notices differ from those prepared for this build"
        }
        check(zip.entries().asSequence().none { it.name.endsWith(".litertlm", ignoreCase = true) }) {
            "A model file is included in the package"
        }
        for (entry in entries) if (entry !== engine && entry.name.endsWith(".so")) {
            verifyElf(zip.getInputStream(entry).use { it.readBytes() }, entry.name)
        }
    }
}

// Use an explicitly staged library when present. Otherwise package Cargo's arm64 output.
val staged = file("src/main/jniLibs/arm64-v8a/libspoke.so")
val cargoJni = tasks.register<Sync>("copyCargoJni") {
    from(rootProject.file("../../target/aarch64-linux-android/release/libspoke.so")) {
        into("arm64-v8a")
    }
    into(layout.buildDirectory.dir("generated/cargoJni"))
}
if (emulatorTests) {
    androidComponents.beforeVariants { if (it.buildType != "debug") it.enable = false }
    val arch = if (engineAbi == "arm64-v8a") "aarch64" else "x86_64"
    val library = rootProject.file("../../target/$arch-linux-android/release/libspoke.so")
    val emulatorJni = tasks.register<Sync>("copyEmulatorJni") {
        inputs.file(library)
        from(library) { into(engineAbi) }
        into(layout.buildDirectory.dir("generated/emulatorJni"))
    }
    android.sourceSets["main"].jniLibs.setSrcDirs(listOf(emulatorJni.map { it.destinationDir }))
    tasks.matching { it.name == "mergeDebugJniLibFolders" }.configureEach { dependsOn(emulatorJni) }
    // RecoveryProcessTest kills this helper's process. No other build contains it.
    android.sourceSets["debug"].java.srcDir("src/emulatorTest/java")
    android.sourceSets["debug"].manifest.srcFile("src/emulatorTest/AndroidManifest.xml")
} else if (!benchmarking && !probing && !staged.exists()) {
    android.sourceSets["main"].jniLibs.srcDir(cargoJni.map { it.destinationDir })
    tasks.named("preBuild").configure { dependsOn(cargoJni) }
}

// -Pspoke.probe=true :app:assembleProbe only builds the local browser-return test.
if (probing) {
    android.buildTypes.create("probe") {
        initWith(android.buildTypes.getByName("debug"))
        matchingFallbacks += "debug"
        applicationIdSuffix = ".probe"
        signingConfig = android.signingConfigs.getByName("debug")
        isDebuggable = true
    }
    androidComponents.beforeVariants { variant ->
        if (variant.buildType != "probe") variant.enable = false
    }
    android.packaging.jniLibs.keepDebugSymbols += "**/libspoke.so"
    android.sourceSets["main"].jniLibs.setSrcDirs(emptyList<File>())
    val library = rootProject.file("../../target/probe-rust/aarch64-linux-android/release/libspoke.so")
    val checkProbeJni = tasks.register("checkProbeJni") {
        inputs.file(library)
        doLast {
            verifyLibrary(library.readBytes(), "callback")
        }
    }
    val probeJni = tasks.register<Sync>("copyProbeJni") {
        dependsOn(checkProbeJni)
        from(library) { into("arm64-v8a") }
        into(layout.buildDirectory.dir("generated/probeJni"))
    }
    android.sourceSets["probe"].jniLibs.setSrcDirs(listOf(probeJni.map { it.destinationDir }))
    tasks.matching { it.name == "preProbeBuild" }.configureEach { dependsOn(probeJni) }
    val aapt = androidComponents.sdkComponents.aapt2.flatMap { it.executable }
    tasks.register("verifyProbeNative") {
        group = "verification"
        description = "Check the isolated browser-return APK and its original Rust engine"
        dependsOn("assembleProbe", checkProbeJni)
        val apk = layout.buildDirectory.file("outputs/apk/probe/app-probe.apk")
        inputs.file(apk)
        inputs.file(library)
        inputs.file(aapt)
        doLast {
            val artifact = apk.get().asFile
            verifyPackage(artifact, "callback", library)
            val permissions = providers.exec {
                commandLine(aapt.get().asFile, "dump", "permissions", artifact)
            }.standardOutput.asText.get().trim().lines()
            check(permissions == listOf(
                "package: org.spoke.mail.probe",
                "uses-permission: name='android.permission.INTERNET'",
            )) { "The isolated browser test must declare only internet access." }
        }
    }
}

// Built separately from the mail engine. The worker has no network permission
// and receives only a model descriptor and two strings for one request.
val writerRoot = layout.buildDirectory.dir("generated/isolatedWriter")
val buildWriter = tasks.register<Exec>("buildIsolatedWriter") {
    val script = rootProject.file("../../scripts/android_writer.py")
    val sdk = androidComponents.sdkComponents.sdkDirectory.get().asFile
    val ndk = sdk.resolve("ndk/28.2.13676358")
    inputs.files(script, fileTree("src/main/cpp"), ndk.resolve("source.properties"),
        rootProject.file("../../notices/android/ThirdPartyNotices.txt"))
    outputs.dir(writerRoot)
    commandLine("python3", script.absolutePath, "--output", writerRoot.get().asFile.absolutePath, "--ndk", ndk.absolutePath)
    if (gradle.startParameter.isOffline) args("--offline")
}
if (withWriter) {
    android.sourceSets["main"].jniLibs.srcDir(writerRoot.map { it.dir("jni") })
    tasks.named("preBuild").configure { dependsOn(buildWriter) }
}

// People open this file from Settings. The build stops if it is missing.
val notices = tasks.register<Sync>("copyNotices") {
    val file = if (withWriter) writerRoot.get().file("ThirdPartyNotices.txt").asFile
        else rootProject.file("../../notices/android/ThirdPartyNotices.txt")
    if (withWriter) dependsOn(buildWriter)
    inputs.file(file)
    from(file)
    into(layout.buildDirectory.dir("generated/notices"))
}
android.sourceSets["main"].assets.srcDir(notices.map { it.destinationDir })
tasks.named("preBuild").configure { dependsOn(notices) }

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2025.10.01")
    implementation("com.google.zxing:core:3.5.4")
    implementation(composeBom)
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")
    implementation("androidx.activity:activity-compose:1.11.0")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.4")
    implementation("androidx.work:work-runtime-ktx:2.10.5")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.9.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-play-services:1.10.2")
    implementation("com.google.android.gms:play-services-auth:21.6.0")
    implementation("com.microsoft.identity.client:msal:8.7.1") {
        // A stub without a license. MSAL's sign-in screens call it only on Surface Duo and do without it if it is missing.
        exclude(group = "com.microsoft.device.display", module = "display-mask")
    }
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.10.2")
    testImplementation("org.robolectric:robolectric:4.16.1")
    testImplementation(composeBom)
    testImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation(composeBom)
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test:runner:1.7.0")
}

// Robolectric would otherwise download its Android runtime while the tests run.
val androidRuntime = configurations.create("androidRuntime") { isTransitive = false }
dependencies { androidRuntime("org.robolectric:android-all-instrumented:16-robolectric-13921718-i7") }
tasks.withType<Test>().configureEach {
    val runtime = files(androidRuntime)
    inputs.files(runtime)
    jvmArgumentProviders.add(CommandLineArgumentProvider {
        listOf("-Drobolectric.offline=true", "-Drobolectric.dependency.dir=${runtime.singleFile.parent}")
    })
    maxHeapSize = "2g"
}

// Keep JVM tests available without an Android toolchain for Rust.
if (!probing && !benchmarking && !emulatorTests) {
    if (distribution) {
        val engine = if (staged.exists()) staged else rootProject.file("../../target/aarch64-linux-android/release/libspoke.so")
        val validate = tasks.register("checkDistributionEngine") {
            inputs.file(engine)
            doLast { verifyLibrary(engine.readBytes(), "mail") }
        }
        tasks.matching { it.name == "preReleaseBuild" }.configureEach { dependsOn(validate) }
    }
    tasks.register("verifyDebugNative") {
        group = "verification"
        description = "Check the debug APK for an ARM64 mail engine"
        dependsOn("assembleDebug")
        val apk = layout.buildDirectory.file("outputs/apk/debug/app-debug.apk")
        inputs.file(apk)
        doLast { verifyPackage(apk.get().asFile, "mail") }
    }
    tasks.register("verifyReleaseNative") {
        group = "verification"
        description = "Check the unsigned APK and app bundle for an ARM64 mail engine"
        dependsOn("assembleRelease", "bundleRelease")
        val apk = layout.buildDirectory.file("outputs/apk/release/app-release-unsigned.apk")
        val bundle = layout.buildDirectory.file("outputs/bundle/release/app-release.aab")
        inputs.files(apk, bundle)
        doLast {
            verifyPackage(apk.get().asFile, "mail")
            verifyPackage(bundle.get().asFile, "mail")
        }
    }
}

// Only with -Pspoke.benchmark=true. See docs/android-benchmark.md.
if (benchmarking) {
    android {
        buildTypes.create("benchmark") {
            initWith(buildTypes.getByName("release"))
            matchingFallbacks += "release"
            applicationIdSuffix = ".benchmark"
            signingConfig = signingConfigs.getByName("debug")
            // No registered providers.
            buildConfigField("boolean", "GOOGLE_REGISTERED", "false")
            buildConfigField("String", "MS_CLIENT", "\"\"")
            buildConfigField("String", "MS_SIGNATURE", "\"\"")
            buildConfigField("boolean", "WRITER_INCLUDED", "false")
            manifestPlaceholders["writerEnabled"] = false
            manifestPlaceholders["msEnabled"] = false
            manifestPlaceholders["msPath"] = "/disabled"
        }
        testBuildType = "benchmark"
    }
    android.packaging.jniLibs.keepDebugSymbols += "**/libspoke.so"
    // This invocation packages only the isolated benchmark engine, never main's staged library.
    android.sourceSets.getByName("main").jniLibs.setSrcDirs(emptyList<File>())
    val benchmarkLibrary = rootProject.file("../../target/benchmark-rust/aarch64-linux-android/release/libspoke.so")
    val checkBenchmarkJni = tasks.register("checkBenchmarkJni") {
        inputs.file(benchmarkLibrary)
        doLast {
            check(benchmarkLibrary.isFile) { "Missing benchmark release library. Run SPOKE_BENCHMARK=1 scripts/build-rust.sh android." }
            verifyLibrary(benchmarkLibrary.readBytes(), "benchmark")
        }
    }
    val benchmarkJni = tasks.register<Sync>("copyBenchmarkJni") {
        dependsOn(checkBenchmarkJni)
        from(benchmarkLibrary) { into("arm64-v8a") }
        into(layout.buildDirectory.dir("generated/benchmarkJni"))
    }
    android.sourceSets.getByName("benchmark").jniLibs.srcDir(benchmarkJni.map { it.destinationDir })
    tasks.matching { it.name == "preBenchmarkBuild" }.configureEach { dependsOn(benchmarkJni) }
    tasks.register("verifyBenchmarkNative") {
        group = "verification"
        description = "Check that the benchmark APK has exactly the isolated release engine"
        dependsOn("assembleBenchmark", checkBenchmarkJni)
        val apk = layout.buildDirectory.file("outputs/apk/benchmark/app-benchmark.apk")
        inputs.file(apk)
        inputs.file(benchmarkLibrary)
        doLast { verifyPackage(apk.get().asFile, "benchmark", benchmarkLibrary) }
    }
}

if (benchmarking) {
    val reportForHostTests = tasks.register<Sync>("copyBenchmarkReportForHostTests") {
        from("src/androidTest/java/org/spoke/mail/InboxPerformanceReport.kt")
        into(layout.buildDirectory.dir("generated/benchmarkHostTests"))
    }
    android.sourceSets["test"].java.srcDir(reportForHostTests.map { it.destinationDir })
    android.sourceSets["test"].java.srcDir("src/benchmarkHostTest/java")
    tasks.matching { it.name.startsWith("compile") && it.name.endsWith("UnitTestKotlin") }.configureEach {
        dependsOn(reportForHostTests)
    }
}
