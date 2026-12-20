# Değişiklik günlüğü

Biçim [Keep a Changelog](https://keepachangelog.com/tr/1.1.0/), sürümler
[Semantic Versioning](https://semver.org/lang/tr/). Etiketler `vX.Y.Z` biçimindedir:
sürüm master'a birleşince `git tag -a v0.2.0 -m 'NaNDE 0.2.0' && git push origin v0.2.0`.

## [Yayınlanmadı]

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
- Tasarım v2 geri alındıktan sonra kalan derleme hataları.

## [0.1.0]

Birinci aşama: tiling pencere yöneticisi, yapılandırma, Wayland protokolleri,
bar, paneller, yerleşik uygulamaların ilk sürümleri (dosyalar, düzenleyici,
resim görüntüleyici, ayarlar, görev yöneticisi), NaNDM giriş ekranı ve nanterm.
Ayrıntı: [docs/ROADMAP-1.md](docs/ROADMAP-1.md).

[Yayınlanmadı]: https://github.com/oguzhandavran/nan-desktop/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/oguzhandavran/nan-desktop/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/oguzhandavran/nan-desktop/releases/tag/v0.1.0
