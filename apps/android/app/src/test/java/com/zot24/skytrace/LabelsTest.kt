package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.random.Random

class LabelsTest {
    /** 6 px a character, 12 px tall, starting 12 px under the aircraft; icons keep 10 px each way. */
    private val m = LabelMetrics(charWidth = 6f, lineHeight = 12f, drop = 12f, iconHalf = 10f, pad = 2f)

    private fun spot(hex: String, x: Float, y: Float, text: String = "RYR1AB", rank: Int = RANK_OTHER) = LabelSpot(hex, x, y, text, rank)

    @Test
    fun aircraftWellApartAllGetALabel() {
        val spots = listOf(spot("a", 100f, 100f), spot("b", 300f, 100f), spot("c", 100f, 300f))
        assertEquals(setOf("a", "b", "c"), placeLabels(spots, m))
    }

    @Test
    fun ofTwoLabelsThatWouldCollideOneIsDropped() {
        // 30 px apart: the icons are clear of each other's labels, but the 40 px wide labels overlap.
        val spots = listOf(spot("b", 130f, 100f), spot("a", 100f, 100f))
        assertEquals(setOf("a"), placeLabels(spots, m))
    }

    @Test
    fun theSelectedAircraftKeepsItsLabelThenAFavourite() {
        val crowd = listOf(spot("a", 100f, 100f), spot("b", 130f, 100f, rank = RANK_PINNED), spot("c", 160f, 100f, rank = RANK_SELECTED))
        // c wins, b collides with c, and a is clear of c.
        assertEquals(setOf("a", "c"), placeLabels(crowd, m))
        assertEquals(setOf("b"), placeLabels(crowd.take(2), m))
    }

    @Test
    fun aLabelNeverCoversAnotherAircraft() {
        // b flies just under a, where a's label would go. b's own label is clear.
        val spots = listOf(spot("a", 100f, 100f), spot("b", 100f, 120f))
        assertEquals(setOf("b"), placeLabels(spots, m))
    }

    @Test
    fun anAircraftWithoutACallsignGetsNoLabelButStillStandsInTheWay() {
        val spots = listOf(spot("a", 100f, 100f), spot("b", 100f, 120f, text = ""))
        assertTrue(placeLabels(spots, m).isEmpty())
    }

    @Test
    fun theOrderOfTheFrameDoesNotChangeWhoIsLabelled() {
        val spots = listOf(spot("a", 100f, 100f), spot("b", 130f, 100f), spot("c", 160f, 100f), spot("d", 190f, 100f))
        assertEquals(placeLabels(spots, m), placeLabels(spots.reversed(), m))
        assertEquals(setOf("a", "c"), placeLabels(spots, m))
    }

    @Test
    fun inAnyCrowdNoTwoLabelsOverlapAndNoneCoversAnIcon() {
        val random = Random(7)
        repeat(50) { round ->
            val spots = List(20 + round * 6) { i ->
                spot("%06x".format(i), random.nextFloat() * 1080f, random.nextFloat() * 1920f, text = "ABC".repeat(1 + i % 3), rank = if (i == 0) RANK_SELECTED else RANK_OTHER)
            }
            val labelled = placeLabels(spots, m)
            val boxes = spots.filter { it.hex in labelled }.map { it to labelBox(it, m) }
            for ((i, a) in boxes.withIndex()) {
                for (b in boxes.drop(i + 1)) assertFalse("${a.first.hex} over ${b.first.hex}", a.second.overlaps(b.second))
                for (other in spots) {
                    if (other.hex != a.first.hex) assertFalse("${a.first.hex} covers ${other.hex}", a.second.overlaps(iconBox(other, m)))
                }
            }
            // Greedy, but not lazy: every aircraft left without a label had a reason.
            for (left in spots.filter { it.hex !in labelled }) {
                val box = labelBox(left, m)
                val blocked = boxes.any { it.second.overlaps(box) } || spots.any { it.hex != left.hex && iconBox(it, m).overlaps(box) }
                assertTrue("${left.hex} had room", blocked)
            }
        }
    }

    @Test
    fun aSkyTooFullForLabelsGetsNone() {
        val spots = List(LABEL_MAX_PLANES + 1) { spot("%06x".format(it), it * 100f, 0f) }
        assertTrue(placeLabels(spots, m).isEmpty())
    }

    private fun plane(hex: String, callsign: String, altFt: Double, gsKt: Double, reg: String = "", resting: Boolean = false) =
        VisiblePlane(hex, callsign, "A320", reg, altFt, gsKt, 90.0, 50.0, 8.0, 1f, Silhouette.NARROW_BODY, resting)

    @Test
    fun onlyAirborneAircraftAreCandidatesAndTheSelectedOneRanksFirst() {
        val planes = listOf(
            plane("a", "DLH4AB", 34_000.0, 450.0),
            plane("b", "BAW5GU", 0.0, 0.0),
            plane("c", "", 12_000.0, 250.0, reg = "D-EABC"),
            plane("d", "EZY12", 9_000.0, 0.0, resting = true),
            plane("e", "KLM1", 20_000.0, 400.0),
        )
        val spots = labelSpots(planes, FloatArray(5) { it * 10f }, FloatArray(5) { 7f }, selected = "e", pins = setOf("c", "e"))
        assertEquals(listOf("DLH4AB", "", "D-EABC", "", "KLM1"), spots.map { it.text })
        assertEquals(listOf(RANK_OTHER, RANK_OTHER, RANK_PINNED, RANK_OTHER, RANK_SELECTED), spots.map { it.rank })
        assertEquals(20f, spots[2].x, 0f)
        assertEquals(7f, spots[2].y, 0f)
    }

    @Test
    fun theMapIsToldWhichAircraftToLabel() {
        val out = StringBuilder()
        val planes = listOf(plane("a", "DLH4AB", 34_000.0, 450.0), plane("b", "KLM1", 20_000.0, 400.0))
        appendNameJson(out, planes, setOf("b"), LABEL_ZOOM)
        val features = org.json.JSONObject(out.toString()).getJSONArray("features")
        assertEquals(1, features.length())
        assertEquals("KLM1", features.getJSONObject(0).getJSONObject("properties").getString("cs"))
        assertFalse(features.getJSONObject(0).getJSONObject("properties").getBoolean("gnd"))
    }
}
