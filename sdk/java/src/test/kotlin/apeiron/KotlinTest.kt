package apeiron

import apeiron.Types.BackupOptions
import apeiron.Types.ListRequest
import java.nio.file.Path
import java.time.Duration
import kotlin.io.path.createDirectory
import kotlin.io.path.writeText
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.assertThrows
import org.junit.jupiter.api.io.TempDir

/** The SDK as Kotlin sees it: `use`, lambdas and values that may be null. */
class KotlinTest {
    @Test
    fun backsUpAndLists(@TempDir dir: Path) {
        val source = dir.resolve("src").createDirectory()
        source.resolve("a.txt").writeText("hello")
        Repository.init("$dir/repo").use { repo ->
            val phases = mutableListOf<Types.Phase>()
            val done = repo.backup(BackupOptions("$source", "main").message("first")).use { job ->
                job.watch(Duration.ofMillis(200)) { phases += it.phase() }
            }
            assertEquals(1L, done.files())
            assert(phases.isNotEmpty())
            // The compiler knows that a folder has no size.
            val sizes: List<Long> = repo.list(ListRequest("main")).map { it.size() ?: 0 }
            assertEquals(listOf(5L), sizes)
            assertThrows<ApeironException.NotFound> { repo.list(ListRequest("main").path("missing")) }
        }
    }
}
