package com.zot24.skytrace

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.ByteArrayOutputStream

/** The radar tiles as the map's HTTP client hands them on: decoded, repainted and encoded again, with real bitmaps. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35])
class RadarTileTest {
    @get:Rule
    val guard = StallGuard()

    /** A tile of four pixels in RainViewer's colours: a weak echo, the lightest rain, the heaviest blue, a downpour. */
    private val tile = intArrayOf(0x6E9E9375, 0xFF88DDEE.toInt(), 0xFF004768.toInt(), 0xFFFF4400.toInt())

    private fun png(pixels: IntArray): ByteArray {
        val bitmap = Bitmap.createBitmap(pixels, pixels.size, 1, Bitmap.Config.ARGB_8888)
        return ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }

    private fun pixels(png: ByteArray): IntArray {
        val bitmap = BitmapFactory.decodeByteArray(png, 0, png.size, BitmapFactory.Options().apply { inPremultiplied = false })
        return IntArray(bitmap.width * bitmap.height).also { bitmap.getPixels(it, 0, bitmap.width, 0, 0, bitmap.width, 1) }
    }

    /** What the server would send, answered here. */
    private fun client(body: ByteArray) = OkHttpClient.Builder().addInterceptor(radarRepaint).addInterceptor(
        Interceptor { chain ->
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(200).message("OK")
                .body(body.toResponseBody("image/png".toMediaType())).build()
        },
    ).build()

    private fun get(client: OkHttpClient, url: String): ByteArray = client.newCall(Request.Builder().url(url).build()).execute().use { it.body!!.bytes() }

    @Test
    fun aTileComesOutRepainted() {
        val out = pixels(repaintRadar(png(tile))!!)
        assertEquals(4, out.size)
        assertEquals(0, out[0] ushr 24)
        // Alpha survives the round trip exactly. Colour is stored against it, so a faint pixel's is a few steps off.
        for (i in 1..3) {
            val want = radarInk(tile[i])
            assertEquals(want ushr 24, out[i] ushr 24)
            val slack = if (want ushr 24 < 32) 12 else 2
            for (shift in listOf(16, 8, 0)) {
                val off = (want shr shift and 0xff) - (out[i] shr shift and 0xff)
                assertTrue("pixel $i is ${Integer.toHexString(out[i])}, wanted ${Integer.toHexString(want)}", off in -slack..slack)
            }
        }
        assertNull(repaintRadar("not a picture".toByteArray()))
    }

    @Test
    fun theMapsClientRepaintsRadarTilesAndNothingElse() {
        val raw = png(tile)
        val radar = get(client(raw), "https://tilecache.rainviewer.com/v2/radar/febd7304013b/256/5/9/11/2/1_1.png")
        assertEquals(0, pixels(radar)[0] ushr 24)
        assertEquals(radarInk(tile[3]) ushr 24, pixels(radar)[3] ushr 24)
        assertArrayEquals(raw, get(client(raw), "https://tiles.maps.eox.at/wmts/1.0.0/s2cloudless/5/9/11.png"))
        // A radar tile that is not a picture goes through as it came.
        val odd = "busy".toByteArray()
        assertArrayEquals(odd, get(client(odd), "https://tilecache.rainviewer.com/v2/radar/febd7304013b/256/5/9/11/2/1_1.png"))
    }
}
