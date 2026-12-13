import groovy.json.JsonSlurper
import java.security.MessageDigest

plugins {
    id("com.android.application")
}

val phoneAssets = providers.gradleProperty("heikoPhoneAssets").orNull?.let { file(it) }
val phoneJniLibs = providers.gradleProperty("heikoPhoneJniLibs").orNull?.let { file(it) }
val phoneAssetsManifest = rootProject.file("phone-assets.json")
val recordingDependencies = providers.gradleProperty("heikoRecordDependencies").orNull == "true"

android {
    namespace = "dev.cfcosta.heiko"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.cfcosta.heiko"
        // Android 12 (API 31) and later: heiko supports Android 12 on.
        minSdk = 31
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    // A debug key committed with the project, so every build, from the
    // dev shell or from `nix build .#heiko-phone-apk`, signs with the same
    // key and installs over the last one. It is public: never sign a
    // release with it.
    signingConfigs {
        getByName("debug") {
            storeFile = rootProject.file("debug.keystore")
            storePassword = "android"
            keyAlias = "androiddebugkey"
            keyPassword = "android"
        }
    }

    sourceSets.getByName("main") {
        assets.setSrcDirs(listOfNotNull(phoneAssets))
        jniLibs.setSrcDirs(listOfNotNull(phoneJniLibs))
    }

    // Both build paths supply the same already stripped arm64 library.
    packaging {
        jniLibs.keepDebugSymbols += setOf("**/libheiko_phone.so", "**/libc++_shared.so")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

val validatePhoneInputs = tasks.register("validatePhoneInputs") {
    doLast {
        if (recordingDependencies) {
            check(phoneAssets == null && phoneJniLibs == null) {
                "Dependency recording expects no APK asset or native inputs"
            }
        } else {
            val assets = requireNotNull(phoneAssets) {
                "Supply the current phone assets with scripts/build-android-debug.sh"
            }
            val jni = requireNotNull(phoneJniLibs) {
                "Supply the ARM64 libraries with scripts/build-android-debug.sh"
            }
            val manifest = JsonSlurper().parse(phoneAssetsManifest) as Map<*, *>
            for (asset in manifest.keys) {
                val file = assets.resolve(asset.toString())
                check(file.isFile && file.length() > 0) { "Missing or empty phone asset $asset" }
            }
            val archive = assets.resolve("client/default.bundle")
            val digest = MessageDigest.getInstance("SHA-256").digest(archive.readBytes())
                .joinToString("") { "%02x".format(it) }
            val sidecar = assets.resolve("client/default.sha256").readText()
            check(sidecar == digest || sidecar == "$digest\n") {
                "Client archive SHA-256 does not match its sidecar"
            }
            for (library in listOf("libheiko_phone.so", "libc++_shared.so")) {
                val file = jni.resolve("arm64-v8a/$library")
                check(file.isFile && file.length() > 0) { "Missing or empty ARM64 library $library" }
            }
        }
    }
}
tasks.named("preBuild") {
    dependsOn(validatePhoneInputs)
}

// Asset compression can reuse an old same-length digest after its source
// directory changes. Treat the sidecar as a non-incremental task input.
tasks.configureEach {
    val sidecar = phoneAssets?.resolve("client/default.sha256")
    if (name == "compressDebugAssets" && sidecar != null) {
        inputs.file(sidecar).withPathSensitivity(PathSensitivity.NONE)
    }
}

dependencies {
    // The viewfinder: CameraX's preview and frames, without Google Play
    // services, so it works on de-Googled phones. The frames are read by
    // heiko's own decoder, in Rust.
    val camerax = "1.6.2"
    implementation("androidx.camera:camera-camera2:$camerax")
    implementation("androidx.camera:camera-lifecycle:$camerax")
    implementation("androidx.camera:camera-view:$camerax")
    implementation("androidx.activity:activity:1.13.0")
}
