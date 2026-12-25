//! Draws the Card. Direct2D runs in software here: the Card is tiny, and it keeps the GPU
//! figures free of our own work.

use crate::metrics::{ROWS, Row};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
        UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
    },
    core::{Result, w},
};
use windows_numerics::Vector2;

const WIDTH: f32 = 180.0;
const PADDING: f32 = 12.0;
const ROW: f32 = 32.0;
const TEXT_HEIGHT: f32 = 15.0;
const GRAPH_TOP: f32 = 17.0;
const GRAPH_HEIGHT: f32 = 9.0;
/// Unscaled width and height.
pub const SIZE_DIP: (f32, f32) =
    (WIDTH, PADDING * 2.0 + ROW * ROWS as f32 - (ROW - GRAPH_TOP - GRAPH_HEIGHT));

const BACKGROUND: (u8, u8, u8) = (20, 21, 24);
const INK: (u8, u8, u8) = (236, 237, 240);
const AMBER: (u8, u8, u8) = (245, 185, 66);

pub fn pixel_size(scale: f32) -> (i32, i32) {
    ((SIZE_DIP.0 * scale).ceil() as i32, (SIZE_DIP.1 * scale).ceil() as i32)
}

pub struct Look {
    /// 0..=1 for the whole Card. A High number ignores it.
    pub opacity: f32,
    /// Outlined, to show it can be dragged.
    pub moving: bool,
}

pub struct Renderer {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    label: IDWriteTextFormat,
    value: IDWriteTextFormat,
    canvas: Option<Canvas>,
}

/// A bitmap of the Card at one scale, and Direct2D's handle on it.
struct Canvas {
    scale: f32,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    target: ID2D1DCRenderTarget,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

impl Renderer {
    pub fn new() -> Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |weight, size, align| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                f.SetTextAlignment(align)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(f)
            };
            Ok(Self {
                factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                label: format(DWRITE_FONT_WEIGHT_NORMAL, 10.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                value: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                write,
                canvas: None,
            })
        }
    }

    pub fn draw(&mut self, window: HWND, scale: f32, rows: &[Row], look: &Look) -> Result<()> {
        if self.canvas.as_ref().is_none_or(|c| c.scale != scale) {
            self.canvas = None;
            self.canvas = Some(self.new_canvas(scale)?);
        }
        let canvas = self.canvas.as_ref().unwrap();
        let result = self.paint(canvas, rows, look).and_then(|_| present(window, canvas));
        if result.is_err() {
            self.canvas = None; // Start afresh next time.
        }
        result
    }

    fn new_canvas(&self, scale: f32) -> Result<Canvas> {
        let (width, height) = pixel_size(scale);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // Top-down.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            ..Default::default()
        };
        unsafe {
            let target = self.factory.CreateDCRenderTarget(&properties)?;
            // ClearType needs an opaque background.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut std::ptr::null_mut(), None, 0)?;
            let dc = CreateCompatibleDC(None);
            let previous = SelectObject(dc, bitmap.into());
            Ok(Canvas { scale, dc, bitmap, previous, target })
        }
    }

    fn paint(&self, canvas: &Canvas, rows: &[Row], look: &Look) -> Result<()> {
        let (width, height) = pixel_size(canvas.scale);
        let target = &canvas.target;
        let brush = |(r, g, b): (u8, u8, u8), alpha: f32| unsafe {
            let part = |v: u8| v as f32 / 255.0;
            target.CreateSolidColorBrush(&D2D1_COLOR_F { r: part(r), g: part(g), b: part(b), a: alpha }, None)
        };
        unsafe {
            target.BindDC(canvas.dc, &RECT { left: 0, top: 0, right: width, bottom: height })?;
            target.BeginDraw();
            target.Clear(None);

            let card = D2D1_ROUNDED_RECT {
                rect: rect(0.5, 0.5, SIZE_DIP.0 - 0.5, SIZE_DIP.1 - 0.5),
                radiusX: 8.0,
                radiusY: 8.0,
            };
            target.FillRoundedRectangle(&card, &brush(BACKGROUND, look.opacity)?);
            if look.moving {
                target.DrawRoundedRectangle(&card, &brush(INK, 0.9)?, 1.0, None);
            }

            // Text fades less than the Card behind it so that a
            // Resting Card can still be read over a white window.
            let strength = 0.7 + 0.3 * look.opacity;
            let ink = brush(INK, strength)?;
            let quiet = brush(INK, strength * 0.75)?;
            let line = brush(INK, strength * 0.7)?;
            let fill = brush(INK, look.opacity * 0.12)?;
            let amber = brush(AMBER, 1.0)?;

            for (i, row) in rows.iter().enumerate() {
                let top = PADDING + ROW * i as f32;
                let text = rect(PADDING, top, WIDTH - PADDING, top + TEXT_HEIGHT);
                self.text(target, row.label, &self.label, &text, &quiet);
                self.value(target, row, &text, if row.high { &amber } else { &ink }, &quiet)?;

                let bottom = top + GRAPH_TOP + GRAPH_HEIGHT;
                for segment in &row.graph {
                    let points: Vec<Vector2> = segment
                        .iter()
                        .map(|(x, y)| Vector2 {
                            X: PADDING + x * (WIDTH - PADDING * 2.0),
                            Y: bottom - y * GRAPH_HEIGHT,
                        })
                        .collect();
                    self.graph(target, &points, bottom, &line, &fill)?;
                }
            }
            target.EndDraw(None, None)?;
            let _ = GdiFlush();
        }
        Ok(())
    }

    fn text(
        &self,
        target: &ID2D1DCRenderTarget,
        text: &str,
        format: &IDWriteTextFormat,
        area: &D2D_RECT_F,
        brush: &ID2D1SolidColorBrush,
    ) {
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            target.DrawText(
                &text,
                format,
                area,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    /// The value, with its Capacity in quieter text after it.
    fn value(
        &self,
        target: &ID2D1DCRenderTarget,
        row: &Row,
        area: &D2D_RECT_F,
        brush: &ID2D1SolidColorBrush,
        quiet: &ID2D1SolidColorBrush,
    ) -> Result<()> {
        let mut text: Vec<u16> = row.value.encode_utf16().collect();
        let start = text.len() as u32;
        text.extend(row.capacity.encode_utf16());
        let capacity = DWRITE_TEXT_RANGE { startPosition: start, length: text.len() as u32 - start };
        unsafe {
            let layout = self.write.CreateTextLayout(
                &text,
                &self.value,
                area.right - area.left,
                area.bottom - area.top,
            )?;
            layout.SetFontWeight(DWRITE_FONT_WEIGHT_NORMAL, capacity)?;
            layout.SetDrawingEffect(quiet, capacity)?;
            let at = Vector2 { X: area.left, Y: area.top };
            target.DrawTextLayout(at, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Ok(())
    }

    fn graph(
        &self,
        target: &ID2D1DCRenderTarget,
        points: &[Vector2],
        bottom: f32,
        line: &ID2D1SolidColorBrush,
        fill: &ID2D1SolidColorBrush,
    ) -> Result<()> {
        let [first, rest @ .., last] = points else { return Ok(()) };
        let path = |filled: bool| -> Result<ID2D1PathGeometry> {
            unsafe {
                let path = self.factory.CreatePathGeometry()?;
                let sink = path.Open()?;
                sink.BeginFigure(
                    *first,
                    if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW },
                );
                sink.AddLines(rest);
                sink.AddLine(*last);
                if filled {
                    sink.AddLine(Vector2 { X: last.X, Y: bottom });
                    sink.AddLine(Vector2 { X: first.X, Y: bottom });
                }
                sink.EndFigure(if filled { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
                sink.Close()?;
                Ok(path)
            }
        };
        unsafe {
            target.FillGeometry(&path(true)?, fill, None);
            target.DrawGeometry(&path(false)?, line, 1.0, None);
        }
        Ok(())
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn present(window: HWND, canvas: &Canvas) -> Result<()> {
    let (width, height) = pixel_size(canvas.scale);
    unsafe {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        UpdateLayeredWindow(
            window,
            None,
            None,
            Some(&SIZE { cx: width, cy: height }),
            Some(canvas.dc),
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{Board, Disk, Readings, Thresholds, Throughput, Used};

    /// Run with: cargo test screenshot -- --ignored
    /// Draws the README picture, Resting then Focused, to screenshot.bmp using made-up Readings.
    #[test]
    #[ignore = "writes screenshot.bmp"]
    fn screenshot() {
        const SCALE: f32 = 2.0;
        const MARGIN: usize = 40;
        let mut board = Board::default();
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
                    load: 30.0 * wave(0.4, 0.5),
                    reads: 420.0 * wave(0.5, 0.2),
                    writes: 130.0 * wave(0.3, 1.0),
                }]),
                net: Some(Throughput { down: 9e6 * wave(0.33, 2.0), up: 6e5 * wave(0.2, 0.0) }),
            });
        }
        let rows = board.rows(Thresholds { load: 90.0, memory: 90.0, temperature: 80.0 });
        let renderer = Renderer::new().unwrap();
        let canvas = renderer.new_canvas(SCALE).unwrap();
        let (w, h) = pixel_size(SCALE);
        let (w, h) = (w as usize, h as usize);
        let (width, height) = (w * 2 + MARGIN * 3, h + MARGIN * 2);
        let mut image: Vec<[f32; 3]> = (0..width * height)
            .map(|i| {
                let t = ((i % width) as f32 / width as f32 + (i / width) as f32 / height as f32) / 2.0;
                [158.0 - 20.0 * t, 124.0 - 12.0 * t, 92.0 + 58.0 * t] // Blue, green, red.
            })
            .collect();
        let settings = crate::settings::Settings::default();
        for (n, opacity) in [settings.resting_opacity, settings.focused_opacity].into_iter().enumerate() {
            renderer.paint(&canvas, &rows, &Look { opacity, moving: false }).unwrap();
            let mut section = DIBSECTION::default();
            let size = size_of::<DIBSECTION>() as i32;
            let pixels = unsafe {
                assert_ne!(GetObjectW(canvas.bitmap.into(), size, Some(&raw mut section as *mut _)), 0);
                std::slice::from_raw_parts(section.dsBm.bmBits as *const [u8; 4], w * h)
            };
            for (i, p) in pixels.iter().enumerate() {
                let at = (MARGIN + i / w) * width + MARGIN + n * (w + MARGIN) + i % w;
                for c in 0..3 {
                    image[at][c] = p[c] as f32 + image[at][c] * (1.0 - p[3] as f32 / 255.0);
                }
            }
        }
        let data: Vec<u8> = image
            .iter()
            .flat_map(|p| [p[0].round() as u8, p[1].round() as u8, p[2].round() as u8, 255])
            .collect();
        let mut file = b"BM".to_vec();
        for v in [54 + data.len() as u32, 0, 54, 40, width as u32, (-(height as i32)) as u32, 1 | (32 << 16)]
        {
            file.extend(v.to_le_bytes());
        }
        file.extend([0; 24]);
        file.extend(data);
        std::fs::write("screenshot.bmp", file).unwrap();
    }
}
