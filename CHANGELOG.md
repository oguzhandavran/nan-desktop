# Değişiklik günlüğü

Biçim [Keep a Changelog](https://keepachangelog.com/tr/1.1.0/), sürümler
[Semantic Versioning](https://semver.org/lang/tr/). Etiketler `vX.Y.Z` biçimindedir:
sürüm master'a birleşince `git tag -a v0.2.0 -m 'NaNDE 0.2.0' && git push origin v0.2.0`.

## [Yayınlanmadı]

## [0.3.1] - 2026-12-23

### Eklenenler
- `ext-transient-seat-v1`: uzak masaüstü sunucuları her uzak kullanıcı için kendi koltuğunu (`transient-N`) açabiliyor; bu koltuktaki wlr sanal işaretçisi kendi konumuyla çalışıyor, ana imleç kımıldamıyor. Korumalı alandaki istemciler göremez. `nan-tseat` bunu oturum içinde sınar.
- `general.xwayland` ayarı: `"satellite"` (varsayılan, HiDPI'da keskin X11 uygulamaları) veya `"off"`; ayarlar → ekran → x11 uygulamaları, çalışırken değiştirilebilir. xwayland-satellite çökünce artan beklemeyle yeniden başlatılıyor, çıkışta kapatılıyor.


## [0.3.0] - 2026-12-23

İkinci aşamanın geri kalanı: yol haritasındaki fiziksel test dışındaki bütün maddeler bitti
([docs/ROADMAP-2.md](docs/ROADMAP-2.md)). Üçüncü aşama planı [ROADMAP.md](ROADMAP.md) içinde.

### Eklenenler
- nanterm ekran kartıyla çiziyor (EGL + OpenGL ES 2): harfler tek bir dokuda, kare birkaç toplu çizimde, resimler doku olarak; görüntü yazılımla çizilenle aynı. EGL yoksa yazılımla çizer; `renderer = "software"` veya `NANTERM_RENDERER=software` bunu zorlar. `NANTERM_FRAME_STATS=1` kare sürelerini yazar.
- tools/clients.py Electron uygulamalarını da deniyor (küçük bir test uygulaması ve Obsidian); CI electron'u npm ile kuruyor.
- tools/wlcs: nande'yi Wayland uyumluluk takımına (wlcs) bağlayan modül ve CI işi; pencere yerleştirme ile sahte fare/dokunmatik henüz yok.
- `nande --headless`: monitörsüz oturum; sanal ekran GPU render düğümünde GLES ile çizilir, DRM yetkisi ve VT gerekmez.
- Dahili VNC sunucusu: yalnızca 0600 izinli Unix soketi (TCP yok), ssh tüneliyle erişilir; oturum kilitli başlar, son izleyici çıkınca yeniden kilitlenir. `nande-vnc.socket` + `nande-headless.service` ilk bağlantıda oturumu başlatır (docs/REMOTE.md).
- Çoklu koltuk: NaNDE yalnızca kendi logind koltuğunun aygıtlarını kullanır; `NANDE_DRM_DEVICE` koltuğa göre denetlenir, wl_seat adı `XDG_SEAT`'ten gelir. İkinci koltuk için greetd/PAM/systemd örnekleri (docs/MULTISEAT.md).
- Ekran klavyesi: bir harfe basılı tutunca (450 ms) aksanlı biçimleri üstünde bir şeritte açılır (a → à á â ä ã å æ, s → ş ß, i → ı î ï í …); parmağı birinin üstünde bırakmak ya da ona dokunmak onu yazar. Düzende olmayan harfler de yazılır (geçici tuş eşlemiyle; GTK ve Qt'de denendi). Betikler için `nande msg osk_down <etiket>` / `osk_up [etiket]`.
- Ekran klavyesi etkin klavye düzeninin harflerini gösteriyor (Türkçe düzende ç ş ğ ü ö ı; düzen değişince güncellenir).
- Masaüstü widget'ları: boş çalışma alanının sağ alt köşesinde ay takvimi ve sistem durumu (işlemci, bellek, disk, pil, sıcaklık, çalışma süresi); saatle ve pasaj kartıyla çakışırsa gizlenir. Ayarlar → masaüstü, `desk_widgets`.
- nanterm: bağlı harfler (`ligatures = false` ya da `NANTERM_LIGATURES=0` kapatır), renkli emoji, `font_fallback` listesi; kitty grafiklerinde dosyadan, geçici dosyadan ve paylaşılan bellekten aktarım, zlib, resim numaraları ve animasyon (`kitten icat` GIF oynatır).
- NaNDE: ilk açılışta beş sayfalık tanıtım turu (`nande msg tour` yeniden açar); `nande msg perf` kare sürelerini verir; iç içe oturum saniyede 60 kareyle sınırlı.
- Araçlar ve CI: `tools/bench.py` + `nan-probe` (kare süresi, tuştan ekrana gecikme, boşta CPU, bellek; temel değere göre), `tools/clients.py` (gerçek GTK, Qt, terminal, Firefox, XWayland istemcileri), cargo-llvm-cov kapsam raporu. Çevrim içi kılavuz: `docs/manual/` (mdBook).
- Renk körlüğü filtreleri (protanopi, döteranopi, tritanopi; düzeltme veya benzetim) ve renkleri ters çevirme, tüm ekrana: mod+ctrl+c / mod+ctrl+i, ayarlar > erişilebilirlik, `[accessibility]`.
- Büyüteç klavye odağını, metin imlecini (text-input-v3) ve panellerde seçili satırı takip eder; ekran klavyesi bir metin alanına odaklanınca kendiliğinden açılır (`osk_auto`).
- Ekran okuyucu: NaNDE panellerinin odaktaki öğesi speech-dispatcher ile okunur (mod+ctrl+r, `speech`); paneller AT-SPI üzerinden Orca'ya yayınlanır (accesskit).
- Klavyeyle tam kullanım: mod+F6 ile çubuk, masaüstü klasörü ve yan çekmeceler; bildirim merkezinde 1-9 düğmeler; yapışkan notlar ctrl+oklarla taşınır/boyutlanır; renk seçici ve ekran görüntüsü bölgesi oklarla. Denetim tablosu: docs/KEYBOARD.md. `nande msg key <tuş> [ctrl] [shift] [alt] [super]`.
- NaNDE artık kendi xdg-desktop-portal arka ucu: ekran paylaşımı (ScreenCast) PipeWire üzerinden ve NaNDE'nin kendi ekran/pencere seçicisiyle; ekran görüntüsü ve renk seçici (Screenshot), izin soruları (Access), görünüm ayarları (Settings: koyu tema, vurgu rengi) ve genel kısayollar (GlobalShortcuts: uygulama her yerde çalışan tuş ister, kullanıcı onaylar; NaNDE'nin kendi kısayolları önce gelir). xdg-desktop-portal-wlr yedek olarak kalıyor.
- Tarayıcıda sekmeyi pencereden koparıp sürükleme (xdg-toplevel-drag-v1).
- wp-color-management-v1: NaNDE ekranın sRGB olduğunu doğru bildiriyor (HDR çıkışı henüz yok).
- Görev yöneticisi sistem izleyiciye dönüştü: tab ile süreçler, süreç ağacı, GPU (DRM fdinfo ve /sys/class/drm'den, root gerekmez; süreç başına GPU yüzdesi) ve disk/ağ geçmişi grafikleri.
- Disk aracı (`nande msg disks`): sürücüler ve bölümler, SMART sağlığı (ATA ve NVMe), bağlama/ayırma, biçimlendirme. Biçimlendirme bağlı birimde reddedilir ve aygıt adının elle yazılmasını ister.
- Arşiv tarayıcısı (zip/tar/7z içinde açmadan gezinme, seçilenleri çıkarma) ve yazı tipi görüntüleyici (örnek, enter ile kurulum); dosyalarda `i`.
- Dosyalar: `*` yıldızlar, `#` etiketler, "yıldızlı" yeri; bul'da `#etiket` ve `"metin` (dosya içinde arama, `content_search = true` ile).
- Düzenleyici: LSP istemcisi (rust-analyzer, pyright/pylsp kuruluysa: hata işaretleri, ctrl+space tamamlama, F12 tanıma git; `lsp = false` kapatır) ve Rust/Python için tree-sitter renklendirme.
- Başlatıcıda global arama: birim çevirme ("10 km in mi", "100 f to c", "1 GiB to MB"), ayar öğeleri (enter o satırda açar), açık pencereler (enter oraya gider), dosya adları (ad dizininden), `?metin` ile dosya içerikleri (ripgrep) ve eklentiler: `~/.config/nande/search.d/` içindeki çalıştırılabilir dosyalar sorguyu alır, "etiket<TAB>açıklama<TAB>komut" satırları yazar.
- `theme_apps = true` artık GNOME ve KDE/Qt 6 ayarlarını da eşliyor: gsettings ile koyu renk şeması, en yakın vurgu rengi (`accent-color`) ve yazı tipi; `~/.config/kdeglobals` içinde renkler, vurgu ve yazı tipi (dosyanın diğer anahtarları korunur). İmleç teması ve boyutu zaten eşleniyordu.
- NaNDM: PAM sohbetinin tamamı: parola değiştirme soruları (mevcut / yeni / tekrar), PIN ve tek kullanımlık kod soruları, "hesap kilitlendi" ve kalan süre mesajları ekranda kalır; giriş parolası PIN ya da kod sorusuna asla gönderilmez. Güvenlik anahtarı / akıllı kart için "anahtara dokunun" uyarısı vurgulanır. Süresi dolan parola, süresi dolan hesap ve hesap kuralı reddi ayrı ayrı anlatılır.
- NaNDM: girişte klavye düzeni (F3) ve dil (F4) seçimi; oturuma XKB_DEFAULT_LAYOUT, NANDE_XKB_LAYOUT ve LANG ile aktarılır, hatırlanır. Yüksek karşıtlık (F5) ve büyük yazı (F6, setfont); speakup/espeakup açıkken ekran durgun kalır. Koltuk (XDG_SEAT) farkındalığı.
- NaNDM: `nandm --autologin on|off|status` (yalnızca çağıranın kendi hesabı ve kurulu bir oturum); NaNDE ayarlar → hesap → "giriş ekranı" satırı pkexec ile açıp kapatır.
- Belgeler: docs/nandm.md, örnek greetd PAM dosyası (u2f, pkcs11, oath), titremesiz Plymouth geçişi için plymouth-quit eki. Parolalar ve PAM yanıtları gönderildikten sonra bellekte sıfırlanır.
- Ekran kaydı menüsü (ctrl+Print): tüm ekran, sürüklenen bölge ya da odaktaki pencere; ses kaynağı masaüstü / mikrofon / yok (`record_audio`, hatırlanır). Süre sayacı barda kalır, ctrl+Print ya da bara tık durdurur.
- Ayarlar → uygulamalar → pencere kuralları: uygulama (ve isteğe bağlı başlık) için çalışma alanı, yüzen, tam ekran, her alanda ve boyut; `a` odaktaki uygulamayla başlar. Kurallara yeni `size = "100x30"` alanı (hücre olarak, ortada yüzer). Bildirimler sayfasında sessiz saatler (`dnd_from`/`dnd_to`).
- Resim görüntüleyici AVIF, HEIC, SVG, TIFF ve RAW açıyor (kurulu araçlarla: heif-convert, rsvg-convert, dcraw_emu, dwebp, magick); JPEG/PNG/WebP EXIF yönüne göre dönüyor; `i` EXIF bilgi kutusunu gösteriyor. `e` ile basit düzenleme: sürükleyerek kırpma, `[`/`]` boyut, `b`/`B` parlaklık, `c`/`C` karşıtlık, enter ile yeni adla kaydetme.
- nanterm kabuk entegrasyonu (OSC 133): biten komutun yanında ✓ / ✗ kod, ctrl+shift+z / ctrl+shift+x ile komuttan komuta atlama; bash/zsh için `shell-integration.sh`. Programların panoyu okuması (OSC 52) `clipboard_read = true` ile açılıyor. Kesirli ölçekte (1.25, 1.5…) keskin çizim (wp_fractional_scale + viewporter).
- Düzenleyicide çoklu imleç (ctrl+d sonraki eşleşme, alt+tık imleç ekle/kaldır, alt+shift+yukarı/aşağı sütun seçimi) ve girintiye göre kod katlama (F9, ctrl+shift+[ / ], shift+F9 hepsini aç). Satırı çoğaltma ctrl+shift+d'ye taşındı.
- Dosya yöneticisinde küçük resim ızgarası (`z`, freedesktop önbelleği: resim, video, PDF), çift bölme (ctrl+d: tab bölme değiştirir, F5 kopyalar, F6 taşır), dosya adı dizininden anında bulma, toplu yeniden adlandırma (işaretliyken `r`: `{name}` `{ext}` `##`) ve iki dosyayı karşılaştırma (`=`, diff).
- Paketler: Arch (`dist/aur/nan-desktop`, `nan-desktop-git`), Debian/Ubuntu (`debian/`), Fedora/COPR (`dist/rpm/nan-desktop.spec`) ve Nix flake'i (paket + NixOS modülü: `programs.nande.enable`). Hepsi `install.sh` üzerinden aynı dosyaları kurar; CI her birini derler, hiçbir yere yüklemez.
- Sürüm betiği `tools/release.sh`: notlar CHANGELOG'dan, imzalı etiket (`git tag -s`; anahtar yoksa komutu yazar), sürüm ikilileri, kaynak arşivi ve `SHA256SUMS`; `v*` etiketi itilince `release.yml` dosyaları GitHub sürümüne ekler.
- Man sayfaları: `nande.toml(5)` (config.toml'un yorumlarından üretilir) ve `nandm(8)`; sayfalar artık `docs/man/` içinde.
- Çökme raporları: bir panik `~/.local/state/nande/crashes/` altına geri izleme, sürüm, çekirdek, GPU ve son 200 günlük satırıyla rapor yazar; hiçbir şey gönderilmez.
- Fuzz testleri: yapılandırma, .desktop, uri-list, epub, kanban, notlar, hatırlatıcılar, `nande msg`, sixel/kitty ve NaNDM ayrıştırıcıları için; `cargo test` içinde sabit tohumlu döngüler, `fuzz/` altında cargo-fuzz hedefleri.
- Güvenlik incelemesi: `docs/SECURITY-REVIEW.md`; `install.sh` paketler için `DESTDIR`/`PREFIX` ile sahnelenmiş kurulum yapıyor.
- Bildirimler: satır içi yanıt (`inline-reply`: toast'taki yanıtla düğmesi bir yazı alanı açar, enter gönderir); bildirim merkezinde aynı uygulamanın bildirimleri tek grupta (enter açar, x hepsini siler); saate bağlı rahatsız etme (`dnd_from`/`dnd_to`); uygulama başına izin (`notify_block`: hiç gösterilmez, `notify_quiet`: yalnız geçmişe düşer).
- Ayarlar › ağ: VPN listesi, bağlan/kes, WireGuard .conf ve OpenVPN .ovpn içe aktarma; hotspot (ad + parola); proxy (yok/elle/otomatik PAC; environment.d, NaNDE ortamı ve gsettings).
- Wi-Fi panelinde kurumsal ağlar (802.1X): kullanıcı adı + parola, PEAP/TTLS (tab).
- Ayarlar › güç › pil ve kapak: güç profili (artık D-Bus ile), pil sağlığı ve döngü sayısı, şarj sınırı (pkexec, yeniden başlatmaya kadar), kapak/güç düğmesi davranışı (logind drop-in, pkexec).
- Ayarlar › hesap › diğer kullanıcılar: listele, ekle, sil, yönetici yap (AccountsService + polkit).
- Ayarlar › hakkında: sistem, oturum, bilgisayar, ekran kartı, smithay sürümü; "sistem raporu" panoya kopyalanır.
- Ayarlar › güvenlik ve paylaşım: firewalld/ufw aç/kapa, port aç/kapat; ssh ve samba paylaşımı aç/kapa.
- `nande msg press` artık ayarlar paneline de tuş gönderir.
- systemd kullanıcı oturumu: NaNDE ortamını D-Bus/systemd'ye aktarıp `nande-session.target`'ı (o da `graphical-session.target`'ı) başlatıyor; `WantedBy=graphical-session.target` olan servisler (barlar, uygulamacıklar) onunla açılıp kapanıyor. Oturum bitince hedef duruyor, değişkenler temizleniyor. `nande.service` (Type=notify, sd_notify READY/STOPPING) da var.
- Temiz kapanış: çıkış (`mod+shift+e`) önce uygulamalardan kapanmalarını istiyor, kapandıklarında ya da 5 saniye sonra çıkıyor; tekrar basmak hemen çıkar.
- Çizim tabletleri (`zwp_tablet_v2`): basınç, eğim, uzaklık, döndürme, kaydırıcı, tekerlek ve kalem tuşları Krita, GIMP gibi uygulamalara gider; tableti desteklemeyen uygulamalarda, NaNDE panellerinde ve kilit ekranında kalem fare gibi çalışır.
- `wlr-virtual-pointer`: wayvnc ve RustDesk gibi uzak masaüstü sunucuları fareyi gerçek fareyle aynı yoldan oynatır; sandbox içindeki uygulamalar bu protokolü görmez.
- Erişilebilirlik: yapışkan tuşlar, yavaş tuşlar, sıçrama tuşları ve fare tuşları (`[accessibility]` tablosu, ayarlar → erişilebilirlik).
- wlr-foreign-toplevel-management: waybar'ın görev çubuğu, nwg-panel ve dock'lar bütün pencereleri (başlık, uygulama, büyütülmüş/küçültülmüş/odakta/tam ekran, hangi ekranda) görüyor; tıklayınca odaklıyor, kapatıyor, küçültüp geri getiriyor, büyütüyor, tam ekran yapıyor.
- ext-workspace-v1: barlar dokuz çalışma alanını adlarıyla (workspace_names), etkin ve acil durumlarıyla görüyor; her ekran bir grup, tıklayınca o alana geçiliyor.
- ext-image-copy-capture-v1 + ext-image-capture-source-v1: bütün ekran ya da tek bir pencere (yalnızca o pencere) yakalanabiliyor; ekran kaybolursa ya da pencere kapanırsa oturum duruyor.
- Arayüz dilleri: Almanca (de), İspanyolca (es) ve Fransızca (fr) yerleşik olarak eklendi; ayarlardan seçilebilir. Çeviri dosyalarının tutarlılığını denetleyen testler ve tools/i18n-check.py eklendi; nasıl çeviri yapılacağı docs/TRANSLATING.md'de.
- `wp-security-context-v1`: Flatpak gibi yalıtılmış istemciler ayrıcalıklı protokolleri (pano yöneticisi, sanal klavye, giriş yöntemi, ekran yakalama, pencere listesi, oturum kilidi) göremez.
- `zwp_pointer_gestures_v1`: touchpad'de sıkıştırma ve basılı tutma hareketleri uygulamalara gider (tarayıcıda yakınlaştırma); 3-4 parmak kaydırma masaüstünde kalır.
- `wp-fifo-v1` ve `wp-commit-timing-v1`: oyun ve videoda kare zamanlaması; gizli çalışma alanındaki uygulamalar donmaz, yavaşlar.
- Çekmeceler: imlecin altındaki satır vurgulanır; kenar çizgisi sürüklenerek genişlik ayarlanır (`general.drawer_width`); küçültülmüş pencereler pencereler bölümünde görünür, tıklayınca geri gelir.
- `ext-session-lock-v1`: swaylock, hyprlock, gtklock gibi dış kilit ekranları. Kilit istemcisi kilidi açmadan çökerse ya da öldürülürse oturum açılmaz, NaNDE'nin kendi kilidi devralır.
- Masaüstündeki günün pasajı kartı katlanır: başlığına tıklamak kartı tek satıra indirir (başlık görünür), tekrar tıklamak açar; gövdesine tıklamak takvimi açar. Ayar: `general.daily_card`.
- Yan çekmeceler (`mod+shift+a` sol, `mod+shift+d` sağ, ya da barın iki ucundaki ◧ ◨): solda açık pencereler, dosya ağacı ve yapışkan notlar; sağda ay takvimi ve bugünün etkinlikleri, günün pasajı, yaklaşan hatırlatıcılar, kanbanın "yapılıyor" sütunu ve bildirimler. Açık çekmece pencereleri iter; başlığa tıklamak bölümü katlar, tekerlek kaydırır. `general.drawer_root` sol ağacın klasörü (varsayılan ev).

- **Saatler (`mod+z`):** dört sekme: dünya saatleri (`~/.config/nande/clocks.txt`, şehir adıyla
  eklenir, yaz saati sistemin zoneinfo'sundan), alarmlar (hatırlatıcı altyapısında "alarm:"
  satırları; her gün ya da haftanın bir günü, susturulana kadar çalar), kronometre (turlar) ve
  zamanlayıcı (25dk, 1sa30dk, 10:00; bitince çalar). Kronometre ve zamanlayıcı panel kapalıyken de
  işler. `nande msg press` artık açık saat, kanban ve hatırlatıcı panellerine de tuş gönderir.

- **Yapışkan notlar (`mod+y`):** ilk ekranın masaüstünde, pencerelerin altında renkli not
  kartları (`~/.config/nande/notes.txt`). Tıklayınca yazılır (esc bitirir), üst şeritten
  sürüklenir, ◢ köşesinden boyutlanır, ● renk değiştirir, × siler.

- **Kanban yapılacaklar (`mod+shift+t`):** `~/.config/nande/kanban.md` (her sütun `## başlık`,
  her kart `- `) sütunları; oklar/hjkl seçer, H/L kartı yan sütuna, boşluk sonraki sütuna taşır,
  J/K sıralar, `n` yeni, enter düzenle, `x` sil; kartlar fareyle sütunlar arası sürüklenir.

- **Hatırlatıcılar (`mod+r`):** kendi listesi (`~/.config/nande/reminders.txt`: tek seferlik,
  `daily`, `weekly`) ve takvim etkinlikleri tek modelde: sonu `!30m` (`!0`, `!1h`, `!1d`) ile biten
  etkinlik o kadar önce hatırlatır. Panelde `n` ile "15dk çay", "18:00 ara", "yarın 9:00 x",
  "hergün 9:00 x", "haftalık cum 17:00 x" yazılır; zamanı gelince kapatılana kadar duran bildirim
  ve ses. Takvimin gündeminde o günün hatırlatıcıları ve etkinliklerin hatırlatma süresi görünür.

- **Günün pasajı:** günlük okuma kitabı (epub, "January 1st" başlıklı; ör. The Daily Stoic)
  `~/.local/share/nande/daily.epub` ya da `general.daily_book` yolundan okunur. Günün pasajı boş
  masaüstünde saatin altında kart olarak görünür; karta tıklayınca takvim açılır, takvimde seçili
  günün tam pasajı üçüncü sütunda okunur (boşluk/tekerlek kaydırır). `general.daily = false`
  kapatır. PDF'ten dönüşmüş kitaplarda bölünmüş satırlar ve kayıp "ll" harfleri onarılır.

- **Sürükleyerek tile:** tiled bir pencere (mod+sol sürükle ya da başlık çubuğundan) başka bir
  tiled pencerenin üstüne bırakılınca onunla yer değiştirir; hedefin çerçevesi sarı ve çift
  çizgi olur. Boş yere bırakılırsa eskisi gibi yüzer.
- **Uygulamanın kare (büyüt) tuşu** çalışır: çalışma alanı monocle olur, pencere öne gelir;
  istemciye `Maximized` durumu gider, tuş "geri al"a döner.
- **Pencereler kendi boyutunu korur:** boyut sınırı (max size) ekrandan küçük olan pencereler
  kendi boyutlarında yüzer; boyutu henüz bilinmeyen diyaloglar boyutu kendileri seçer ve çerçeve
  ona oturur. Kapanan pencerenin yeri artık yalnızca elle taşındıysa hatırlanır.
- **Pencere yöneticisi:** kesirli ölçekleme (`[[output]] scale`, ekranlar paneli, wlr-output-management;
  ızgara her ekranın ölçeğinde keskin rasterize edilir, istemcilere `wp_fractional_scale`);
  `linux-drm-syncobj` (explicit sync); `tearing-control` ve VRR (`general.vrr`); VR gözlükleri için
  `drm-lease`; genel görünümde canlı pencere küçük resimleri ve sürükleyip taşıma, `alt+tab` önizlemesi.
- **Girdi:** ekran klavyesi (`mod+ctrl+k`, `nande msg osk`; pencereler yer açar), dokunmatik ekran
  olayları istemcilere `wl_touch` olarak; ekran büyüteci ve yüksek karşıtlık teması.
- **Dosya yöneticisi:** sekmeler; ağ konumları (sftp, smb, ftp, dav; `gio mount`); uygulamalara ve
  uygulamalardan sürükle-bırak; disk kullanımı görünümü; özellikler kutusu (izinler, sahip);
  kopyalama/taşımada ilerleme ve iptal.
- **Metin düzenleyici:** sekmeler, son açılanlar, bul ve değiştir, sözdizimi renklendirme, uzun satır
  kaydırma ve boşluk gösterimi.
- **nanterm:** sixel ve kitty grafik protokolüyle resim; `config.toml` (yazı tipi, renkler, geçmiş,
  kabuk, kısayollar); sekmeleri geri getirme.
- **Resim görüntüleyici ve ekran görüntüsü:** döndür/ayna, kaydet, arka plan yap, hareketli GIF,
  slayt gösterisi; ekran görüntüsüne ok, kutu, yazı ve bulanıklaştırma.
- **Ayarlar:** yazıcılar (CUPS), kullanıcı hesabı (tam ad, parola, profil resmi), kısayol düzenleyici,
  başlangıç uygulamaları, varsayılan uygulamalar, arka plan, saat dilimi ve dil; uygulama başına ses.
- **Kilit ve giriş:** fprintd ile parmak izi; kilit ekranında çalan parça, medya kontrolü ve yeni
  bildirim sayısı; NaNDM kullanıcının tam adını gösterir.
- **Varsayılan araçlar:** NaNDE oturumunda klasörler, resimler ve metin dahili dosya yöneticisi,
  görüntüleyici ve düzenleyicide açılır (`nande-mimeapps.list`; diğer masaüstleri etkilenmez).
  Uygulamaların aç/kaydet pencereleri dosya panelinde (xdg-desktop-portal FileChooser arka ucu),
  "klasörde göster" de (`org.freedesktop.FileManager1`). `nande msg files|view <yol>`, `press <tuş>`.
- **Saat paneli** boş masaüstünde tıklayınca tek satıra katlanır, tekrar tıklayınca açılır
  (`general.desk_clock`, ayarlar → masaüstü → saat paneli).
- **Masaüstü klasörü:** sol kenarda arka plana gömülü (çerçevesiz) ASCII ağaç ya da boş masaüstünün tamamında canlı kuvvet
  grafiği (`general.desk = tree | graph`, ayarlar → masaüstü; braille bağlantılar, üzerine gelince
  komşular parlar, düğüm sürüklenir); tıkla aç/kapa, çift tıkla aç, sağ tık dosya panelinde, sürükle-bırak;
  `desk_pin` pencereleri üstünden uzak tutar.
- **Bar:** bekleyen güncellemeler. **Yapılandırma:** adı değişen ayarlar uyarıyla çalışmaya devam eder.

### Değişenler
- Ayarlar > diğer kullanıcılar: bir kullanıcıyı ev klasörüyle birlikte silmek ("all") artık hesabın oturum adının da yazılmasını istiyor; ad eşleşmezse hiçbir şey silinmez.
- Klavye girdisi tek bir yoldan geçer (`Nan::key`); ekran klavyesi de panelleri ve kısayolları
  gerçek klavye gibi kullanır.
- Ekran görüntüsü ve screencopy ölçekli ekranlarda fiziksel çözünürlükte alınır.

## [0.2.0] - 2026-12-20

İkinci aşama: sağlamlık ve günlük kullanım.

### Eklenenler
- Bir panel ya da yerleşik uygulama çökerse oturum düşmüyor: panel kapanıyor,
  bildirim çıkıyor, ayrıntı `crash.log`'a yazılıyor.
- Yeniden başlatmada (`mod+shift+r`, güncelleme) açık programlar aynı çalışma
  alanında, aynı yüzen konumda geri geliyor (`session.json`).
- Düzenleyicide kaydedilmemiş metin için kurtarma dosyası
  (`~/.local/state/nande/recover/`); dosya yeniden açılınca soruluyor.
- Türkçe arayüz: `LANG` ya da `general.language` ile `tr` / `en`; kullanıcı dil
  dosyaları `~/.config/nande/lang/<kod>.toml`.
- GitHub Actions: clippy (`-D warnings`), testler, IPC fuzz testi.

### Düzeltilenler
- Fuzz düzeneği alt modül klasörlerini (editor/fold, lsp, multi) derliyor; fuzz/Cargo.lock yeni bağımlılıklarla güncel.
- tools/clients.py test oturumunun D-Bus servislerini ve FUSE bağlamalarını arkasında bırakmıyor.
- Ekran görüntüsü referansları (help, help-tr, files, editor) yenilendi; CI'da bench, coverage ve clients işleri pipewire başlıklarını kuruyor.
- Ekran klavyesi: Türkçede h tuşu "sa" gösteriyordu; artık yalnızca sözcük etiketleri çevriliyor.
- `nande msg` soketi 0600, klasörü kullanıcıya ait olmalı; `XDG_RUNTIME_DIR` yoksa `/tmp/nande-<uid>`; istek satırı 64 KiB ile sınırlı.
- Ekran yakalama: istemcinin seçtiği arabellek konumu artık sınır dışını göstermiyor.
- Görev yöneticisi, PID başka sürece geçtiyse yanlış süreci sonlandırmıyor; dosyalar panelinde `chown` `-` ile başlayan adları seçenek saymıyor.
- Çok büyük süreli hatırlatıcı/zamanlayıcı ve nanterm'de kitty'nin dev `s=`/`v=` değerleri çökertmiyor; epub üye adları unzip'e seçenek olarak gitmiyor; NaNDM greetd'den gelen dev yanıtı reddediyor.
- Tasarım v2 geri alındıktan sonra kalan derleme hataları.

## [0.1.0]

Birinci aşama: tiling pencere yöneticisi, yapılandırma, Wayland protokolleri,
bar, paneller, yerleşik uygulamaların ilk sürümleri (dosyalar, düzenleyici,
resim görüntüleyici, ayarlar, görev yöneticisi), NaNDM giriş ekranı ve nanterm.
Ayrıntı: [docs/ROADMAP-1.md](docs/ROADMAP-1.md).

[Yayınlanmadı]: https://github.com/oguzhandavran/nan-desktop/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/oguzhandavran/nan-desktop/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/oguzhandavran/nan-desktop/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/oguzhandavran/nan-desktop/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/oguzhandavran/nan-desktop/releases/tag/v0.1.0
