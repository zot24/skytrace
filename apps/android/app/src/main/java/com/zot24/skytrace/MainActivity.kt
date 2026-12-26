package com.zot24.skytrace

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.LaunchedEffect
import org.maplibre.android.MapLibre

/**
 * Opens [url] in the phone's browser. A plain VIEW of a web app link could come straight back here, since this app
 * is offered those links, so the browser is asked for by its category.
 */
fun browserIntent(url: String): Intent =
    Intent.makeMainSelectorActivity(Intent.ACTION_MAIN, Intent.CATEGORY_APP_BROWSER).setData(Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

class MainActivity : ComponentActivity() {
    private val vm: SkyViewModel by viewModels()

    /** Multi-finger gestures belong to the map, even when a finger lands on a chip, the search bar, the credit line or a sheet. */
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        val map = MapTouchRouter.view ?: return super.dispatchTouchEvent(ev)
        if (MapTouchRouter.routing) {
            MapTouchRouter.forward(map, ev)
            if (ev.actionMasked == MotionEvent.ACTION_UP || ev.actionMasked == MotionEvent.ACTION_CANCEL) MapTouchRouter.routing = false
            return true
        }
        if (ev.actionMasked == MotionEvent.ACTION_DOWN) MapTouchRouter.mapSawDown = false
        // Only take over when the first finger landed on an overlay; if the map already has the gesture, leave it alone.
        if (ev.actionMasked == MotionEvent.ACTION_POINTER_DOWN && ev.pointerCount == 2 && !MapTouchRouter.mapSawDown) {
            val cancel = MotionEvent.obtain(ev).apply { action = MotionEvent.ACTION_CANCEL }
            super.dispatchTouchEvent(cancel)
            cancel.recycle()
            MapTouchRouter.firstDown(ev).also { MapTouchRouter.forward(map, it) }.recycle()
            MapTouchRouter.forward(map, ev)
            MapTouchRouter.routing = true
            return true
        }
        return super.dispatchTouchEvent(ev)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (BuildConfig.DEBUG) {
            SyntheticTraffic.planes = intent.getIntExtra("synthetic", 0)
            SyntheticTraffic.camera = intent.getStringExtra("camera")
            SyntheticTraffic.overlay = intent.getBooleanExtra("overlay", false)
        }
        MapLibre.getInstance(this)
        SatellitePrefetch.installHttp(this)
        enableEdgeToEdge()
        if (savedInstanceState == null) vm.openLink(intent?.dataString)
        setContent {
            val forBrowser = vm.browserLink
            LaunchedEffect(forBrowser) {
                if (forBrowser != null) {
                    vm.browserLink = null
                    runCatching { startActivity(browserIntent(forBrowser)) }
                }
            }
            SkytraceTheme {
                SkyScreen(vm)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        vm.openLink(intent.dataString)
    }
}
