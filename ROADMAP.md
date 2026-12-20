# NaNDE / NaNDM yol haritası: ikinci aşama

Birinci aşama (tiling, yapılandırma, protokoller, bar, paneller, yerleşik uygulamaların
ilk sürümleri) bitti; ayrıntısı [docs/ROADMAP-1.md](docs/ROADMAP-1.md) içinde.
Bu aşamanın hedefi: NaNDE'yi başka bir masaüstüne ihtiyaç duymadan her gün, sorunsuz
kullanılabilir hâle getirmek. Yani sağlamlık, eksik günlük araçlar ve yerleşik
uygulamaların olgunlaşması.

`[x]` yapıldı, `[ ]` yapılacak. Öncelik: **P1** günlük kullanım için şart,
**P2** olması gerekir, **P3** olsa iyi olur.

---

## 1. Sağlamlık

- [x] **P1** Bir panelde ya da yerleşik uygulamada çıkan hata oturumu düşürmesin: panel kodu
  `catch_unwind` ile sarılsın, panel kapanıp bildirim gösterilsin, oturum sürsün
- [x] **P1** Yeniden başlatmada (`mod+shift+r`, güncelleme) açık uygulamalar kaybolmasın: oturum kaydı
  (hangi uygulama, hangi çalışma alanı, yüzen konumu) tutulsun, açılışta yeniden başlatılsın
- [x] **P1** Düzenleyicide kaydedilmemiş metin için kurtarma dosyası: kapanma ya da çökmede
  `~/.local/state/nande/recover/` altına yazılsın, düzenleyici açılınca sorsun
- [x] **P2** Uzun oturum testi: 24 saat açık kalınca bellek ve CPU artmasın (sızıntı ölçümü).
  `tools/soak.py`; 45 dk yerel koşu: bellek düz (−3,9 MB/sa), haftalık 5 saatlik CI koşusu `soak.yml`
- [x] **P2** Ekran görüntüsüyle regresyon testleri: iç içe oturumda paneller açılıp
  önceki görüntüyle karşılaştırılsın
- [x] **P2** GitHub Actions: her gönderimde `cargo test`, `cargo clippy`, IPC fuzz testi
- [x] **P2** Sürümleme: 0.2 sürümü, `CHANGELOG.md`, git etiketleri (etiket master birleşince atılır)
- [x] **P3** Yapılandırma göçü: bir ayarın adı değişince eski ad okunup uyarı verilsin

## 2. Pencere yöneticisi

- [x] **P2** Kesirli ölçekleme (1.25×, 1.5×), yüksek DPI ekranlar için: `[[output]] scale`, ekranlar
  paneli (`mod+p`) ve wlr-output-management (kanshi, wlr-randr). Hücre ızgarası mantıksal pikselde kalır,
  her ekranın yazı tipi kendi ölçeğinde rasterize edilir (keskin metin); istemcilere
  `wp_fractional_scale` ile tam, eskilere yukarı yuvarlanmış tamsayı ölçek gider; ekran görüntüsü ve
  screencopy fiziksel çözünürlükte
- [x] **P2** `linux-drm-syncobj` (açık senkronizasyon): NVIDIA ve yeni Mesa sürümlerinde titremesiz çizim. Çekirdek destekliyorsa açılır (`NANDE_NO_SYNCOBJ=1` kapatır); dmabuf'lar hazır olana dek commit bekletilir
- [x] **P2** `tearing-control` ve VRR: oyunlarda düşük gecikme. `general.vrr = off|on|games`; tearing ipucu alınır ve VRR'yi açar. Gerçek yırtılma (async page flip) smithay'e gelince eklenecek
- [x] **P3** Genel görünümde (`mod+g`) ve `alt+tab`'da pencere küçük resimleri, fareyle sürükleyip
  başka alana taşıma: genel görünümde her alanda 3'e kadar canlı pencere, sürükle-bırak taşır;
  `alt+tab` geniş ekranda seçili pencerenin canlı önizlemesini gösterir
- [x] **P3** `drm-lease` (VR gözlükleri): "non-desktop" bağlantılar ekran yapılmaz, kiralanmaya sunulur (Monado/SteamVR)

## 3. Günlük araçlar

- [x] **P1** Türkçe arayüz: bütün paneller, ipuçları ve bildirimler için `tr` / `en` dil dosyaları,
  `LANG`'a göre seçilsin
- [x] **P2** Güncelleme bildirimi: `checkupdates` ile barda `upd N`, tıklayınca terminalde
  `sudo pacman -Syu` (ya da `paru`)
- [x] **P2** Ekran görüntüsü düzenleme: bölge seçtikten sonra ok, kutu, yazı, bulanıklaştırma (bildirimde "düzenle", görüntüleyicide `a`)
- [x] **P2** Kısayol düzenleyici: ayarlarda kısayolları görme ve yeniden atama, çakışma uyarısı
- [x] **P2** Varsayılan uygulamalar: ayarlarda tarayıcı, e-posta, resim, video, metin için seçim (`xdg-mime`)
- [x] **P2** Duvar kâğıdı seçici: ayarlarda resim seçme, ASCII / nokta / Brian's Brain arasında geçiş
- [x] **P2** Tarih, saat ve saat dilimi; dil ve bölge ayarları (`timedatectl`, `localectl`)
- [x] **P2** Uygulama başına ses düzeyi (ses panelinde çalan uygulamalar)
- [x] **P3** Ekran büyüteci ve yüksek karşıtlık teması (erişilebilirlik)
- [x] **P3** Ekran klavyesi (dokunmatik ekranlar için): `mod+ctrl+k` / `nande msg osk`; pencereler yer açar,
  tuşlar gerçek klavye yolundan geçer (panellerde de çalışır), shift/ctrl/alt kilitlenir; dokunmatik ekran
  olayları artık istemcilere `wl_touch` olarak iletiliyor
- [x] **P3** Disk kullanımı görünümü (hangi klasör ne kadar yer kaplıyor): dosyalarda `s`

## 4. Yerleşik uygulamalar

### Metin düzenleyici
- [x] **P2** Bul ve değiştir (`ctrl+h`), tümünü değiştir
- [x] **P2** Sözdizimi renklendirme (Rust, Python, shell, TOML, Markdown, JSON)
- [x] **P2** Birden çok dosya: sekmeler, son açılanlar, başlatıcıdan dosya açma
- [x] **P3** Uzun satırları kaydırma, boşluk ve sekme gösterimi (ctrl+l, ctrl+.)

### Dosya yöneticisi
- [x] **P2** Büyük kopyalama ve taşımada ilerleme çubuğu ve iptal
- [x] **P2** Uygulamalara ve uygulamalardan sürükle-bırak (dosyayı tarayıcıya bırakmak): satırdan sürükle → `text/uri-list`; uygulamadan panele bırakılan dosyalar klasöre kopyalanır
- [x] **P2** Özellikler: izinleri ve sahibi değiştirme, klasör boyutu
- [x] **P3** Küçük resimli ızgara görünümü, sekmeler ya da çift bölme: sekmeler (`ctrl+t` aç, `ctrl+w` kapat, `ctrl+tab` /
  `ctrl+1..9` geç); pano sekmeler arasında taşınır
- [x] **P3** Ağ konumları (sftp, smb) `gio mount` ile: dosyalarda yerlerde `c` sunucuya bağlanır (şifre maskeli,
  yanlış şifre yakalanır), `⇄` ile listelenir, `u` ayırır

### Resim görüntüleyici
- [x] **P2** Döndürme ve çevirme, duvar kâğıdı yapma
- [x] **P3** Hareketli GIF, slayt gösterisi

### nanterm
- [x] **P2** Yapılandırma dosyası: font, renkler, geçmiş uzunluğu, kısayollar. Böylece
  `ctrl+tab` ve `ctrl+shift+ok` istenirse içerideki programa (vim, micro) bırakılabilir
- [x] **P2** Yeniden açılınca sekmeleri ve klasörleri geri getirme
- [x] **P3** Terminalde resim gösterme (sixel / kitty grafik protokolü): pty çıktısı süzülür, resim OSC 8 bağlı
  boş hücrelere yerleşir (kaydırmada ve geçmişte yerinde kalır); kitty'de PNG/RGB(A), parçalı gönderim, `a=q` yanıtı

### Ayarlar
- [x] **P2** Yazıcılar: ekleme, varsayılan yapma, kuyruk (CUPS): ayarlar → yazıcılar
- [x] **P2** Başlangıç uygulamaları düzenleyicisi (`autostart` listesi)
- [x] **P3** Kullanıcı hesabı: ad, parola değiştirme, profil resmi (NaNDM'de de görünsün): ayarlar → hesap; NaNDM tam adı gösterir

## 5. NaNDM ve kilit ekranı

- [x] **P2** Parmak izi (`fprintd`): kilit ekranı ve giriş için (kilit fprintd D-Bus ile, giriş pam_fprintd ile)
- [x] **P3** Kilit ekranında medya kontrolü ve okunmamış bildirim sayısı (ctrl+space, ctrl+← →)
- [x] **P3** Çoklu ekranda giriş ekranı her ekranda: NaNDM VT konsolunda çalışır, çekirdek konsolu bağlı tüm ekranlara aynalar ve NaNDM en küçük ekrana sığar (donanımda denenecek, bkz. 6)

## 6. Gerçek donanımda denenmesi gerekenler

Kodda var, gerçek oturumda henüz denenmedi. Sorun çıkanları bildir, düzelteyim:

- [ ] Tam ekran: tarayıcıda F11, mpv/YouTube tam ekran
- [ ] Ekran paylaşımı (Discord/Meet/OBS, xdg-desktop-portal-wlr)
- [ ] Boşta kalma: ekran kapanması, kilit, uyku; video açıkken engellenmesi
- [ ] Kapak kapatınca uykudan önce kilit
- [ ] Ekran tak/çıkar (HDMI) ve ekranlar panelinde çözünürlük değiştirme / geri alma
- [ ] Oyunlarda fare kilidi
- [ ] fcitx5 gibi giriş yöntemleri (kurulu değil)
- [ ] Yüzen pencereler ve fareyle taşıma/boyutlandırma
- [ ] Touchpad hareketleri (3/4 parmak)
- [ ] Medya tuşları ve OSD
- [ ] Güç menüsü (uyku, yeniden başlatma)
- [ ] Küçültülen pencereyi geri getirme
- [ ] Wifi şifreli ağa ilk bağlanma, Bluetooth yeni cihaz eşleme
- [ ] Ses çıkışını kulaklık ↔ hoparlör arasında değiştirme
- [ ] USB disk takma, bağlama, çıkarma
- [ ] Yazıcı (ayarlar → yazıcılar: ekleme, deneme sayfası)
- [ ] Parmak izi ile kilit açma ve giriş (fprintd)
- [ ] NVIDIA / yeni Mesa'da explicit sync: titreme yok mu
- [ ] VR gözlüğü kiralama (drm-lease, Monado/SteamVR)
- [ ] VRR (`vrr = "games"`): tam ekran oyunda monitörün değişken yenilemeye geçmesi
- [ ] Çoklu ekranda NaNDM giriş ekranı
- [ ] Dokunmatik ekran: dokunarak pencere seçme, ekran klavyesiyle yazma
- [ ] Yüksek DPI ekranda `scale = 1.5`: metin keskin mi, imleç ve tıklamalar doğru yerde mi
- [ ] Dosyalar → `c` ile gerçek bir sftp/smb sunucusuna bağlanma (gvfs-backends ve gvfs-fuse kurulu olmalı)
- [ ] Girişte gnome-keyring açılması, polkit şifre penceresi, gece ışığı (gamma)
- [ ] Panodaki hızlı ayarlarla wifi ve bluetooth aç/kapat
