> **English:** [README.md](README.md)

# Java ve Kotlin için Apeiron

Java 22 ve sonrası için, Apeiron'un C ABI'si üzerinde Java'nın kendi yabancı işlev arayüzünü kullanan ince bir katman ([docs/SDK.tr.md](../../docs/SDK.tr.md)); Android'de çalışmaz. Her işlemin tipli değerleri olan bir yöntemi vardır, uzun olanlar bir `Job` verir; her hata türü `ApeironException.NotFound` gibi bir sınıftır. Kotlin aynı sınıfları kullanır ve hangi değerlerin boş olabileceğini bilir.

Maven Central'da değildir. Kütüphaneyi `cargo build --release -p apeiron-ffi-rs` ile derleyin, bu klasörde `mvn install` ile SDK'yı kendi Maven deponuza koyun, ardından bir programa ekleyin:

```xml
<dependency>
  <groupId>io.github.efe-clk</groupId>
  <artifactId>apeiron</artifactId>
  <version>0.0.0</version>
</dependency>
```

`APEIRON_LIB`'i `target/release/libapeiron.so` dosyasına (macOS'ta `libapeiron.dylib`, Windows'ta `apeiron.dll`) yöneltin ve Java'yı `--enable-native-access=ALL-UNNAMED` ile başlatın; yoksa yerel kod çağrıldığını söyleyen bir uyarı verir.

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

[example/Example.java](example/Example.java) bütün bir programdır. Testler: mutlak ya da bu klasöre göre bir yolla `APEIRON_LIB=… mvn test`. `Types.java` ile `Operations.java`'yı `sdk/generate.py` yazar.
