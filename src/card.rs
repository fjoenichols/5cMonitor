//! How the Card is laid out and coloured, whichever platform draws it.

use crate::metrics::Metric;

pub const WIDTH: f32 = 180.0;
pub const PADDING: f32 = 12.0;
pub const TEXT_HEIGHT: f32 = 15.0;
pub const GRAPH_TOP: f32 = 17.0;
pub const GRAPH_HEIGHT: f32 = 9.0;
/// Between one row and the next.
pub const GAP: f32 = 6.0;

pub const BACKGROUND: (u8, u8, u8) = (20, 21, 24);
pub const INK: (u8, u8, u8) = (236, 237, 240);
pub const AMBER: (u8, u8, u8) = (245, 185, 66);

pub fn row_height(has_graph: bool) -> f32 {
    if has_graph { GRAPH_TOP + GRAPH_HEIGHT } else { TEXT_HEIGHT }
}

/// The unscaled width and height of a Card with these Metrics.
pub fn size(shown: &[Metric]) -> (f32, f32) {
    let rows: f32 = shown.iter().map(|m| row_height(m.has_graph()) + GAP).sum();
    (WIDTH, PADDING * 2.0 + rows - GAP)
}

pub fn pixel_size(size: (f32, f32), scale: f32) -> (i32, i32) {
    ((size.0 * scale).ceil() as i32, (size.1 * scale).ceil() as i32)
}

pub struct Look {
    /// 0..=1 for the whole Card. A High number ignores it.
    pub opacity: f32,
    /// Outlined, to show it can be dragged.
    pub moving: bool,
}

#[cfg(test)]
pub mod tests {
    use crate::metrics::{Board, Disk, Drive, Metric, Ping, Readings, Row, Used, tests::LIMITS};

    /// A Card of made-up Readings for the README pictures.
    pub fn sample_rows() -> Vec<Row> {
        let mut board = Board::new(&Metric::DEFAULT);
        for i in 0..60 {
            let t = i as f64;
            let wave =
                |speed: f64, phase: f64| ((t * speed + phase).sin() + (t * speed * 2.7).sin()) / 4.0 + 0.5;
            let gb = |n: f64| (n * (1u64 << 30) as f64) as u64;
            board.record(Readings {
                cpu: Some(12.0 + 45.0 * wave(0.21, 1.0)),
                ram: Some(Used { used: gb(13.0 + t / 40.0), total: gb(32.0) }),
                gpu: Some((t * 2.2 - 38.0 + 8.0 * wave(0.9, 0.0)).clamp(4.0, 96.0)),
                vram: Some(Used { used: gb(2.0 + (t / 9.0).min(5.4)), total: gb(16.0) }),
                temperature: Some(41.0 + t * 0.45),
                disks: Some(vec![Disk {
                    name: "0 C:".into(),
                    load: Some(30.0 * wave(0.4, 0.5)),
                    reads: 420.0 * wave(0.5, 0.2),
                    writes: 130.0 * wave(0.3, 1.0),
                    latency: Some(0.0002 + 0.0016 * wave(0.33, 2.0)),
                }]),
                drives: Some(vec![Drive {
                    name: if cfg!(windows) { "C:" } else { "Macintosh HD" }.into(),
                    space: Used { used: gb(290.0 + t / 9.0), total: gb(465.0) },
                }]),
                ping: Some(Ping {
                    internet: Some(0.013 + 0.012 * wave(0.7, 0.4)),
                    router: None,
                    fault: None,
                    loss: 0.0,
                }),
                ..Default::default()
            });
        }
        board.rows(&LIMITS)
    }
}
