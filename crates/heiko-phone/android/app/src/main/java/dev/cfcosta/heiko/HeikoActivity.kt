package dev.cfcosta.heiko

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import dev.rune.RuneActivity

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
        nativeAttach(this, filesDir.absolutePath)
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

    companion object {
        @JvmStatic
        private external fun nativeAttach(activity: Activity, filesDir: String)

        @JvmStatic
        private external fun nativeDetach()
    }
}
