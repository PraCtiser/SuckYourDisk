use super::*;
use anyhow::{ensure, Result};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom},
};
fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |n, &x| n << 8 | x as u64)
}
fn exif(b: &[u8]) -> Option<bool> {
    let le = match b.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let num = |s: &[u8]| {
        if le {
            s.iter().rev().fold(0, |n, &x| n << 8 | x as usize)
        } else {
            be(s) as usize
        }
    };
    let ifd = b.get(num(b.get(4..8)?)..)?;
    for i in 0..num(ifd.get(..2)?) {
        if matches!(num(ifd.get(2 + i * 12..4 + i * 12)?), 271 | 272) {
            return Some(true);
        }
    }
    Some(false)
}
// Reject unreadable, ambiguous or camera-tagged metadata.
fn image(p: &Path) -> Option<(u32, u32)> {
    let mut f = fs::File::open(p).ok()?;
    let mut h = [0; 8];
    f.read_exact(&mut h).ok()?;
    if h == *b"\x89PNG\r\n\x1a\n" {
        let mut size = None;
        for _ in 0..4096 {
            f.read_exact(&mut h).ok()?;
            let n = be(&h[..4]);
            match &h[4..] {
                b"IEND" => return size,
                b"IDAT" => {
                    f.seek(SeekFrom::Current(n as i64 + 4)).ok()?;
                    continue;
                }
                b"zTXt" => return None,
                _ => {}
            }
            if n > 1 << 20 {
                return None;
            }
            let mut data = vec![0; n as usize];
            f.read_exact(&mut data).ok()?;
            f.seek(SeekFrom::Current(4)).ok()?;
            match &h[4..] {
                b"IHDR" => size = Some((be(data.get(..4)?) as u32, be(data.get(4..8)?) as u32)),
                b"eXIf" if exif(&data)? => return None,
                b"tEXt" | b"iTXt" => {
                    let s = String::from_utf8_lossy(&data).to_lowercase();
                    if ["make", "model", "exif"].iter().any(|k| s.contains(k)) {
                        return None;
                    }
                }
                _ => {}
            }
        }
        return None;
    }
    if h.starts_with(&[255, 216]) {
        f.seek(SeekFrom::Start(2)).ok()?;
        let mut size = None;
        for _ in 0..512 {
            f.read_exact(&mut h[..4]).ok()?;
            if h[0] != 255 {
                return None;
            }
            if h[1] == 218 {
                return size;
            }
            let mut data = vec![0; (be(&h[2..4]) as usize).checked_sub(2)?];
            f.read_exact(&mut data).ok()?;
            if h[1] == 225 {
                if let Some(t) = data.strip_prefix(b"Exif\0\0") {
                    if exif(t)? {
                        return None;
                    }
                } else {
                    let s = String::from_utf8_lossy(&data).to_lowercase();
                    if s.contains("make") || s.contains("model") {
                        return None;
                    }
                }
            }
            if matches!(h[1], 192..=195) {
                size = Some((be(data.get(3..5)?) as u32, be(data.get(1..3)?) as u32))
            }
        }
        return None;
    }
    if h.starts_with(b"II") || h.starts_with(b"MM") {
        let mut b = h.to_vec();
        f.take(1 << 20).read_to_end(&mut b).ok()?;
        if exif(&b)? {
            return None;
        }
    }
    match extension(p).as_str() {
        "bmp" if h.starts_with(b"BM") => Some((0, 0)),
        "exr" if h.starts_with(&[118, 47, 49, 1]) => Some((0, 0)),
        "dpx" if h.starts_with(b"SDPX") || h.starts_with(b"XPDS") => Some((0, 0)),
        "tif" | "tiff" if h.starts_with(b"II") || h.starts_with(b"MM") => Some((0, 0)),
        "tga" if matches!(h[2],1..=3|9..=11) => Some((0, 0)),
        _ => None,
    }
}
fn boxes(mut b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let mut n = be(b.get(..4)?) as usize;
        let key = b.get(4..8)?;
        let mut start = 8;
        if n == 1 {
            n = be(b.get(8..16)?) as usize;
            start = 16
        }
        if n == 0 {
            n = b.len()
        }
        let v = b.get(start..n)?;
        b = &b[n..];
        Some((key, v))
    })
}
fn field<'a>(b: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    boxes(b).find(|x| x.0 == key).map(|x| x.1)
}
fn duration(b: &[u8]) -> Option<f64> {
    let (offset, len) = match *b.first()? {
        0 => (12, 4),
        1 => (20, 8),
        _ => return None,
    };
    let scale = be(b.get(offset..offset + 4)?);
    let d = be(b.get(offset + 4..offset + 4 + len)?);
    (scale > 0 && d > 0).then_some(d as f64 / scale as f64)
}
fn mp4(f: &mut fs::File) -> Option<(f64, f64)> {
    let mut h = [0; 16];
    for _ in 0..4096 {
        f.read_exact(&mut h[..8]).ok()?;
        let mut n = be(&h[..4]);
        let mut head = 8;
        if n == 1 {
            f.read_exact(&mut h[8..]).ok()?;
            n = be(&h[8..]);
            head = 16
        }
        let len = i64::try_from(n.checked_sub(head)?).ok()?;
        if &h[4..8] != b"moov" {
            f.seek(SeekFrom::Current(len)).ok()?;
            continue;
        }
        if len > 32 << 20 {
            return None;
        }
        let mut b = vec![0; len as usize];
        f.read_exact(&mut b).ok()?;
        let sec = duration(field(&b, b"mvhd")?)?;
        for (_, track) in boxes(&b).filter(|x| x.0 == b"trak") {
            let m = field(track, b"mdia")?;
            if field(m, b"hdlr").is_some_and(|h| h.get(8..12) != Some(b"vide")) {
                continue;
            }
            let s = field(field(field(m, b"minf")?, b"stbl")?, b"stts")?;
            let num = be(s.get(4..8)?) as usize;
            let count = s
                .get(8..8 + 8 * num)?
                .chunks_exact(8)
                .map(|x| be(&x[..4]))
                .sum::<u64>();
            let track_sec = field(m, b"mdhd").and_then(duration).unwrap_or(sec);
            return Some((sec, count as f64 / track_sec));
        }
        return None;
    }
    None
}
fn vint(b: &mut &[u8], id: bool) -> Option<u64> {
    let n = b.first()?.leading_zeros() as usize + 1;
    if n > 8 {
        return None;
    }
    let v = be(b.get(..n)?);
    *b = &b[n..];
    Some(if id { v } else { v & ((1 << (7 * n)) - 1) })
}
fn elements(mut b: &[u8]) -> impl Iterator<Item = (u64, &[u8])> {
    std::iter::from_fn(move || {
        let id = vint(&mut b, true)?;
        let n = (vint(&mut b, false)? as usize).min(b.len());
        let v = &b[..n];
        b = &b[n..];
        Some((id, v))
    })
}
fn elem(b: &[u8], id: u64) -> Option<&[u8]> {
    elements(b).find(|x| x.0 == id).map(|x| x.1)
}
fn ebml(b: &[u8]) -> Option<(f64, f64)> {
    let segment = elem(b, 0x18538067)?;
    let info = elem(segment, 0x1549a966)?;
    let scale = elem(info, 0x2ad7b1).map(be).unwrap_or(1000000);
    let d = elem(info, 0x4489)?;
    let ticks = match d.len() {
        4 => f32::from_bits(be(d) as _) as f64,
        8 => f64::from_bits(be(d)),
        _ => return None,
    };
    let (_, track) = elements(elem(segment, 0x1654ae6b)?)
        .find(|(id, t)| *id == 174 && elem(t, 131).map(be) == Some(1))?;
    Some((
        ticks * scale as f64 / 1e9,
        1e9 / be(elem(track, 0x23e383)?) as f64,
    ))
}
fn extension(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}
fn video(p: &Path) -> Option<(f64, f64)> {
    if !local(p) {
        return None;
    }
    let mut f = fs::File::open(p).ok()?;
    match extension(p).as_str() {
        "mp4" | "mov" => mp4(&mut f),
        "mkv" | "webm" => {
            let mut b = vec![];
            f.take(4 << 20).read_to_end(&mut b).ok()?;
            ebml(&b)
        }
        _ => None,
    }
}
fn nearby(dir: &Path) -> Vec<(String, f64, f64)> {
    let mut out = vec![];
    for base in dir.ancestors().take(2) {
        for s in [
            "", "render", "renders", "output", "exports", "final", "videos",
        ] {
            let p = base.join(s);
            if !local(&p) {
                continue;
            }
            for e in fs::read_dir(p).into_iter().flatten().flatten() {
                let path = e.path();
                if matches!(extension(&path).as_str(), "mp4" | "mov" | "mkv" | "webm") {
                    if let Some((sec, fps)) = video(&path) {
                        if sec > 0. && fps > 0. && fps.is_finite() {
                            out.push((e.file_name().to_string_lossy().into_owned(), sec, fps))
                        }
                    }
                }
            }
        }
    }
    out
}
pub fn scan(dir: &Path) -> Vec<Thing> {
    let mut groups = BTreeMap::new();
    let mut out = vec![];
    if !local(dir)
        || dir.components().any(|c| {
            matches!(
                c.as_os_str().to_string_lossy().to_lowercase().as_str(),
                "appdata"
                    | "user data"
                    | "extensions"
                    | "dcim"
                    | "camera roll"
                    | ".git"
                    | "node_modules"
            )
        })
    {
        return out;
    }
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let ext = extension(&p);
        if !matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "exr" | "tga" | "tif" | "tiff" | "dpx" | "bmp"
        ) {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let prefix = stem.trim_end_matches(|c: char| c.is_ascii_digit());
        if let Ok(n) = stem[prefix.len()..].parse::<u64>() {
            groups
                .entry((prefix.to_owned(), ext))
                .or_insert_with(Vec::new)
                .push((n, p))
        }
    }
    let tracked = dir.ancestors().any(|a| a.join(".git").exists());
    let movies = std::cell::OnceCell::new();
    for ((prefix, ext), mut group) in groups {
        if group.len() < 24 {
            continue;
        }
        group.sort();
        if !group
            .windows(2)
            .all(|w| w[0].0.checked_add(1) == Some(w[1].0))
        {
            continue;
        }
        let mut sizes = HashSet::new();
        let mut bytes = 0;
        let mut paths = vec![];
        for (_, p) in &group {
            if !local(p) || !p.is_file() {
                break;
            }
            if tracked && !crate::reclaim::guards::untracked(&p.to_string_lossy()) {
                break;
            }
            let Some(size) = image(p) else { break };
            sizes.insert(size);
            bytes += p.metadata().map(|m| m.len()).unwrap_or_default();
            let Some(path) = p.to_str() else { break };
            paths.push(path.to_owned())
        }
        if sizes.len() != 1 || paths.len() != group.len() {
            continue;
        }
        let n = paths.len();
        let found = movies
            .get_or_init(|| nearby(dir))
            .iter()
            .find(|(_, sec, fps)| (*sec * *fps - n as f64).abs() <= 3f64.max(n as f64 * 0.005));
        let label = format!("{prefix}*.{ext} · {n}");
        let mut i = item(
            &label,
            &paths[0],
            bytes,
            if found.is_some() {
                Tier::Regenerable
            } else {
                Tier::Yours
            },
            "",
        );
        if let Some((name, sec, fps)) = found {
            i.reason = format!("{name} · {n} ≈ {sec:.3}s × {fps:.3} fps");
            i.preselected = true
        }
        i.action = Some(ReclaimAction::Frames {
            paths,
            matched: i.preselected,
        });
        let mut x = thing(
            ThingKind::Media,
            &label,
            &dir.to_string_lossy(),
            bytes,
            vec![i],
        );
        x.id.push_str(&format!(":{prefix}.{ext}"));
        out.push(x)
    }
    out
}
pub(crate) fn verify(paths: &[String], matched: bool) -> Result<()> {
    let dir = paths
        .first()
        .and_then(|p| Path::new(p).parent())
        .ok_or_else(|| anyhow::anyhow!("Missing frames"))?;
    ensure!(scan(dir).iter().any(|x|matches!(&x.items[0].action,Some(ReclaimAction::Frames{paths:p,matched:m}) if p==paths&&*m==matched)),"Frame sequence changed");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn element(id: &[u8], b: &[u8]) -> Vec<u8> {
        [id, &[128 + b.len() as u8], b].concat()
    }
    #[test]
    fn webm_track() {
        let info = element(
            &[0x15, 0x49, 0xa9, 0x66],
            &element(&[0x44, 0x89], &1000f64.to_be_bytes()),
        );
        let track = element(
            &[174],
            &[
                element(&[131], &[1]),
                element(&[0x23, 0xe3, 0x83], &40000000u32.to_be_bytes()),
            ]
            .concat(),
        );
        let tracks = element(&[0x16, 0x54, 0xae, 0x6b], &track);
        let segment = element(&[0x18, 0x53, 0x80, 0x67], &[info, tracks].concat());
        assert_eq!(ebml(&segment), Some((1., 25.)));
        assert_eq!(ebml(&segment[..10]), None)
    }
    #[test]
    fn big_endian_camera() {
        assert_eq!(exif(b"MM\0*\0\0\0\x08\0\x01\x01\x10"), Some(true));
        assert!(exif(b"II*\0\xff\xff\xff\xff").is_none())
    }
}
