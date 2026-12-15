use super::composer::{BarEvents, Composer, TuneConfig, TuneHistory};
use super::fx::FxChain;
use super::rng::Rng;
use super::synth::Synth;
use super::theory::Mood;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum FadeState {
    Steady,
    FadingOut,
    FadingIn,
}

pub struct Engine {
    sample_rate: u32,
    master_rng: Rng,
    mood: Mood,
    tune_index: u64,
    history: TuneHistory,

    composer: Composer,
    bar_events: BarEvents,
    event_cursor: usize,
    sample_in_bar: u32,
    tail_remaining: u32,
    in_tail: bool,

    fade_state: FadeState,
    fade_gain: f32,
    fade_out_step: f32,
    fade_in_step: f32,

    synth: Box<Synth>,
    fx: Box<FxChain>,
}

impl Engine {
    pub fn new(seed: u64, sample_rate: u32) -> Self {
        Self::with_mood(seed, sample_rate, Mood::Focus)
    }

    pub fn with_mood(seed: u64, sample_rate: u32, mood: Mood) -> Self {
        let sr = sample_rate.max(8000);
        let mut master_rng = Rng::new(seed);
        let mut history = TuneHistory::new();
        let first_tune_seed = master_rng.next_u64();
        let mut composer = Composer::new_with_history(first_tune_seed, mood, &mut history);

        let mut synth = Box::new(Synth::new(sr, seed));
        let mut fx = Box::new(FxChain::new(sr, seed));
        synth.apply_tune(&composer.config);
        fx.apply_tune(&composer.config);

        let mut bar_events = BarEvents::empty();
        composer.generate_next_bar(sr, &mut bar_events);

        Self {
            sample_rate: sr,
            master_rng,
            mood,
            tune_index: 0,
            history,
            composer,
            bar_events,
            event_cursor: 0,
            sample_in_bar: 0,
            tail_remaining: 0,
            in_tail: false,
            fade_state: FadeState::FadingIn,
            fade_gain: 0.0,
            fade_out_step: 1.0 / (1.0 * sr as f32),
            fade_in_step: 1.0 / (0.35 * sr as f32),
            synth,
            fx,
        }
    }

    pub fn mood(&self) -> Mood {
        self.mood
    }

    pub fn tune_index(&self) -> u64 {
        self.tune_index
    }

    pub fn current_tune(&self) -> &TuneConfig {
        &self.composer.config
    }

    pub fn dropped_events(&self) -> usize {
        self.bar_events.dropped_events
    }

    pub fn set_mood(&mut self, mood: Mood) {
        if self.mood != mood {
            self.mood = mood;
            self.next_tune();
        }
    }

    pub fn set_rain(&mut self, enabled: bool) {
        self.fx.set_rain(enabled);
    }

    pub fn set_crackle(&mut self, enabled: bool) {
        self.fx.set_crackle(enabled);
    }

    /// Smoothly fades out the current tune over ~1 second, then starts a new tune with no click.
    pub fn next_tune(&mut self) {
        self.fade_state = FadeState::FadingOut;
    }

    fn start_fresh_tune(&mut self, clear_fx: bool) {
        let tune_seed = self.master_rng.next_u64();
        self.composer = Composer::new_with_history(tune_seed, self.mood, &mut self.history);
        self.tune_index = self.tune_index.wrapping_add(1);

        if clear_fx {
            self.synth.reset_voices();
            self.fx.clear_tails();
        }
        self.synth.apply_tune(&self.composer.config);
        self.fx.apply_tune(&self.composer.config);

        self.composer
            .generate_next_bar(self.sample_rate, &mut self.bar_events);
        self.event_cursor = 0;
        self.sample_in_bar = 0;
        self.in_tail = false;
        self.tail_remaining = 0;
        self.fade_state = FadeState::FadingIn;
    }

    /// Renders interleaved stereo `[L, R, L, R, ...]` samples into `out`.
    /// Zero heap allocations.
    pub fn render(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        for f in 0..frames {
            // 1. Dispatch any musical events scheduled for this exact sample.
            let mut kick_trig = 0.0f32;
            if !self.in_tail {
                while self.event_cursor < self.bar_events.len
                    && self.bar_events.events[self.event_cursor].sample_offset <= self.sample_in_bar
                {
                    let ev = self.bar_events.events[self.event_cursor];
                    let k = self.synth.trigger(&ev);
                    if k > kick_trig {
                        kick_trig = k;
                    }
                    self.event_cursor += 1;
                }

                self.sample_in_bar += 1;
                if self.sample_in_bar >= self.bar_events.bar_samples {
                    if self.composer.is_finished() {
                        // Enter ~2.0 second decaying tail before next tune.
                        self.in_tail = true;
                        self.tail_remaining = self.sample_rate * 2;
                    } else {
                        self.composer
                            .generate_next_bar(self.sample_rate, &mut self.bar_events);
                        self.event_cursor = 0;
                        self.sample_in_bar = 0;
                    }
                }
            } else if self.tail_remaining > 0 {
                self.tail_remaining -= 1;
            } else {
                // Natural transition to next tune (let any remaining soft tail blend naturally).
                self.start_fresh_tune(false);
            }

            // 2. Advance music-only tune transition fade envelope (guarantees clickless
            // `next_tune()` while rain and crackle continue unchanged).
            let music_fade = match self.fade_state {
                FadeState::Steady => 1.0,
                FadeState::FadingOut => {
                    self.fade_gain -= self.fade_out_step;
                    if self.fade_gain <= 0.0 {
                        self.fade_gain = 0.0;
                        self.start_fresh_tune(true);
                    }
                    self.fade_gain
                }
                FadeState::FadingIn => {
                    self.fade_gain += self.fade_in_step;
                    if self.fade_gain >= 1.0 {
                        self.fade_gain = 1.0;
                        self.fade_state = FadeState::Steady;
                    }
                    self.fade_gain
                }
            };

            // 3. Render synth and FX chain (ambience added after music_fade, limiter last).
            let syn = self.synth.render_sample();
            let (l, r) = self.fx.process(syn, kick_trig, music_fade);

            out[f * 2] = l;
            out[f * 2 + 1] = r;
        }
    }
}
