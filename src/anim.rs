//! Movement. Every moving thing has a key; its state lives here only while it's being drawn, so
//! something that comes back on screen plays its entrance again. A few bytes each, nothing else.
use crate::util::now;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

struct Spring {
    at: f32,
    speed: f32,
    seen: u32,
}
struct Clock {
    start: f64,
    seen: u32,
}

pub struct Anim {
    pub t: f64,
    pub dt: f32,
    /// something is still moving, so another frame is needed
    pub busy: bool,
    pub on: bool,
    /// set to step through time by hand (tests, recordings)
    pub fake: Option<f64>,
    frame: u32,
    springs: HashMap<u64, Spring>,
    clocks: HashMap<u64, Clock>,
}

fn id(k: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    k.hash(&mut h);
    h.finish()
}
/// Quick start, soft landing.
pub fn ease_out(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(4)
}
/// Soft start and landing.
pub fn ease_in_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (2.0 - 2.0 * x).powi(3) / 2.0 }
}
/// Goes a little past the end and settles back.
pub fn ease_pop(x: f32) -> f32 {
    let y = x.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.7 * y * y * y + 1.7 * y * y
}
pub fn lerp(a: f32, b: f32, f: f32) -> f32 {
    a + (b - a) * f
}

impl Anim {
    pub fn new() -> Anim {
        Anim { t: now(), dt: 0.0, busy: false, on: true, fake: None, frame: 0, springs: HashMap::new(), clocks: HashMap::new() }
    }

    /// Call at the start of every frame.
    pub fn begin(&mut self, on: bool) {
        let t = self.fake.unwrap_or_else(now);
        // after a pause, carry on as if the last frame was just now
        self.dt = if self.busy { ((t - self.t) as f32).clamp(0.0, 0.05) } else { 1.0 / 60.0 };
        (self.t, self.on, self.busy) = (t, on, false);
        self.frame = self.frame.wrapping_add(1);
    }
    /// And at the end: forget what wasn't drawn.
    pub fn end(&mut self) {
        let f = self.frame;
        self.springs.retain(|_, s| s.seen == f);
        self.clocks.retain(|_, c| c.seen == f);
    }

    /// Glide towards `to`; starts at `from` when it's new. `w` is how quick (10 calm, 25 snappy).
    pub fn glide_from(&mut self, key: impl Hash, from: f32, to: f32, w: f32) -> f32 {
        let (f, dt) = (self.frame, self.dt);
        let s = self.springs.entry(id(key)).or_insert(Spring { at: from, speed: 0.0, seen: f });
        s.seen = f;
        if !self.on {
            (s.at, s.speed) = (to, 0.0);
            return to;
        }
        // a spring with just enough damping to never overshoot
        let (e, d) = ((-w * dt).exp(), s.at - to);
        let k = (s.speed + w * d) * dt;
        s.speed = (s.speed - w * k) * e;
        s.at = to + (d + k) * e;
        let close = (to.abs() * 0.0005).clamp(0.002, 0.3);
        if (s.at - to).abs() < close && s.speed.abs() < close * 20.0 {
            (s.at, s.speed) = (to, 0.0);
        } else {
            self.busy = true;
        }
        s.at
    }
    pub fn glide(&mut self, key: impl Hash, to: f32, w: f32) -> f32 {
        self.glide_from(key, to, to, w)
    }
    pub fn glide_if(&mut self, key: impl Hash, on: bool, w: f32) -> f32 {
        self.glide(key, on as i32 as f32, w)
    }

    /// 0 to 1 over `secs`, starting `delay` after the key first shows up. Not eased.
    pub fn enter(&mut self, key: impl Hash, delay: f32, secs: f32) -> f32 {
        if !self.on {
            return 1.0;
        }
        let (t, f) = (self.t, self.frame);
        let c = self.clocks.entry(id(key)).or_insert(Clock { start: t, seen: f });
        c.seen = f;
        let x = (((t - c.start) as f32 - delay) / secs).clamp(0.0, 1.0);
        self.busy |= x < 1.0;
        x
    }
    /// A wave that keeps going, for things that are loading.
    pub fn wave(&mut self, secs: f64) -> f32 {
        if !self.on {
            return 0.5;
        }
        self.busy = true;
        ((self.t / secs).fract()) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glides_arrive_and_go_quiet() {
        let mut a = Anim::new();
        a.fake = Some(0.0);
        let (mut last, mut frames) = (0.0, 0);
        for i in 0..200 {
            a.fake = Some(i as f64 / 60.0);
            a.begin(true);
            let v = a.glide_from("x", 0.0, 100.0, 18.0);
            assert!(v >= last - 0.01 && v <= 100.01, "went backwards or past the end: {last} -> {v}");
            last = v;
            a.end();
            if !a.busy {
                break;
            }
            frames = i;
        }
        assert_eq!(last, 100.0);
        assert!(frames < 60, "took {frames} frames");
        a.begin(true);
        a.end();
        assert!(a.springs.is_empty(), "forgotten once it's off screen");
    }
}
