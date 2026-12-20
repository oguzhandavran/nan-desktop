# NaNDE / NaNDM yol haritası: birinci aşama (tamamlandı, arşiv)

Gerçek, her gün kullanılabilir bir masaüstü ortamında olması gerekenler.
`[x]` yapıldı, `[ ]` yapılacak. Öncelik: **P1** günlük kullanım için şart,
**P2** olması gerekir, **P3** olsa iyi olur.

---

## 1. Pencere yöneticisi (tiling)

### Yerleşim
- [x] Master–stack yerleşim, master oranı (`mod+h/l`), öne alma (`mod+space`)
- [x] Odak ve yer değiştirme (`mod+j/k`, `mod+shift+j/k`)
- [x] Yüzen pencereler, diyalogların kendiliğinden yüzmesi, fareyle taşıma/boyutlandırma
- [x] Küçültme / geri getirme
- [x] **P1** Tam ekran (`mod+shift+f`): video, oyun, sunum. İstemcinin tam ekran isteğine de uymalı
- [x] **P1** Tek pencereyi büyütme (monocle): bar kalır, diğerleri gizlenir
- [x] **P2** Başka yerleşimler: yatay yığın, ızgara, sütunlar; `mod+tab` ile geçiş
- [x] **P2** Yön tuşlarıyla odak (`mod+ok`): sol/sağ/üst/alt komşuya git (`mod+shift+ok` yer değiştirir; yüzen pencerede taşır)
- [x] **P2** Master'daki pencere sayısını değiştirme (`mod+,` / `mod+.`)
- [x] **P2** Pencereler arası boşluk (gap) ve çerçeve kalınlığı ayarı (`gap`, `border = single|double`)
- [x] **P2** Yığındaki pencerelerin boyunu tek tek değiştirme (`mod+shift+h/l`)
- [x] **P3** Kaydırmalı yerleşim (`scroll`, niri tarzı): sütunlar şeritte, ekran odağı izler; `mod+h/l`
  sütun genişliği (ekranda 1-6 sütun), çubukta `2<>1` gizli sütunlar
- [x] **P3** Sekmeli görünüm: `mod+t` tek pencere gösterir, diğerleri çerçevenin üstünde tıklanabilir sekme
  (i3 tabbed; yığılmış/stacked ayrıca yok)

### Pencere kuralları
- [x] **P1** Uygulamaya göre kural: "firefox → çalışma alanı 2", "pavucontrol → yüzer",
  "mpv → tam ekran". `app_id` ve başlığa göre eşleşmeli
- [x] **P2** Açılışta konum ve boyut hatırlama (yüzen pencereler için; uygulamaya göre, `~/.local/state/nande/floats.json`)
- [x] **P2** Acil (urgent) pencere (turuncu çerçeve, barda `!3!`, `mod+u` ile git): bildirim gönderen ya da odak isteyen pencerenin
  çalışma alanı barda vurgulanmalı
- [x] **P3** Scratchpad (`` mod+` ``): kısayolla açılıp kapanan gizli terminal veya not penceresi

### Çalışma alanları ve ekranlar
- [x] 9 çalışma alanı, pencereyi başka alana taşıma
- [x] Çoklu ekran, ekranlar arası geçiş ve pencere gönderme
- [x] **P1** Ekran tak/çıkar: HDMI takılınca yerleşimin bozulmaması, çıkarılınca
  pencerelerin kaybolmaması (gerçek donanımda denenmeli)
- [x] **P2** Ekran ayarları (`[[output]]` yapılandırması ve `wlr-randr`; ölçek ayrı madde): çözünürlük, yenileme hızı, konum, döndürme, ölçek;
  kalıcı ve kısayolla değişebilir
- [ ] **P2** Kesirli ölçekleme (1.25×, 1.5×), yüksek DPI ekranlar için. *Ertelendi:* NaNDE her yerde
  mantıksal piksel = fiziksel piksel varsayıyor (hücre ızgarası, yakalama, imleç); ölçek bütün koordinatları
  değiştirir. Şimdilik arayüz `font_size` / `mod+=` ile büyür; uygulamalar için `QT_SCALE_FACTOR`, `GDK_DPI_SCALE`
- [x] **P3** Çalışma alanlarına isim verme (`workspace_names`)
- [x] **P3** Önceki çalışma alanına dönme (`mod+backspace` ya da aynı numaraya tekrar basmak)

---

## 2. Yapılandırma

- [x] **P1** Yapılandırma dosyası: `~/.config/nande/config.toml`. Şu an her şey ortam
  değişkeni (`NANDE_*`). Kısayollar, terminal, font, renkler, autostart, kurallar,
  klavye düzeni ve touchpad buradan okunmalı
- [x] **P1** Dosya değişince canlı yeniden yükleme (oturumu yeniden başlatmadan)
- [x] **P1** Kısayolların yapılandırmadan tanımlanması; `exec` ile istenen komutu bağlama
- [x] **P1** Autostart listesi: oturum açılınca başlayan programlar
- [x] **P2** Yapılandırma hatasında çökmek yerine bildirim gösterip eski ayarla devam etmek
- [x] **P2** `nande msg` IPC komutu (`nande msg help`): betiklerden çalışma alanı değiştirme,
  pencere listesi alma, olaylara abone olma (Hyprland `hyprctl`, sway `swaymsg` gibi)
- [x] **P3** Temalar: `theme = "light"` (nan, light, amber, ice, mono) ya da rol renkleri olan bir dosya
  (`nande/data/theme.example.toml`); canlı değişir, GTK teması ve nanterm de uyar

---

## 3. Ayarlar ve sistem

### Mevcut olanlar
- [x] Wifi paneli: tarama, bağlanma, şifre, unutma, aç/kapat
- [x] Bluetooth paneli: arama, eşleşme, bağlanma, kaldırma, aç/kapat
- [x] Ses paneli: çıkış/giriş cihazı seçimi, ses seviyesi, sessiz, port
- [x] Ses, parlaklık ve medya tuşları; ekranda gösterge (OSD)
- [x] Güç menüsü: kilit, çıkış, uyku, yeniden başlat, kapat
- [x] Touchpad: dokunarak tıklama, doğal kaydırma, 3/4 parmak hareketleri

### Eksikler
- [x] **P1** Ekran kapanması ve otomatik kilit: X dakika boşta kalınca ekranı karart,
  sonra kilitle, sonra uyut. Video izlerken engellenmeli (idle inhibit)
- [x] **P1** Kapak kapanınca kilitleyip uyutma; şarj azalınca uyarı ve uyku
- [x] **P1** Klavye düzeni değiştirme (tr/us) ve bardaki gösterge
- [x] **P2** Ayarlar paneli (`mod+s`, başlatıcıda "settings"): touchpad hızı, fare hızı, klavye tekrar hızı, düzen,
  ekran zaman aşımı. Değişiklikler yapılandırma dosyasına yazılmalı
- [x] **P2** Gece ışığı (mavi ışık filtresi), saate göre (`mod+shift+b`, `[night_light]`)
- [x] **P2** Güç profilleri (performans/dengeli/tasarruf, `powerprofilesctl`; güç menüsünde)
- [x] **P2** VPN durumu ve bağlantısı (NetworkManager üzerinden; barda `vpn ad`, wifi panelinde `v`)
- [x] **P2** Mikrofon kullanımda göstergesi (barda kırmızı `mic <uygulama>`)
- [x] **P3** Disk takılınca bağlama ve bildirim (udisks); dosya yöneticisinde `⏏` yer, `u` çıkarır. `automount = false` kapatır
- [x] **P3** Yazıcı durumu: CUPS (`lpstat`), çubukta `print N`, duran yazıcı için uyarı.
  Bu makinede `lpstat` hata veriyor (CUPS istemci ayarı), gerçek yazıcıyla denenmedi

---

## 4. Wayland protokolleri

Uygulamaların düzgün çalışması için gerekenler. Şu an olanlar: compositor, xdg-shell,
xdg-decoration, xdg-activation, xdg-output, viewporter, dmabuf, shm, seat,
data-device, primary-selection.

- [x] **P1** `wlr-screencopy` / `ext-image-copy-capture`: ekran görüntüsü (`grim`)
- [x] **P1** `xdg-desktop-portal` desteği: ekran paylaşımı (Discord, Meet, OBS),
  dosya seçici. Screencopy'ye bağlı
- [x] **P1** `idle-inhibit` ve `ext-idle-notify`: video izlerken ekran kapanmasın,
  boşta kalma algılansın
- [x] **P1** `wlr-data-control`: pano yöneticileri (`cliphist`, `wl-paste --watch`)
- [x] **P1** `pointer-constraints` + `relative-pointer`: oyunlar, Blender, sanal makineler
- [x] **P1** `text-input` / `input-method`: emoji ve çok dilli giriş (fcitx5)
- [x] **P2** `wlr-layer-shell` (waybar ve fuzzel ile denendi): harici bar, başlatıcı, duvar kağıdı programları (waybar,
  fuzzel, swaybg) isteyenler için
- [x] **P2** `presentation-time` (vblank zamanıyla), `cursor-shape`, `fractional-scale` (ölçek şimdilik 1)
- [x] **P2** `keyboard-shortcuts-inhibit` (`mod+shift+Escape` geri alır): sanal makine ve uzak masaüstü kısayolları yutmasın
- [x] **P2** `ext-foreign-toplevel-list`: pencere listesi isteyen araçlar
- [x] **P2** `wlr-output-management`: `wlr-randr`, `kanshi` ile ekran ayarı
- [x] **P2** `wlr-gamma-control`: gece ışığı programları (`wlsunset`)
- [x] **P3** `xdg-dialog` (modal pencereler yüzer), `xdg-toplevel-icon`, `content-type`, `alpha-modifier`,
  `xdg-foreign`, `single-pixel-buffer`, `xdg-system-bell`, `virtual-keyboard`. Kalan: `tearing-control`,
  `linux-drm-syncobj`, `drm-lease` (VR)

---

## 5. Masaüstü parçaları

- [x] Bar: çalışma alanları, başlık, hava, cpu, bellek, pil, wifi, bluetooth, ses, saat, çalan parça, Claude Code kotası
- [x] Uygulama başlatıcı (`.desktop` dosyalarından)
- [x] Bildirim sunucusu (freedesktop), bildirim balonları
- [x] Panolar: dashboard, takvim (etkinlikli), hava durumu, kısayol yardımı
- [x] Kilit ekranı (PAM)
- [x] Duvar kağıdı: nokta ızgarası, Brian's Brain, ASCII'ye çevrilmiş resim
- [x] **P1** Ekran görüntüsü: tüm ekran, bölge seçme, pencere; `Print` tuşu, panoya kopyalama
- [x] **P1** Bildirim geçmişi ve "rahatsız etme" modu
- [x] **P1** Bildirim eylemleri (butonlar) ve tıklayınca uygulamaya geçiş
- [x] **P1** Pano geçmişi: son kopyalananlar listesi, seçip yapıştırma
- [x] **P2** Sistem tepsisi (StatusNotifierItem): Discord, Steam, Nextcloud simgeleri (barda adıyla; sol tık açar, sağ tık menü, orta tık ikincil eylem)
- [x] **P2** Pencere değiştirici (`alt+tab`, son kullanılan sırasıyla): tüm pencereler, önizleme yerine başlık listesi
- [x] **P2** Başlatıcıda (`2*3`, `~/`, `>komut`) hesap makinesi, dosya arama, komut çalıştırma, son kullanılanlar
- [x] **P2** Ekran kaydı (`wf-recorder` ile; `ctrl+Print`, masaüstü sesiyle, `~/Videos/Recordings`)
- [x] **P2** Polkit ajanı: şifre isteyen sistem işlemleri için pencere
  (şu an GUI uygulamalarında yetki istemi çıkmaz)
- [x] **P2** Secret service / anahtarlık (`gnome-keyring` başlatma; girişte PAM ile açılır), tarayıcı ve
  e-posta şifreleri için
- [x] **P3** Emoji seçici: başlatıcıda `:kalp`, kopyalar ve yazar (renkli emoji fontu tek renk çizilir)
- [x] **P3** Renk seçici (`mod+shift+x`): tıklanan pikselin `#rrggbb` değeri panoya
- [x] **P3** Medya kontrolü paneli: çalan şarkı, ileri/geri (MPRIS); barda çalan parça, açılır oynatıcı, ses görselleştirici

---

## 6. Görünüm ve tasarım dili

Tasarım kararlarını yazıya dökmek, her yeni panelin aynı kurallara uymasını sağlar.

- [x] Palet: koyu yeşil ve beyaz, tek kaynak (`desktop.rs`)
- [x] Font: VT323, keskin piksel çizimi
- [x] **P1** Tasarım kuralları belgesi (`DESIGN.md`): renk rolleri, çerçeve, boşluk,
  başlık, seçili satır, ipucu satırı, hata/uyarı rengi kuralları
- [x] **P1** Ortak panel bileşeni: tüm paneller (wifi, ses, takvim, güç…) aynı başlık,
  liste, seçim ve ipucu kodunu kullansın
- [x] **P2** GTK ve Qt temalarını palete uydurma (`theme_apps = true`; gtk.css korunur, sona `nande.css` eklenir) (koyu tema, vurgu rengi). İmleç teması yapıldı: her yerde aynı `nande` imleci
- [x] **P2** Hafif geçişler (çalışma alanı değişiminde 0.2 sn karakter süpürmesi; `animations = false` kapatır) (karakter tabanlı, abartısız)
- [x] **P2** Font boyutunu kısayolla büyütme/küçültme (`mod+-`, `mod+*`/`mod+=`, `mod+0`)
- [x] **P3** Açık tema (`theme = "light"`)

---

## 7. NaNDM (giriş ekranı)

- [x] greetd üzerinden giriş, oturum seçimi
- [x] Yanlış şifre efektleri, desen kilidi
- [ ] **P1** Desen kilidini ayarlamak: `sudo nandm --set-pattern` (senin yapman gerekiyor: deseni sen çizmelisin)
- [x] **P1** NaNDE ile aynı tasarım dili: yeşil-beyaz palet
- [x] **P2** Kullanıcı listesi (kullanıcı alanında ←/→)
- [x] **P2** Klavye düzeni göstergesi ve Caps Lock uyarısı
- [x] **P2** Kapat / yeniden başlat / uyku seçenekleri (F10/F11/F12, iki kez basınca)
- [x] **P3** Son oturumu ve kullanıcıyı hatırlama

---

## 8. Kararlılık ve dağıtım

- [x] Oturumu kapatmadan yeni sürüme geçiş (`mod+shift+r`)
- [x] **P1** Çökme anında pencereleri kaybetmemek: yeniden başlarken uygulamalar kapanıyor.
  En azından çökme kaydı ve bildirim
- [x] **P1** Kurtarma yolu: NaNDE açılmazsa TTY'ye ya da yedek oturuma düşmek
- [x] **P2** Testler: yerleşim, yapılandırma (gelen config.toml ve tüm örnek satırlar), hesap makinesi, gece ışığı, ayarlar
- [x] **P2** AUR paketi (`nan-desktop-git`; `dist/aur/PKGBUILD`, yerelde derlendi; AUR'a yükleme senin kararın)
- [x] **P2** Performans: boşta ~%2 CPU; sadece değişen hücreler yeniden çiziliyor, DRM tarafında damage
- [x] **P3** Belgeler: README (kurulum, kısayollar, temalar, betik), `config.toml` içinde tam referans,
  man sayfaları `dist/man/nande.1`, `dist/man/nanterm.1`

---

## 9. Yerleşik uygulamalar

- [x] Ekranlar (`mod+p`): çözünürlük, döndürme, yerleşim, aç/kapat; 15 sn içinde onaylanmazsa geri alır,
  onaylanınca `[[output]]` olarak config.toml'a yazar
- [x] Ayarlar (`mod+s`): touchpad, klavye, boşta kalma, görünüm, gece ışığı; config.toml'a yazar
- [x] Dosya yöneticisi (`mod+e`): yerler, önizleme, kopyala/kes/yapıştır, çöp kutusu (geri yükle `r`, kalıcı sil `d`), yeniden adlandır, filtre, alt klasörlerde arama (`f`), birlikte aç (`o`, `d` varsayılan yapar), arşiv aç/sıkıştır (`a`, bsdtar), yer imleri (`b`, GTK ile ortak), son kullanılanlar (GTK recently-used); resimler
  (png/jpg) yarım blok karakterlerle renkli önizlenir
- [x] Terminal `nanterm` (NaNDE fontu ve paleti, alacritty_terminal çekirdeği, kutu çizimi, CJK, fare, OSC 52, scrollback).
  Varsayılan terminal kitty kalır; `terminal = "nanterm"` ile seçilir
- [x] Metin görüntüleyici (dosya yöneticisinde `i`: satır numaraları, arama, `n/N`); düzenleme `e` ile `$EDITOR`
- [x] Görev yöneticisi (`ctrl+shift+esc`): süreçler, cpu/bellek, sıralama, filtre, sonlandır (TERM/KILL, onaylı)
- [x] Ayarlar uygulaması (`mod+s`) iki bölmeli: görünüm, klavye, fare ve touchpad, ekran, ses, ağ, bildirimler, güç, uygulamalar, hakkında; parlaklık, ses, güç modu, gece ışığı, rahatsız etme ve uyanık tut gibi canlı ayarlar; tab ile bölüm değişir
- [x] Yerleşik resim görüntüleyici: dosyalarda resimde `i` veya ekran görüntüsü bildiriminde "open"; klasörde ←/→, yakınlaştırma, gerçek boyut, çöpe at; GPU dokusu olarak net çizim (png, jpeg, webp, gif, bmp)
- [x] Yerleşik metin düzenleyici: dosya yöneticisinde `e` (`E` dış `$EDITOR`), `edit [YOL]` eylemi; seçim, geri al/yinele, bul, satıra git, farklı kaydet, güvenli (geçici dosya + rename) kaydetme
- [x] nanterm sekme ve bölme: `ctrl+shift+t` sekme, `ctrl+shift+e/o` yan yana / alt alta böl, `ctrl+shift+ok` odak, `ctrl+shift+alt+ok` bölücüyü taşı, `ctrl+shift+w` kapat
- [x] nanterm: `ctrl+click` bağlantı açar (OSC 8 dahil), `ctrl+shift+f` geçmişte arar, arka plandayken zil çalışma alanını acil işaretler
- [x] Çalışma alanı genel görünümü (`mod+g`): dokuz alan 3x3, pencereyi `shift+ok` ile taşı
- [x] Panellerde fare: dosyalar (tık, çift tık, tekerlek), ayarlar (değere tıkla), görevler, genel görünüm; çubukta tekerlek (ses, alanlar)
- [x] Panoda hızlı ayarlar (`mod+a`, sonra 1-5 veya tık): wifi, bluetooth, rahatsız etme, gece ışığı, uyanık tut
- [x] Kilit ekranında Caps Lock / klavye düzeni göstergesi
- [x] Sabitlenmiş pencere (`mod+shift+s`): yüzer ve her çalışma alanında görünür (resim içinde resim, müzik)
- [x] XDG autostart (`xdg_autostart = "user" | "all"`; `nande autostart all` neyin başlayacağını listeler)

---

## 10. Gerçek donanımda denenmesi gerekenler

Kodda var, gerçek oturumda henüz denenmedi:

- [ ] Tam ekran: tarayıcıda F11, mpv/YouTube tam ekran
- [ ] Ekran paylaşımı (Discord/Meet/OBS, xdg-desktop-portal-wlr)
- [ ] Boşta kalma: ekran kapanması, kilit, uyku; video açıkken engellenmesi
- [ ] Kapak kapatınca uykudan önce kilit
- [ ] Ekran tak/çıkar (HDMI)
- [ ] Oyunlarda fare kilidi
- [ ] fcitx5 gibi giriş yöntemleri (kurulu değil)

- [ ] Yüzen pencereler ve fareyle taşıma/boyutlandırma
- [ ] Touchpad hareketleri (3/4 parmak)
- [ ] Medya tuşları ve OSD
- [ ] Kilit ekranı
- [ ] Güç menüsü (uyku, yeniden başlatma)
- [ ] Küçültülen pencereyi geri getirme
- [ ] Wifi şifreli ağa ilk bağlanma, Bluetooth yeni cihaz eşleme
- [ ] Ses çıkışını kulaklık ↔ hoparlör arasında değiştirme
