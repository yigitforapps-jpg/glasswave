use serde::Serialize;
use wasapi::{Device, DeviceEnumerator, Direction, Role};

#[derive(Debug, Clone, Serialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub interface_name: String,
    pub kind: String,
    pub is_default: bool,
    pub is_virtual: bool,
    pub sample_rate: u32,
    pub channels: u16,
}

fn classify_device(name: &str, desc: &str, iface: &str) -> (String, bool) {
    let combined = format!("{name} {desc} {iface}").to_lowercase();

    let is_virtual = combined.contains("steam streaming")
        || combined.contains("vb-audio")
        || combined.contains("cable ")
        || combined.contains("voicemeeter")
        || combined.contains("virtual")
        || combined.contains("nahimic mirroring");

    if is_virtual {
        return ("virtual".to_string(), true);
    }
    if combined.contains("hdmi")
        || combined.contains("displayport")
        || combined.contains("nvidia high definition")
        || combined.contains("amd high definition")
        || combined.contains("intel(r) display")
        || combined.contains("tv")
        || combined.contains("lg ")
        || combined.contains("samsung")
        || combined.contains("sony")
        || combined.contains("philips")
        || combined.contains("monitor")
    {
        return ("tv".to_string(), false);
    }
    if combined.contains("bluetooth")
        || combined.contains("hands-free")
        || combined.contains("airpods")
        || combined.contains("buds")
        || combined.contains("jbl")
        || combined.contains("bose")
        || combined.contains("bt ")
    {
        return ("bluetooth".to_string(), false);
    }
    if combined.contains("usb")
        || combined.contains("dac")
        || combined.contains("rampage")
        || combined.contains("hyperx")
        || combined.contains("logitech")
        || combined.contains("razer")
        || combined.contains("steelseries")
        || combined.contains("headset")
    {
        return ("usb".to_string(), false);
    }
    if combined.contains("headphone")
        || combined.contains("kulakl")
        || combined.contains("aux")
        || combined.contains("line out")
        || combined.contains("hat ")
    {
        return ("aux".to_string(), false);
    }
    if combined.contains("realtek")
        || combined.contains("conexant")
        || combined.contains("high definition audio")
        || combined.contains("smart sound")
    {
        return ("laptop".to_string(), false);
    }

    ("speaker".to_string(), false)
}

fn inspect_device(dev: &Device, default_id: Option<&str>) -> Option<AudioDeviceInfo> {
    let id = dev.get_id().ok()?;
    let name = dev
        .get_friendlyname()
        .unwrap_or_else(|_| "Bilinmeyen Ses Aygıtı".to_string());
    let description = dev.get_description().unwrap_or_default();
    let interface_name = dev.get_interface_friendlyname().unwrap_or_default();
    let (kind, is_virtual) = classify_device(&name, &description, &interface_name);

    let (sample_rate, channels) = dev
        .get_device_format()
        .map(|wf| (wf.get_samplespersec(), wf.get_nchannels()))
        .unwrap_or((48000, 2));

    let is_default = default_id.map(|d| d == id).unwrap_or(false);

    Some(AudioDeviceInfo {
        id,
        name,
        description,
        interface_name,
        kind,
        is_default,
        is_virtual,
        sample_rate,
        channels,
    })
}

pub fn enumerate_devices() -> (Vec<AudioDeviceInfo>, Vec<AudioDeviceInfo>, Option<String>) {
    let Ok(enumerator) = DeviceEnumerator::new() else {
        return (Vec::new(), Vec::new(), None);
    };

    let default_render_id = enumerator
        .get_default_device_for_role(Direction::Render, Role::Console)
        .or_else(|_| enumerator.get_default_device_for_role(Direction::Render, Role::Multimedia))
        .ok()
        .and_then(|d| d.get_id().ok());

    let default_capture_id = enumerator
        .get_default_device_for_role(Direction::Capture, Role::Console)
        .ok()
        .and_then(|d| d.get_id().ok());

    let mut render_devices = Vec::new();
    if let Ok(col) = enumerator.get_device_collection(Direction::Render) {
        for item in &col {
            if let Ok(dev) = item {
                if let Some(info) = inspect_device(&dev, default_render_id.as_deref()) {
                    render_devices.push(info);
                }
            }
        }
    }

    // Sort physical devices first, default first among them, virtual devices at the end
    render_devices.sort_by(|a, b| {
        a.is_virtual
            .cmp(&b.is_virtual)
            .then_with(|| b.is_default.cmp(&a.is_default))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut capture_devices = Vec::new();
    if let Ok(col) = enumerator.get_device_collection(Direction::Capture) {
        for item in &col {
            if let Ok(dev) = item {
                if let Some(info) = inspect_device(&dev, default_capture_id.as_deref()) {
                    capture_devices.push(info);
                }
            }
        }
    }
    capture_devices.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.cmp(&b.name))
    });

    (render_devices, capture_devices, default_render_id)
}
