> **English:** [README.md](README.md)

# JavaScript ve TypeScript için Apeiron

Node.js 22 ve sonrası için Apeiron'un C ABI'si üzerinde ince bir katman ([docs/SDK.tr.md](../../docs/SDK.tr.md)); tarayıcıda çalışmaz. Kütüphaneyi [Koffi](https://koffi.dev) ile çağırır; türleri her işlemin isteğini ve sonucunu bilir.

npm'de değildir. Kütüphaneyi `cargo build --release -p apeiron-ffi-rs` ile derleyin, bu klasörde `npm install` çalıştırın, ardından klasörü bir programa `npm install /path/to/apeiron/sdk/js` ile ekleyin. `APEIRON_LIB`'i `target/release/libapeiron.so` dosyasına (macOS'ta `libapeiron.dylib`, Windows'ta `apeiron.dll`) yöneltin ya da dosyayı `index.js`'in yanına kopyalayın.

```js
import { Repository } from "apeiron";

const repo = Repository.open("/mnt/backup/apeiron");
const job = repo.start("backup", { source: "/home/ada/Documents", ref: "main" });
for await (const progress of job.watch()) console.log(progress.phase, progress.items_done);
console.log((await job.wait()).snapshot);
job.close();
repo.close();
```

Açtığınızı kapatın; dilde varsa `using` bunu yapar. Uzun bir işlem JavaScript'in yanında çalışır; `call`, okuma ve yazma ise `readFileSync` gibi dönene kadar programı bekletir. Bir sunucu bunları bir worker thread'de yapabilir.

[example.js](example.js) bütün bir programdır. Testler: `APEIRON_LIB=… npm test`. `types.d.ts` içindeki türleri `sdk/generate.py` yazar.
