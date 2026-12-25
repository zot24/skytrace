package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TimeZone

class FavouriteAlertsTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val t0 = 1_800_000_000_000L // 08:00:00 UTC
    private val minute = 60_000L
    private val hour = 60 * minute
    private val lhr = LegAirport("EGLL", "LHR", 51.47, -0.46)
    private val bcn = LegAirport("LEBL", "BCN", 41.3, 2.08)

    private fun leg(
        start: Long = t0,
        status: LegStatus = LegStatus.AIRBORNE,
        takeoff: Long? = start + minute,
        landed: Long? = null,
        lastSeen: Long = landed ?: (start + 10 * minute),
        origin: LegAirport? = lhr,
        destination: LegAirport? = null,
        hex: String = "4ca6fb",
        callsign: String = "RYR922",
        reg: String = "EI-DYX",
    ) = FlightLeg("$hex-$start", hex, callsign, reg, "B738", status, start, takeoff, landed, lastSeen, origin, destination, 36_000, 100.0)

    private fun landed(start: Long = t0, at: Long? = start + 2 * hour) =
        leg(start, LegStatus.LANDED, landed = at, lastSeen = at ?: (start + 115 * minute), destination = bcn)

    private val flying = leg()
    private val now = t0 + 15 * minute

    @Test
    fun theFirstCheckOfAnAircraftSaysNothing() {
        assertEquals(emptyList<AlertEvent>(), alertEvents(null, listOf(flying), now))
        assertEquals(emptyList<AlertEvent>(), alertEvents(null, listOf(landed()), t0 + 2 * hour))
    }

    @Test
    fun aNewFlightInTheAirIsATakeOff() {
        val previous = landed(start = t0 - 5 * hour)
        assertEquals(listOf(AlertEvent.TookOff(flying)), alertEvents(alertMemory(listOf(previous)), listOf(flying, previous), now))
    }

    @Test
    fun theFirstFlightEverOfAKnownAircraftIsATakeOff() {
        // Checked before with no flight on record, which is not the same as never checked.
        assertEquals(listOf(AlertEvent.TookOff(flying)), alertEvents(alertMemory(emptyList()), listOf(flying), now))
    }

    @Test
    fun theSameFlightStillInTheAirSaysNothing() {
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(listOf(flying)), listOf(flying), now))
    }

    @Test
    fun theSameFlightNowOnTheGroundIsALanding() {
        val down = landed()
        assertEquals(listOf(AlertEvent.Landed(down)), alertEvents(alertMemory(listOf(flying)), listOf(down), t0 + 2 * hour + minute))
        // Checked again later: it already said so.
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(listOf(down)), listOf(down), t0 + 2 * hour + 16 * minute))
    }

    @Test
    fun aWholeFlightBetweenTwoChecksIsOneLanding() {
        val previous = landed(start = t0 - 5 * hour)
        val hop = landed(start = t0, at = t0 + 12 * minute)
        assertEquals(listOf(AlertEvent.Landed(hop)), alertEvents(alertMemory(listOf(previous)), listOf(hop, previous), now))
    }

    @Test
    fun aQuickTurnaroundAnnouncesOnlyTheNewTakeOff() {
        // In the air at the last check; since then it landed and left again.
        val next = leg(start = t0 + 3 * hour)
        val events = alertEvents(alertMemory(listOf(flying)), listOf(next, landed()), t0 + 3 * hour + 5 * minute)
        assertEquals(listOf(AlertEvent.TookOff(next)), events)
    }

    @Test
    fun losingContactSaysNothingAndBeingHeardAgainIsTheSameFlight() {
        val lost = leg(status = LegStatus.LOST)
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(listOf(flying)), listOf(lost), t0 + 45 * minute))
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(listOf(lost)), listOf(flying), t0 + 50 * minute))
    }

    @Test
    fun aLostFlightLaterHeardOnTheGroundIsALanding() {
        val lost = leg(status = LegStatus.LOST)
        val down = landed(at = null)
        assertEquals(listOf(AlertEvent.Landed(down)), alertEvents(alertMemory(listOf(lost)), listOf(down), t0 + 2 * hour))
    }

    @Test
    fun aTouchAndGoIsNotATakeOff() {
        // The backend keeps the leg, and it reads airborne again within two minutes.
        val down = landed()
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(listOf(down)), listOf(flying), t0 + 2 * hour + 2 * minute))
    }

    @Test
    fun aNewFlightAlreadyLostSaysNothing() {
        val gone = leg(status = LegStatus.LOST)
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(emptyList()), listOf(gone), t0 + hour))
    }

    @Test
    fun oldNewsIsNotAnnounced() {
        // The phone was off: the check runs four hours after the take-off, and five after a landing.
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(emptyList()), listOf(flying), t0 + 4 * hour))
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(listOf(flying)), listOf(landed()), t0 + 2 * hour + ALERT_MAX_AGE_MS + minute))
        assertEquals(1, alertEvents(alertMemory(listOf(flying)), listOf(landed()), t0 + 2 * hour + ALERT_MAX_AGE_MS).size)
    }

    @Test
    fun noFlightsAtAllSaysNothing() {
        assertEquals(emptyList<AlertEvent>(), alertEvents(alertMemory(listOf(flying)), emptyList(), now))
        assertEquals(AlertMemory(null, null), alertMemory(emptyList()))
    }

    @Test
    fun aCheckComparesEachAircraftAndRemembersWhatItSaw() {
        val other = leg(hex = "40649f", callsign = "BAW5GU", reg = "G-EUYK")
        val before = mapOf(
            "4ca6fb" to alertMemory(listOf(flying)),
            "40649f" to alertMemory(emptyList()),
            "aaaaaa" to AlertMemory("aaaaaa-1", LegStatus.LANDED),
        )
        val down = landed()
        val step = alertStep(setOf("4ca6fb", "40649f", "3c6444"), before, mapOf("4ca6fb" to listOf(down), "40649f" to listOf(other), "3c6444" to emptyList()), now)
        assertEquals(listOf(AlertEvent.TookOff(other), AlertEvent.Landed(down)), step.events)
        assertEquals(
            mapOf(
                "3c6444" to AlertMemory(null, null),
                "40649f" to AlertMemory(other.id, LegStatus.AIRBORNE),
                "4ca6fb" to AlertMemory(down.id, LegStatus.LANDED),
            ),
            step.memory,
        )
    }

    @Test
    fun aFailedRequestKeepsWhatWasRememberedAndSaysNothing() {
        val before = mapOf("4ca6fb" to alertMemory(listOf(flying)))
        val step = alertStep(setOf("4ca6fb", "40649f"), before, mapOf("4ca6fb" to null), now)
        assertEquals(emptyList<AlertEvent>(), step.events)
        assertEquals(before, step.memory)
        // The next check that does get an answer still sees the landing.
        val down = landed()
        assertEquals(listOf(AlertEvent.Landed(down)), alertStep(setOf("4ca6fb"), step.memory, mapOf("4ca6fb" to listOf(down)), t0 + 2 * hour + minute).events)
    }

    @Test
    fun memorySurvivesBeingWrittenAndRead() {
        val memory = mapOf(
            "4ca6fb" to AlertMemory("4ca6fb-1800000000000", LegStatus.AIRBORNE),
            "40649f" to AlertMemory(null, null),
            "3c6444" to AlertMemory("3c6444-1799990000000", LegStatus.LOST),
        )
        assertEquals(memory, decodeAlertMemory(encodeAlertMemory(memory)))
        assertEquals(emptyMap<String, AlertMemory>(), decodeAlertMemory(null))
        assertEquals(emptyMap<String, AlertMemory>(), decodeAlertMemory(""))
        assertEquals("", encodeAlertMemory(emptyMap()))
    }

    @Test
    fun damagedMemoryLinesAreDropped() {
        val raw = "4ca6fb\t4ca6fb-1\tAIRBORNE\ngarbage\n40649f\t40649f-1\tFLYING\n\t\t\n3c6444\t\tLANDED"
        assertEquals(mapOf("4ca6fb" to AlertMemory("4ca6fb-1", LegStatus.AIRBORNE)), decodeAlertMemory(raw))
    }

    @Test
    fun alertsRunOnlyWhenOnWithSomethingStarredOnASkytraceBackend() {
        val one = setOf("4ca6fb")
        assertTrue(alertsWanted(true, one, DEFAULT_BASE))
        assertFalse(alertsWanted(false, one, DEFAULT_BASE))
        assertFalse(alertsWanted(true, emptySet(), DEFAULT_BASE))
        assertFalse(alertsWanted(true, one, "https://api.adsb.lol"))
    }

    @Test
    fun aRunThatCouldShowNothingAsksNothingButStaysScheduled() {
        assertEquals(AlertRun.CHECK, alertRun(wanted = true, canNotify = true))
        assertEquals(AlertRun.WAIT, alertRun(wanted = true, canNotify = false))
        assertEquals(AlertRun.STOP, alertRun(wanted = false, canNotify = true))
        assertEquals(AlertRun.STOP, alertRun(wanted = false, canNotify = false))
    }

    @Test
    fun aTakeOffReadsWithItsAirportAndTime() {
        val text = alertText(AlertEvent.TookOff(flying), utc) { "London (${it.code})" }
        assertEquals(AlertText("RYR922 (EI-DYX) took off", "From London (LHR) at 08:01"), text)
        assertEquals("At 08:01", alertText(AlertEvent.TookOff(leg(origin = null)), utc).body)
    }

    @Test
    fun aTakeOffNobodyHeardIsNotGivenATime() {
        val text = alertText(AlertEvent.TookOff(leg(takeoff = null, callsign = "")), utc)
        assertEquals("EI-DYX is in the air", text.title)
        assertEquals("First heard at 08:00, leaving LHR. The take-off itself was not heard.", text.body)
    }

    @Test
    fun aLandingReadsWithItsAirportTimeAndLength() {
        val text = alertText(AlertEvent.Landed(landed()), utc)
        assertEquals(AlertText("RYR922 (EI-DYX) landed", "At BCN at 10:00 from LHR · flew 1 h 59 min"), text)
    }

    @Test
    fun aLandingNobodyHeardSaysSo() {
        val text = alertText(AlertEvent.Landed(landed(at = null).copy(callsign = "", reg = "")), utc)
        assertEquals("4CA6FB is on the ground", text.title)
        assertEquals("At BCN. The landing itself was not heard; last heard in the air at 09:55.", text.body)
    }
}
