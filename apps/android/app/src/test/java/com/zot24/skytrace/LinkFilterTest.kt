package com.zot24.skytrace

import android.content.Intent
import android.net.Uri
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

/** What the manifest's intent filters hand to the app, resolved the way Android's package manager does. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LinkFilterTest {
    @get:Rule
    val guard = StallGuard()

    private fun opener(uri: String): String? {
        val app = RuntimeEnvironment.getApplication()
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(uri)).addCategory(Intent.CATEGORY_BROWSABLE).setPackage(app.packageName)
        return app.packageManager.resolveActivity(intent, 0)?.activityInfo?.name
    }

    @Test
    fun aSharedFlightAndAWidgetLinkReachTheApp() {
        val shared = aircraftWebLink("4ca7b5", 51.2346, -0.1234, 7.0)!!
        assertEquals(MainActivity::class.java.name, opener(shared))
        // The whole link, fragment included, is what the activity reads back.
        assertEquals(AppLink.AircraftLink("4ca7b5"), parseAppLink(Intent(Intent.ACTION_VIEW, Uri.parse(shared)).dataString))
        assertEquals(MainActivity::class.java.name, opener("https://skytrace.skylog.lat/#11.00/41.3000/2.0800/apt/LEBL"))
        assertEquals(MainActivity::class.java.name, opener("skytrace://aircraft/4ca7b5"))
        assertEquals(MainActivity::class.java.name, opener("skytrace://airport/EGLL"))
    }

    /** A link passed on to a browser asks for the browser by category, so it cannot come straight back to this app. */
    @Test
    fun aLinkForTheBrowserIsNotOfferedBackToTheApp() {
        val app = RuntimeEnvironment.getApplication()
        val link = "https://skytrace.skylog.lat/#/stats"
        val intent = browserIntent(link)
        assertEquals(link, intent.dataString)
        assertEquals(Intent.ACTION_MAIN, intent.action)
        assertEquals(setOf(Intent.CATEGORY_APP_BROWSER), intent.selector?.categories)
        assertNull(app.packageManager.resolveActivity(intent, 0)?.activityInfo?.takeIf { it.packageName == app.packageName })
        // The plain way would: this is the loop the selector avoids.
        assertEquals(MainActivity::class.java.name, opener(link))
    }

    /** The same host serves the backend's API, and other sites are none of the app's business. */
    @Test
    fun theApiAndOtherSitesDoNot() {
        assertNull(opener("https://skytrace.skylog.lat/v1/stats"))
        assertNull(opener("https://skytrace.skylog.lat/v2/hex/4ca7b5"))
        assertNull(opener("http://skytrace.skylog.lat/#7.00/51.2/-0.1/ac/4ca7b5"))
        assertNull(opener("https://example.com/#7.00/51.2/-0.1/ac/4ca7b5"))
    }
}
