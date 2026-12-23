# NaNDE / NaNDM yol haritası: üçüncü aşama

Birinci aşama (tiling, yapılandırma, protokoller, paneller) ve ikinci aşama (sağlamlık,
günlük araçlar, yerleşik uygulamaların olgunlaşması) bitti; ayrıntısı
[docs/ROADMAP-1.md](docs/ROADMAP-1.md) ve [docs/ROADMAP-2.md](docs/ROADMAP-2.md) içinde.

Bu aşamanın hedefi: NaNDE, NaNDM ve araçlarını GNOME, KDE Plasma, Sway/niri ve GDM/SDDM
ile **aynı ölçütlerle** karşılaştırılabilir hâle getirmek. Ölçütler: Wayland protokol
kapsamı, erişilebilirlik, güvenlik ve yalıtım, dağıtımlarda paketlenebilirlik, ölçülmüş
performans, belgeleme ve çeviri. Tasarım (eski görünüm) bu aşamada değişmiyor.

`[x]` yapıldı, `[ ]` yapılacak. Öncelik: **P1** endüstri standardı için şart,
**P2** olması gerekir, **P3** olsa iyi olur.

---

## 0. Gerçek donanımda denenmesi gerekenler (ikinci aşamadan)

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
- [ ] Çizim tableti: Krita/GIMP'te basınç ve eğim, tablet desteklemeyen uygulamada kalemin fare gibi çalışması
- [ ] wayvnc/RustDesk ile uzaktan fare
- [ ] Yapışkan/yavaş/sıçrama/fare tuşları gerçek klavyede
- [ ] Ayarlardaki yazan işlemler gerçek sistemde: VPN bağlan/içe aktar, hotspot, proxy, şarj sınırı, kapak ayarı, kullanıcı ekle/sil, güvenlik duvarı, ssh/samba paylaşımı; 802.1X kurumsal wifi

## 1. Platform ve Wayland protokolleri

Bugün 40'a yakın protokol var; eksikler, uygulamaların "başka masaüstünde çalışıyor,
burada çalışmıyor" dediği yerler:

- [x] **P1** `ext-session-lock-v1`: swaylock, hyprlock gibi dış kilit ekranları; kilit istemcisi
  açmadan çökerse oturum açılmaz, NaNDE'nin kendi PAM kilidi devralır; `locked` ancak tüm ekranlar
  boş çizildikten sonra gider
- [x] **P1** Kendi `xdg-desktop-portal` arka ucu (`nande-portal`): ekran paylaşımı PipeWire ile
  (pencere / ekran seçici NaNDE panelinde), ekran görüntüsü, renk seçici, `org.freedesktop.appearance`
  (koyu/açık tema, vurgu rengi), genel kısayollar (`GlobalShortcuts`). Bugün xdg-desktop-portal-wlr'a dayanıyoruz
- [x] **P1** `ext-image-copy-capture-v1` + `ext-image-capture-source-v1` (screencopy'nin yerini alan
  standart), pencere bazında yakalama ile
- [x] **P1** `wlr-foreign-toplevel-management` ve `ext-workspace-v1`: waybar, nwg-panel, dock'lar
  pencereleri ve çalışma alanlarını görsün, yönetsin
- [x] **P2** `wp-security-context-v1`: Flatpak/sandbox istemcileri ayrıcalıklı protokollere
  (screencopy, data-control, virtual-keyboard, output-management) erişemesin
- [x] **P2** `zwp_tablet_v2`: çizim tabletleri (basınç, eğim, kalem tuşları; Krita, GIMP)
- [x] **P2** `zwp_pointer_gestures_v1`: touchpad sıkıştırma/kaydırma hareketleri uygulamalara da gitsin
  (tarayıcıda yakınlaştırma), NaNDE'nin kendi hareketleriyle çakışmadan
- [ ] **P2** `wp-color-management-v1` ve HDR: HDR ekranda HDR video/oyun, SDR içerik doğru parlaklıkta;
  ICC profili ile renk kalibrasyonu
  — `wp-color-management-v1` yalnızca sRGB olarak duyuruluyor; HDR çıkış yolu yok (donanım ve smithay desteği gerekiyor)
  — kapsam dışı (kullanıcı kararı, 2026-12-23): donanım/smithay/güvenlik nedeniyle bekliyor
- [x] **P2** `wp-commit-timing-v1` ve `wp-fifo-v1`: oyun ve video için kare zamanlaması (Proton, mpv)
- [ ] **P2** Gerçek tearing (async page flip) smithay desteği gelince; şu an yalnızca VRR açılıyor
  — smithay 0.7.1'de async page flip yok, bekleniyor
  — kapsam dışı (kullanıcı kararı, 2026-12-23): donanım/smithay/güvenlik nedeniyle bekliyor
- [ ] **P2** Çoklu GPU: dizüstünde harici GPU'ya bağlı ekranlar (PRIME, kopyalayarak çizim), GPU çıkarma
  — ikinci GPU'lu donanım gerektiriyor
  — kapsam dışı (kullanıcı kararı, 2026-12-23): donanım/smithay/güvenlik nedeniyle bekliyor
- [x] **P3** `xdg-toplevel-drag-v1`: sekmeyi pencereden koparıp sürükleme (Firefox, Chromium)
- [x] **P3** `ext-transient-seat-v1` (`wlr-virtual-pointer` yapıldı): uzak masaüstü (RustDesk, wayvnc) için
  — smithay 0.7.1 + sistem libwayland yeni koltuğun global adını vermiyor; bekleniyor
  — yapıldı: koltuk başına sanal işaretçi ve klavye; uzak imleç çizilmiyor, dokunmatik yok
- [x] **P3** XWayland: HiDPI'da bulanıklığı önleyen `xwayland-satellite` seçeneği, X11 sürükle-bırak köprüsü

## 2. Erişilebilirlik

Endüstri standardı bir masaüstünün en büyük eksiği; GNOME ve KDE'nin yasal olarak da
istenen (EN 301 549, Section 508) kısmı:

  — xwayland-satellite 0.8 ölçeği kendisi yapıyor (Xft.dpi, keskin); X11 sürükle-bırak köprüsü satellite'ta yok
  — `general.xwayland` (satellite/off), denetlenen xwayland-satellite; X11↔Wayland sürükle-bırak ne smithay 0.7.1'de ne satellite'ta var (pano köprüleniyor)
- [x] **P1** Ekran okuyucu (Orca): NaNDE'nin kendi panelleri (bar, başlatıcı, ayarlar, dosyalar...)
  AT-SPI2 üzerinden erişilebilir ağaç yayınlasın; odak değişimi, seçili satır, düğme adları okunsun
- [x] **P1** Klavyeyle tam kullanım denetimi: her panelin her işlevi fare olmadan erişilebilir mi
  (otomatik test: her panel için klavye yolu listesi)
- [x] **P2** Yapışkan tuşlar, yavaş tuşlar, sıçrama tuşları (xkb erişilebilirlik özellikleri), fare tuşları
- [x] **P2** Ekran klavyesi: giriş alanına odaklanınca kendiliğinden açılma (`text-input-v3`), klavye
  düzenine göre tuş etiketleri (bugün ABD düzeni), uzun basışta aksanlı harfler
  — kendiliğinden açılma (`osk_auto`), etkin düzenin etiketleri, uzun basışta aksan şeridi (düzende olmayan harf geçici tuş eşlemiyle yazılır)
- [x] **P2** Renk körlüğü filtreleri (protanopi, döteranopi, tritanopi) ve renkleri ters çevirme
- [x] **P3** Büyüteçte odağı ve metin imlecini takip etme

## 3. NaNDE kabuğu

- [x] **P1** systemd kullanıcı oturumu entegrasyonu: `graphical-session.target`, `nande.service`,
  ortam değişkenlerinin `dbus-update-activation-environment` ile aktarılması, temiz kapanış
- [x] **P1** Bildirimler: eylemli ve satır içi yanıtlı bildirimler (`inline-reply`), bildirim gruplama,
  rahatsız etme modu zamanlaması, uygulama başına izin
- [x] **P2** Ayarlar ile GTK 4/libadwaita ve Qt 6 temalarının tam eşlenmesi (vurgu rengi, yazı tipi,
  imleç teması ve boyutu, `gsettings` + `kdeglobals`)
- [x] **P2** Global arama (başlatıcıdan): dosya içerikleri (yerel dizin), ayarlar sayfaları, hesap makinesi
  ve birim çevirme, pencereler; eklenti arayüzü
- [x] **P2** Pencere kuralları arayüzü (ayarlar içinden): uygulama → çalışma alanı, yüzen, boyut
- [x] **P2** Ekran kaydı arayüzü: bölge / pencere, ses (PipeWire), süre sayacı, bar göstergesi
- [x] **P3** Pencere gruplama (sekmeli kaplar) ve kaydırmalı (scrolling) yerleşim seçeneği — `scroll` yerleşimi ve monocle sekmeleri (mod+t: çalışma alanı sekmeli kap olur, sekmeye tıklamak öne getirir); çalışma alanı içinde ayrı alt gruplar yok
- [x] **P3** Masaüstü widget'ları (saat, takvim, sistem durumu) arka plan katmanında

## 4. NaNDM (giriş yöneticisi)

GDM/SDDM ile karşılaştırınca eksikler:

- [x] **P1** PAM sohbetinin tamamı: süresi dolan parolayı girişte değiştirme, "hesap kilitlendi" ve
  kalan deneme mesajları, OTP/2FA (pam_oath, pam_u2f) soruları
  (greetd 0.10 `pam_chauthtok` çağırmıyor: yerel hesapta süresi dolan parola için nandm yalnızca ne yapılacağını anlatır; SSSD gibi kimlik doğrulama içinde soran yığınlarda değişim çalışır)
- [x] **P1** Girişte klavye düzeni ve dil seçimi; seçilen oturuma aktarılması
- [x] **P2** Erişilebilirlik: yüksek karşıtlık, büyük yazı, ekran okuyucu ile giriş (speakup/espeakup)
- [ ] **P2** Otomatik giriş ve misafir oturumu ayarı (NaNDE ayarlarından, polkit ile) — otomatik giriş yapıldı (`nandm --autologin`, ayarlar → hesap); misafir oturumu parolasız bir PAM kuralı gerektirdiği için yalnızca belgelendi (docs/nandm.md)
  — kapsam dışı (kullanıcı kararı, 2026-12-23): donanım/smithay/güvenlik nedeniyle bekliyor
- [x] **P2** Akıllı kart / YubiKey ile giriş (pam_pkcs11, pam_u2f)
- [x] **P2** Plymouth'tan titremesiz geçiş, HiDPI konsolda yazı boyutu
- [x] **P3** Çoklu koltuk (multi-seat, logind seat'leri) ve uzaktan giriş (XDMCP yerine RDP: gnome-remote-desktop benzeri)
  — koltuk ayrımı ve `nande --headless` + VNC (yalnızca Unix soketi, ssh tüneli, kilitli başlar); RDP yerine VNC, ikinci koltuk donanımda denenmedi

## 5. Araçlar ve yerleşik uygulamalar

### Dosya yöneticisi
- [x] **P2** Küçük resimli ızgara görünümü ve çift bölme (sekmeler yapıldı); küçük resim önbelleği
  (`~/.cache/thumbnails`, freedesktop spec, video ve PDF için de)
- [x] **P2** Arama dizini (dosya adları anında, içerik isteğe bağlı), etiketler / yıldızlı dosyalar
- [x] **P3** Toplu yeniden adlandırma, dosya karşılaştırma

### Metin düzenleyici
- [x] **P2** LSP istemcisi (tanıma git, tamamlama, hata altı çizgileri; rust-analyzer, pyright; altı çizgi yerine kırmızı/amber zemin, gerçek sunucularla henüz denenmedi)
- [x] **P2** Çoklu imleç ve sütun seçimi, kod katlama
- [x] **P3** tree-sitter tabanlı sözdizimi renklendirme (Rust ve Python; diğer diller eski ayrıştırıcıda)

### nanterm
- [x] **P1** Kesirli ölçekte keskin çizim (`wp_fractional_scale` + viewporter; bugün 1× çizip büyütülüyor)
- [x] **P2** Kabuk entegrasyonu (OSC 133: komut sınırları, çıkış kodu, komuttan komuta atlama), OSC 52 pano
- [x] **P2** Bağlı harfler (ligatures) ve yazı tipi geri düşüşü (emoji, CJK), GPU ile çizim
  — bağlı harfler, renkli emoji ve CJK geri düşüşü yapıldı; GPU ile çizim (EGL + GLES2, yazılım yedek) yapıldı
- [x] **P3** Kitty grafik protokolünde dosyadan/paylaşılan bellekten aktarım ve animasyon

### Resim görüntüleyici
- [x] **P2** WebP, AVIF, HEIC, SVG, RAW biçimleri; EXIF yönü ve bilgileri
- [x] **P3** Basit düzenleme: kırpma, boyutlandırma, parlaklık/karşıtlık

### Ayarlar
- [x] **P1** Ağ: VPN (WireGuard, OpenVPN, NetworkManager üzerinden), hotspot, proxy, 802.1X kurumsal wifi
- [x] **P2** Güç: güç profilleri (power-profiles-daemon), pil sağlığı ve şarj sınırı, kapak/düğme davranışı
- [x] **P2** Kullanıcılar: yeni kullanıcı ekleme/silme, yönetici yapma (AccountsService, polkit)
- [x] **P2** Hakkında sayfası: donanım, sürümler, sistem raporu kopyalama (hata bildirimi için)
- [x] **P3** Güvenlik duvarı (firewalld/ufw), paylaşım (dosya paylaşımı, uzak masaüstü)

### Yeni araçlar
- [x] **P2** Sistem izleyici: süreç ağacı, GPU kullanımı, disk/ağ geçmişi grafikleri (görev yöneticisinin büyüğü)
- [x] **P2** Disk aracı: bölümler, biçimlendirme, SMART durumu (UDisks2)
- [x] **P3** Arşiv yöneticisi arayüzü (bugün dosyalarda paketle/aç var), yazı tipi görüntüleyici

## 6. Kalite, güvenlik, dağıtım

- [x] **P1** Paketler: Arch (PKGBUILD/AUR), Debian/Ubuntu (.deb), Fedora (RPM spec, COPR), Nix flake;
  CI'da her biri için derleme
- [x] **P1** İmzalı sürümler: imzalı git etiketleri, sürüm notları CHANGELOG'dan otomatik, ikili dosyalar
  için sağlama toplamları
- [x] **P1** Performans ölçümleri CI'da: kare süresi, girdi gecikmesi (tuştan ekrana), boşta CPU,
  bellek; eşik aşılınca CI kırmızı
- [x] **P1** Güvenlik incelemesi: `unsafe` blokların denetimi, IPC soketi izinleri, polkit eylemleri,
  dışarıdan gelen veri ayrıştırıcıları için fuzz testleri (yapılandırma, .desktop, sixel/kitty, uri-list)
- [x] **P2** Kullanıcı belgeleri: man sayfaları (`nande(1)`, `nande.toml(5)`, `nandm(8)`, `nanterm(1)`),
  çevrim içi kılavuz, ilk açılışta tanıtım turu
- [x] **P2** Çeviri altyapısı: gettext/PO ya da Fluent, Weblate gibi bir platform, en az 5 dil
- [x] **P2** Kod kapsamı raporu ve entegrasyon testleri: gerçek istemcilerle (GTK, Qt, Electron, Firefox,
  XWayland) protokol testleri, `wlcs` (Wayland conformance suite)
  — kapsam (cargo-llvm-cov), gerçek istemciler (GTK, Qt, Electron, terminaller, Firefox, XWayland) ve wlcs işi CI'da; wlcs için pencere yerleştirme ve sahte fare/dokunmatik eksik
- [x] **P3** Çökme raporlama: geri izleme ve sistem bilgisiyle yerel rapor, isteğe bağlı gönderim
