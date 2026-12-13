<div align="center">
  <img src="assets/glasswave_logo.png" alt="GlassWave Logo" width="136" height="136" />
  <h1>🌊 GlassWave</h1>
  <p><strong>Windows İçin Çoklu Ses Çıkışı &amp; Gerçek Zamanlı Bass/EQ Stüdyosu</strong></p>
  <p><em>Multi-Output WASAPI Audio Router • Real-Time Rust DSP • Liquid Glass Desktop UI</em></p>

  <p>
    <img src="https://img.shields.io/badge/Rust-2024%20Edition-orange?style=for-the-badge&logo=rust" alt="Rust" />
    <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-0078D6?style=for-the-badge&logo=windows" alt="Windows" />
    <img src="https://img.shields.io/badge/Audio-WASAPI%20Loopback-5eead4?style=for-the-badge" alt="WASAPI" />
    <img src="https://img.shields.io/badge/UI-Liquid%20Glass-a78bfa?style=for-the-badge" alt="Liquid Glass" />
    <a href="https://buymeacoffee.com/yegwt"><img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-yegwt-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black" alt="Buy Me a Coffee" /></a>
  </p>
</div>

---

## ✨ Ekran Görüntüsü / App Preview

<div align="center">
  <img src="assets/preview.png" alt="GlassWave Liquid Glass Arayüzü" width="90%" />
  <br />
  <sub>🧊 Windows 11 Acrylic saydamlık efektli, canlı bass enerjisine duyarlı <strong>Liquid Glass</strong> arayüzü</sub>
</div>

---

## 🚀 Neden GlassWave?

Normalde Windows aynı anda **yalnızca tek bir ses çıkış cihazı** seçmene izin verir. **GlassWave**, bilgisayarına bağlı **📺 HDMI TV**, **🎧 AUX hoparlör**, **💻 laptop dahili hoparlörü**, **🔌 USB kulaklık/DAC** ve **📶 Bluetooth** cihazlarını **tek bir merkezden aynı anda** çalıştırmanı sağlar — üstelik gerçek zamanlı **Bass Boost** ve **5-Bant Ekolayzır** ile!

---

## 🔥 Öne Çıkan Özellikler

| Modül | Özellikler |
| :--- | :--- |
| 🔊 **Çoklu Çıkış Motoru** | Birden fazla fiziksel ses çıkışını (`TV`, `AUX`, `Laptop`, `USB`, `BT`) eşzamanlı çalıştırır |
| 🛡️ **Geri Beslemesiz Yakalama** | Windows `Process Loopback` (`EXCLUDE_TARGET_PROCESS_TREE`) ile kendi sesini hariç tutar, sonsuz döngü oluşturmaz |
| 🎛️ **Sanal Kablo / Loopback Modu** | Sanal hoparlörden (ör. *Steam Streaming Speakers* / *VB-CABLE*) yakalayıp **tüm** çıkışlara %100 aynı EQ & Bass verir |
| ⏱️ **Gecikme Senkronu (`0–240 ms`)** | HDMI TV veya Bluetooth gecikmesini AUX/laptop ile milisaniye hassasiyetinde hizalar + otomatik **clock-drift** telafisi |
| 🎚️ **Gerçek Zamanlı Rust DSP** | Parametrik Low-Shelf **Bass Boost** (`0..+15 dB`), **5-Bant EQ**, **Stereo Genişlik**, **Mono** ve **Akıllı Limiter** |
| 📊 **Canlı Spektrum & Test Sinyalleri** | 16 bant spektrum analizörü, L/R VU metre ve dahili *Bass Groove / 60 Hz / Stereo Kontrol / Pembe Gürültü* testleri |
| 🧊 **Liquid Glass Arayüz** | `tao` + `wry` (WebView2) + `window-vibrancy` ile Acrylic cam kartlar ve basla nabız tutan arka plan küreleri |

---

## 🧠 Ses İşleme Mimarisi

```mermaid
flowchart LR
    A["🎵 Sistem Sesi / Sanal Loopback / Mic"] --> B["⚡ Rust DSP Motoru\n(Bass Boost + 5-Bant EQ + Limiter)"]
    B --> C["📺 TV HDMI (0 ms)"]
    B --> D["🎧 AUX Hoparlör (+45 ms Sync)"]
    B --> E["💻 Laptop / USB (+45 ms Sync)"]
```

- **Sıfır Tahsisli DSP (`src/audio/dsp.rs`):** RBJ Biquad filtre katsayıları `f64` hassasiyetinde hesaplanır, yumuşak ses geçişleri ve soft-limiter ile `+15 dB` bassta bile çatlama yapmaz.
- **Lock-Free Ring Buffer (`src/audio/engine.rs`):** Her çıkış kendi ayrı WASAPI iş parçacığında çalışır; farklı örnekleme hızlarını (`44.1 kHz / 48 kHz / 96 kHz`) ve kanal sayılarını otomatik uyarlar.

---

## 🛠️ Kurulum ve Derleme

### 📋 Gereksinimler
- 🪟 **Windows 10 (20H1+)** veya **Windows 11**
- 🦀 **Rust** (`x86_64-pc-windows-gnu` + MinGW-w64 veya MSVC)
- 🌐 **Microsoft Edge WebView2 Runtime** *(Windows 11'de yerleşik gelir)*

### ⚡ Hızlı Başlatma
Hazır derlenmiş sürüm için çift tıkla:
```bat
Baslat.bat
```

### 🧑‍💻 Kaynak Koddan Derleme
```powershell
$env:Path = "C:\mingw64\bin;" + $env:Path
cargo build --release
```
> 💡 **Not:** `target\release\glasswave.exe` çalıştırılırken yanında `WebView2Loader.dll` bulunmalıdır (`target\release\build\webview2-com-sys-*\out\x64\WebView2Loader.dll` yanına kopyalanır).

### 🧪 Birim Testleri
```powershell
$env:Path = "C:\mingw64\bin;" + $env:Path
cargo test
```

---

## 💡 Yankısız & Senkron Kullanım İpuçları

1. 🎯 **Tüm Cihazlarda Tam Bass/EQ (Önerilen):**
   - Sağ üstteki **Windows Ses** butonuna basıp Windows varsayılan çıkışını bir sanal hoparlöre (ör. **Steam Streaming Speakers** veya **VB-CABLE**) alın.
   - GlassWave'de **Sanal / Cihaz Loopback** sekmesinden o sanal cihazı seçin.
   - Alt listeden **TV + AUX + Laptop + USB** çıkışlarının hepsini açın — sıfır yankı, %100 senkron EQ!
2. ⏱️ **TV & Hoparlör Hizalama:**
   - HDMI TV sesi doğal olarak ~30–80 ms geç gelir. TV'yi `0 ms` bırakıp daha erken çalan hoparlörlerin **Gecikme Senkronu** sürgüsünü yavaşça artırarak sesleri tek noktada birleştirin.
3. 🛡️ **Çatlama Önleyici:**
   - Yüksek **Bass Gücü (`+10..+15 dB`)** kullanırken **Akıllı Limiter** anahtarını açık tutun.

---

## ☕ Destek Ol / Support

Projeyi beğendiysen ve geliştirmeye destek olmak istersen bir kahve ısmarlayabilirsin:

<a href="https://buymeacoffee.com/yegwt">
  <img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-Destek%20Ol-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black" alt="Buy Me a Coffee" />
</a>

---

<div align="center">
  <sub>🦀 Rust ile tutkuyla geliştirildi • <strong>GlassWave</strong></sub>
</div>
