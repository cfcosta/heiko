package dev.cfcosta.heiko

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import dev.rune.RuneActivity
import java.io.ByteArrayOutputStream
import java.io.IOException

/**
 * Heiko's Android activity extending Rune's [RuneActivity].
 *
 * Loads `libheiko_phone.so` and attaches the [Activity] and private `filesDir`
 * to Rust before `super.onCreate` constructs [dev.rune.RuneView] and invokes
 * `rune::android_main!`, and forwards notification intents to [HeikoNotices].
 */
class HeikoActivity : RuneActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary(nativeLibraryName())
        nativeAttach(this, filesDir.absolutePath, intent.getBooleanExtra(CLIENT_ROOT_EXTRA, false))
        HeikoNotices.heard(intent)
        super.onCreate(savedInstanceState)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        HeikoNotices.heard(intent)
    }

    override fun onDestroy() {
        nativeDetach()
        super.onDestroy()
    }

    // JNI reads only the fixed bundled archive and digest through this method.
    @Suppress("unused")
    private fun readHeikoClientAsset(path: String, limit: Int): ByteArray =
        assets.open(path).use { input ->
            val output = ByteArrayOutputStream()
            val buffer = ByteArray(8192)
            while (true) {
                val size = input.read(buffer)
                if (size < 0) break
                if (size > limit - output.size()) throw IOException("Client asset exceeds its size limit")
                output.write(buffer, 0, size)
            }
            output.toByteArray()
        }

    companion object {
        private const val CLIENT_ROOT_EXTRA = "heiko_luau_root"

        @JvmStatic
        private external fun nativeAttach(activity: Activity, filesDir: String, clientRoot: Boolean)

        @JvmStatic
        private external fun nativeDetach()
    }
}
