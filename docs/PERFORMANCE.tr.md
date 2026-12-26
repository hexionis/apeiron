> **English:** [PERFORMANCE.md](PERFORMANCE.md)

# Performans Ölçümleri

> **Durum: Devam ediyor.** [VISION.tr.md](VISION.tr.md) hedefleri Raspberry Pi 4 için yazılmıştır. Bu sayılar çok daha güçlü bir bilgisayardan gelir; programın ne yaptığını gösterir, hedeflerin Raspberry Pi 4'te karşılandığını göstermez. O ölçüm henüz yapılmadı ([ROADMAP.tr.md](ROADMAP.tr.md) §8).

## 1. Nasıl ölçülür

```bash
cargo install --locked --path crates/apeiron-cli
scripts/measure.py ~/.cargo/bin/apeiron /bos/bir/klasor
```

Betik kendi test verisini üretir, her senaryoyu kurulu programla çalıştırır ve bir tablo yazar. Verilen klasörün içinde kendi ev klasörünü kullanır, `--big-gb` değerinin (varsayılan 10) yaklaşık üç katı boş disk ister ve klasörü silmez. `--files` küçük dosya sayısını değiştirir (varsayılan 100000).

## 2. Sonuçlar

2026-12-27'de Linux üzerinde 20 mantıksal işlemci, 16 GB bellek ve NVMe disk ile, sıkıştırılamayan ve tekilleştirilemeyen rastgele veriyle ölçüldü.

| Senaryo | Raspberry Pi 4 hedefi | Önce (0.14.0 sonrası) | Şimdi | Şimdiki en yüksek bellek |
| --- | --- | --- | --- | --- |
| 16 KiB'lık 100000 dosyanın ilk yedeği | — | 14,7 sn | 2,4 sn | 104 MiB |
| Aynı dosyaların değişmeden yedeği | 10 sn altı | 0,5 sn | 0,6 sn | 32 MiB |
| O yedeğin geçmişini okumak | 2 sn altı | 0,1 sn | 0,0 sn | 32 MiB |
| Aralarından adıyla bir dosya bulmak | 2 sn altı | 0,1 sn | 0,1 sn | 32 MiB |
| O dosyaları geri yüklemek | — | 85,5 sn | 2,7 sn | 32 MiB |
| Onları tutan depoyu denetlemek | — | 9,5 sn | 0,6 sn | 56 MiB |
| 10 GiB'lık bir dosya eklemek | 256 MiB bellek altı | 20,6 sn | 12,5 sn | 168 MiB |
| O dosyanın değişmeden yedeği | — | 0,1 sn | 0,1 sn | 33 MiB |
| O dosyayı geri yüklemek | — | 18,4 sn | 13,0 sn | 81 MiB |
| Boşta arka plan hizmeti | 50 MiB bellek altı | — | — | 12 MiB |
| 10 GiB'lık push yarıda kesildikten sonra kalanı göndermek | En çok bir paket, yaklaşık 32 MiB, iki kez | 18,3 sn | 15,0 sn | 70 MiB |

128439 gerçek kaynak dosyayla (24074 klasör, 1,8 GiB), birer çalıştırma:

| Senaryo | Önce | Şimdi |
| --- | --- | --- |
| İlk yedek | 22,0 sn | 4,9 sn |
| Değişmeden yedek | 1,1 sn | 0,9 sn |
| Her dosyayı okuyan yedek (`--reread`) | 15,6 sn | 2,7 sn |
| Her dosyanın metninde arama | 2,4 sn | 1,7 sn |
| Her şeyi geri yüklemek | 112,7 sn | 8,7 sn |
| `apeiron verify` | 2,4 sn | 0,7 sn |
| Bir klasöre ilk push | 3,3 sn | 3,1 sn |

Apeiron'un `status` komutu yoktur; vizyondaki durum sorgusunu geçmişi okumak ve `sync --dry-run` karşılar, bu yüzden tablo bu okumaları ölçer.

## 3. Ölçümlerin değiştirdikleri

| Bulgu | Değişiklik |
| --- | --- |
| Değişmemiş bir yedek her dosyayı okuyordu | Boyutu ve zamanı son snapshot'la aynı olan ve ondan eski dosya okunmaz ([CLI.tr.md](CLI.tr.md) §4); `--reread` hepsini okur |
| Durdurulan push sıfırdan başlıyordu, çünkü uzak deponun indeksi yalnızca sonda yazılıyordu | Her paketin ardından indeks gelir ve nesneler başvurduklarından sonra gönderilir ([FORMAT.tr.md](FORMAT.tr.md) §15.5) |
| Durdurulan pull sonraki çalışmada başarısız olabiliyordu, çünkü nesneleri başvurduklarından önce yazıyordu | Pull, push ile aynı sırayla yazar ([FORMAT.tr.md](FORMAT.tr.md) §15.5) |
| Aktarım bir paketin içinden devam edemez, bu yüzden vizyondaki "en çok 1 chunk" tutamaz | Hedef artık bir pakettir ([DECISIONS.tr.md](DECISIONS.tr.md) ADR-041) |
| Okuyan, sıkıştıran ve yazan tek iş parçacığıydı; ilk yedek tek işlemci kullanıyordu | Sıkıştırma birkaç iş parçacığında, sıralı tek yazıcı ([DECISIONS.tr.md](DECISIONS.tr.md) ADR-066) |
| Geri yükleme her dosyadan sonra diski bekliyordu | Linux'ta çok sayıda dosya bir kerede sabitlenir ([DECISIONS.tr.md](DECISIONS.tr.md) ADR-066) |
| `verify` her nesne için paketi yeniden açıyordu | Her paket bir kez okunur, aynı anda en çok dördü |
| Okunan her nesne için, belleği çoğu nesneden çok daha büyük yeni bir açıcı kuruluyordu | İş parçacığı başına bir tane |
| Nesne listesi, kısa bir komutun belleğinin çoğunu alıyordu | Nesne başına 56 baytlık sıralı bir liste |
| Push, bir şeyin değişip değişmediğini bilmeden uzak deponun indeksini okuyordu | Önce ref'ler karşılaştırılır ([FORMAT.tr.md](FORMAT.tr.md) §15.5) |
