//! Draws the widget to PNG files: `cargo run --example preview -- out`. With `icon` as a
//! second argument it also writes `assets/icon.ico`.

use itana::config::{Mode, Side};
use itana::quota::{Meter, Problem, ServiceState};
use itana::render::{self, Fonts, OrbFrame, Page, PanelView, Rows};
use itana::stats::{GpuUse, Sample, Sampler};
use tiny_skia::Pixmap;

fn main() {
    let mut sampler = Sampler::default();
    let start = std::time::Instant::now();
    (0..20).for_each(|_| drop(sampler.read()));
    println!("reading: {:?}", start.elapsed() / 20);

    let out = std::env::args().nth(1).unwrap_or_else(|| "preview".into());
    std::fs::create_dir_all(&out).unwrap();
    let fonts = Fonts::load();
    let scale = 2.0;
    let side = (render::ORB_SIZE * scale) as u32;

    let orbs = [
        ("orb", [Some(23.0), Some(61.0), Some(8.0)], 0.0),
        ("orb-high", [Some(100.0), Some(94.0), Some(100.0)], 0.35),
        ("orb-hover", [Some(23.0), Some(61.0), Some(8.0)], 0.0),
        ("orb-low", [Some(3.0), Some(18.0), None], 0.0),
    ];
    for (name, levels, tilt) in orbs {
        let color = render::heat(render::RAM, levels[1].unwrap());
        let hover = if name == "orb-hover" { 1.0 } else { 0.0 };
        let frame = OrbFrame {
            time: 3.3,
            levels,
            color,
            tilt,
            hover,
            pressed: 0.0,
            quota: [Some(100.0), Some(12.0)],
            alert_at: 20.0,
        };
        let mut pixmap = Pixmap::new(side, side).unwrap();
        let start = std::time::Instant::now();
        (0..100).for_each(|_| render::orb(&mut pixmap, &fonts, &frame, scale));
        println!("{name}: {:?} a frame", start.elapsed() / 100);
        pixmap.save_png(format!("{out}/{name}.png")).unwrap();
    }

    let gb = 1u64 << 30;
    let mut gauges = Vec::new();
    for i in 0..60 {
        let t = i as f32;
        let gpu = |name: &str, load, used, total| GpuUse {
            name: name.into(),
            load,
            memory_used: used * gb / 10,
            memory_total: total * gb,
        };
        let sample = Sample {
            cpu: 30.0 + 22.0 * (t * 0.4).sin() + 9.0 * (t * 1.3).cos(),
            ram_used: (60 + i) * gb / 10,
            ram_total: 160 * gb / 10,
            gpus: vec![
                gpu("Example Graphics Card", if i > 30 { 97.0 } else { 0.0 }, 23, 8),
                gpu("Example Built-in Graphics", 12.0 + 6.0 * (t * 0.7).sin(), 0, 0),
            ],
        };
        render::record(&mut gauges, &sample, "Example 12-core Processor");
    }
    let limit = |label: &str, left| Meter { label: label.into(), left, resets_at: Some(1_008_000), whole_plan: true };
    let mut quotas = [ServiceState::default(), ServiceState::default()];
    quotas[0].apply(Ok(vec![limit("5-hour", 58.0), limit("Weekly", 73.0)]), 999_870);
    quotas[1].apply(Ok(vec![limit("5-hour", 12.0), limit("Weekly", 91.0)]), 999_900);
    let mut signed_out = quotas.clone();
    signed_out[1].apply(Err(Problem::SignedOut), 0);
    for (name, page, quotas) in [
        ("panel", Page::Usage, &quotas),
        ("panel-signed-out", Page::Usage, &signed_out),
        ("settings", Page::Settings, &quotas),
    ] {
        let (w, h) = render::panel_size(page, Rows::of(&gauges, quotas));
        let mut pixmap = Pixmap::new((w * scale) as u32, (h * scale) as u32).unwrap();
        let view = PanelView {
            page,
            page_shown: 1.0,
            height: h,
            gauges: &gauges,
            mode: Mode::Edge,
            side: Side::Right,
            hidden: 1.0,
            autostart: 0.0,
            interval: 1,
            quota_minutes: 5,
            alert_at: 20.0,
            close_after: 2,
            quotas,
            refreshing: false,
            now: 1_000_000,
            mouse: Some((100.0, 385.0)),
        };
        let start = std::time::Instant::now();
        (0..20).for_each(|_| render::panel(&mut pixmap, &fonts, &view, scale));
        println!("{name}: {:?} a frame", start.elapsed() / 20);
        pixmap.save_png(format!("{out}/{name}.png")).unwrap();
    }

    // The panel on a dark and on a light background, to check that its outline stands out.
    let panel = Pixmap::load_png(format!("{out}/panel.png")).unwrap();
    let (w, h) = (panel.width(), panel.height());
    let mut both = Pixmap::new(w * 2, h).unwrap();
    for (x, shade) in [(0, 18), (w, 245)] {
        let mut half = Pixmap::new(w, h).unwrap();
        half.fill(tiny_skia::Color::from_rgba8(shade, shade, shade, 255));
        half.draw_pixmap(0, 0, panel.as_ref(), &Default::default(), Default::default(), None);
        both.draw_pixmap(x as i32, 0, half.as_ref(), &Default::default(), Default::default(), None);
    }
    both.save_png(format!("{out}/outline.png")).unwrap();

    if std::env::args().nth(2).as_deref() == Some("icon") {
        std::fs::write("assets/icon.ico", ico(&[16, 24, 32, 48, 256])).unwrap();
    }
}

/// An icon file is a small directory followed by one PNG per size.
fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|s| render::tray(*s, 60.0).unwrap().encode_png().unwrap()).collect();
    let mut file = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut offset = 6 + 16 * sizes.len();
    for (size, image) in sizes.iter().zip(&images) {
        file.extend([*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        file.extend((image.len() as u32).to_le_bytes());
        file.extend((offset as u32).to_le_bytes());
        offset += image.len();
    }
    images.iter().for_each(|image| file.extend(image));
    file
}
