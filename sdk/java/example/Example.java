// Backs up a folder into a new repository, then prints what is in it.
// Usage: java -cp <the jar and its two dependencies> Example.java <new repository> <folder>

import apeiron.Repository;
import apeiron.Types.BackupOptions;
import apeiron.Types.ListRequest;
import java.time.Duration;

public class Example {
    public static void main(String[] args) throws InterruptedException {
        try (var repo = Repository.init(args[0])) {
            try (var job = repo.backup(new BackupOptions(args[1], "main"))) {
                var done = job.watch(Duration.ofMillis(200), p -> System.out.println(p.phase() + " " + p.itemsDone()));
                System.out.println("snapshot " + done.snapshot());
            }
            repo.list(new ListRequest("main")).forEach(e -> System.out.println(e.kind() + " " + e.name()));
        }
    }
}
