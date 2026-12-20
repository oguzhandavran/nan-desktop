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

- [ ] **P1** Bir panelde ya da yerleşik uygulamada çıkan hata oturumu düşürmesin: panel kodu
  `catch_unwind` ile sarılsın, panel kapanıp bildirim gösterilsin, oturum sürsün
- [ ] **P1** Yeniden başlatmada (`mod+shift+r`, güncelleme) açık uygulamalar kaybolmasın: oturum kaydı
  (hangi uygulama, hangi çalışma alanı, yüzen konumu) tutulsun, açılışta yeniden başlatılsın
- [ ] **P1** Düzenleyicide kaydedilmemiş metin için kurtarma dosyası: kapanma ya da çökmede
  `~/.local/state/nande/recover/` altına yazılsın, düzenleyici açılınca sorsun
- [ ] **P2** Uzun oturum testi: 24 saat açık kalınca bellek ve CPU artmasın (sızıntı ölçümü)
- [ ] **P2** Ekran görüntüsüyle regresyon testleri: iç içe oturumda paneller açılıp
  önceki görüntüyle karşılaştırılsın
- [ ] **P2** GitHub Actions: her gönderimde `cargo test`, `cargo clippy`, IPC fuzz testi
- [ ] **P2** Sürümleme: 0.2 sürümü, `CHANGELOG.md`, git etiketleri
- [ ] **P3** Yapılandırma göçü: bir ayarın adı değişince eski ad okunup uyarı verilsin

## 2. Tasarım (DESIGN.md, ikinci sürüm)

- [x] **P1** Departure Mono piksel fontu (22 px, hücre 14×28)
- [ ] **P1** Renk rampası: `VOID`, `SURFACE`, `RAISED`, `GLOW`; panel yüzeyleri
- [ ] **P1** Modal panel açıkken arkayı karartma, panel gölgesi, yuvarlak çerçeve
- [ ] **P1** Seçim: `RAISED` zemin + `ACCENT ▌` (ters renk yok); ipucu satırı sığana kadar kısalır
- [ ] **P1** Braille, yarım ve çeyrek blokların rasterleyicide prosedürel çizimi (`art.rs`)
- [ ] **P2** Braille büyük saat ve yazı (fonttan büyütülerek), boş çalışma alanı ve kilit ekranında
- [ ] **P2** Braille çözünürlüğünde üretken desen (Brian's Brain), braille cpu/bellek grafikleri
- [ ] **P2** Hava durumu braille resimleri
- [ ] **P2** Fosfor ışıması (GPU), `glow = soft | strong | off`
- [ ] **P2** Bar ve bildirimlerin yeni düzene geçmesi; tüm panellerin taranması

## 3. Pencere yöneticisi

- [ ] **P2** Kesirli ölçekleme (1.25×, 1.5×), yüksek DPI ekranlar için. NaNDE her yerde
  mantıksal piksel = fiziksel piksel varsayıyor (hücre ızgarası, yakalama, imleç); önce ölçeğin
  bu üç yerde ayrılması gerekiyor
- [ ] **P2** `linux-drm-syncobj` (açık senkronizasyon): NVIDIA ve yeni Mesa sürümlerinde titremesiz çizim
- [ ] **P2** `tearing-control` ve VRR: oyunlarda düşük gecikme
- [ ] **P3** Genel görünümde (`mod+g`) ve `alt+tab`'da pencere küçük resimleri, fareyle sürükleyip
  başka alana taşıma
- [ ] **P3** `drm-lease` (VR gözlükleri)

## 4. Günlük araçlar

- [ ] **P1** Türkçe arayüz: bütün paneller, ipuçları ve bildirimler için `tr` / `en` dil dosyaları,
  `LANG`'a göre seçilsin
- [ ] **P2** Güncelleme bildirimi: `checkupdates` ile barda `upd N`, tıklayınca terminalde
  `sudo pacman -Syu` (ya da `paru`)
- [ ] **P2** Ekran görüntüsü düzenleme: bölge seçtikten sonra ok, kutu, yazı, bulanıklaştırma
- [ ] **P2** Kısayol düzenleyici: ayarlarda kısayolları görme ve yeniden atama, çakışma uyarısı
- [ ] **P2** Varsayılan uygulamalar: ayarlarda tarayıcı, e-posta, resim, video, metin için seçim (`xdg-mime`)
- [ ] **P2** Duvar kâğıdı seçici: ayarlarda resim seçme, ASCII / nokta / Brian's Brain arasında geçiş
- [ ] **P2** Tarih, saat ve saat dilimi; dil ve bölge ayarları (`timedatectl`, `localectl`)
- [ ] **P2** Uygulama başına ses düzeyi (ses panelinde çalan uygulamalar)
- [ ] **P3** Ekran büyüteci ve yüksek karşıtlık teması (erişilebilirlik)
- [ ] **P3** Ekran klavyesi (dokunmatik ekranlar için)
- [ ] **P3** Disk kullanımı görünümü (hangi klasör ne kadar yer kaplıyor)

## 5. Yerleşik uygulamalar

### Metin düzenleyici
- [ ] **P2** Bul ve değiştir (`ctrl+h`), tümünü değiştir
- [ ] **P2** Sözdizimi renklendirme (Rust, Python, shell, TOML, Markdown, JSON)
- [ ] **P2** Birden çok dosya: sekmeler, son açılanlar, başlatıcıdan dosya açma
- [ ] **P3** Uzun satırları kaydırma, boşluk ve sekme gösterimi

### Dosya yöneticisi
- [ ] **P2** Büyük kopyalama ve taşımada ilerleme çubuğu ve iptal
- [ ] **P2** Uygulamalara ve uygulamalardan sürükle-bırak (dosyayı tarayıcıya bırakmak)
- [ ] **P2** Özellikler: izinleri ve sahibi değiştirme, klasör boyutu
- [ ] **P3** Küçük resimli ızgara görünümü, sekmeler ya da çift bölme
- [ ] **P3** Ağ konumları (sftp, smb) `gio mount` ile

### Resim görüntüleyici
- [ ] **P2** Döndürme ve çevirme, duvar kâğıdı yapma
- [ ] **P3** Hareketli GIF, slayt gösterisi

### nanterm
- [ ] **P2** Yapılandırma dosyası: font, renkler, geçmiş uzunluğu, kısayollar. Böylece
  `ctrl+tab` ve `ctrl+shift+ok` istenirse içerideki programa (vim, micro) bırakılabilir
- [ ] **P2** Yeniden açılınca sekmeleri ve klasörleri geri getirme
- [ ] **P3** Terminalde resim gösterme (sixel / kitty grafik protokolü)

### Ayarlar
- [ ] **P2** Yazıcılar: ekleme, varsayılan yapma, kuyruk (CUPS)
- [ ] **P2** Başlangıç uygulamaları düzenleyicisi (`autostart` listesi)
- [ ] **P3** Kullanıcı hesabı: ad, parola değiştirme, profil resmi (NaNDM'de de görünsün)

## 6. NaNDM ve kilit ekranı

- [ ] **P2** Parmak izi (`fprintd`): kilit ekranı ve giriş için
- [ ] **P3** Kilit ekranında medya kontrolü ve okunmamış bildirim sayısı
- [ ] **P3** Çoklu ekranda giriş ekranı her ekranda

## 7. Gerçek donanımda denenmesi gerekenler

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
- [ ] Yazıcı
- [ ] Girişte gnome-keyring açılması, polkit şifre penceresi, gece ışığı (gamma)
- [ ] Panodaki hızlı ayarlarla wifi ve bluetooth aç/kapat
