<div align="center">
  <img src="assets/glasswave_logo.png" alt="GlassWave Logo" width="136" height="136" />
  <h1>🌊 GlassWave v0.2.0</h1>
  <p><strong>Windows İçin %100 Saf Rust Çoklu Ses Çıkışı &amp; Yankısız Bass/EQ Stüdyosu</strong></p>
  <p><em>Pure Rust Native Win32/Direct2D UI • Real-Time Rust DSP • Echo-Free Default Device Isolation</em></p>

  <p>
    <img src="https://img.shields.io/badge/Rust-2024%20Edition-orange?style=for-the-badge&logo=rust" alt="Rust" />
    <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-0078D6?style=for-the-badge&logo=windows" alt="Windows" />
    <img src="https://img.shields.io/badge/UI-Pure%20Rust%20Direct2D-a78bfa?style=for-the-badge" alt="Direct2D" />
    <img src="https://img.shields.io/badge/Audio-WASAPI%20Loopback-5eead4?style=for-the-badge" alt="WASAPI" />
    <a href="https://buymeacoffee.com/yegwt"><img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-yegwt-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black" alt="Buy Me a Coffee" /></a>
  </p>
</div>

---

## ✨ v0.2.0 Yenilikler & Düzeltmeler

- ✅ **Çift Ses / Yankı (Çifteleme) Sorunu Düzeltildi:** Varsayılan ses cihazına Bass Boost/EQ uygulandığında oluşan çift ses problemi, `IChannelAudioVolume` (`-120 dB`) izolasyonu ve Process Loopback geri kazanımı ile tamamen çözüldü. Sanal kablo veya yönetici izni gerekmez.
- ⚡ **%100 Saf Rust + Native Direct2D Yeniden Yazımı:** WebView2, HTML/CSS/JS ve `WebView2Loader.dll` bağımlılıkları tamamen kaldırıldı. Yeni release build tek başına çalışan ultra hafif (~526 KB) `glasswave.exe` olarak derlendi.
- 🛠️ **Hata Düzeltmeleri & Çökme Koruması:** Oturum geri yükleme koruması (`--restore-guard`), tek örnek (single-instance) koruması ve ses akışı kararlılık düzeltmeleri eklendi.

> ⚠️ **Bilinen Sorun (Yakında Düzeltilecek):**  
> Şu an varsayılan cihaz ses izolasyonu aktifken **Discord ekran paylaşımı / yayınında** (ve benzeri uygulama bazlı ses yakalayan araçlarda) karşı tarafa ses gitmemektedir. Bu konu biliniyor ve bir sonraki güncellemede düzeltilecektir.

---

## 🔥 Öne Çıkan Özellikler

| Modül | Özellikler |
| :--- | :--- |
| 🛡️ **Yankısız Varsayılan Cihaz İzolasyonu** | Varsayılan ses cihazına Bass Boost/EQ uygulandığında diğer uygulamaların kuru sesini `-120 dB` (`IChannelAudioVolume`) izole edip Process Loopback ile `~150 dB SNR` kalitesinde geri kazanır — **çift ses / yankı yok**, sanal kablo veya yönetici izni gerekmez, Windows Ses Karıştırıcısı normal çalışmaya devam eder |
| 🔊 **Çoklu Çıkış Motoru** | Birden fazla fiziksel ses çıkışını (`TV`, `AUX`, `Laptop`, `USB`, `BT`) aynı anda çalıştırır, `0–240 ms` gecikme senkronu ve otomatik clock-drift telafisi uygular |
| 🎚️ **Gerçek Zamanlı Rust DSP** | `f64` hassasiyetinde RBJ Biquad Low-Shelf **Bass Boost (`0..+15 dB`)**, **5-Bant EQ**, **5 Hazır Profil**, **Stereo Genişlik**, **Mono** ve **Akıllı Limiter** |
| 🧊 **%100 Saf Rust & Tek `.exe`** | HTML/CSS/JS, WebView2 ve `WebView2Loader.dll` yok — doğrudan GPU hızlandırmalı Direct2D + DirectWrite Liquid Glass arayüzü, ultra küçük tek çalıştırılabilir dosya |
| 🔄 **Otomatik Geri Yükleme Koruması** | Uygulama kapatıldığında veya beklenmedik şekilde sonlandığında (`--restore-guard`) tüm ses oturumu kanallarını otomatik olarak eski haline döndürür |

---

## 🛠️ Kurulum ve Derleme

### 📋 Gereksinimler
- 🪟 **Windows 10 (20H1+)** veya **Windows 11**
- 🦀 **Rust** (`x86_64-pc-windows-gnu` veya `x86_64-pc-windows-msvc`)

### ⚡ Hızlı Başlatma
```bat
Baslat.bat
```

### 🧑‍💻 Kaynak Koddan Derleme
```powershell
cargo build --release
```
Çıktı tek başına çalışan `target\release\glasswave.exe` dosyasıdır (ek DLL gerekmez).

### 🧪 Birim Testleri
```powershell
cargo test
```

---

## ☕ Destek Ol / Support

Projeyi beğendiysen ve geliştirmeye destek olmak istersen bir kahve ısmarlayabilirsin:

<a href="https://buymeacoffee.com/yegwt">
  <img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-Destek%20Ol-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black" alt="Buy Me a Coffee" />
</a>

---

<div align="center">
  <sub>🦀 %100 Saf Rust ile geliştirildi • <strong>GlassWave</strong></sub>
</div>
