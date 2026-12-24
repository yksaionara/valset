//! Agent, rank, map and gun pictures. Downloaded once, kept on disk, and scaled on a background
//! thread to exactly the size they're shown at, so only small copies stay in memory.
use crate::gfx::Pic;
use crate::live::spawn;
use crate::util::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fit {
    /// all of it, without the see-through border around it
    Contain,
    /// fill the box and cut off what sticks out
    Cover,
    /// head and shoulders out of an agent's full-size artwork
    Bust,
}
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Key {
    url: String,
    w: i32,
    h: i32,
    fit: Fit,
}
enum Slot {
    Loading,
    Ready(Rc<Pic>),
    Failed(f64),
}

pub struct Images {
    map: HashMap<Key, Slot>,
    jobs: Sender<Key>,
    done: Receiver<(Key, Option<Pic>)>,
}

impl Images {
    pub fn new() -> Images {
        let (jobs, rx) = channel::<Key>();
        let (tx, done) = channel();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..2 {
            let (rx, tx) = (rx.clone(), tx.clone());
            spawn(move || loop {
                let job = lock(&rx).recv();
                let Ok(k) = job else { return };
                let pic = std::panic::catch_unwind(|| load(&k)).ok().flatten();
                if tx.send((k, pic)).is_err() {
                    return;
                }
                wake();
            });
        }
        Images { map: HashMap::new(), jobs, done }
    }

    /// Take in finished pictures. True if there were any.
    pub fn collect(&mut self) -> bool {
        let mut any = false;
        while let Ok((k, p)) = self.done.try_recv() {
            self.map.insert(k, p.map_or(Slot::Failed(now()), |p| Slot::Ready(Rc::new(p))));
            any = true;
        }
        any
    }

    /// The picture at this size, or None while it loads (or if it can't be had).
    pub fn get(&mut self, url: &str, w: i32, h: i32, fit: Fit) -> Option<Rc<Pic>> {
        if w < 2 || h < 2 {
            return None;
        }
        let k = Key { url: url.into(), w, h, fit };
        match self.map.get(&k) {
            Some(Slot::Ready(p)) => return Some(p.clone()),
            Some(Slot::Loading) => return None,
            Some(Slot::Failed(at)) if now() - at < 30.0 => return None,
            _ => {}
        }
        if self.map.len() > 250 {
            self.map.retain(|_, s| matches!(s, Slot::Loading)); // sizes left over from resizing
        }
        let _ = self.jobs.send(k.clone());
        self.map.insert(k, Slot::Loading);
        None
    }
}

fn load(k: &Key) -> Option<Pic> {
    let name: String = Sha256::digest(k.url.as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect();
    let file = cache_dir().join("icons").join(name + ".png");
    if let Some(p) = std::fs::read(&file).ok().and_then(|b| decode(&b)) {
        return Some(scale(&p, k));
    }
    let raw = http_bytes("GET", &k.url, &[], None).ok()?;
    // unpacked, the big artwork takes up to 30 MB: one at a time
    static BIG: Mutex<()> = Mutex::new(());
    let _one = (raw.len() > 300_000).then(|| BIG.lock().unwrap_or_else(|e| e.into_inner()));
    let p = decode(&raw)?;
    if p.w > 1400 {
        // the agents' artwork is huge: keep a half-size copy, so it only takes that much memory once
        drop(raw);
        let half = resize(&p, (0, 0, p.w, p.h), p.w / 2, p.h / 2);
        drop(p);
        let _ = encode(&half).map(|b| write_atomic(&file, &b));
        return Some(scale(&half, k));
    }
    let _ = write_atomic(&file, &raw);
    Some(scale(&p, k))
}

fn decode(raw: &[u8]) -> Option<Pic> {
    let mut d = png::Decoder::new(raw);
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    let n = info.color_type.samples();
    let one = |p: &[u8]| {
        let (r, g, b, a) = match n {
            4 => (p[0], p[1], p[2], p[3]),
            3 => (p[0], p[1], p[2], 255),
            2 => (p[0], p[0], p[0], p[1]),
            _ => (p[0], p[0], p[0], 255),
        };
        let m = |c: u8| (c as u32 * a as u32 + 127) / 255;
        (a as u32) << 24 | m(r) << 16 | m(g) << 8 | m(b)
    };
    let px = buf[..info.buffer_size()].chunks_exact(n).map(one).collect();
    Some(Pic { w: info.width as i32, h: info.height as i32, px })
}

/// The part of the picture that isn't see-through: x, y, w, h.
fn solid(p: &Pic) -> (i32, i32, i32, i32) {
    let (mut x0, mut y0, mut x1, mut y1) = (p.w, p.h, 0, 0);
    for y in 0..p.h {
        for x in 0..p.w {
            if p.px[(y * p.w + x) as usize] >> 24 > 12 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    if x0 < x1 { (x0, y0, x1 - x0, y1 - y0) } else { (0, 0, p.w, p.h) }
}

/// Cut the picture as `k.fit` says and bring it to size.
fn scale(p: &Pic, k: &Key) -> Pic {
    let from = match k.fit {
        Fit::Contain => solid(p),
        Fit::Cover => {
            let f = (p.w as f64 / k.w as f64).min(p.h as f64 / k.h as f64);
            let (w, h) = (((k.w as f64 * f) as i32).clamp(1, p.w), ((k.h as f64 * f) as i32).clamp(1, p.h));
            ((p.w - w) / 2, (p.h - h) / 2, w, h)
        }
        Fit::Bust => {
            // faces sit in the middle, a bit under a fifth of the way down
            let w = p.w * 32 / 100;
            let h = (w as f64 * k.h as f64 / k.w as f64) as i32;
            let (w, h) = if h > p.h { ((p.h as f64 * k.w as f64 / k.h as f64) as i32, p.h) } else { (w, h) };
            let y = (p.h * 21 / 100 - h * 45 / 100).clamp(0, p.h - h);
            ((p.w - w) / 2, y, w.max(1), h.max(1))
        }
    };
    let (w, h) = match k.fit {
        Fit::Cover | Fit::Bust => (k.w, k.h),
        Fit::Contain => {
            let f = (k.w as f64 / from.2 as f64).min(k.h as f64 / from.3 as f64);
            (((from.2 as f64 * f).round() as i32).clamp(1, k.w), ((from.3 as f64 * f).round() as i32).clamp(1, k.h))
        }
    };
    resize(p, from, w, h)
}

/// Averages every source pixel under each target pixel, so small icons stay clean.
fn resize(p: &Pic, (sx, sy, sw, sh): (i32, i32, i32, i32), w: i32, h: i32) -> Pic {
    let (fx, fy) = (sw as f64 / w as f64, sh as f64 / h as f64);
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let (y0, y1) = (y as f64 * fy, (y + 1) as f64 * fy);
        for x in 0..w {
            let (x0, x1) = (x as f64 * fx, (x + 1) as f64 * fx);
            let (mut sum, mut area) = ([0f64; 4], 0f64);
            for yy in y0 as i32..(y1.ceil() as i32).min(sh) {
                let wy = y1.min(yy as f64 + 1.0) - y0.max(yy as f64);
                for xx in x0 as i32..(x1.ceil() as i32).min(sw) {
                    let a = wy * (x1.min(xx as f64 + 1.0) - x0.max(xx as f64));
                    let c = p.px[((sy + yy) * p.w + sx + xx) as usize];
                    for (i, s) in sum.iter_mut().enumerate() {
                        *s += a * (c >> (24 - 8 * i) & 255) as f64;
                    }
                    area += a;
                }
            }
            let v = sum.map(|s| (s / area.max(1e-9)).round().min(255.0) as u32);
            px.push(v[0] << 24 | v[1] << 16 | v[2] << 8 | v[3]);
        }
    }
    Pic { w, h, px }
}

fn encode(p: &Pic) -> Option<Vec<u8>> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, p.w as u32, p.h as u32);
    e.set_color(png::ColorType::Rgba);
    e.set_compression(png::Compression::Fast);
    let plain = |c: u32| {
        let a = c >> 24;
        let ch = |s: u32| ((c >> s & 255) * 255 / a.max(1)).min(255) as u8;
        [ch(16), ch(8), ch(0), a as u8]
    };
    let raw: Vec<u8> = p.px.iter().flat_map(|c| plain(*c)).collect();
    e.write_header().ok()?.write_image_data(&raw).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contain_trims_and_keeps_the_shape() {
        // a solid 4x2 block in an 8x8 see-through picture
        let px = (0..64).map(|i| if (2..6).contains(&(i % 8)) && (3..5).contains(&(i / 8)) { 0xffff0000 } else { 0 }).collect();
        let k = Key { url: String::new(), w: 20, h: 20, fit: Fit::Contain };
        let p = scale(&Pic { w: 8, h: 8, px }, &k);
        assert_eq!((p.w, p.h), (20, 10));
        assert!(p.px.iter().all(|c| *c == 0xffff0000));
    }

    #[test]
    fn cover_fills_the_box() {
        let k = Key { url: String::new(), w: 30, h: 10, fit: Fit::Cover };
        let p = scale(&Pic { w: 100, h: 100, px: vec![0xff102030; 10_000] }, &k);
        assert_eq!((p.w, p.h, p.px.len()), (30, 10, 300));
        assert!(p.px.iter().all(|c| *c == 0xff102030));
    }
}
