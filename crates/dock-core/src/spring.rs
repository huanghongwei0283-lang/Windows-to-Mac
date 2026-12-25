use std::f32::consts::PI;

const MAX_DT: f32 = 0.05;
const MAX_SUBSTEP: f32 = 1.0 / 240.0;
const VALUE_EPS: f32 = 1e-3;
const VELOCITY_EPS: f32 = 1e-2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    pub stiffness: f32,
    pub damping: f32,
}

impl SpringParams {
    pub const fn new(stiffness: f32, damping: f32) -> Self {
        Self { stiffness, damping }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Spring {
    pub const fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, val: f32) {
        self.value = val;
        self.target = val;
        self.velocity = 0.0;
    }

    pub fn is_active(&self) -> bool {
        (self.target - self.value).abs() >= VALUE_EPS || self.velocity.abs() >= VELOCITY_EPS
    }

    /// Advances the spring with fixed sub-stepping using semi-implicit Euler.
    /// Returns `true` while still moving, `false` once settled at target.
    pub fn step(&mut self, dt: f32, params: SpringParams) -> bool {
        if !self.is_active() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }

        let clamped_dt = if dt.is_finite() {
            dt.clamp(0.0, MAX_DT)
        } else {
            0.0
        };
        if clamped_dt == 0.0 {
            return true;
        }

        let steps = (clamped_dt / MAX_SUBSTEP).ceil().max(1.0) as u32;
        let h = clamped_dt / steps as f32;
        let k = params.stiffness.max(1.0);
        let c = params.damping.max(0.1);

        for _ in 0..steps {
            let acc = k * (self.target - self.value) - c * self.velocity;
            self.velocity += acc * h;
            self.value += self.velocity * h;
        }

        if !self.is_active() || !self.value.is_finite() || !self.velocity.is_finite() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }

        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BounceMode {
    Tap,
    Launch,
    Attention,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BounceState {
    mode: Option<BounceMode>,
    elapsed: f32,
    height: f32,
}

impl Default for BounceState {
    fn default() -> Self {
        Self {
            mode: None,
            elapsed: 0.0,
            height: 18.0,
        }
    }
}

impl BounceState {
    const TAP_DURATION: f32 = 0.36;
    const LAUNCH_CYCLE: f32 = 0.62;
    const LAUNCH_MAX_DURATION: f32 = 2.48;
    const ATTENTION_CYCLE: f32 = 0.44;
    const ATTENTION_MAX_DURATION: f32 = 1.05;

    pub fn trigger(&mut self, mode: BounceMode, height: f32) {
        self.mode = Some(mode);
        self.elapsed = 0.0;
        self.height = height.max(0.0);
    }

    pub fn cancel_launch(&mut self) {
        if self.mode == Some(BounceMode::Launch) {
            self.mode = None;
            self.elapsed = 0.0;
        }
    }

    pub fn is_active(&self) -> bool {
        self.mode.is_some()
    }

    pub fn mode(&self) -> Option<BounceMode> {
        self.mode
    }

    /// Steps the bounce animation forward. Returns `true` if still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        let Some(mode) = self.mode else {
            return false;
        };

        let clamped_dt = if dt.is_finite() {
            dt.clamp(0.0, MAX_DT)
        } else {
            0.0
        };
        self.elapsed += clamped_dt;

        let max_duration = match mode {
            BounceMode::Tap => Self::TAP_DURATION,
            BounceMode::Launch => Self::LAUNCH_MAX_DURATION,
            BounceMode::Attention => Self::ATTENTION_MAX_DURATION,
        };

        if self.elapsed >= max_duration {
            self.mode = None;
            self.elapsed = 0.0;
            return false;
        }

        true
    }

    /// Upward displacement in logical pixels (`>= 0.0`).
    pub fn offset_y(&self) -> f32 {
        let Some(mode) = self.mode else {
            return 0.0;
        };

        match mode {
            BounceMode::Tap => {
                let t = (self.elapsed / Self::TAP_DURATION).clamp(0.0, 1.0);
                // Crisp single arc that returns cleanly to 0.
                (PI * t).sin().powf(0.85) * self.height * 0.55
            }
            BounceMode::Launch => {
                let cycle_index = (self.elapsed / Self::LAUNCH_CYCLE).floor();
                let local_t =
                    ((self.elapsed % Self::LAUNCH_CYCLE) / Self::LAUNCH_CYCLE).clamp(0.0, 1.0);
                let decay = 0.72_f32.powf(cycle_index);
                (PI * local_t).sin().abs() * self.height * decay
            }
            BounceMode::Attention => {
                // Gentle two-hop macOS notification bounce.
                let hop_idx = (self.elapsed / Self::ATTENTION_CYCLE).floor() as u32;
                let hop_scale = match hop_idx {
                    0 => 0.85,
                    1 => 0.55,
                    _ => return 0.0,
                };
                let local_t =
                    ((self.elapsed % Self::ATTENTION_CYCLE) / Self::ATTENTION_CYCLE).clamp(0.0, 1.0);
                (PI * local_t).sin().abs() * self.height * hop_scale
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_and_settles() {
        let mut s = Spring::new(0.0);
        s.set_target(100.0);
        let params = SpringParams::new(420.0, 30.0);
        let mut active = true;
        for _ in 0..240 {
            active = s.step(1.0 / 60.0, params);
            if !active {
                break;
            }
        }
        assert!(!active, "spring should settle");
        assert_eq!(s.value, 100.0);
        assert_eq!(s.velocity, 0.0);
    }

    #[test]
    fn spring_remains_stable_on_large_dt_spike() {
        let mut s = Spring::new(1.0);
        s.set_target(1.62);
        let params = SpringParams::new(420.0, 30.0);
        for _ in 0..60 {
            s.step(1.0, params);
            assert!(s.value.is_finite());
            assert!(s.value >= 0.9 && s.value <= 2.2);
        }
        assert_eq!(s.value, 1.62);
        assert!(!s.is_active());
    }

    #[test]
    fn spring_overshoot_controlled_by_damping() {
        let mut s = Spring::new(0.0);
        s.set_target(1.0);
        let crit = SpringParams::new(400.0, 40.0);
        let mut max_val = 0.0_f32;
        for _ in 0..180 {
            s.step(1.0 / 120.0, crit);
            max_val = max_val.max(s.value);
        }
        assert!(max_val <= 1.01, "critically damped spring overshot: {max_val}");
        assert_eq!(s.value, 1.0);
    }

    #[test]
    fn bounce_offset_non_negative_and_terminates() {
        let mut b = BounceState::default();
        b.trigger(BounceMode::Tap, 20.0);
        let mut peak = 0.0_f32;
        for _ in 0..60 {
            let y = b.offset_y();
            assert!(y >= 0.0);
            peak = peak.max(y);
            if !b.step(1.0 / 60.0) {
                break;
            }
        }
        assert!(peak > 5.0);
        assert!(!b.is_active());
        assert_eq!(b.offset_y(), 0.0);

        b.trigger(BounceMode::Launch, 24.0);
        for _ in 0..200 {
            assert!(b.offset_y() >= 0.0);
            if !b.step(1.0 / 60.0) {
                break;
            }
        }
        assert!(!b.is_active());
        assert_eq!(b.offset_y(), 0.0);
    }

    #[test]
    fn launch_bounce_cancels_early() {
        let mut b = BounceState::default();
        b.trigger(BounceMode::Launch, 18.0);
        b.step(0.1);
        assert!(b.is_active());
        b.cancel_launch();
        assert!(!b.is_active());
        assert_eq!(b.offset_y(), 0.0);
    }

    #[test]
    fn attention_bounce_non_negative_and_terminates() {
        let mut b = BounceState::default();
        b.trigger(BounceMode::Attention, 20.0);
        let mut peak = 0.0_f32;
        for _ in 0..120 {
            let y = b.offset_y();
            assert!(y >= 0.0);
            peak = peak.max(y);
            if !b.step(1.0 / 60.0) {
                break;
            }
        }
        assert!(peak > 10.0);
        assert!(!b.is_active());
        assert_eq!(b.offset_y(), 0.0);
    }
}
