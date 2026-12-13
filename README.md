<div align="center">
  <img src="assets/glasswave_logo.png" alt="GlassWave Logo" width="128" height="128" />
  <h1>GlassWave</h1>
  <p><strong>Multi-Output Windows WASAPI Audio Router, Bass Boost &amp; 5-Band EQ Studio</strong></p>
  <p><em>Built in Rust with a real-time Liquid Glass desktop UI</em></p>
</div>

---

## Nedir? / What is GlassWave?

**GlassWave**, Windows 10/11 üzerinde normalde tek bir ses çıkışı seçebilme sınırını ortadan kaldıran **Rust** tabanlı bir çoklu ses yönlendirme ve DSP stüdyosudur. Bilgisayarınıza bağlı **HDMI TV**, **AUX hoparlör**, **laptop dahili hoparlörü**, **USB kulaklık/DAC** ve **Bluetooth** cihazlarını aynı anda senkronize şekilde çalıştırır.

> GlassWave routes Windows system audio (or any loopback/input source) simultaneously to multiple playback devices (TV HDMI, AUX speakers, laptop speakers, USB DACs) with real-time Bass Boost, 5-band EQ, per-device volume, and millisecond delay synchronization.

---

## Öne Çıkan Özellikler

- **Çoklu Çıkış WASAPI Motoru (`src/audio/engine.rs`):**
  - **Akıllı Sistem Sesi (Process Loopback):** Windows 10/11 `EXCLUDE_TARGET_PROCESS_TREE` ile kendi sürecini hariç tutarak geri beslemesiz/yankısız sistem sesi yakalar.
  - **Sanal / Cihaz Loopback:** Windows varsayılan çıkışını bir sanal hoparlöre (ör. *Steam Streaming Speakers* veya *VB-CABLE*) alıp tüm fiziksel hoparlörlere aynı EQ ve Bass ayarını uygular.
  - **Harici Giriş & Dahili Bass Testi:** Mikrofon/Hat girişi veya dahili test sinyalleri (*Sub-Bass Groove*, *60 Hz Sine*, *Stereo Check*, *Pink Noise*).
  - **Gecikme Senkronizasyonu (`0–240 ms`) & Drift Telafisi:** Farklı ses kartları arasındaki saat kaymasını otomatik dengeler ve HDMI TV / Bluetooth gecikmesini milisaniye bazında hizalar.
- **Gerçek Zamanlı Rust DSP (`src/audio/dsp.rs`):**
  - Parametrik Low-Shelf **Bass Boost** (`0–+15 dB`, `55–150 Hz`)
  - **5-Bant Ekolayzır** (`60 Hz`, `230 Hz`, `910 Hz`, `3.6 kHz`, `14 kHz`) + hazır profiller
  - **Stereo Genişlik**, **Mono Birleştirme** ve çatlama önleyici **Akıllı Limiter**
  - **16-Bant Canlı Spektrum Analizörü** & Stereo VU metre
- **Liquid Glass Masaüstü Arayüzü (`ui/`, `src/main.rs`):**
  - `tao` + `wry` (WebView2) + `window-vibrancy` (Windows 11 Acrylic/Mica)
  - Canlı bass enerjisine göre tepki veren saydam cam efektleri ve özel başlık çubuğu

---

## Kurulum ve Çalıştırma

### Gereksinimler
- Windows 10 (20H1+) veya Windows 11
- [Rust](https://rustup.rs/) (`x86_64-pc-windows-gnu` + MinGW-w64 veya MSVC)
- Microsoft Edge WebView2 Runtime (Windows 11'de yerleşik)

### Derleme ve Başlatma
Doğrudan çalıştırmak için:
```bat
Baslat.bat
```
veya PowerShell ile kaynak koddan derlemek için:
```powershell
$env:Path = "C:\mingw64\bin;" + $env:Path
cargo build --release
```
> Not: `target\release\glasswave.exe` çalıştırılırken yanında `WebView2Loader.dll` bulunmalıdır (`cargo build` çıktısındaki `target\release\build\webview2-com-sys-*\out\x64\WebView2Loader.dll` yanına kopyalanır).

### Birim Testleri
```powershell
$env:Path = "C:\mingw64\bin;" + $env:Path
cargo test
```

---

## Çoklu Çıkışta Yankısız Kullanım İpucu
1. **Sistem Sesi** modunda Windows varsayılan çıkış cihazını doğrudan değiştirmek istemiyorsanız, GlassWave varsayılan cihazı yankı koruması için atlar ve yalnızca diğer çıkışlara (TV, AUX vb.) ses gönderir.
2. Tüm cihazlarda (Laptop + TV + AUX) **aynı anda tam EQ/Bass** duymak için Windows ses ayarlarından bir sanal hoparlörü (ör. *Steam Streaming Speakers*) varsayılan yapıp GlassWave'de **Sanal / Cihaz Loopback** modunu seçin.
3. TV (HDMI) sesi diğerlerinden geç geliyorsa, hızlı çalan hoparlörün **Gecikme Senkronu (`ms`)** sürgüsünü artırarak sesleri hizalayın.
