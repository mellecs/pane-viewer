//! File and camera details for the info panel.

use crate::i18n::{bytes, num, t};
use exif::{In, Tag, Value};
use std::path::Path;

pub struct Section {
    pub title: &'static str,
    pub rows: Vec<(&'static str, String)>,
}

#[derive(Default)]
pub struct Info {
    pub sections: Vec<Section>,
    pub location: Option<(f64, f64)>,
}

pub fn read(path: &Path) -> Info {
    let mut info = Info::default();
    let mut file = Vec::new();
    if let Some(dir) = path.parent() {
        file.push((t("Carpeta", "Folder"), dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned()));
    }
    if let Ok(m) = std::fs::metadata(path) {
        file.push((t("Tamaño", "Size"), bytes(m.len())));
        if let Some(d) = m.modified().ok().and_then(local_time) {
            file.push((t("Modificado", "Modified"), d));
        }
    }
    info.sections.push(Section { title: t("Archivo", "File"), rows: file });

    let Some(ex) = std::fs::File::open(path)
        .ok()
        .and_then(|f| exif::Reader::new().read_from_container(&mut std::io::BufReader::new(f)).ok())
    else {
        return info;
    };
    let text = |tag| {
        ex.get_field(tag, In::PRIMARY).and_then(|f| match &f.value {
            Value::Ascii(v) => v.first().map(|s| String::from_utf8_lossy(s).trim().to_owned()),
            _ => Some(f.display_value().to_string()),
        })
        .filter(|s| !s.is_empty())
    };
    let float = |tag| {
        ex.get_field(tag, In::PRIMARY).and_then(|f| match &f.value {
            Value::Rational(v) => v.first().map(|r| r.to_f64()),
            Value::SRational(v) => v.first().map(|r| r.to_f64()),
            v => v.get_uint(0).map(f64::from),
        })
        .filter(|v| v.is_finite())
    };

    let mut cam = Vec::new();
    if let Some(d) = text(Tag::DateTimeOriginal) {
        cam.push((t("Capturada", "Taken"), exif_date(&d)));
    }
    let make = text(Tag::Make).unwrap_or_default();
    if let Some(model) = text(Tag::Model) {
        let first = make.split_whitespace().next().unwrap_or("");
        let name = if first.is_empty() || model.to_lowercase().contains(&first.to_lowercase()) {
            model
        } else {
            format!("{first} {model}")
        };
        cam.push((t("Cámara", "Camera"), name));
    }
    if let Some(l) = text(Tag::LensModel) {
        cam.push((t("Objetivo", "Lens"), l));
    }
    if let Some(f) = float(Tag::FNumber) {
        cam.push((t("Apertura", "Aperture"), format!("ƒ/{}", num(f, 1))));
    }
    if let Some(e) = float(Tag::ExposureTime).filter(|e| *e > 0.0) {
        let s = if e < 0.4 { format!("1/{} s", (1.0 / e).round()) } else { format!("{} s", num(e, 1)) };
        cam.push((t("Exposición", "Exposure"), s));
    }
    if let Some(iso) = float(Tag::PhotographicSensitivity) {
        cam.push(("ISO", format!("{iso}")));
    }
    if let Some(f) = float(Tag::FocalLength) {
        cam.push((t("Focal", "Focal length"), format!("{} mm", num(f, if f.fract() < 0.05 { 0 } else { 1 }))));
    }
    if !cam.is_empty() {
        info.sections.push(Section { title: t("Cámara", "Camera"), rows: cam });
    }

    let coord = |tag, rtag, neg: &str| {
        let f = ex.get_field(tag, In::PRIMARY)?;
        let Value::Rational(v) = &f.value else { return None };
        let [d, m, s] = v.get(..3)? else { return None };
        let deg = d.to_f64() + m.to_f64() / 60.0 + s.to_f64() / 3600.0;
        let sign = if text(rtag).is_some_and(|r| r.starts_with(neg)) { -1.0 } else { 1.0 };
        deg.is_finite().then_some(deg * sign)
    };
    info.location = coord(Tag::GPSLatitude, Tag::GPSLatitudeRef, "S")
        .zip(coord(Tag::GPSLongitude, Tag::GPSLongitudeRef, "W"));
    info
}

/// "2024:05:01 18:30:12" → "01/05/2024, 18:30".
fn exif_date(s: &str) -> String {
    let (d, h) = s.split_once(' ').unwrap_or((s, ""));
    let p: Vec<_> = d.split(':').collect();
    match (p.as_slice(), h.get(..5)) {
        ([y, m, d], Some(h)) => format!("{d}/{m}/{y}, {h}"),
        _ => s.to_owned(),
    }
}

fn local_time(st: std::time::SystemTime) -> Option<String> {
    let secs = st.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    // SAFETY: localtime writes to our own struct and is reentrant.
    let tm = unsafe {
        let mut tm = std::mem::zeroed::<libc::tm>();
        #[cfg(unix)]
        let ok = !libc::localtime_r(&secs, &mut tm).is_null();
        #[cfg(windows)]
        let ok = libc::localtime_s(&mut tm, &secs) == 0;
        if !ok {
            return None;
        }
        tm
    };
    Some(format!(
        "{:02}/{:02}/{}, {:02}:{:02}",
        tm.tm_mday,
        tm.tm_mon + 1,
        tm.tm_year + 1900,
        tm.tm_hour,
        tm.tm_min
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use exif::experimental::Writer;
    use exif::{Field, Rational};

    #[test]
    fn camera_and_location() {
        let r = |num, denom| Rational { num, denom };
        let f = |tag, value| Field { tag, ifd_num: In::PRIMARY, value };
        let ascii = |s: &str| Value::Ascii(vec![s.as_bytes().to_vec()]);
        let fields = [
            f(Tag::Make, ascii("Canon")),
            f(Tag::Model, ascii("Canon EOS R5")),
            f(Tag::DateTimeOriginal, ascii("2024:05:01 18:30:12")),
            f(Tag::ExposureTime, Value::Rational(vec![r(1, 250)])),
            f(Tag::GPSLatitude, Value::Rational(vec![r(40, 1), r(30, 1), r(0, 1)])),
            f(Tag::GPSLatitudeRef, ascii("N")),
            f(Tag::GPSLongitude, Value::Rational(vec![r(3, 1), r(45, 1), r(0, 1)])),
            f(Tag::GPSLongitudeRef, ascii("W")),
        ];
        let mut w = Writer::new();
        fields.iter().for_each(|f| w.push_field(f));
        let mut out = std::io::Cursor::new(Vec::new());
        w.write(&mut out, false).unwrap();
        let path = std::env::temp_dir().join(format!("pane-viewer-exif-{}.tif", std::process::id()));
        std::fs::write(&path, out.into_inner()).unwrap();
        let info = read(&path);
        std::fs::remove_file(&path).unwrap();

        assert_eq!(info.location, Some((40.5, -3.75)));
        let values: Vec<&str> = info.sections[1].rows.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(values, ["01/05/2024, 18:30", "Canon EOS R5", "1/250 s"]);
    }
}
