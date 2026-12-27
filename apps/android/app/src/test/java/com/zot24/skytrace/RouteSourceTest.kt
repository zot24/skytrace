package com.zot24.skytrace

import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test

class RouteSourceTest {
    private val base = "https://backend.test"
    private val direct =
        """{"standing_as_of":"2026-10-24","standing":[{"callsign":"BAW117","origin":{"icao":"EGLL"},"destination":{"icao":"KJFK"}}]}"""

    /** A client whose every request is answered by the next of [replies], the last one again after that. */
    private fun client(asked: MutableList<String>, vararg replies: Pair<Int, String>): OkHttpClient {
        var at = 0
        return OkHttpClient.Builder().addInterceptor(Interceptor { chain ->
            asked += chain.request().url.toString()
            val (code, body) = replies[at.coerceAtMost(replies.size - 1)]
            at++
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(code).message("x")
                .body(body.toResponseBody("application/json".toMediaType())).build()
        }).build()
    }

    @Before
    fun forget() = RouteSource.clear()

    @Test
    fun theStepsOfARouteAreJoinedIntoItsStops() {
        assertEquals(listOf("EGLL", "KJFK"), chainStops(listOf("EGLL" to "KJFK")))
        // The backend lists the steps in no order.
        assertEquals(listOf("EGLL", "WSSS", "YSSY"), chainStops(listOf("WSSS" to "YSSY", "EGLL" to "WSSS")))
        // A step the backend left out breaks the chain: what joins on from the start is all that is shown.
        assertEquals(listOf("EGLL", "WSSS"), chainStops(listOf("EGLL" to "WSSS", "YSSY" to "NZAA")))
        assertEquals(emptyList<String>(), chainStops(emptyList()))
    }

    @Test
    fun aRoundTripStartsAtTheFirstStepListed() {
        // Nothing in the steps says which end a round trip starts at, so the same two airports come either way round.
        assertEquals(listOf("KORD", "KLAX", "KORD"), chainStops(listOf("KORD" to "KLAX", "KLAX" to "KORD")))
        assertEquals(listOf("KLAX", "KORD", "KLAX"), chainStops(listOf("KLAX" to "KORD", "KORD" to "KLAX")))
    }

    @Test
    fun anAnswerIsKeptAndAFailureIsAskedAgain() {
        val asked = ArrayList<String>()
        val http = client(asked, 429 to "", 503 to "", 200 to direct)
        assertNull(RouteSource.lookup(http, base, "BAW117"))
        assertNull(RouteSource.lookup(http, base, "BAW117"))
        assertEquals(listOf("EGLL", "KJFK"), RouteSource.lookup(http, base, "BAW117")?.airports)
        assertEquals(listOf("EGLL", "KJFK"), RouteSource.lookup(http, base, "BAW117")?.airports)
        assertEquals(List(3) { "$base/v1/routes/BAW117" }, asked)
    }

    @Test
    fun aBackendWithoutTheRouteIsAskedOncePerCallsign() {
        val asked = ArrayList<String>()
        val http = client(asked, 404 to "not found")
        assertNull(RouteSource.lookup(http, base, "BAW117"))
        assertNull(RouteSource.lookup(http, base, "BAW117"))
        assertEquals(1, asked.size)
    }
}
