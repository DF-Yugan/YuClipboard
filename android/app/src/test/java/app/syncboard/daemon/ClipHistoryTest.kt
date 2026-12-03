package app.syncboard.daemon

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class ClipHistoryTest {
    @Test
    fun records_deduplicates_and_reloads() {
        val dir = File("build/test-clip-history/${System.nanoTime()}").apply { mkdirs() }
        try {
            val file = File(dir, "history.json")
            val history = ClipHistory(file)
            history.record("first")
            history.record("second")
            history.record("first")

            val items = history.snapshot().getJSONArray("items")
            assertEquals(2, items.length())
            assertEquals("first", items.getJSONObject(0).getString("text"))

            val reopened = ClipHistory(file)
            assertEquals(2, reopened.snapshot().getJSONArray("items").length())
            assertTrue(reopened.get(reopened.snapshot().getJSONArray("items").getJSONObject(0).getLong("id")) == "first")
        } finally {
            dir.deleteRecursively()
        }
    }
}
