> **English:** [MOUNT.md](MOUNT.md)

# Bir Depoyu Bağlamak

> **Durum:** Linux, macOS ve Windows'ta **tamamlandı.** `apeiron mount`, bir deponun her snapshot'ını salt okunur bir klasör olarak gösterir; böylece dosyaları önce geri yüklemeden açılabilir, `grep` ile aranabilir ya da `diff` ile karşılaştırılabilir. Arkasındaki kararlar ADR-056 ve ADR-063'tür ([DECISIONS.tr.md](DECISIONS.tr.md)).

## 1. Komut

```text
$ mkdir ~/backups
$ apeiron --repo /run/media/user/disk/apeiron mount ~/backups
Mounted at /home/user/backups; press Ctrl+C or unmount it to stop
```

`apeiron mount <folder>`, depoyu boş bir klasöre bağlar ve Ctrl+C'ye ya da klasör dışarıdan çözülene kadar sunar (Linux'ta `fusermount3 -u <folder>`, macOS'ta `umount <folder>`; Windows'ta yalnızca Ctrl+C ya da penceresini kapatmak). Şifreli bir depo, her komutta olduğu gibi önce parolasını sorar.

## 2. Ne gösterir

```text
~/backups/backup/documents/latest/…
~/backups/backup/documents/2026-11-20T103000Z_3f9ae1c2/…
~/backups/sync/photos/latest/…
```

| Yol | İçerik |
| --- | --- |
| Kök ve klasörleri | Her ref adının her parçası için bir klasör: `backup/documents` ref'i `backup/documents` klasörüdür |
| Bir ref'in klasörü | `latest`, ref'in şimdi gösterdiği snapshot, ve geçmişindeki (ilk ebeveyne göre) her snapshot için UTC zamanı ve kimliğinin başıyla adlandırılmış bir klasör |
| Bir snapshot'ın klasörü | Dosyaları, klasörleri ve sembolik bağlantıları; kaydedilmiş boyutları, zamanları ve izin bitleriyle |

`apeiron/` ve `folder/` altındaki ref'ler Apeiron'un kendisine aittir ve gösterilmez. Depo bağlıyken oluşturulan ya da taşınan bir ref bir saniye içinde görünür. Her şey salt okunurdur: yazmak, yeniden adlandırmak ve silmek başarısız olur ve izin bitleri yazma bitleri olmadan gösterilir. Dosyalar ve klasörler onlara bakan kişiye aittir; çünkü yedek anında kaydedilen sahipler bu bilgisayarda olmayabilir.

### 2.1 Kopyası olmayan bir uzak depo

`apeiron mount <folder> --remote <url>`, bir uzak depoyu (bir klasör ya da bir uzak deponun aldığı herhangi bir URL, CLI.tr.md §2.2) onun kopyası olmayan bir bilgisayara bağlar; örneğin ev sunucusundaki yedeklere bakan bir dizüstü. Yalnızca uzak deponun config'i, anahtar dosyaları, indeksi ve ref'leri kullanıcının önbellek klasöründe (Linux'ta `~/.cache/apeiron/remotes/`, macOS'ta `~/Library/Caches/apeiron/remotes/`, Windows'ta `%LOCALAPPDATA%\apeiron\remotes\`) tutulur; her dosyanın içeriği açıldığında nesne nesne uzak depodan okunur; uzak depoya hiçbir şey yazılmaz. Okunan her nesne, her nesne gibi kimliğine göre denetlenir; şifreli bir uzak depo parolasını sorar. Bir sonraki bağlama önbelleği uzak deponun ref'lerine göre günceller; başka bir deponun önbelleği yeniden yapılır.

## 3. Nasıl çalışır

Bağlama yalnızca herkese açık API'yi kullanır ([API.tr.md](API.tr.md)): ref'ler, her ref'in geçmişi ve her klasörün listesi `refs`, `log` ve `list`'ten gelir; bir dosya `FileReader::read_at` ile herhangi bir konumdan okunur, böylece büyük bir dosyanın ortasından birkaç bayt okuyan bir program yalnızca gereken chunk'ları getirir. Her chunk, geri yüklemede olduğu gibi okunurken kimliğine karşı denetlenir. Bir snapshot asla değişmez; bu yüzden en son kullanılan listeler tutulur (toplam 100.000 girdi) ve sistem sayfalarını bir saat tutabilir; ref klasörleri bir saniye sonra yeniden okunur.

Dosyaların sisteme nasıl ulaştığı değişir.

### 3.1 Linux

`apeiron`, çekirdekle FUSE protokolünü konuşur. Yalnızca depoyu bağlayan kullanıcı içine bakabilir.

### 3.2 macOS

macOS'un kendi FUSE'u yoktur ama bir NFS istemcisi vardır; bu yüzden `apeiron` ona bir NFS sürüm 3 sunucusu olarak yanıt verir ve kendisini `mount_nfs` ile bağlar. Hiçbir şey kurmak gerekmez ve yönetici parolası istenmez.

Sunucu yalnızca bu bilgisayarda dinler (`127.0.0.1`, sistemin seçtiği bir port); başka kullanıcıların programları ona yine de ulaşabilir. Bu yüzden bağlamanın kökünü bir kez, bağlamanın kendisine verir: başka bir program önce davranırsa bağlama başarısız olur. Diğer her dosya, bu bağlamaya ait rastgele bir sırla başlayan bir tanıtıcıyla adlandırılır ve yöneticininkiler dışında başka bir kullanıcı adına yapılan çağrılar reddedilir. `apeiron` öldürülürse macOS bağlamayı yaklaşık bir dakika sonra kaldırır.

### 3.3 Windows

Windows'ta, bir programın verdiği dosyaları bir klasördeymiş gibi gösteren Projected File System vardır. Diğer ikisinden sakladıklarıyla ayrılır:

- Okunan bir dosya, depo çözülene kadar klasörde, diskte kalır; sonra silinir. Bu, açılan dosyalar için yer ister ve şifreli bir deponun dosyaları bu sırada orada okunabilir durumda durur. `apeiron` öldürülürse ya da elektrik kesilirse kalırlar: klasörü silip yeniden oluşturun.
- Bir ref ilerlediğinde `latest` altında okunmuş olanlar bir saniye içinde silinir, böylece yeniden okunurlar. Hâlâ açık olan bir dosya kapatılana kadar eski içeriğini korur.
- Windows bir dosyayı silmenin her yolunu sormaz; salt okunur işaretini kaldırıp dosyaya yazmaya da izin verir. Klasörde silinen ya da değiştirilen bir dosya birkaç saniye içinde eski haline döner; bu yüzden orada bir şey saklamayın. Depoya asla dokunulmaz. Oraya yeni dosya oluşturulamaz ve taşınamaz.
- Windows'un tutamadığı adlar (`: * ? " < > | \` içeren, nokta ya da boşlukla biten veya UTF-8 olmayan) dışarıda bırakılır ve yalnızca büyük küçük harfle ayrılan adların ilki gösterilir. `apeiron ls` hepsini listeler.

## 4. Sistemler

| Sistem | Gerekenler | Durum |
| --- | --- | --- |
| Linux | FUSE 3: `fusermount3`'ü veren `fuse3` paketi | Tamamlandı |
| macOS | Hiçbir şey | Tamamlandı |
| Windows | Windows 10 sürüm 1809 ya da yenisi, NTFS bir diskte bir klasör ve başta kapalı olan Projected File System özelliği; sembolik bağlantılar sürüm 2004'ten itibaren gösterilir | Tamamlandı |

Windows özelliğini bir yönetici PowerShell'de bir kez açar:

```powershell
Enable-WindowsOptionalFeature -Online -FeatureName Client-ProjFS
```

## 5. Bu işin parçası olmayanlar

| Konu | Nerede |
| --- | --- |
| Bağlı bir snapshot'a yazmak | Planlanmadı: snapshot'lar asla değişmez; bunun yerine bir klasörü yedekleyin |
| Bir eklenti uzak deposunu indeksi olmadan bağlamak | Planlanmadı: her uzak depo indeksini tutar (FORMAT.tr.md §15) |

## 6. Crate'ler ve kütüphaneler

| Crate | Görev | Durum |
| --- | --- | --- |
| `apeiron-mount` | Bağlamanın klasörleri, FUSE dosya sistemi, NFS sunucusu ve Windows tarafı | Tamamlandı |
| `apeiron-sys` | Projected File System'in sistem çağrıları | Tamamlandı |
| `apeiron-core`, `apeiron` | Yerinde açılan uzak depo: önbellek ve uzak depodan okunan nesneler (§2.1) | Tamamlandı |
| `apeiron-cli` | `apeiron mount`, `mount --remote` | Tamamlandı |

| İhtiyaç | Kütüphane | Gerekçe |
| --- | --- | --- |
| FUSE | libfuse olmadan `fuser` | Saf Rust; FUSE protokolünü kendisi konuşur ve bağlamak için yalnızca `fusermount3` ister, böylece libfuse'a karşı hiçbir şey derlenmez |
| NFS | `nfs3_server` | NFS sürüm 3 konuşur ve dosyaları bize bırakır; kimin çağırabileceğini de bize sorar |
| Projected File System | `windows-sys` | Yalnızca türleri: özelliğin kütüphanesi bir depo bağlanınca yüklenir, böylece `apeiron` özelliğin kapalı olduğu yerde de başlar |
