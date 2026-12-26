> **Türkçe:** [README.tr.md](README.tr.md)

# Apeiron for Java and Kotlin

A thin layer over the C ABI of Apeiron ([docs/SDK.md](../../docs/SDK.md)) for Java 22 and later, with the foreign function interface of Java itself; it does not run on Android. Every operation has a method with typed values, long ones give a `Job`, and each kind of error is a class, such as `ApeironException.NotFound`. Kotlin uses the same classes, and knows which values may be null.

It is not on Maven Central. Build the library with `cargo build --release -p apeiron-ffi-rs`, put the SDK into your own Maven repository with `mvn install` in this folder, then add it to a program:

```xml
<dependency>
  <groupId>io.github.efe-clk</groupId>
  <artifactId>apeiron</artifactId>
  <version>0.0.0</version>
</dependency>
```

Point `APEIRON_LIB` at `target/release/libapeiron.so` (`libapeiron.dylib` on macOS, `apeiron.dll` on Windows), and start Java with `--enable-native-access=ALL-UNNAMED`, or it warns that native code is called.

Java:

```java
try (var repo = Repository.open("/mnt/backup/apeiron");
        var job = repo.backup(new BackupOptions("/home/ada/Documents", "main").message("daily"))) {
    var done = job.watch(Duration.ofMillis(200), p -> System.out.println(p.itemsDone()));
    System.out.println(done.snapshot());
} catch (ApeironException.NotFound e) {
    System.err.println("missing: " + e.path());
}
```

Kotlin:

```kotlin
Repository.open("/mnt/backup/apeiron").use { repo ->
    repo.backup(BackupOptions("/home/ada/Documents", "main")).use { job ->
        println(job.watch(Duration.ofMillis(200)) { println(it.itemsDone()) }.snapshot())
    }
}
```

[example/Example.java](example/Example.java) is a whole program. Tests: `APEIRON_LIB=… mvn test`, with an absolute path or one from this folder. `Types.java` and `Operations.java` are written by `sdk/generate.py`.
