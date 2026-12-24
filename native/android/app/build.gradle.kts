import java.util.UUID
import java.util.zip.ZipFile
plugins {
    id("com.android.application") version "8.13.2"
    id("org.jetbrains.kotlin.android") version "2.2.21"
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.21"
    id("org.jetbrains.kotlin.plugin.serialization") version "2.2.21"
}

val googleRegistered = providers.gradleProperty("spoke.googleRegistered").orNull == "true"
val msClient = providers.gradleProperty("spoke.microsoftClientId").orNull.orEmpty()
val msSignature = providers.gradleProperty("spoke.microsoftSignature").orNull.orEmpty()
if (msClient.isNotEmpty() || msSignature.isNotEmpty()) {
    require(UUID.fromString(msClient).toString() == msClient.lowercase())
    require(msSignature.matches(Regex("[a-zA-Z0-9+/]{27}=")))
}

android {
    namespace = "org.spoke.mail"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    defaultConfig {
        applicationId = "org.spoke.mail"
        minSdk = 28
        targetSdk = 36
        versionCode = 1
        versionName = "0.1"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        buildConfigField("boolean", "GOOGLE_REGISTERED", "$googleRegistered")
        buildConfigField("String", "MS_CLIENT", "\"$msClient\"")
        buildConfigField("String", "MS_SIGNATURE", "\"$msSignature\"")
        manifestPlaceholders["msPath"] = "/${msSignature.ifEmpty { "disabled" }}"
        manifestPlaceholders["msEnabled"] = msClient.isNotEmpty()
    }
    buildFeatures { compose = true; buildConfig = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    packaging.resources.excludes += setOf("META-INF/DEPENDENCIES", "META-INF/INDEX.LIST")
    testOptions.unitTests.isIncludeAndroidResources = true
    // The same synthetic mailboxes as the Rust tests.
    sourceSets["test"].resources.srcDir(rootProject.file("../../fixtures"))
}

kotlin { jvmToolchain(21); compilerOptions.jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) }

// Use an explicitly staged library when present. Otherwise package Cargo's arm64 output.
val staged = file("src/main/jniLibs/arm64-v8a/libspoke.so")
val cargoJni = tasks.register<Sync>("copyCargoJni") {
    from(rootProject.file("../../target/aarch64-linux-android/release/libspoke.so")) {
        into("arm64-v8a")
    }
    into(layout.buildDirectory.dir("generated/cargoJni"))
}
if (!staged.exists()) {
    android.sourceSets["main"].jniLibs.srcDir(cargoJni.map { it.destinationDir })
    tasks.named("preBuild").configure { dependsOn(cargoJni) }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.10.01"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")
    implementation("androidx.activity:activity-compose:1.11.0")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.4")
    implementation("androidx.work:work-runtime-ktx:2.10.5")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.9.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-play-services:1.10.2")
    implementation("com.google.android.gms:play-services-auth:21.6.0")
    implementation("com.microsoft.identity.client:msal:8.7.1")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.10.2")
    testImplementation("org.robolectric:robolectric:4.16.1")
    testImplementation(platform("androidx.compose:compose-bom:2025.10.01"))
    testImplementation("androidx.compose.ui:ui-test-junit4")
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

// Keep source-only compilation possible on hosts without an Android Rust toolchain.
tasks.register("verifyDebugNative") {
    group = "verification"
    description = "Check that the debug APK includes the ARM64 Rust library"
    dependsOn("assembleDebug")
    val apk = layout.buildDirectory.file("outputs/apk/debug/app-debug.apk")
    inputs.file(apk)
    doLast {
        ZipFile(apk.get().asFile).use { zip ->
            val entry = checkNotNull(zip.getEntry("lib/arm64-v8a/libspoke.so")) {
                "Missing libspoke.so. Build the aarch64-linux-android release library first."
            }
            val header = zip.getInputStream(entry).use { it.readNBytes(20) }
            check(header.size == 20 && header.take(6).map { it.toInt() } == listOf(127, 69, 76, 70, 2, 1)
                && (header[18].toInt() and 255) == 183 && header[19].toInt() == 0) {
                "Expected a little-endian ARM64 ELF library."
            }
        }
    }
}
