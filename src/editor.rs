use crate::analyzer::{Analyzer, Density, FftPoint, Speed};
use crate::spectrum_capture::Capture as SpectrumCapture;
use crate::stereo_view::CorrelationHistory;
use crate::dsp::{beat_label, CompSettings, FreqAnalyzer};
use crate::style::*;
use crate::sub::{SubView, DELAY_S};
use crate::view::{bar_seconds, freeze_window, history_capacity, History, BARS, MILLIS};
use crate::trace::{column_range, column_trace};
use crate::{ChannelMode, Frame, LevelLine, ScopeParams, Shared, UiSettings, ViewMode};
use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, resizable_window::ResizableWindow};
use nih_plug_egui::egui::{
    self, Align2, Color32, FontId, FontData, FontDefinitions, FontFamily, Pos2, Rect, Sense, Shape,
    Stroke, TextureHandle, Vec2,
};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

pub const WIDTH: u32 = 1100;
pub const HEIGHT: u32 = 760;

const LEVEL_COLOR: Color32 = Color32::from_rgb(235, 235, 245);
const COMP_COLOR: Color32 = Color32::from_rgb(255, 255, 255);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    L,
    R,
    M,
    S,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::L => "LEFT",
            Kind::R => "RIGHT",
            Kind::M => "MID",
            Kind::S => "SIDE",
        }
    }
}

#[inline]
fn val(f: &Frame, k: Kind, sc: bool) -> f32 {
    let (l, r) = if sc { (f.sl, f.sr) } else { (f.l, f.r) };
    match k {
        Kind::L => l,
        Kind::R => r,
        Kind::M => (l + r) * 0.5,
        Kind::S => (l - r) * 0.5,
    }
}

fn lanes_for(m: ChannelMode) -> &'static [Kind] {
    match m {
        ChannelMode::LR => &[Kind::L, Kind::R],
        ChannelMode::MS => &[Kind::M, Kind::S],
        ChannelMode::Left => &[Kind::L],
        ChannelMode::Right => &[Kind::R],
        ChannelMode::Mid => &[Kind::M],
        ChannelMode::Side => &[Kind::S],
    }
}

fn to_db(a: f32) -> f32 {
    20.0 * a.abs().max(1e-9).log10()
}

fn format_level(amplitude: f32) -> String {
    if amplitude.abs() <= 1e-9 { "−∞ dBFS".into() } else { format!("{:.1} dBFS", to_db(amplitude)) }
}

fn from_db(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

struct Capture {
    frames: Vec<Frame>,
    sr: f32,
    tempo: f32,
    bpb: f32,
    start: f64,
    samples: usize,
    base: f64,
    bars: Option<u32>,
}

#[derive(Default)]
struct CompCache {
    key: Option<(CompSettings, bool, usize, usize, bool)>,
    start: usize,
    gain: Vec<f32>,
    gr: Vec<f32>,
}

struct AnalyzerView {
    dsp: Analyzer,
    rate: f32,
    density: Density,
    bank: bool,
    mode: ViewMode,
    next: u64,
    pending_samples: usize,
    pending_power: f64,
    live: Vec<FftPoint>,
    raw: Vec<FftPoint>,
    corr: CorrelationHistory,
}

struct PendingSpectrum {
    bank: bool,
    density: Density,
    rate: f32,
    after_sample: u64,
    recorded: SpectrumCapture,
}

/// Use one fixed logarithmic bucket per 1/48 octave for captured FFT spectra.
/// Keep the highest measured bin in each occupied bucket, without inventing
/// narrow-band data where the FFT does not have individual bins.
fn capture_fft_points(points: &[FftPoint]) -> Vec<FftPoint> {
    let mut out: Vec<FftPoint> = Vec::new();
    let mut bucket = -1;
    for p in points.iter().filter(|p| (20.0..=20_000.0).contains(&p.hz)) {
        let at = ((p.hz/20.0).log2()*48.0).floor() as i32;
        if at == bucket {
            let q = out.last_mut().unwrap();
            q.db = q.db.max(p.db);
        } else {
            bucket = at;
            out.push(FftPoint { hz: (20.0 * 2.0_f32.powf((at as f32 + 0.5)/48.0)).min(20_000.0), db:p.db });
        }
    }
    out
}

fn smooth_spectrum(previous: &mut Vec<FftPoint>, fresh: &[FftPoint], seconds: f32, speed: Speed) {
    if previous.len()!=fresh.len() {
        previous.clear();
        previous.extend_from_slice(fresh);
        return;
    }
    let rise=1.0-(-seconds/(speed.seconds()*0.65)).exp();
    let fall=1.0-(-seconds/(speed.seconds()*1.35)).exp();
    for (cur, p) in previous.iter_mut().zip(fresh) {
        cur.hz = p.hz;
        cur.db += (p.db-cur.db)*if p.db>=cur.db {rise}else{fall};
    }
}

pub struct EditorData {
    consumer: rtrb::Consumer<Frame>,
    analysis: Option<AnalyzerView>,
    pending_spectrum: Option<PendingSpectrum>,
    show_spectrum_capture: bool,
    capture_notice: Option<&'static str>,
    shared: Arc<Shared>,
    live: History,
    live_total: u64,
    live_rate: f32,
    sub: SubView,
    capture: Option<Capture>,
    scroll_steps: f32,
    /// Ruler endpoints as source indices (frozen) or offsets from the newest sample (live).
    ruler: Option<(f64, f64, Kind)>,
    ruler_dragging: bool,
    show_adv: bool,
    comp: CompCache,
    analyzer: Option<FreqAnalyzer>,
    freq_cache: Option<((i64, u8, bool), Option<f32>)>,
    metal: Option<TextureHandle>,
    logo: Option<TextureHandle>,
}

impl EditorData {
    pub fn new(consumer: rtrb::Consumer<Frame>, shared: Arc<Shared>) -> Self {
        Self {
            consumer,
            analysis: None,
            pending_spectrum: None,
            show_spectrum_capture: true,
            capture_notice: None,
            shared,
            live: History::default(),
            live_total: 0,
            live_rate: 0.0,
            sub: SubView::default(),
            capture: None,
            scroll_steps: 0.0,
            ruler: None,
            ruler_dragging: false,
            show_adv: false,
            comp: CompCache::default(),
            analyzer: None,
            freq_cache: None,
            metal: None,
            logo: None,
        }
    }

    fn pull(&mut self) {
        let sr = self.shared.sample_rate.load(Ordering::Relaxed).max(1.0);
        let bpm = self.shared.tempo.load(Ordering::Relaxed);
        let bpb = self.shared.beats_per_bar.load(Ordering::Relaxed);
        if (self.live_rate - sr).abs() > 0.5 {
            self.live.clear();
            self.live_total = 0;
            self.live_rate = sr;
            self.sub.clear_live();
        }
        let cap = history_capacity(sr, bpm, bpb);
        let n = self.consumer.slots();
        // Discard from the front before appending, so storage doesn't repeatedly
        // reorganize all of a long window when the input wraps.
        self.live.drop_front((self.live.len() + n).saturating_sub(cap));
        if n == 0 {
            return;
        }
        let Ok(chunk) = self.consumer.read_chunk(n) else { return };
        let (a, b) = chunk.as_slices();
        for f in a.iter().chain(b.iter()).skip(n.saturating_sub(cap)) {
            self.live.push(*f);
        }
        chunk.commit_all();
        self.live_total += n as u64;
    }

    fn advance_analyzer(&mut self, mode: ViewMode, bank: bool, density: Density, speed: Speed) {
        let rate = self.live_rate.max(1000.0);
        let history = self.live.slice();
        let first = self.live_total-history.len() as u64;
        let oldest = first.max(self.live_total.saturating_sub((rate*0.8) as u64));
        if self.analysis.as_ref().is_none_or(|a| (a.rate-rate).abs()>0.5 || a.bank!=bank
            || a.density!=density || a.mode!=mode || a.next<oldest || a.next>self.live_total) {
            let mut dsp=Analyzer::new(rate);
            if bank {dsp.set_density(density);}
            self.analysis=Some(AnalyzerView {dsp,rate,density,bank,mode,next:oldest,
                pending_samples:0,pending_power:0.,live:Vec::new(),raw:Vec::new(),corr:CorrelationHistory::default()});
        }
        let analysis=self.analysis.as_mut().unwrap();
        let tick=if bank {(rate/20.).round().max(1.) as usize} else {analysis.dsp.fft_hop()};
        let mut i=(analysis.next-first) as usize;
        let mut input=[[0.0_f32;2];512];
        while i<history.len() {
            let n=(history.len()-i).min(input.len()).min(tick-analysis.pending_samples);
            for (pair,f) in input.iter_mut().zip(&history[i..i+n]) {
                *pair=[f.l,f.r];
                if f.l.is_finite() && f.r.is_finite() {
                    let (l,r)=(f.l as f64,f.r as f64);
                    analysis.pending_power+=0.5*(l*l+r*r);
                }
            }
            analysis.dsp.feed(&input[..n],!bank,bank);
            analysis.pending_samples+=n;
            i+=n;
            if analysis.pending_samples==tick {
                let mean_power=analysis.pending_power/tick as f64;
                analysis.pending_samples=0;
                analysis.pending_power=0.;
                if mode==ViewMode::Stereo {
                    analysis.corr.push(analysis.dsp.bands());
                } else if bank || analysis.dsp.fft_ready() {
                    analysis.raw.clear();
                    if bank {
                        analysis.raw.extend(analysis.dsp.bands().iter().map(|b|FftPoint {
                            hz:b.hz,db:10.0*((b.left+b.right)*0.5).max(1e-14).log10(),
                        }));
                    } else {analysis.raw.extend_from_slice(analysis.dsp.fft());}
                    smooth_spectrum(&mut analysis.live,&analysis.raw,tick as f32/rate,speed);
                    if let Some(c)=self.pending_spectrum.as_mut().filter(|c|
                        c.bank==bank && (!bank || c.density==density) && (c.rate-rate).abs()<=0.5
                        && first+i as u64>=c.after_sample+tick as u64 && mean_power>3.1623e-8) {
                        // Use raw analyzer statistics, never the user's display-speed filter.
                        if bank {c.recorded.push(&analysis.raw);} else {c.recorded.push(&capture_fft_points(&analysis.raw));}
                    }
                }
            }
        }
        analysis.next=self.live_total;
    }

    fn finish_spectrum_capture(&mut self, params:&ScopeParams) {
        if let Some(c)=self.pending_spectrum.take() {
            if let Some(snapshot)=c.recorded.finish() {
                let mut saved=params.spectrum_snapshots.write().unwrap();
                if c.bank {saved.filter_bank=Some((c.density,snapshot));} else {saved.fft=Some(snapshot);}
                self.show_spectrum_capture=true;
                self.capture_notice=None;
            } else {
                self.capture_notice=Some("NO AUDIO CAPTURED");
            }
        }
    }

    fn toggle_freeze(&mut self, visible_samples: usize, delay: usize, bars: Option<u32>, sr: f32, bpm: f32, bpb: f32) {
        if self.capture.take().is_none() {
            if self.live.len() <= delay { return; }
            let (r, start, base) = freeze_window(self.live.len(), visible_samples, delay, (sr * DELAY_S).round() as usize);
            self.capture = Some(Capture {
                frames: self.live.slice()[r].to_vec(), sr, tempo: bpm, bpb, start,
                samples: visible_samples, base, bars,
            });
        }
        self.sub.clear_frozen();
        self.ruler = None;
        self.comp.key = None;
        self.freq_cache = None;
    }

}

pub fn create(
    params: Arc<ScopeParams>,
    data: Arc<Mutex<EditorData>>,
) -> Option<Box<dyn Editor>> {
    let build_data = data.clone();
    let resize_state = params.editor_state.clone();
    create_egui_editor(
        params.editor_state.clone(),
        (),
        move |ctx, _| {
            let mut fonts = FontDefinitions::default();
            fonts.font_data.insert(
                "montserrat".into(),
                Arc::new(FontData::from_static(include_bytes!(
                    "../assets/fonts/Montserrat-Bold.ttf"
                ))),
            );
            fonts
                .families
                .get_mut(&FontFamily::Proportional)
                .unwrap()
                .insert(0, "montserrat".into());
            ctx.set_fonts(fonts);
            let mut d = build_data.lock().unwrap();
            d.metal = Some(metal_texture(ctx));
            d.logo = logo_texture(ctx);
        },
        move |ctx, setter, _| {
            let mut guard = data.lock().unwrap();
            if guard.metal.is_none() {
                guard.metal = Some(metal_texture(ctx));
                guard.logo = logo_texture(ctx);
            }
            ResizableWindow::new("primascope-window")
                .min_size(egui::vec2(950.0, 560.0))
                .show(ctx, &resize_state, |ui| draw(ui, setter, &params, &mut guard));
            ctx.request_repaint();
        },
    )
}

fn draw(ui: &mut egui::Ui, setter: &ParamSetter, params: &ScopeParams, d: &mut EditorData) {
    d.pull();

    let full = ui.max_rect();
    if let Some(metal) = &d.metal {
        draw_background(ui, full, metal);
    }

    // ---------------------------------------------------------------- header
    let header_y = full.top() + 31.0;
    if let Some(logo) = &d.logo {
        let h = 28.0;
        let w = h * logo.size()[0] as f32 / logo.size()[1] as f32;
        let r = Rect::from_center_size(Pos2::new(full.left() + 47.0, header_y), Vec2::new(w, h));
        ui.painter().image(
            logo.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), PINK,
        );
    }
    label(ui, Pos2::new(full.left() + 72.0, header_y), Align2::LEFT_CENTER, "ANALYSIS", 18.0, TEXT);
    ui.painter().line_segment(
        [Pos2::new(full.left() + 178.0, header_y - 10.0), Pos2::new(full.left() + 178.0, header_y + 10.0)],
        Stroke::new(1.0_f32, Color32::from_rgb(62, 60, 69)),
    );
    let mut settings = params.ui.read().unwrap().clone();
    let settings_before = settings.clone();
    let mode_slot = Rect::from_min_size(Pos2::new(full.left() + 192.0, header_y - 13.0), Vec2::new(138.0, 26.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(mode_slot).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        ui.spacing_mut().interact_size.y = 25.0;
        egui::ComboBox::from_id_salt("analysis-mode").width(124.0).selected_text(settings.view_mode.label())
            .show_ui(ui, |ui| {
                for mode in [ViewMode::Scope, ViewMode::Spectrum, ViewMode::Stereo] {
                    ui.selectable_value(&mut settings.view_mode, mode, mode.label());
                }
            });
    });
    if settings.view_mode != ViewMode::Spectrum {
        d.finish_spectrum_capture(params);
    }
    if settings.view_mode != ViewMode::Scope {
        draw_analysis(ui, full, &mut settings, d, params);
        if settings.view_mode != settings_before.view_mode
            || settings.spectrum_bank != settings_before.spectrum_bank
            || settings.spectrum_low != settings_before.spectrum_low
            || settings.band_density != settings_before.band_density
            || settings.spectrum_speed != settings_before.spectrum_speed
            || settings.stereo_correlation != settings_before.stereo_correlation
        {
            *params.ui.write().unwrap() = settings;
        }
        return;
    }
    // Do not run a second analyzer while the oscilloscope is visible.
    d.analysis = None;

    // Channel mode pills
    let modes = [
        ("L / R", ChannelMode::LR),
        ("M / S", ChannelMode::MS),
        ("L", ChannelMode::Left),
        ("R", ChannelMode::Right),
        ("M", ChannelMode::Mid),
        ("S", ChannelMode::Side),
    ];
    let mut x = full.right() - 40.0;
    let sc_rect = Rect::from_min_size(Pos2::new(x - 92.0, header_y - 13.0), Vec2::new(92.0, 26.0));
    let sc_resp = pill(ui, sc_rect, "SIDECHAIN", settings.show_sidechain);
    if sc_resp.clicked() {
        settings.show_sidechain = !settings.show_sidechain;
    }
    x -= 108.0;
    for (name, mode) in modes.iter().rev() {
        let w = if name.len() > 2 { 64.0 } else { 36.0 };
        let r = Rect::from_min_size(Pos2::new(x - w, header_y - 13.0), Vec2::new(w, 26.0));
        if pill(ui, r, name, settings.channel_mode == *mode).clicked() {
            settings.channel_mode = *mode;
        }
        x -= w + 8.0;
    }
    let sub_rect = Rect::from_min_size(Pos2::new(x - 128.0, header_y - 13.0), Vec2::new(128.0, 26.0));
    let sub_button = pill(ui, sub_rect, "SUB CONTROL", settings.sub_control)
        .on_hover_text("Linear-phase 100 Hz low-pass · display only");
    if sub_button.clicked() {
        settings.sub_control = !settings.sub_control;
        d.ruler = None;
        d.comp.key = None;
        d.freq_cache = None;
    }
    if settings.sub_control {
        label(ui, Pos2::new(sub_rect.center().x, sub_rect.bottom() + 10.0), Align2::CENTER_CENTER,
            "100 Hz  /  LINEAR PHASE", 9.0, TEXT_DIM);
    }
    let sc_peak = d.shared.sc_peak.load(Ordering::Relaxed);
    if settings.show_sidechain {
        let txt = if sc_peak > 1e-6 { "SIGNAL" } else { "NO SIGNAL" };
        let col = if sc_peak > 1e-6 { CYAN } else { TEXT_DIM };
        label(ui, Pos2::new(sc_rect.center().x, sc_rect.bottom() + 10.0), Align2::CENTER_CENTER, txt, 9.0, col);
    }

    // ---------------------------------------------------------------- layout
    let adv_h = if d.show_adv { 170.0 } else { 0.0 };
    let screen_rect = Rect::from_min_max(
        Pos2::new(full.left() + 28.0, full.top() + 82.0),
        Pos2::new(full.right() - 28.0, full.bottom() - 28.0 - adv_h - 34.0 - 48.0),
    );
    screen(ui, screen_rect);

    // ---------------------------------------------------------------- data source
    let sr_live = d.live_rate;
    let bpm = d.shared.tempo.load(Ordering::Relaxed);
    let beats = d.shared.beats_per_bar.load(Ordering::Relaxed).max(0.25);
    let selected_bars = BARS[settings.view_bar_idx.min(BARS.len() - 1)];
    let seconds = bar_seconds(selected_bars, bpm, beats);
    let bars_live = seconds.map(|_| selected_bars);
    let window_seconds = seconds.unwrap_or(settings.live_window_ms * 0.001).clamp(0.005, 3600.0);
    let samples_live = (window_seconds * sr_live).round().max(1.0) as usize;
    let frozen = d.capture.is_some();
    let (src, sr, display_delay, v0, vlen, base, window_bars): (&[Frame], f32, usize, f64, f64, f64, Option<u32>) =
        if let Some(c) = &d.capture {
            let src = if settings.sub_control { d.sub.frozen(&c.frames, c.sr) } else { &c.frames };
            (src, c.sr, 0, c.start, c.samples as f64, c.base, c.bars)
        } else {
            let raw = d.live.slice();
            let (src, delay) = if settings.sub_control { d.sub.live(raw, d.live_total, sr_live) } else { (raw, 0) };
            (src, sr_live, delay, src.len() as f64 - samples_live as f64, samples_live as f64,
                (src.len() + delay) as f64, bars_live)
        };
    let n = src.len();

    let inner = screen_rect.shrink2(Vec2::new(54.0, 12.0));
    let inner = Rect::from_min_max(Pos2::new(screen_rect.left() + 54.0, inner.top()), Pos2::new(screen_rect.right() - 20.0, inner.bottom() - 26.0));
    let w = inner.width().max(1.0);
    let x_to_idx = |px: f32| v0 + ((px - inner.left()) / w) as f64 * vlen;
    let idx_to_x = |i: f64| inner.left() + ((i - v0) / vlen.max(1.0)) as f32 * w;

    let lanes = lanes_for(settings.channel_mode);
    let lane_h = inner.height() / lanes.len() as f32;
    let lane_rects: Vec<Rect> = (0..lanes.len())
        .map(|i| {
            Rect::from_min_size(Pos2::new(inner.left(), inner.top() + i as f32 * lane_h), Vec2::new(w, lane_h))
                .shrink2(Vec2::new(0.0, 6.0))
        })
        .collect();
    let vz = settings.vzoom.clamp(0.25, 64.0);
    let half = |r: &Rect| (r.height() / 2.0 - 19.0).max(1.0);
    let y_of = |r: &Rect, a: f32| r.center().y - (a * vz).clamp(-1.0, 1.0) * half(r);

    // ---------------------------------------------------------------- compressor preview
    let comp_on = params.comp_on.value();
    let key_sc = params.comp_key_sc.value();
    let cs = CompSettings {
        threshold_db: params.threshold.value(),
        ratio: params.ratio.value(),
        attack_ms: params.attack.value(),
        release_ms: params.release.value(),
        knee_db: params.knee.value(),
        makeup_db: params.makeup.value(),
    };
    if comp_on && n > 0 {
        let pre = (sr * 0.5) as usize;
        let start = (v0 as usize).saturating_sub(pre);
        let end = ((v0 + vlen).ceil() as usize).min(n);
        let key = (cs, key_sc, start, end, frozen);
        if frozen && d.comp.key == Some(key) {
            // cached
        } else {
            let det = |i: usize| {
                let f = &src[start + i];
                if key_sc {
                    f.sl.abs().max(f.sr.abs())
                } else {
                    f.l.abs().max(f.r.abs())
                }
            };
            cs.run(end - start, sr, det, &mut d.comp.gain, &mut d.comp.gr);
            d.comp.start = start;
            d.comp.key = Some(key);
        }
    }
    let comp_ok = comp_on && d.comp.key.is_some() && !d.comp.gain.is_empty();
    let gain_at = |i: usize| -> f32 {
        if i >= d.comp.start && i - d.comp.start < d.comp.gain.len() {
            d.comp.gain[i - d.comp.start]
        } else {
            1.0
        }
    };
    let gr_at = |i: usize| -> f32 {
        if i >= d.comp.start && i - d.comp.start < d.comp.gr.len() {
            d.comp.gr[i - d.comp.start]
        } else {
            0.0
        }
    };

    // ---------------------------------------------------------------- columns
    let cols = (w * ui.ctx().pixels_per_point()).round().max(1.0) as usize;
    let spp = vlen / cols.max(1) as f64;
    let col_range = |c: usize| column_range(v0, spp, c, n);

    // Beat/bar grid from per-sample host beat positions.
    let bpb = if frozen {
        d.capture.as_ref().map(|c| c.bpb).unwrap_or(4.0)
    } else {
        d.shared.beats_per_bar.load(Ordering::Relaxed)
    }
    .max(0.25) as f64;
    let mut grid: Vec<(f32, bool, String)> = Vec::new();
    let mut have_beats = false;
    if n > 0 && cols > 0 {
        let mut prev: Option<f64> = None;
        for c in 0..cols {
            let index = v0 + c as f64 * spp;
            let i = index.floor() as usize;
            let beat = if index >= 0.0 { src.get(i).map(|f| f.beat).unwrap_or(f64::NAN) } else { f64::NAN };
            if beat.is_finite() {
                have_beats = true;
                if let Some(p) = prev {
                    if (beat + 1e-6).floor() != (p + 1e-6).floor() {
                        let bi = (beat + 1e-6).floor();
                        let is_bar = ((bi / bpb) - (bi / bpb).round()).abs() < 1e-6;
                        let bar_no = (bi / bpb).floor() as i64 + 1;
                        let beat_no = (bi - (bar_no - 1) as f64 * bpb) as i64 + 1;
                        grid.push((idx_to_x(i as f64), is_bar, format!("{bar_no}.{beat_no}")));
                    }
                }
                prev = Some(beat);
            } else {
                prev = None;
            }
        }
    }
    if !have_beats {
        let total_ms = vlen / sr as f64 * 1000.0;
        let steps = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 20000.0, 30000.0, 60000.0, 120000.0, 300000.0, 600000.0];
        let step = *steps.iter().find(|s| (**s / total_ms) * w as f64 >= 80.0).unwrap_or(&600000.0);
        let t0 = (v0 - base) / sr as f64 * 1000.0;
        let t1 = t0 + total_ms;
        let mut t = (t0 / step).ceil() * step;
        while t <= t1 {
            let i = t / 1000.0 * sr as f64 + base;
            let gx = idx_to_x(i);
            grid.push((gx, false, format!("{} ms", trim_num(t))));
            t += step;
        }
    }

    // ---------------------------------------------------------------- draw lanes
    let painter = ui.painter().with_clip_rect(screen_rect.shrink(2.0));
    let resp = ui.interact(screen_rect, ui.id().with("scope"), Sense::click_and_drag());
    let lane_at = |p: Pos2| lane_rects.iter().position(|r| r.shrink2(Vec2::new(0.0, 18.0)).contains(p));
    let hover = resp.hover_pos().filter(|p| lane_at(*p).is_some());
    // The guide follows the pointer's vertical position, not the signal at its X coordinate.
    let cursor_amplitude = |p: Pos2, li: usize| {
        let lr = &lane_rects[li];
        (lr.center().y - p.y) / half(lr) / vz
    };
    if resp.clicked_by(egui::PointerButton::Primary) {
        if let Some((p, li)) = resp.interact_pointer_pos().and_then(|p| lane_at(p).map(|li| (p, li))) {
            let mut pins = params.level_lines.write().unwrap();
            if !pins.is_empty() {
                pins.clear();
            } else {
                let amplitude = cursor_amplitude(p, li);
                pins.push(LevelLine::Pinned { db: to_db(amplitude), negative: amplitude.is_sign_negative() });
            }
        }
    }
    let level_lines = params.level_lines.read().unwrap().clone();
    if hover.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    for (li, (&kind, lr)) in lanes.iter().zip(lane_rects.iter()).enumerate() {
        // Separate the readout strip from the trace, which is clipped to its own lane.
        let plot_rect = lr.shrink2(Vec2::new(0.0, 18.0));
        let plot_painter = painter.with_clip_rect(plot_rect);
        painter.rect_filled(plot_rect, 0.0, Color32::from_rgb(16, 16, 20));
        for (gx, is_bar, _) in &grid {
            let col = if *is_bar { Color32::from_rgb(60, 44, 54) } else { Color32::from_rgb(32, 31, 37) };
            plot_painter.line_segment([Pos2::new(*gx, plot_rect.top()), Pos2::new(*gx, plot_rect.bottom())], Stroke::new(1.0_f32, col));
        }
        let mut last_tick = f32::NEG_INFINITY;
        for db in [12.0f32, 6.0, 0.0, -6.0, -12.0, -18.0, -24.0, -36.0, -48.0] {
            let a = from_db(db);
            if a * vz > 1.00001 {
                continue;
            }
            let y = y_of(lr, a);
            if y - last_tick < 14.0 || lr.center().y - y < 13.0 {
                continue;
            }
            last_tick = y;
            for s in [1.0, -1.0] {
                let y = y_of(lr, a * s);
                plot_painter.line_segment([Pos2::new(lr.left(), y), Pos2::new(lr.right(), y)], Stroke::new(1.0_f32, Color32::from_rgb(39, 37, 44)));
            }
            painter.text(Pos2::new(inner.left() - 9.0, y), Align2::RIGHT_CENTER, trim_num(db as f64), FontId::monospace(10.0), TEXT_DIM);
        }
        painter.text(Pos2::new(inner.left() - 9.0, lr.center().y), Align2::RIGHT_CENTER, "−∞", FontId::monospace(10.0), TEXT_DIM);
        plot_painter.line_segment([Pos2::new(lr.left(), lr.center().y), Pos2::new(lr.right(), lr.center().y)], Stroke::new(1.0_f32, Color32::from_rgb(64, 59, 70)));
        if li > 0 {
            let y = lr.top() - 6.0;
            painter.line_segment([Pos2::new(screen_rect.left() + 12.0, y), Pos2::new(screen_rect.right() - 12.0, y)], Stroke::new(1.0_f32, Color32::from_rgb(44, 42, 50)));
        }

        let plot = |f: &dyn Fn(usize) -> f32, color: Color32| {
            let mut pts = Vec::with_capacity(cols * 3);
            let f = |i| f(i);
            let mut add = |i, sample: f32| pts.push(Pos2::new(idx_to_x(i as f64), y_of(lr, sample)));
            if spp < 2.0 {
                // Include a neighbor outside each edge so the clipped line starts cleanly.
                let a = v0.floor() as usize;
                let b = ((v0 + vlen).ceil() as usize + 1).min(n);
                for i in a..b {
                    let sample = f(i);
                    add(i, if sample.is_finite() { sample } else { 0.0 });
                }
            } else {
                for c in 0..cols {
                    let (a, b) = col_range(c);
                    column_trace(a, b, &f, &mut add);
                }
            }
            if pts.len() > 1 {
                plot_painter.add(Shape::line(pts, Stroke::new(if spp < 2.0 { 1.35_f32 } else { 1.0_f32 }, color)));
            } else if let Some(p) = pts.first() {
                plot_painter.circle_filled(*p, 1.0, color);
            }
        };
        let a = (v0.ceil() as usize).min(n);
        let b = ((v0 + vlen).ceil() as usize).min(n);
        let peak = (a..b).fold(0.0f32, |m, i| m.max(val(&src[i], kind, false).abs()));

        let side_peak = if settings.show_sidechain {
            (a..b).fold(0.0f32, |m, i| m.max(val(&src[i], kind, true).abs()))
        } else { 0.0 };
        if side_peak > 1e-7 {
            plot(&|i| val(&src[i], kind, true), alpha(CYAN, 0.78));
        }
        let main_col = if comp_ok { alpha(PINK, 0.48) } else { PINK };
        if peak > 1e-7 {
            plot(&|i| val(&src[i], kind, false), main_col);
        }
        if comp_ok && (peak > 1e-7 || side_peak > 1e-7) {
            if peak > 1e-7 {
                plot(&|i| val(&src[i], kind, false) * gain_at(i), alpha(COMP_COLOR, 0.9));
            }
            // Gain-reduction curve hanging from the top of the lane (0..24 dB).
            let gr_pts: Vec<Pos2> = (0..cols)
                .map(|c| {
                    let (a, b) = col_range(c);
                    let mut g = 0.0f32;
                    for i in a..b {
                        g = g.max(gr_at(i));
                    }
                    Pos2::new(inner.left() + c as f32 * w / cols as f32, plot_rect.top() + 1.0 + (g / 24.0).min(1.0) * plot_rect.height() * 0.45)
                })
                .collect();
            if gr_pts.len() > 1 { plot_painter.add(Shape::line(gr_pts, Stroke::new(1.2_f32, AMBER))); }
            let ta = from_db(cs.threshold_db);
            for s in [1.0, -1.0] {
                let y = y_of(lr, ta * s);
                dashed(&plot_painter, lr.left(), lr.right(), y, alpha(AMBER, 0.7));
            }
        }

        // Pinned level keeps its value and polarity when display gain changes.
        for line in &level_lines {
            let db = line.db();
            if !db.is_finite() { continue; }
            let a = if db <= -180.0 { 0.0 } else { from_db(db) };
            let level_text = format_level(a);
            let guide_y = |sign| lr.center().y - a * sign * vz * half(lr);
            for sign in line.sides() {
                let y = guide_y(*sign);
                if y < plot_rect.top() - 0.1 || y > plot_rect.bottom() + 0.1 { continue; }
                plot_painter.line_segment([Pos2::new(lr.left(), y), Pos2::new(lr.right(), y)],
                    Stroke::new(1.15_f32, alpha(LEVEL_COLOR, 0.82)));
            }
            let y = guide_y(line.sides()[0]);
            if y >= plot_rect.top() - 0.1 && y <= plot_rect.bottom() + 0.1 {
                value_pill(ui, Pos2::new(lr.right() - 50.0, (y - 10.0).max(plot_rect.top() + 9.0)),
                    &level_text, LEVEL_COLOR);
            }
        }

        let peak_text = |x: f32| if x > 1e-7 { format!("{:.1} dBFS", to_db(x)) } else { "−∞ dBFS".into() };
        label(ui, Pos2::new(lr.left(), lr.top() + 8.0), Align2::LEFT_CENTER, kind.name(), 11.0, TEXT);
        painter.text(Pos2::new(inner.left() - 9.0, lr.top() + 8.0), Align2::RIGHT_CENTER, "dBFS", FontId::monospace(9.0), TEXT_DIM);
        let mut ptxt = format!("PEAK {}", peak_text(peak));
        if comp_ok && peak > 1e-7 {
            let pc = (a..b).fold(0.0f32, |m, i| m.max((val(&src[i], kind, false) * gain_at(i)).abs()));
            ptxt.push_str(&format!("  /  PREVIEW {}", peak_text(pc)));
        }
        let readout = painter.text(Pos2::new(lr.right(), lr.top() + 8.0), Align2::RIGHT_CENTER, ptxt, FontId::monospace(11.0), TEXT);
        if side_peak > 1e-7 {
            painter.text(Pos2::new(readout.left() - 18.0, lr.top() + 8.0), Align2::RIGHT_CENTER,
                format!("SC {}", peak_text(side_peak)), FontId::monospace(11.0), CYAN);
        }
    }

    // time / bar labels
    let grid_bpm = d.capture.as_ref().map_or(bpm, |c| c.tempo);
    let mut last_right = f32::MIN;
    for (gx, is_bar, txt) in &grid {
        if have_beats && !is_bar && spp * 80.0 > (60.0 / grid_bpm.max(1.0) * sr) as f64 {
            continue;
        }
        let color = if *is_bar { PINK } else { TEXT_DIM };
        let galley = painter.layout_no_wrap(txt.clone(), FontId::monospace(10.0), color);
        let tw = galley.size().x;
        let x = (*gx - tw / 2.0).clamp(inner.left(), (inner.right() - tw).max(inner.left()));
        if x < last_right + 10.0 {
            continue;
        }
        last_right = x + tw;
        let y = inner.bottom() + 4.0;
        painter.galley(Pos2::new(x, y), galley, color);
    }

    if n == 0 {
        label(ui, screen_rect.center(), Align2::CENTER_CENTER, "PLAY AUDIO TO VIEW SIGNAL", 12.0, TEXT_DIM);
    }

    // Discrete zoom steps for a wheel; accumulate fractional touchpad motions.
    if resp.hovered() {
        let (wheel, amplitude) = ui.input(|i| {
            let mut wheel = 0.0;
            let mut amplitude = 0.0;
            for event in &i.events {
                if let egui::Event::MouseWheel { unit, delta, modifiers } = event {
                    let steps = match unit {
                        egui::MouseWheelUnit::Point => delta.y / 40.0,
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Page => delta.y.signum(),
                    };
                    if modifiers.shift || modifiers.command { amplitude += steps; } else { wheel += steps; }
                }
            }
            (wheel, amplitude)
        });
        if amplitude != 0.0 {
            settings.vzoom = (settings.vzoom * (amplitude * 0.16).exp()).clamp(0.25, 64.0);
        }
        if !frozen && wheel != 0.0 {
            if wheel.signum() != d.scroll_steps.signum() { d.scroll_steps = 0.0; }
            d.scroll_steps += wheel.clamp(-4.0, 4.0);
            let steps = d.scroll_steps.trunc() as isize;
            d.scroll_steps -= steps as f32;
            if steps != 0 {
                let update = |idx: usize, max: usize| (idx as isize - steps).clamp(0, max as isize) as usize;
                if bars_live.is_some() {
                    settings.view_bar_idx = update(settings.view_bar_idx.min(BARS.len() - 1), BARS.len() - 1);
                } else {
                    let current = MILLIS.iter().enumerate().min_by(|(_, a), (_, b)|
                        (*a - settings.live_window_ms).abs().total_cmp(&(*b - settings.live_window_ms).abs())).map_or(7, |(i, _)| i);
                    settings.live_window_ms = MILLIS[update(current, MILLIS.len() - 1)];
                }
            }
        }
    } else {
        d.scroll_steps = 0.0;
    }

    let right = egui::PointerButton::Secondary;
    if resp.drag_started_by(right) {
        // Use the press origin, not the position after the drag threshold.
        if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
            if let Some(li) = lane_at(origin) {
                let i = x_to_idx(origin.x) - base;
                d.ruler = Some((i, i, lanes[li]));
                d.ruler_dragging = true;
            }
        }
    }
    let end_drag = resp.drag_stopped_by(right);
    if d.ruler_dragging && (resp.dragged_by(right) || end_drag) {
        if let (Some(p), Some((a, _, kind))) = (resp.interact_pointer_pos(), d.ruler) {
            d.ruler = Some((a, x_to_idx(p.x.clamp(inner.left(), inner.right())) - base, kind));
        }
    }
    if end_drag { d.ruler_dragging = false; }
    if resp.secondary_clicked() { d.ruler = None; }

    // ---------------------------------------------------------------- ruler overlay
    if let Some((ra, rb, kind)) = d.ruler {
        let (ia, ib) = (ra + base, rb + base);
        let (xa, xb) = (idx_to_x(ia), idx_to_x(ib));
        let top = inner.top();
        let bot = inner.bottom();
        for xx in [xa, xb] {
            painter.line_segment([Pos2::new(xx, top), Pos2::new(xx, bot)], Stroke::new(4.0_f32, alpha(Color32::WHITE, 0.12)));
            painter.line_segment([Pos2::new(xx, top), Pos2::new(xx, bot)], Stroke::new(1.2_f32, Color32::WHITE));
        }
        let (l, r) = (xa.min(xb), xa.max(xb));
        painter.rect_filled(Rect::from_min_max(Pos2::new(l, top), Pos2::new(r, bot)), 0.0, alpha(Color32::WHITE, 0.04));
        let yb = top + 14.0;
        painter.line_segment([Pos2::new(l, yb), Pos2::new(r, yb)], Stroke::new(1.0_f32, Color32::WHITE));
        let dt = (ib - ia).abs() / sr as f64;
        let mut txt = format!("Δ {} ms", fmt_ms(dt * 1000.0));
        if dt > 0.0 {
            txt.push_str(&format!("  ·  {:.2} Hz", 1.0 / dt));
        }
        let tempo = if frozen {
            d.capture.as_ref().map(|c| c.tempo).unwrap_or(0.0)
        } else {
            d.shared.tempo.load(Ordering::Relaxed)
        };
        if tempo > 0.0 {
            let beats = dt * tempo as f64 / 60.0;
            txt.push_str(&format!("  ·  {:.3} beats", beats));
            if let Some(lbl) = beat_label(beats) {
                txt.push_str(&format!(" = {lbl}"));
            }
        }
        if n > 0 {
            let pk = |i: f64| {
                let c = i.round() as isize;
                let span = (spp.max(1.0) * 1.5) as isize;
                (c - span..=c + span)
                    .filter_map(|j| src.get(j as usize).filter(|_| j >= 0))
                    .fold(0.0f32, |m, f| m.max(val(f, kind, false).abs()))
            };
            let dd = to_db(pk(ib)) - to_db(pk(ia));
            txt.push_str(&format!("  ·  Δ {:+.1} dB", dd));
        }
        value_pill(ui, Pos2::new(((l + r) / 2.0).clamp(inner.left() + 160.0, inner.right() - 160.0), yb + 14.0), &txt, Color32::WHITE);
    }

    // The free guide works even over blank history; the detailed signal tooltip
    // is available only where a sample actually exists.
    if let Some(p) = hover.filter(|_| !d.ruler_dragging && level_lines.is_empty()) {
        if let Some(li) = lane_at(p) {
            let lr = &lane_rects[li];
            painter.with_clip_rect(lr.shrink2(Vec2::new(0.0, 18.0))).line_segment(
                [Pos2::new(lr.left(), p.y), Pos2::new(lr.right(), p.y)], Stroke::new(1.0_f32, alpha(PINK, 0.65)));
            value_pill(ui, Pos2::new(lr.right() - 50.0, (p.y - 10.0).max(lr.top() + 27.0)),
                &format_level(cursor_amplitude(p, li)), PINK);
        }
    }

    // ---------------------------------------------------------------- hover info
    if let Some(p) = hover.filter(|_| !d.ruler_dragging && n > 0) {
        if let Some(li) = lane_at(p).filter(|_| (0.0..=n as f64).contains(&x_to_idx(p.x))) {
            let kind = lanes[li];
            painter.line_segment([Pos2::new(p.x, inner.top()), Pos2::new(p.x, inner.bottom())], Stroke::new(1.0_f32, alpha(Color32::WHITE, 0.25)));
            let idx = x_to_idx(p.x).clamp(0.0, (n - 1) as f64);
            let i = idx.round() as usize;
            let span = (spp * 0.5).ceil().max(0.0) as usize;
            let (a, b) = (i.saturating_sub(span), (i + span + 1).min(n));
            let t_ms = (idx - base) / sr as f64 * 1000.0;
            let mut lines = vec![
                (format!("{}  ·  {} ms", kind.name(), fmt_ms(t_ms)), TEXT),
                (format!("CURSOR  {}", format_level(cursor_amplitude(p, li))), PINK),
            ];
            let beat = src[i].beat;
            if beat.is_finite() {
                let bar = (beat / bpb).floor();
                let in_bar = beat - bar * bpb;
                lines.insert(1, (format!("BAR {}.{}.{:02}", bar as i64 + 1, in_bar.floor() as i64 + 1, ((in_bar.fract()) * 100.0) as i64), TEXT_DIM));
            }
            if comp_ok {
                let pc = (a..b).fold(0.0f32, |m, j| m.max((val(&src[j], kind, false) * gain_at(j)).abs()));
                lines.push((format!("COMP   {:.1} dB  (GR {:.1})", to_db(pc), gr_at(i)), COMP_COLOR));
            }
            if settings.show_sidechain {
                let ps = (a..b).fold(0.0f32, |m, j| m.max(val(&src[j], kind, true).abs()));
                if ps > 1e-7 {
                    lines.push((format!("SC     {:.1} dB", to_db(ps)), CYAN));
                }
            }
            // frequency
            if d.analyzer.as_ref().map(|a| (a.sample_rate() - sr).abs() > 1.0).unwrap_or(true) {
                d.analyzer = Some(FreqAnalyzer::new(sr));
                d.freq_cache = None;
            }
            let key = ((i as i64 - base as i64) / 128, li as u8, frozen);
            let freq = match d.freq_cache {
                Some((k, f)) if k == key && frozen => f,
                _ => {
                    let an = d.analyzer.as_mut().unwrap();
                    let f = an.dominant(i as isize, |j| {
                        if j >= 0 && (j as usize) < n {
                            Some(val(&src[j as usize], kind, false))
                        } else {
                            None
                        }
                    });
                    d.freq_cache = Some((key, f));
                    f
                }
            };
            if let Some(f) = freq {
                lines.push((format!("FREQ   {}  {}", fmt_hz(f), note_name(f)), Color32::WHITE));
            }
            info_box(ui, p, screen_rect, &lines);
        }
    }

    // ---------------------------------------------------------------- control row
    let row_y = screen_rect.bottom() + 18.0;
    let h = 28.0;
    let mut x = screen_rect.left();
    let place = |x: &mut f32, wd: f32| {
        let r = Rect::from_min_size(Pos2::new(*x, row_y), Vec2::new(wd, h));
        *x += wd + 10.0;
        r
    };

    if pill(ui, place(&mut x, 96.0), "FREEZE", frozen)
        .on_hover_text("Freeze the visible waveform; click again to return to live input").clicked()
    {
        d.toggle_freeze(vlen as usize, display_delay, window_bars, sr_live, bpm, beats);
    }
    let mut window_txt = match window_bars {
        Some(1) => "1 BAR".to_string(),
        Some(bars) => format!("{bars} BARS"),
        None => format!("{} ms", fmt_ms(vlen / sr as f64 * 1000.0)),
    };
    if frozen { window_txt = format!("FROZEN  ·  {window_txt}"); }
    if display_delay > 0 {
        window_txt.push_str(&format!("  ·  {} ms DISPLAY DELAY", fmt_ms(display_delay as f64 / sr as f64 * 1000.0)));
    }
    label(ui, Pos2::new(screen_rect.right(), row_y + h / 2.0), Align2::RIGHT_CENTER, &window_txt, 11.0, TEXT_DIM);
    let footer_y = full.bottom() - 28.0 - adv_h - 14.0;
    let hint = if frozen {
        "Right-drag: measure  ·  Click: pin / release level"
    } else {
        "Scroll: window  ·  Shift + scroll: amplitude  ·  Right-drag: measure  ·  Click: pin / release level"
    };
    label(ui, Pos2::new(screen_rect.left() + 4.0, footer_y), Align2::LEFT_CENTER, hint, 11.0, TEXT_DIM);

    // Compressor controls are optional; their height goes back to the scope when closed.
    let tog = Rect::from_min_size(Pos2::new(screen_rect.right() - 220.0, footer_y - 12.0), Vec2::new(220.0, 24.0));
    let caption = if d.show_adv { "COMPRESSOR PREVIEW   −" } else { "COMPRESSOR PREVIEW   +" };
    if pill(ui, tog, caption, false).clicked() {
        d.show_adv = !d.show_adv;
    }
    if d.show_adv {
        let pr = Rect::from_min_max(Pos2::new(full.left() + 28.0, full.bottom() - 28.0 - adv_h + 6.0), Pos2::new(full.right() - 28.0, full.bottom() - 28.0));
        panel(ui, pr, 14.0);
        label(ui, Pos2::new(pr.left() + 24.0, pr.top() + 22.0), Align2::LEFT_CENTER, "PREVIEW", 12.0, TEXT);
        label(ui, Pos2::new(pr.left() + 24.0, pr.top() + 40.0), Align2::LEFT_CENTER, "Display only · no audio processing", 9.5, TEXT_DIM);
        let b1 = Rect::from_min_size(Pos2::new(pr.left() + 24.0, pr.top() + 62.0), Vec2::new(120.0, 28.0));
        if pill(ui, b1, if comp_on { "PREVIEW ON" } else { "PREVIEW OFF" }, comp_on).clicked() {
            setter.begin_set_parameter(&params.comp_on);
            setter.set_parameter(&params.comp_on, !comp_on);
            setter.end_set_parameter(&params.comp_on);
        }
        let b2 = Rect::from_min_size(Pos2::new(pr.left() + 24.0, pr.top() + 102.0), Vec2::new(120.0, 28.0));
        if pill(ui, b2, if key_sc { "KEY: SIDECHAIN" } else { "KEY: INPUT" }, key_sc).clicked() {
            setter.begin_set_parameter(&params.comp_key_sc);
            setter.set_parameter(&params.comp_key_sc, !key_sc);
            setter.end_set_parameter(&params.comp_key_sc);
        }
        let knobs: [(&str, &FloatParam, KnobDrag); 6] = [
            ("THRESHOLD", &params.threshold, KnobDrag::Normalized),
            ("RATIO", &params.ratio, KnobDrag::Ratio),
            ("ATTACK", &params.attack, KnobDrag::Normalized),
            ("RELEASE", &params.release, KnobDrag::Normalized),
            ("KNEE", &params.knee, KnobDrag::Normalized),
            ("MAKEUP", &params.makeup, KnobDrag::Normalized),
        ];
        let x0 = pr.left() + 263.0;
        let step = (pr.right() - 60.0 - x0) / 5.0;
        for (k, (name, p, taper)) in knobs.iter().enumerate() {
            knob(ui, Pos2::new(x0 + k as f32 * step, pr.top() + 58.0), 25.0, name, p, *taper, setter);
        }
    }

    if settings.view_mode != settings_before.view_mode
        || settings.channel_mode != settings_before.channel_mode
        || settings.show_sidechain != settings_before.show_sidechain
        || settings.sub_control != settings_before.sub_control
        || settings.live_window_ms != settings_before.live_window_ms
        || settings.vzoom != settings_before.vzoom
        || settings.view_bar_idx != settings_before.view_bar_idx
    {
        if settings.channel_mode != settings_before.channel_mode {
            d.ruler = None;
            d.freq_cache = None;
        }
        *params.ui.write().unwrap() = settings;
    }
}

fn draw_analysis(ui: &mut egui::Ui, full: Rect, settings: &mut UiSettings, data: &mut EditorData, params: &ScopeParams) {
    let spectrum=settings.view_mode==ViewMode::Spectrum;
    let board=Rect::from_min_max(full.min+Vec2::new(28.,82.),full.max-Vec2::new(28.,if spectrum {108.} else {72.}));
    let y=board.bottom()+14.;
    let control=|x:&mut f32,y,width| {
        let r=Rect::from_min_size(Pos2::new(*x,y),Vec2::new(width,28.));
        *x+=width+8.;
        r
    };
    let mut x=board.left();
    if spectrum {
        let busy=data.pending_spectrum.is_some();
        if pill(ui,control(&mut x,y,70.),"FFT",!settings.spectrum_bank).clicked() && !busy {
            settings.spectrum_bank=false;
        }
        if pill(ui,control(&mut x,y,112.),"FILTER BANK",settings.spectrum_bank).clicked() && !busy {
            settings.spectrum_bank=true;
        }
        if settings.spectrum_bank {
            x+=8.;
            for (name,density) in [("1/3 OCT",Density::Third),("1/6 OCT",Density::Sixth),
                ("1/12 OCT",Density::Twelfth),("1/24 OCT",Density::TwentyFourth)] {
                if pill(ui,control(&mut x,y,75.),name,settings.band_density==density).clicked() && !busy {
                    settings.band_density=density;
                }
            }
        }
        if pill(ui,control(&mut x,y,65.),"LOW",settings.spectrum_low).on_hover_text("Focus on 20–200 Hz").clicked() {
            settings.spectrum_low=!settings.spectrum_low;
        }
        x=board.left();
        let lower=y+36.;
        for (name,speed) in [("FAST",Speed::Fast),("MED",Speed::Medium),("SLOW",Speed::Slow)] {
            if pill(ui,control(&mut x,lower,64.),name,settings.spectrum_speed==speed)
                .on_hover_text("Live display speed. Does not change the captured measurements.").clicked() {
                settings.spectrum_speed=speed;
            }
        }
        x+=8.;
        let toggle=pill(ui,control(&mut x,lower,105.),if busy {"STOP CAPTURE"} else {"CAPTURE"},busy)
            .on_hover_text("Capture the live spectrum until you press Stop. Does not record audio.").clicked();
        if data.pending_spectrum.as_ref().is_some_and(|c| (c.rate-data.live_rate).abs()>0.5) {
            data.finish_spectrum_capture(params);
        }
        data.advance_analyzer(ViewMode::Spectrum,settings.spectrum_bank,settings.band_density,settings.spectrum_speed);
        if toggle {
            if busy {data.finish_spectrum_capture(params);}
            else {
                data.pending_spectrum=Some(PendingSpectrum {bank:settings.spectrum_bank,density:settings.band_density,
                    rate:data.live_rate,after_sample:data.live_total,recorded:SpectrumCapture::new()});
                data.capture_notice=None;
            }
        }
        let saved=params.spectrum_snapshots.read().unwrap();
        let matching=if settings.spectrum_bank {
            saved.filter_bank.as_ref().filter(|(d,_)|*d==settings.band_density).map(|(_,s)|s)
        } else {saved.fft.as_ref()};
        if matching.is_some() && pill(ui,control(&mut x,lower,104.),"OVERLAY",data.show_spectrum_capture).clicked() {
            data.show_spectrum_capture=!data.show_spectrum_capture;
        }
        let trace=&data.analysis.as_ref().unwrap().live;
        let overlay=matching.filter(|_|data.show_spectrum_capture);
        crate::spectrum_view::draw(ui,board,trace,settings.spectrum_bank,settings.spectrum_low,overlay);
        let status=if let Some(c)=&data.pending_spectrum {
            let time=data.live_total.saturating_sub(c.after_sample) as f32/c.rate.max(1.);
            format!("CAPTURING  ·  {time:.1} s")
        } else if let Some(msg)=data.capture_notice {msg.into()}
        else if matching.is_some() {String::from("CAPTURE SAVED")}
        else if settings.spectrum_bank && saved.filter_bank.is_some() {String::from("CAPTURE USES A DIFFERENT DENSITY")}
        else {String::from("DISPLAY ONLY")};
        label(ui,Pos2::new(board.right(),lower+14.),Align2::RIGHT_CENTER,&status,11.,TEXT_DIM);
    } else {
        if pill(ui,control(&mut x,y,85.),"WIDTH",!settings.stereo_correlation).clicked() {
            settings.stereo_correlation=false;
        }
        if pill(ui,control(&mut x,y,130.),"CORRELATION",settings.stereo_correlation).clicked() {
            settings.stereo_correlation=true;
        }
        data.advance_analyzer(ViewMode::Stereo,true,Density::Sixth,Speed::Medium);
        let a=data.analysis.as_ref().unwrap();
        if settings.stereo_correlation {crate::stereo_view::draw_correlation(ui,board,a.dsp.bands(),&a.corr);}
        else {crate::stereo_view::draw(ui,board,a.dsp.bands());}
        label(ui,Pos2::new(board.right(),y+14.),Align2::RIGHT_CENTER,"MAIN INPUT  /  DISPLAY ONLY",11.,TEXT_DIM);
    }
}

fn dashed(p: &egui::Painter, x0: f32, x1: f32, y: f32, c: Color32) {
    let mut x = x0;
    while x < x1 {
        p.line_segment([Pos2::new(x, y), Pos2::new((x + 6.0).min(x1), y)], Stroke::new(1.2_f32, c));
        x += 11.0;
    }
}

fn trim_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.1}", v)
    }
}

fn fmt_ms(ms: f64) -> String {
    if ms.abs() >= 100.0 {
        format!("{:.0}", ms)
    } else if ms.abs() >= 10.0 {
        format!("{:.1}", ms)
    } else {
        format!("{:.2}", ms)
    }
}

fn fmt_hz(f: f32) -> String {
    if f >= 1000.0 {
        format!("{:.2} kHz", f / 1000.0)
    } else {
        format!("{:.1} Hz", f)
    }
}

fn note_name(f: f32) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let midi = 69.0 + 12.0 * (f / 440.0).log2();
    let m = midi.round();
    let cents = ((midi - m) * 100.0).round() as i32;
    let idx = (m as i32).rem_euclid(12) as usize;
    let oct = (m as i32) / 12 - 1;
    format!("{}{} {:+}c", NAMES[idx], oct, cents)
}

#[cfg(test)]
mod interaction_tests {
    use super::*;
    use egui::{Event, Modifiers, MouseWheelUnit, PointerButton};

    struct TestHost;
    impl GuiContext for TestHost {
        fn plugin_api(&self) -> PluginApi { PluginApi::Clap }
        fn request_resize(&self) -> bool { false }
        unsafe fn raw_begin_set_parameter(&self, _: ParamPtr) {}
        unsafe fn raw_set_parameter_normalized(&self, _: ParamPtr, _: f32) {}
        unsafe fn raw_end_set_parameter(&self, _: ParamPtr) {}
        fn get_state(&self) -> PluginState { unreachable!() }
        fn set_state(&self, _: PluginState) {}
    }

    fn frame(ctx: &egui::Context, plug: &crate::PrimaScope, tick: &mut usize, events: Vec<Event>) -> egui::FullOutput {
        *tick += 1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(WIDTH as f32, HEIGHT as f32))),
            time: Some(*tick as f64 / 60.0),
            events,
            ..Default::default()
        };
        let mut editor = plug.editor_data.lock().unwrap();
        ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                draw(ui, &ParamSetter::new(&TestHost), &plug.params, &mut editor);
            });
        })
    }

    fn click(ctx: &egui::Context, plug: &crate::PrimaScope, tick: &mut usize, pos: Pos2) {
        for pressed in [true, false] {
            frame(ctx, plug, tick, vec![
                Event::PointerMoved(pos),
                Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
            ]);
        }
    }

    fn scroll(ctx: &egui::Context, plug: &crate::PrimaScope, tick: &mut usize, mods: Modifiers) {
        frame(ctx, plug, tick, vec![
            Event::PointerMoved(Pos2::new(900.0, 180.0)),
            Event::MouseWheel { unit: MouseWheelUnit::Line, delta: Vec2::new(0.0, -1.0), modifiers: mods },
        ]);
    }

    fn fill(plug: &mut crate::PrimaScope, n: usize, l: f32, r: f32) {
        for _ in 0..n {
            plug.producer.push(Frame { l, r, beat: f64::NAN, ..Frame::default() }).unwrap();
        }
    }

    #[test]
    fn wheel_selects_bar_presets_and_freeze_preserves_the_visible_frame() {
        let mut plug = crate::PrimaScope::default();
        plug.shared.sample_rate.store(8000., Ordering::Relaxed);
        plug.shared.tempo.store(120., Ordering::Relaxed);
        fill(&mut plug, 50_000, 0.5, -0.25);
        let ctx = egui::Context::default();
        let mut tick = 0;
        frame(&ctx, &plug, &mut tick, vec![]);
        for expected in [1, 2, 3, 4, 4] {
            scroll(&ctx, &plug, &mut tick, Modifiers::NONE);
            assert_eq!(plug.params.ui.read().unwrap().view_bar_idx, expected);
        }
        let freeze = Pos2::new(76.0, 682.0);
        click(&ctx, &plug, &mut tick, freeze);
        {
            let d = plug.editor_data.lock().unwrap();
            let shot = d.capture.as_ref().unwrap();
            assert_eq!(shot.bars, Some(16));
            assert_eq!(shot.samples, 256_000);
            assert_eq!(shot.start, -206_000.0);
            assert_eq!(shot.frames.last().unwrap().l, 0.5);
        }
        fill(&mut plug, 3_000, 0.8, 0.8);
        scroll(&ctx, &plug, &mut tick, Modifiers::SHIFT);
        assert!(plug.params.ui.read().unwrap().vzoom < 1.0);
        {
            let d = plug.editor_data.lock().unwrap();
            assert_eq!(d.capture.as_ref().unwrap().frames.last().unwrap().l, 0.5);
            assert_eq!(d.live.slice().last().unwrap().l, 0.8);
        }
        click(&ctx, &plug, &mut tick, freeze);
        assert!(plug.editor_data.lock().unwrap().capture.is_none());
    }

    #[test]
    fn without_tempo_wheel_changes_milliseconds_and_left_click_toggles_level() {
        let mut plug = crate::PrimaScope::default();
        fill(&mut plug, 48_000, 0.5, -0.25);
        let ctx = egui::Context::default();
        let mut tick = 0;
        frame(&ctx, &plug, &mut tick, vec![]);
        scroll(&ctx, &plug, &mut tick, Modifiers::NONE);
        assert_eq!(plug.params.ui.read().unwrap().live_window_ms, 2000.);
        let peak = Pos2::new(900.0, 155.0);
        click(&ctx, &plug, &mut tick, peak);
        let level = |plug: &crate::PrimaScope| match plug.params.level_lines.read().unwrap().as_slice() {
            [LevelLine::Pinned { db, negative: false }] => *db,
            _ => panic!("expected a positive-polarity guide"),
        };
        let first = level(&plug);
        assert!((first - to_db(0.5)).abs() > 1.0, "must not snap to 0.5-amplitude signal");
        click(&ctx, &plug, &mut tick, Pos2::new(950.0, 520.0));
        assert!(plug.params.level_lines.read().unwrap().is_empty());
        // Same height pins the same dBFS even in the blank left half of the window.
        click(&ctx, &plug, &mut tick, Pos2::new(200.0, peak.y));
        assert!((level(&plug) - first).abs() < 0.0001);
        click(&ctx, &plug, &mut tick, Pos2::new(200.0, peak.y));
        click(&ctx, &plug, &mut tick, Pos2::new(569.0, 31.0));
        assert!(plug.params.ui.read().unwrap().sub_control);
    }

    #[test]
    fn right_drag_measures_from_press_point_and_short_right_click_clears() {
        let mut plug = crate::PrimaScope::default();
        fill(&mut plug, 48_000, 0.5, -0.25);
        let ctx = egui::Context::default();
        let mut tick = 0;
        frame(&ctx, &plug, &mut tick, vec![]);
        let origin = Pos2::new(400.0, 540.0);
        let end = Pos2::new(740.0, 540.0);
        let right = |pos, pressed| Event::PointerButton {
            pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE,
        };
        frame(&ctx, &plug, &mut tick, vec![Event::PointerMoved(origin), right(origin, true)]);
        frame(&ctx, &plug, &mut tick, vec![Event::PointerMoved(Pos2::new(570.0, 540.0))]);
        frame(&ctx, &plug, &mut tick, vec![Event::PointerMoved(end), right(end, false)]);
        {
            let edit = plug.editor_data.lock().unwrap();
            let (a, b, kind) = edit.ruler.expect("right drag must create a measurement");
            assert!(kind == Kind::R);
            assert!(!edit.ruler_dragging);
            assert!(((b - a) / 48_000.0 - 340.0 / 970.0).abs() < 0.002);
        }
        assert!(plug.params.level_lines.read().unwrap().is_empty());
        frame(&ctx, &plug, &mut tick, vec![right(end, true)]);
        frame(&ctx, &plug, &mut tick, vec![right(end, false)]);
        assert!(plug.editor_data.lock().unwrap().ruler.is_none());
    }


    fn text_center(output: &egui::FullOutput, target: &str) -> Option<Pos2> {
        fn match_shape(shape: &Shape, target: &str) -> Option<Pos2> {
            match shape {
                Shape::Text(t) if t.galley.text() == target => Some(t.pos + t.galley.rect.center().to_vec2()),
                Shape::Vec(children) => children.iter().find_map(|s| match_shape(s, target)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|s| match_shape(&s.shape, target))
    }

    #[test]
    fn mode_menu_and_filter_controls_drive_the_real_editor() {
        let mut plug = crate::PrimaScope::default();
        for i in 0..36_000 {
            let x = (std::f32::consts::TAU * 50.0 * i as f32 / 48_000.0).sin() * 0.5;
            plug.producer.push(Frame { l: x, r: -x, beat: f64::NAN, ..Frame::default() }).unwrap();
        }
        let ctx = egui::Context::default();
        let mut tick = 0;
        let initial = frame(&ctx, &plug, &mut tick, vec![]);
        let selector = text_center(&initial, "SCOPE").expect("SCOPE selector");
        click(&ctx, &plug, &mut tick, selector);
        let popup = frame(&ctx, &plug, &mut tick, vec![]);
        let spectrum = text_center(&popup, "SPECTRUM").expect("SPECTRUM in menu");
        click(&ctx, &plug, &mut tick, spectrum);
        assert!(plug.params.ui.read().unwrap().view_mode == ViewMode::Spectrum);
        let fft_frame = frame(&ctx, &plug, &mut tick, vec![]);
        assert!(text_center(&fft_frame, "FFT SPECTRUM").is_some());
        let filter_bank = text_center(&fft_frame, "FILTER BANK").expect("FILTER BANK control");
        click(&ctx, &plug, &mut tick, filter_bank);
        let bank_frame = frame(&ctx, &plug, &mut tick, vec![]);
        assert!(plug.params.ui.read().unwrap().spectrum_bank);
        let precise = text_center(&bank_frame, "1/12 OCT").expect("density button");
        click(&ctx, &plug, &mut tick, precise);
        assert_eq!(plug.params.ui.read().unwrap().band_density, Density::Twelfth);
        let low = text_center(&bank_frame, "LOW").expect("LOW focus button");
        click(&ctx, &plug, &mut tick, low);
        assert!(plug.params.ui.read().unwrap().spectrum_low);

        let bank_frame = frame(&ctx, &plug, &mut tick, vec![]);
        click(&ctx, &plug, &mut tick, text_center(&bank_frame, "SPECTRUM").unwrap());
        let popup = frame(&ctx, &plug, &mut tick, vec![]);
        click(&ctx, &plug, &mut tick, text_center(&popup, "STEREO").unwrap());
        assert!(plug.params.ui.read().unwrap().view_mode == ViewMode::Stereo);
        let stereo_frame = frame(&ctx, &plug, &mut tick, vec![]);
        assert!(text_center(&stereo_frame, "STEREO WIDTH").is_some());
        let d = plug.editor_data.lock().unwrap();
        let bass = d.analysis.as_ref().unwrap().dsp.bands().iter()
            .min_by(|a,b| (a.hz-50.).abs().total_cmp(&(b.hz-50.).abs())).unwrap();
        assert!(bass.left > 0.065 && bass.cross < -0.065);
    }


    #[test]
    fn live_capture_keeps_fft_and_filter_bank_separate_and_switches_correlation() {
        let mut plug=crate::PrimaScope::default();
        plug.params.ui.write().unwrap().view_mode=ViewMode::Spectrum;
        let ctx=egui::Context::default();
        let mut tick=0;
        let mut phase=0.0_f32;
        let mut tone=|plug:&mut crate::PrimaScope, amp:f32| {
            for _ in 0..4_800 {
                let sample=phase.sin()*amp;
                phase=(phase+std::f32::consts::TAU*50.0/48_000.0) % std::f32::consts::TAU;
                plug.producer.push(Frame{l:sample,r:-sample,beat:f64::NAN,..Frame::default()}).unwrap();
            }
        };
        for _ in 0..8 {tone(&mut plug,0.2);}
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        click(&ctx,&plug,&mut tick,text_center(&output,"CAPTURE").unwrap());
        for n in 0..14 {
            tone(&mut plug,if n<7 {0.05}else{0.65});
            frame(&ctx,&plug,&mut tick,vec![]);
        }
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        click(&ctx,&plug,&mut tick,text_center(&output,"STOP CAPTURE").unwrap());
        {
            let s=plug.params.spectrum_snapshots.read().unwrap();
            let fft=s.fft.as_ref().unwrap();
            assert!(fft.frames>=20);
            let p=fft.points.iter().filter(|p|(45.0..55.0).contains(&p.hz))
                .max_by(|a,b|a.peak.total_cmp(&b.peak)).unwrap();
            assert!(p.p90-p.p10>12.0 && p.peak> -8.0,"{p:?}");
            assert!(s.filter_bank.is_none());
        }
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        assert!(text_center(&output,"CAPTURE SAVED").is_some());
        click(&ctx,&plug,&mut tick,text_center(&output,"FILTER BANK").unwrap());
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        click(&ctx,&plug,&mut tick,text_center(&output,"1/24 OCT").unwrap());
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        click(&ctx,&plug,&mut tick,text_center(&output,"CAPTURE").unwrap());
        for _ in 0..10 {
            tone(&mut plug,0.5);
            frame(&ctx,&plug,&mut tick,vec![]);
        }
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        click(&ctx,&plug,&mut tick,text_center(&output,"STOP CAPTURE").unwrap());
        {
            let s=plug.params.spectrum_snapshots.read().unwrap();
            assert!(s.fft.is_some());
            let (density,bank)=s.filter_bank.as_ref().unwrap();
            assert_eq!(*density,Density::TwentyFourth);
            assert!(bank.points.len()>220);
        }
        plug.params.ui.write().unwrap().view_mode=ViewMode::Stereo;
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        click(&ctx,&plug,&mut tick,text_center(&output,"CORRELATION").unwrap());
        let output=frame(&ctx,&plug,&mut tick,vec![]);
        assert!(text_center(&output,"STEREO CORRELATION").is_some());
    }

}
