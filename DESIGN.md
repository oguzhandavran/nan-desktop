# NaNDE tasarım sistemi

NaNDE bir fosfor terminali gibi görünür, ama özenle basılmış bir kitap gibi
okunur. Karakter ızgarası ve yeşil fosfor kimliğimizdir; profesyonellik
düzenden, ritimden ve azdan gelir. Sanat, ızgaranın sınırları içinde en yüksek
çözünürlüğe ulaşmaktan gelir.

Üç ilke:

1. **Izgara kutsaldır.** Her şey hücreye oturur. Ama bir hücre tek bir piksel
   değildir: yarım bloklarla 1×2, braille ile 2×4 alt piksel çizilir.
2. **Sessiz arayüz, canlı içerik.** Çerçeveler, etiketler ve ipuçları geri
   çekilir; veri, sanat ve odaktaki şey öne çıkar. Vurgu rengi bir ekranda azdır.
3. **Boşluk yoktur, nefes vardır.** Boş bir yüzey ya veriyle ya sanatla
   doldurulur, ama her zaman düzenli kenar boşlukları ve ritimle.

Kod tarafında: renkler `nande/src/desktop.rs`, panel parçaları `nande/src/ui.rs`,
yüksek çözünürlüklü çizim (braille, yarım blok) `nande/src/art.rs`.

---

## 1. Tipografi

- **Font: Departure Mono**, 22 px (`~/.local/share/fonts/DepartureMono-Regular.otf`).
  Her font pikseli 2×2 ekran pikseli, hücre 14×28. Yumuşatma yok. Yoksa VT323 24 px,
  o da yoksa vektör mono 16 px.
- Tek font, tek boyut. Hiyerarşi boyutla değil **renk, büyük harf ve boşlukla** kurulur.
- Seviyeler:

| Seviye | Biçim | Örnek |
|---|---|---|
| başlık | küçük harf, `TEXT` | `files` |
| bölüm etiketi | BÜYÜK HARF, `FAINT` | `PLACES` |
| içerik | `TEXT` | dosya adı |
| ikincil | `SUBTLE` | boyut, tarih |
| ipucu | tuş `ACCENT`, açıklama `FAINT` | `enter open` |

- Büyük yazı (saat, başlık sanatı) fontun kendisinden braille ile büyütülerek çizilir
  (`art::big_text`): pürüzsüz, yüksek çözünürlüklü, aynı fontun karakteri.
- Sayılar sağa hizalı ve sabit genişlikte (`{:>3}%`).

## 2. Renk

Tek tonlu bir fosfor rampası (yeşil, ~145°) ve anlam taşıyan dört renk.

| Rol | Sabit | Değer | Kullanım |
|---|---|---|---|
| boşluk | `VOID` | #030605 | masaüstü zemini |
| yüzey | `SURFACE` | #08110c | panel gövdesi |
| yükseltilmiş | `RAISED` | #0f1d15 | seçili satır, girdi alanı, tuş çipleri |
| çizgi | `LINE` | #1d3a27 | çerçeve, ayırıcı, ızgara noktaları |
| soluk | `FAINT` | #2f553b | bölüm etiketi, kapalı/boş olan |
| ikincil | `SUBTLE` | #6f9a7d | etiket, gösterge, ikincil bilgi |
| metin | `TEXT` | #e8f0ea | asıl içerik |
| vurgu | `ACCENT` | #33dd66 | odaktaki/etkin olan tek şey |
| parlak | `GLOW` | #8dffb0 | vurgunun en parlak noktası (imleç, saat segmenti) |
| başarı | `GREEN` | #5fc97e | açık, tamamlandı |
| uyarı | `ORANGE` | #ffa657 | dikkat: zayıf sinyal, sessiz, rahatsız etme |
| hata | `RED` | #ff6b6b | hata, kritik pil, geri dönüşsüz eylem |
| bilgi | `BLUE` | #6ab0f3 | bağlantı, nötr bilgi |

Kurallar:

- Bir ekranda vurgu az olur. "Bu şu an etkin olan şey mi?" sorusuna evet değilse yeşil değildir.
  Klasörler, başlıklar, etiketler vurgu almaz.
- Kırmızı ve turuncu sadece anlam taşırken kullanılır, süs için asla.
- Temalar (`light`, `amber`, `ice`, `mono`) aynı rolleri kendi rampasıyla doldurur.

## 3. Derinlik

Üç katman, gölgesiz ama ayırt edilebilir:

1. **Masaüstü** (`VOID`): ızgara noktaları, sanat, pencereler.
2. **Örtü:** bir modal panel açıkken arkadaki her şey %55 karartılır.
3. **Panel** (`SURFACE`): çerçeveli, dolu gövde. Sağında ve altında bir hücrelik
   koyu gölge (`VOID` üstüne yarım blok `▐ ▄`).

## 4. Panel anatomisi

```
╭─ files ──────────────────────────────── 14 items ─╮   çerçeve LINE, köşeler yuvarlak
│                                                   │   başlıktan sonra bir boş satır
│  PLACES          ~/nan                            │   bölüm etiketi FAINT, BÜYÜK HARF
│  home          ▌ nandm/              19 dec 23:50 │   seçili: RAISED zemin + ACCENT ▌
│  desktop         docs/               20 dec 11:33 │
│                                                   │
│  enter open  ← up  space mark  /  filter      …   │   ipucu: tuş ACCENT, açıklama FAINT
╰───────────────────────────────────────────────────╯▐
 ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀  gölge
```

- `ui::open` hepsini çizer: örtü, gölge, yüzey, yuvarlak çerçeve, başlık, sağ üstte bağlam.
- **İç boşluk:** yatayda 2 hücre, dikeyde 1 satır. Sütunlar arasında 2 hücre ya da `│`.
- **Başlık:** üst çerçevede `─ başlık ─`, küçük harf, `TEXT`. Sağ üstte bağlam (`SUBTLE`):
  sayı, saat, yol.
- **Seçili satır:** satırın tamamı `RAISED`, solda `ACCENT` `▌`, metin `TEXT`.
  Ters renk (beyaz zemin) kullanılmaz.
- **İpucu satırı:** panelin içinde, son satırda. `tuş açıklama` çiftleri, aralarında iki boşluk.
  Sığmayanlar önem sırasına göre düşer, sonunda `…`. Her panelde `esc` kapatır.
- **Durum satırı:** ipucunun üstünde. Sürüyor `SUBTLE` + dönen `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏`, başarı `GREEN`,
  hata `RED`, 8 sn sonra kaybolur.
- **Girdi alanı:** `RAISED` zemin, imleç `GLOW` blok.
- **Durum işaretleri:** açık `●`, kapalı `○`, aç `›`, tamam `✓`, hata `✕`.
- **Boş liste** ne yapılacağını söyler: `no networks · r to scan`.
- Panel klavyeyi alır; kendi kısayolu tekrar basılınca kapanır.

## 5. Bar

- Tek satır, `SURFACE` zemin, altında `LINE` ince çizgi yok: bar ekranın üstüne yapışık.
- Sol: `nan`, çalışma alanları (etkin `ACCENT` zemin çip, dolu `TEXT`, boş `FAINT`), yerleşim simgesi,
  küçültülmüş pencereler.
- Orta: odaklı pencerenin başlığı, `SUBTLE`.
- Sağ: göstergeler `SUBTLE`, değeri `TEXT`; uyarıda `ORANGE`/`RED`. Gruplar arasında `·`.
  En sağda saat `TEXT`.
- Her gösterge tıklanınca kendi panelini açar; tekerlek değeri değiştirir.
- Kısaltma yok (`bluetooth`, `wifi`, `vol`). Dar gelince önce önemsiz parçalar düşer.

## 6. Sanat

Boş kalan her yüzey sanatla dolar; sanat ızgaranın en yüksek çözünürlüğünde çizilir.

- **Çözünürlük araçları** (`art.rs`):
  - braille `⠁…⣿`: hücre başına 2×4 nokta, tek renk; çizgi, eğri, grafik, büyük yazı.
  - yarım blok `▀ ▄`: hücre başına 1×2 renkli piksel; fotoğraf, duvar kâğıdı, önizleme.
  - çeyrek blok `▖▗▘▝`: kenar yumuşatma.
  - Bu karakterler fonttan değil, rasterleyicide **prosedürel** çizilir: her boyutta piksel kusursuz.
- **Boş çalışma alanı:** braille büyük saat, tarih, hava ve canlı bir üretken desen
  (Brian's Brain ya da akış alanı) braille çözünürlüğünde.
- **Kilit ekranı:** büyük braille saat, desenin yavaşlatılmış hâli.
- **Grafikler:** cpu, bellek, ağ geçmişi braille alan grafikleri; tek satırlık `▁▂▃▄▅▆▇█` yalnızca
  çok dar yerde.
- **Hava durumu:** gökyüzü durumu braille resim, sıcaklık büyük yazı.
- **Resimler:** dosya önizlemesi ve duvar kâğıdı yarım blok renkli; tam görünüm GPU dokusu.
- Sanat `FAINT`–`SUBTLE` arasında kalır, `ACCENT` ve `GLOW` sadece odak noktasında (saat segmenti,
  canlı hücre). İçerikle yarışmaz.

## 7. Işık ve hareket

- **Fosfor ışıması** (`glow = "soft"` varsayılan, `"strong"`, `"off"`): GPU'da, parlak piksellerin
  çevresine hafif yayılım. `strong` tarama çizgisi ve kenar karartması ekler.
- **Hareket:** kısa ve amaçlı. Panel açılışı 120 ms satır süpürmesi; çalışma alanı geçişi 200 ms
  karakter süpürmesi. `animations = false` hepsini kapatır.
- Yanıp sönme yok; imleç sabit.

## 8. Metin dili

- Arayüz küçük harf (`wifi on`), İngilizce; Türkçe çeviri `tr` dil dosyasıyla (yol haritası).
- Uygulama adları ve kullanıcı verisi olduğu gibi kalır.
- Eylem fiille başlar: `scan`, `connect`, `forget`.

## 9. Bildirimler

- Sağ üstte, `SURFACE` gövde ve gölgeyle, en yenisi üstte, en fazla 5.
- Sol kenarda anlam rengi `▌`: normal `LINE`, kritik `RED`. Kritik olanlar süresiz.
- Eylem düğmeleri `RAISED` çip; ilerleme braille çubuk.
- Tıklanınca uygulamanın varsayılan eylemi çalışır, penceresi öne gelir.
- Rahatsız etme açıkken kritik olmayanlar yalnızca geçmişe gider.

## 10. Kontrol listesi

Yeni bir yüzey eklerken:

- [ ] `ui::open` ile mi açılıyor (örtü, gölge, yüzey, çerçeve)?
- [ ] Vurgu yalnızca etkin olan tek şeyde mi?
- [ ] Seçim `RAISED` + `▌` mi?
- [ ] İpucu satırı dar ekranda düzgün kısalıyor mu?
- [ ] Boş durumda ne yapılacağı yazıyor mu?
- [ ] Boş kalan alan sanat ya da veriyle mi dolu?
- [ ] `light` temada da okunuyor mu?
