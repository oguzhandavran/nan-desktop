# NaNDE tasarım kuralları

NaNDE bir terminal gibi görünür: karakter ızgarası, tek font, tek palet. Yeni bir
panel ya da gösterge eklerken bu kurallara uy. Kod tarafında hepsi iki yerde:
renkler `nande/src/desktop.rs`, panel parçaları `nande/src/ui.rs`.

## Izgara

- Her şey hücrelere oturur. Pencereler bile hücre sınırına hizalanır.
- Font: VT323, 24 px, yumuşatmasız. VT323'te olmayan karakterler için yedek font.
- Kullanılan karakterler: ASCII, ince kutu çizgileri (`─ │ ┌ ┐ └ ┘`) ve `·`.
  Tek istisna büyük saat: 7 segment rakamlar, yanık segment `●`, sönük `·`.
  Blok karakterleri (`█ ▄ ▂`), emoji ve simge fontları kullanılmaz.

## Renkler (rol → değer)

| Rol | Sabit | Kullanım |
|---|---|---|
| zemin | `BG` #000000 | her şeyin arkası |
| metin | `FG` / `TEXT` #e8f0ea | asıl içerik |
| vurgu | `ACCENT` #33dd66 | etkin/odaklı olan: aktif çalışma alanı, odaklı çerçeve, seçili bölüm başlığı, "kullanımda" |
| ikincil | `MID` / `SUBTLE` #6f9a7d | etiketler, ipuçları, bar göstergeleri |
| soluk | `DIM` / `FAINT` #2f553b | kapalı/boş olan, çok ikincil bilgi |
| çizgi | `LINE` #1d3a27 | çerçeveler, ayırıcılar, arka plan noktaları |
| başarı | `GREEN` #5fc97e | "on", başarılı işlem mesajı |
| uyarı | `ORANGE` #ffa657 | zayıf sinyal, sessiz, rahatsız etme, bildirim sayısı |
| hata | `RED` #ff6b6b | hata, kritik pil, tehlikeli eylem (güç menüsü) |

Kural: bir ekranda vurgu rengi az olmalı. Bir şeyi yeşil yapmadan önce "bu şu an
etkin olan şey mi?" diye sor. Kırmızı ve turuncu sadece anlam taşırken kullanılır,
süs için değil.

## Panel

Tüm paneller `ui::open` ile açılır:

```
┌ başlık ───────────────────────────────┐   çerçeve LINE (güç menüsü RED)
│                                       │   başlıktan sonra bir boş satır
│  içerik x+3'ten başlar                │
│  ───────────────────────────────────  │   ui::rule
│  > seçili satır (ters renk)           │   ui::row
│                                       │
└ enter seç  x sil  esc kapat ──────────┘   ui::hint, MID
```

- Ortada açılır. Genişlik 66–104 hücre, yükseklik içeriğe göre büyür
  (listeler 3 ile 10–14 satır arası) ve `ui::scroll` ile kayar.
- Başlık küçük harf, çerçevenin üstünde `" başlık "` olarak, x+2'de.
- Alt çerçevedeki ipucu satırı: `tuş eylem` çiftleri, aralarında iki boşluk.
  Her panelde `esc` kapatır.
- Seçili satır ters renk: zemin `FG`, yazı `BG`. Satırın tamamı boyanır.
- Durum satırı (işlem sürüyor / sonuç) panelin altında, ipucunun hemen üstünde.
  Sürüyor: `MID` ve sonunda `..`. Başarı `GREEN`, hata `RED`, 8 saniye sonra kaybolur.
- Bir panel açıkken boş çalışma alanındaki saat paneli gizlenir.
- Panel klavyeyi tamamen alır. Kendi kısayolu tekrar basılınca kapanır.

## Bar

- Tek satır, sadece metin, aralarda `│` (`LINE`).
- Sol: `nan`, çalışma alanları (`[1]` aktif, ` 2 ` dolu, soluk boş), yerleşim simgesi (`[]=` tile, `TTT` bstack, `###` grid, `|||` columns, `[3]` monocle; tıklayınca sonraki), `_2` küçültülmüş.
- Orta: odaklı pencerenin başlığı.
- Sağ: göstergeler `MID`, uyarı halinde `ORANGE`/`RED`. Sonra saat.
- Kısaltma yok: `bluetooth`, `wifi`, `vol`. Okunmayan kısaltmalar (`bt`) kullanılmaz.
- Her gösterge tıklanınca kendi panelini açar.
- Tepsi uygulamaları göstergelerin solunda, adıyla (`discord`, `steam`). Simge yok.
  Dikkat isteyen `ORANGE`, menüsü açık olan `ACCENT`. Menüsü barın altından,
  öğenin hizasından açılır.
- Çalan parça: `> başlık · sanatçı`, duraklatılmışsa `|| ...` soluk. Tıklanınca
  açılır oynatıcı, orta tık oynat/duraklat. Claude Code kotası `claude 47%`;
  %80'de turuncu, %95'te kırmızı.
- İmleç her yerde aynı: NaNDE'nin piksel imleçleri, uygulamalar için `nande`
  Xcursor teması olarak da yazılır.
- Bar dar gelince önce önemsiz parçalar düşer: bellek, hava, cpu, tepsi; en son
  uyarılar (`dnd`, bildirim sayısı, düşük pil).

## Metin

- Arayüz dili İngilizce, küçük harf (`wifi on`, `no devices — r to search`).
  Uygulama adları ve kullanıcı verisi olduğu gibi kalır.
- Sayılar sağa hizalı (`{:>3}%`).
- Boş liste her zaman ne yapılacağını söyler: `nothing yet`, `no networks — r to scan`.

## Bildirimler

- Sağ üstte kutular, en yenisi üstte, en fazla 5.
- Kritik olanlar kırmızı çerçeve ve süresiz.
- Tıklanınca uygulamanın varsayılan eylemi çalışır ve penceresi öne gelir.
- Rahatsız etme açıkken kritik olmayanlar sadece geçmişe gider.
