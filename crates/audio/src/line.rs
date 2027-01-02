//! The shortest queue that holds between two clocks, for one channel of sound. No Windows code, so it can be tested.
//!
//! Sound arrives in packets of one size and leaves in packets of another, so how much is queued goes up and down all the
//! time. What counts is the least that is ever left after taking sound out: more than a little of that is delay for
//! nothing. It is held at `spare` by reading very slightly faster or slower than real time.
use crate::mix::{Table, TAPS};

/// Rounds of `take` that show the least: all ways in which packets of 7 and 10 ms can meet come up in 70 ms.
const ROUNDS: usize = 32;
/// Spare frames at the start, and the most after running dry several times
const SPARE: usize = 96;
const MOST: usize = 480;
/// More than this on top of the spare frames goes away at once, in a short cross-fade. Early on, less is enough.
const EXCESS: usize = 720;
const EARLY: usize = 144;
const FADE: usize = 240;
/// Taper missing sound to and from silence without adding any queued frames.
const EDGE: usize = 96;
const ROOM: usize = 1 << 15;

pub struct Line {
    table: Table,
    queue: Vec<f32>,
    at: usize,
    part: f64,
    speed: f64,
    spare: usize,
    least: usize,
    rounds: usize,
    /// Looks at `least` since the sound came
    looks: usize,
    live: bool,
    /// Largest packet so far. The first sound waits for one more of them, until it is known how packets meet.
    packet: usize,
    /// Times that sound was missing
    pub dry: u32,
    last: f32,
    release: usize,
    attack: usize,
    attack_from: f32,
}

impl Default for Line {
    fn default() -> Self {
        let mut queue = Vec::with_capacity(ROOM);
        queue.resize(TAPS, 0.0);
        Self {
            table: Table::new(),
            queue,
            at: 0,
            part: 0.0,
            speed: 1.0,
            spare: SPARE,
            least: usize::MAX,
            rounds: 0,
            looks: 0,
            live: false,
            packet: 0,
            dry: 0,
            last: 0.0,
            release: 0,
            attack: 0,
            attack_from: 0.0,
        }
    }
}

impl Line {
    fn ready(&self) -> usize {
        (self.queue.len() - self.at).saturating_sub(TAPS)
    }

    /// How much can move to the mixer while keeping the start reserve here?
    pub(crate) fn transferable(&self) -> usize {
        if !self.live {
            return 0;
        }
        // Allow for fractional position and the fastest read below.
        self.ready().saturating_sub(self.packet + self.spare + 1) * 1000 / 1003
    }

    pub fn put(&mut self, sound: &[f32]) {
        self.packet = self.packet.max(sound.len());
        for sound in sound.chunks(ROOM / 4) {
            if self.queue.len() + sound.len() > ROOM {
                self.queue.drain(..self.at);
                self.at = 0;
            }
            if self.queue.len() + sound.len() > ROOM {
                // Nobody reads. Keep the newest sound only.
                self.queue.drain(..ROOM / 2);
            }
            self.queue.extend_from_slice(sound);
        }
    }

    /// Tells how many frames came at once, for sound that is `put` in smaller pieces than it arrived in.
    pub fn note_arrival(&mut self, frames: usize) {
        self.packet = self.packet.max(frames);
    }

    /// Fills `out`, with silence where there is no sound. `lucky` is how many of the frames in the queue came only just
    /// in time. When two clocks are nearly the same they come after `out` was needed some day, so they do not count.
    pub fn take(&mut self, out: &mut [f32], lucky: usize) {
        out.fill(0.0);
        if !self.live && self.ready() < out.len() + self.spare + self.packet {
            self.silence_edge(out);
            return;
        }
        if !self.live {
            self.live = true;
            self.attack_from = self.last * self.release as f32 / EDGE as f32;
            self.release = 0;
            self.looks = 0;
        }
        for i in 0..out.len() {
            if self.ready() < 2 {
                // The silence that follows is the missing time, so the next sound is not late again.
                self.live = false;
                self.dry += 1;
                self.spare = (self.spare + SPARE / 2).min(MOST);
                (self.least, self.rounds) = (usize::MAX, 0);
                self.finish_edge(&mut out[..i]);
                self.release = EDGE;
                self.attack = EDGE;
                self.silence_edge(&mut out[i..]);
                return;
            }
            let x = self.queue[self.at..].as_chunks::<1>().0.first_chunk().expect("a whole window");
            [out[i]] = self.table.read(x, self.part);

            self.part += self.speed;
            self.at += self.part as usize;
            self.part = self.part.fract();
        }
        self.finish_edge(out);
        self.least = self.least.min(self.ready().saturating_sub(lucky));
        self.rounds += 1;
        if self.rounds == ROUNDS {
            let over = self.least as f64 - self.spare as f64;
            self.looks += 1;
            if self.least > self.spare + if self.looks < 8 { EARLY } else { EXCESS } {
                self.skip(self.least - self.spare);
                self.speed = 1.0;
            } else {
                self.speed = 1.0 + (over * 3e-5).clamp(-0.003, 0.003);
            }
            (self.least, self.rounds) = (usize::MAX, 0);
        }
    }

    fn finish_edge(&mut self, out: &mut [f32]) {
        let count = self.attack.min(out.len());
        for value in &mut out[..count] {
            self.attack -= 1;
            let old = self.attack as f32 / EDGE as f32;
            *value = self.attack_from * old + *value * (1.0 - old);
        }
        if let Some(last) = out.last() {
            self.last = *last;
        }
    }
    fn silence_edge(&mut self, out: &mut [f32]) {
        let count = self.release.min(out.len());
        for value in &mut out[..count] {
            self.release -= 1;
            *value = self.last * self.release as f32 / EDGE as f32;
        }
        if self.release == 0 {
            self.last = 0.0;
        }
    }
    /// Leaves out `n` frames.
    fn skip(&mut self, n: usize) {
        let fade = FADE.min(self.ready() - n);
        // From the end, because the two places can overlap
        for i in (0..fade).rev() {
            let k = (i as f32 + 0.5) / fade as f32;
            let to = self.at + n + TAPS / 2 + i;
            self.queue[to] = self.queue[to] * k + self.queue[to - n] * (1.0 - k);
        }
        // The window of the interpolation starts before the fade, so that part comes from the old place too.
        self.queue.copy_within(self.at..self.at + TAPS / 2, self.at + n);
        self.at += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packets of `size` arrive on a clock that is off by `drift`, 480 frames are taken every 10 ms. Returns how late
    /// the sound is, in frames after it was recorded, for each second.
    fn run(size: usize, drift: f64, jitter: f64, seconds: usize) -> (Line, Vec<f64>, f32) {
        let mut line = Line::default();
        let (mut made, mut late, mut before, mut step) = (0usize, vec![], 0.0, 0f32);
        let mut seed = 7u32;
        let mut out = [0.0; 480];
        let turn = std::f64::consts::TAU / 9600.0;
        let mut next = size as f64;
        for round in 1..=seconds * 100 {
            let now = round as f64 * 480.0 + 100.0;
            let mut lucky = 0;
            while next <= now {
                if next > now - 96.0 {
                    lucky += size;
                }
                let x: Vec<f32> = (made..made + size).map(|i| (i as f64 * turn).sin() as f32 * 0.5).collect();
                line.put(&x);
                made += size;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                next = (made + size) as f64 * (1.0 + drift) + jitter * (seed >> 16) as f64 / 65536.0;
            }
            line.take(&mut out, lucky);
            for v in out {
                if round > 200 {
                    step = step.max((v - before).abs());
                }
                before = v;
            }
            if round % 100 == 0 {
                // Sound taken last was made this long ago.
                late.push(now - (made as f64 - line.ready() as f64 - 480.0) * (1.0 + drift));
            }
        }
        (line, late, step)
    }

    #[test]
    fn delay_stays_the_same_for_minutes_whatever_the_clocks_do() {
        for (size, drift) in [(336, 0.0002), (336, -0.0002), (480, 0.0001), (480, 0.0), (480, -0.0001), (336, 0.0)] {
            let (line, late, step) = run(size, drift, 20.0, 600);
            assert_eq!(line.dry, 0, "{size} at {drift} ran dry");
            let after = &late[5..];
            let (low, high) = after.iter().fold((f64::MAX, 0f64), |(l, h), x| (l.min(*x), h.max(*x)));
            println!("{size} at {drift}: {low} to {high} frames");
            assert!(high < 480.0 + 480.0 + 200.0 + size as f64, "{size} at {drift}: {high} frames late");
            assert!(step < 0.5 * std::f32::consts::TAU / 9600.0 * 1.2, "a jump of {step}");
        }
    }

    #[test]
    fn a_pile_of_old_sound_goes_away_without_a_click() {
        let mut line = Line::default();
        let tone: Vec<f32> = (0..9600).map(|i| (i as f32 * 0.02).sin() * 0.5).collect();
        line.put(&tone);
        let mut out = [0.0; 480];
        let (mut before, mut step) = (0.0f32, 0f32);
        for r in 0..200 {
            line.put(&(0..480).map(|i| ((9600 + r * 480 + i) as f32 * 0.02).sin() * 0.5).collect::<Vec<_>>());
            line.take(&mut out, 0);
            for v in out {
                step = step.max((v - before).abs());
                before = v;
            }
        }
        assert!(line.ready() < SPARE + EARLY + 1, "{} still wait", line.ready());
        assert!(step < 0.5 * 0.02 + 1.0 / FADE as f32 * 1.6, "a jump of {step}");
    }

    #[test]
    fn underrun_and_recovery_taper_the_edges_without_adding_frames() {
        let mut l = Line::default();
        let mut block = [0.0; 144];
        l.put(&[0.4; 720]);
        l.put(&[0.4; 720]);
        let mut prev = 0.0f32;
        let mut worst = 0.0f32;
        for round in 0..30 {
            if round == 20 {
                l.put(&[0.4; 720]);
                l.put(&[0.4; 720]);
            }
            l.take(&mut block, 0);
            for x in block {
                if round > 1 {
                    worst = worst.max((x - prev).abs());
                }
                prev = x;
            }
        }
        assert!(l.dry > 0);
        assert!(worst < 0.015, "underrun edge {worst}");
    }

    #[test]
    fn a_packet_in_pieces_waits_like_a_whole_one() {
        let (mut whole, mut pieces) = (Line::default(), Line::default());
        let sound = [0.3; 480];
        let (mut a, mut b) = ([0.0; 144], [0.0; 144]);
        for round in 0..2 {
            whole.put(&sound);
            for x in sound.chunks(128) {
                pieces.put(x);
            }
            pieces.note_arrival(sound.len());
            assert_eq!((whole.packet, pieces.packet), (480, 480));
            whole.take(&mut a, 0);
            pieces.take(&mut b, 0);
            assert_eq!(a, b);
            // One packet is not enough to start with, two are.
            assert_eq!(pieces.live, round == 1);
        }
        pieces.note_arrival(96);
        assert_eq!(pieces.packet, 480);
    }

    #[test]
    fn missing_sound_is_silence_and_makes_it_more_careful() {
        let mut line = Line::default();
        let mut out = [1.0; 480];
        line.take(&mut out, 0);
        assert_eq!(out, [0.0; 480]);
        line.put(&[0.1; 600]);
        line.put(&[0.1; 600]);
        line.take(&mut out, 0);
        assert!((out[300] - 0.1).abs() < 1e-3);
        line.take(&mut out, 0);
        line.take(&mut out, 0);
        assert_eq!((line.dry, line.spare), (1, SPARE * 3 / 2));
    }
}
