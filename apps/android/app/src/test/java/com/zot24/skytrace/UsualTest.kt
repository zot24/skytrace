package com.zot24.skytrace

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.util.TimeZone

/** What usually leaves an airport and arrives there: habit, and worded as that. The web app words it the same way. */
class UsualTest {
    private val utc = TimeZone.getTimeZone("UTC")
    private val minute = 60_000L

    private fun fixture(name: String): String {
        var dir: File? = File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null && !File(dir, "contract/fixtures").isDirectory) dir = dir.parentFile
        return File(dir!!, "contract/fixtures/$name.json").readText()
    }

    private val board = parseBoard(fixture("v1_board_usual"), "EGLL")!!
    private val usual = board.usual!!
    private val now = org.json.JSONObject(fixture("v1_board_usual")).getLong("now_ms")

    @Test
    fun aBoardSaysWhatUsuallyLeavesApartFromWhatWasHeard() {
        assertEquals(listOf("BAW283", "RYR922", "TOM9CB"), usual.departures.map { it.callsign })
        assertEquals(listOf(3, 1), listOf(usual.departureCount, usual.arrivalCount))
        val (late, due, weekly) = usual.departures
        assertEquals(UsualRow("BAW283", late.origin, late.destination, now - 50 * minute, now - 50 * minute, 25, true, 7, 7, null), late)
        assertEquals(listOf("LHR", "JFK"), listOf(late.origin.label, late.destination!!.label))
        assertFalse(due.late)
        assertEquals(DaysSeen(2, 2), weekly.weekday)
        assertEquals(now + 40 * minute, usual.arrivals.single().leavesMs)
        // Only the flight that was heard is among the departures and in their count.
        assertEquals(1, board.departureCount)
        assertEquals(Habit(now - 35 * minute, 14), board.departures.single().habit)
        // A backend from before the lists has none, and the sheet then says nothing about them.
        assertNull(parseBoard(fixture("v1_board").replace("\"usual\"", "\"other\""), "LEBL")!!.usual)
    }

    @Test
    fun aRowSaysAboutWhenHowWideAndOnHowManyDays() {
        val (late, due, weekly) = usual.departures
        assertEquals("about 11:05", usualTime(due, utc))
        assertEquals("usually to BCN · within 25 min of that time · seen on 7 of the last 7 days", usualLine(due, false, now, utc))
        assertEquals("not heard leaving, 50 min past its usual time · usually to JFK · seen on 7 of the last 7 days", usualLine(late, false, now, utc))
        assertEquals("usually to GRO · within 25 min of that time · seen on the last 2 Tuesdays", usualLine(weekly, false, now, utc))
        assertEquals("usually from BCN · within 25 min of that time · seen on 7 of the last 7 days", usualLine(usual.arrivals.single(), true, now, utc))
        assertTrue(usualLine(late, true, now, utc).startsWith("not heard leaving LHR, 50 min past its usual time · usually from LHR"))
        assertTrue(usualLine(due.copy(destination = null), false, now, utc).startsWith("to more than one place · "))
        assertEquals("seen on 4 of the last 5 days", seenWords(due.copy(seen = 4, of = 5), utc))
        assertEquals("seen on the last day heard", seenWords(due.copy(seen = 1, of = 1), utc))
        assertEquals("seen last Tuesday", seenWords(due.copy(weekday = DaysSeen(1, 1)), utc))
        assertEquals("seen on 2 of the last 3 Tuesdays", seenWords(due.copy(weekday = DaysSeen(2, 3)), utc))
    }

    @Test
    fun aDepartureHeardSaysHowFarFromItsUsualTimeItLeft() {
        assertEquals("left 14 min after its usual time", offWords(Habit(now, 14)))
        assertEquals("left 1 h 15 min before its usual time", offWords(Habit(now, -75)))
        assertEquals("left at its usual time", offWords(Habit(now, -5)))
        assertTrue(departureRow(board.departures.single(), utc).line.endsWith(" · left 14 min after its usual time"))
    }

    @Test
    fun theListsSayWhatTheyAreAndWhyTheyAreEmpty() {
        val unheard = usual.copy(departuresHeard = false, arrivalsHeard = false)
        assertTrue("not a schedule" in usualNote(usual, false))
        assertTrue(usualNote(unheard, false).endsWith("Take-offs are not heard well here now, so a flight listed may have left already."))
        assertTrue(usualNote(unheard, true).endsWith("so one listed may be on its way already."))
        assertTrue(usualEmpty(usual, false).startsWith("No flight number is known to leave here in the next 4 hours"))
        assertTrue("two days or more" in usualEmpty(usual, true))
        assertTrue("Take-offs are not heard well here" in usualEmpty(unheard, false))
        val said = listOf(usual, unheard).flatMap { u -> listOf(true, false).flatMap { listOf(usualNote(u, it), usualEmpty(u, it)) } } +
            usual.departures.map { usualLine(it, false, now, utc) } + usual.arrivals.map { usualLine(it, true, now, utc) }
        for (text in said) assertFalse(text, Regex("delayed|cancell?ed|scheduled", RegexOption.IGNORE_CASE).containsMatchIn(text))
    }

    @Test
    fun theStatisticsSayHowOftenTheHabitHeld() {
        assertEquals(HabitTally(0, 0, 0, 0), parseStats(fixture("v1_stats"))!!.habits)
        assertNull(habitTallyText(HabitTally(0, 0, 0, 0)))
        assertEquals(
            "82% of 1,738 flights listed as usually leaving in the last 7 days left within the time given. 9% left outside it and 9% were not heard leaving.",
            habitTallyText(HabitTally(1738, 1432, 151, 155)),
        )
    }
}
