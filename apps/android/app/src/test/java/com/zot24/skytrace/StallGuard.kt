package com.zot24.skytrace

import org.junit.rules.TestRule
import org.junit.runner.Description
import org.junit.runners.model.Statement
import java.util.concurrent.atomic.AtomicReference

/**
 * Fails a test that does not finish in [limitMs], its `@After` methods included, instead of letting it hold the
 * whole run until CI gives up. JUnit's own timeout moves the test to another thread, which a Robolectric test
 * cannot take: it has to run on the main thread. This rule stays on the test's thread and interrupts it.
 *
 * The failure names the test and says where every thread was, the stalled one first. An interrupt ends a wait,
 * such as a `runBlocking` or a `sleep`. A thread that spins without waiting is not ended by it: the stacks are
 * then on standard error, and the test task's own `timeout` in `build.gradle.kts` ends the run.
 */
class StallGuard(private val limitMs: Long = 180_000L) : TestRule {
    private class State(val name: String, val stacks: String? = null)

    override fun apply(base: Statement, description: Description): Statement = object : Statement() {
        override fun evaluate() {
            val tested = Thread.currentThread()
            val running = State("running")
            val state = AtomicReference(running)
            val guard = Thread({
                try {
                    Thread.sleep(limitMs)
                } catch (_: InterruptedException) {
                    return@Thread
                }
                val stalled = State("stalled", stacks(tested))
                if (!state.compareAndSet(running, stalled)) return@Thread
                System.err.println("${description.displayName} did not finish in ${limitMs / 1000} s. Threads:\n${stalled.stacks}")
                tested.interrupt()
            }, "stall guard").apply { isDaemon = true }
            guard.start()
            var thrown: Throwable? = null
            try {
                base.evaluate()
            } catch (t: Throwable) {
                thrown = t
            }
            val finished = state.compareAndSet(running, State("finished"))
            guard.interrupt()
            guard.join()
            if (finished) {
                thrown?.let { throw it }
                return
            }
            // The interrupt was sent: it must not be left for the next test to trip over.
            Thread.interrupted()
            throw AssertionError(
                "${description.displayName} did not finish in ${limitMs / 1000} s and was interrupted. Threads at that moment:\n${state.get().stacks}",
                thrown,
            )
        }
    }

    private fun stacks(first: Thread): String {
        val all = Thread.getAllStackTraces()
        val order = listOf(first) + all.keys.filter { it !== first && all[it]!!.isNotEmpty() }.sortedBy { it.name }
        return order.joinToString("\n") { thread ->
            val frames = (all[thread] ?: thread.stackTrace).take(if (thread === first) 60 else 12)
            "\"${thread.name}\" ${thread.state}\n" + frames.joinToString("\n") { "    at $it" }
        }
    }
}
