> **English:** [README.md](README.md)

# Go için Apeiron

Apeiron'un C ABI'si üzerinde cgo ile ince bir katman ([docs/SDK.tr.md](../../docs/SDK.tr.md)); bu yüzden bir C derleyicisi ister. Her işlemin tipli bir yöntemi vardır, uzun olanlar bir `Job` verir; `errors.Is(err, apeiron.ErrNotFound)` hatanın türünü sorar.

Bu deponun bir kopyasından kullanılır, çünkü C başlık dosyasını oradan okur. Bir programın `go.mod` dosyasında:

```
require github.com/efe-clk/apeiron/sdk/go v0.0.0
replace github.com/efe-clk/apeiron/sdk/go => /path/to/apeiron/sdk/go
```

Kütüphaneyi `cargo build --release -p apeiron-ffi-rs` ile derleyin, ardından derlerken ve çalıştırırken yerini söyleyin:

```bash
CGO_LDFLAGS="-L/path/to/apeiron/target/release" LD_LIBRARY_PATH=/path/to/apeiron/target/release go run .
```

macOS'ta ikinci değişken `DYLD_LIBRARY_PATH`'tir. Windows'ta `apeiron.dll`'i tek başına bir klasöre kopyalayın ve o klasörü `-L` ile `PATH`'e verin: yanında dururken bağlayıcı, başka bir derleyici için olan statik kütüphaneyi alır.

[example/main.go](example/main.go) bütün bir programdır. Testler: bu klasörde, aynı değişkenlerle `go test ./...`. `types.go` içindeki türleri `sdk/generate.py` yazar.
