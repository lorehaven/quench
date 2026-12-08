package {{ package }}

import dev.quench.shell.Plugin
import dev.quench.shell.QuenchSurfaceActivity

/**
 * The app's activity: the screen is drawn by the app's Rust program, with no WebView. The shell (`quench-shell`) does
 * the rest; override `beforeStart`, `configure`, `onResume` ... here for what is the app's own. It is exported so it can
 * be started with `adb shell am start -n {{ package }}/.SurfaceActivity`; make it the app's launcher by moving the
 * `LAUNCHER` intent filter of the manifest from `.MainActivity` to it.
 */
class SurfaceActivity : QuenchSurfaceActivity() {
    override fun offered(): List<Plugin> = plugins(this)
}
