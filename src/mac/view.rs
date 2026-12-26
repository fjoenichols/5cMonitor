//! Draws the Card, and lets it be dragged while Moving.

use crate::{app, card::*, metrics::Row};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol},
};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub struct Shown {
    card: RefCell<Option<(Vec<Row>, Look)>>,
    /// Where on the Card the user took hold of it.
    held: Cell<Option<NSPoint>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Shown]
    pub struct CardView;

    unsafe impl NSObjectProtocol for CardView {}

    impl CardView {
        /// Counts from the top, like the rest of the app.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            if let Some((rows, look)) = &*self.ivars().card.borrow() {
                paint(self.bounds().size, rows, look);
            }
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        // The mouse is only heard while Moving.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _: &NSEvent) {
            if let Some(window) = self.window() {
                let (pointer, corner) = (NSEvent::mouseLocation(), window.frame().origin);
                self.ivars().held.set(Some(NSPoint::new(pointer.x - corner.x, pointer.y - corner.y)));
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _: &NSEvent) {
            if let (Some(window), Some(held)) = (self.window(), self.ivars().held.get()) {
                let pointer = NSEvent::mouseLocation();
                window.setFrameOrigin(NSPoint::new(pointer.x - held.x, pointer.y - held.y));
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _: &NSEvent) {
            if self.ivars().held.take().is_some() {
                app::with_app(|a| a.dropped());
            }
        }
    }
);

impl CardView {
    pub fn new(main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(Shown::default());
        unsafe { msg_send![super(this), init] }
    }

    pub fn show(&self, rows: Vec<Row>, look: Look) {
        *self.ivars().card.borrow_mut() = Some((rows, look));
        self.setNeedsDisplay(true);
    }
}

fn color((r, g, b): (u8, u8, u8), alpha: f32) -> Retained<NSColor> {
    let part = |v: u8| v as f64 / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(part(r), part(g), part(b), alpha as f64)
}

/// Into the current graphics context, which must count from the top.
fn paint(size: NSSize, rows: &[Row], look: &Look) {
    let edge = NSRect::new(NSPoint::new(0.5, 0.5), NSSize::new(size.width - 1.0, size.height - 1.0));
    let card = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(edge, 8.0, 8.0);
    color(BACKGROUND, look.opacity).setFill();
    card.fill();
    if look.moving {
        color(INK, 0.9).setStroke();
        card.stroke();
    }

    // Text fades less than the Card behind it so that a
    // Resting Card can still be read over a white window.
    let strength = 0.7 + 0.3 * look.opacity;
    let quiet = color(INK, strength * 0.75);
    // Digits of equal width, so that a changing number doesn't jitter.
    let font = |size, weight| NSFont::monospacedDigitSystemFontOfSize_weight(size, weight);
    let (small, bold, plain) = unsafe {
        (font(10.0, NSFontWeightRegular), font(12.0, NSFontWeightSemibold), font(12.0, NSFontWeightRegular))
    };
    let mut next = PADDING;
    for row in rows {
        let top = next;
        next += row_height(row.graph.is_some()) + GAP;
        let ink = if row.high { color(AMBER, 1.0) } else { color(INK, strength) };
        let right = (WIDTH - PADDING) as f64;
        let left = text(row.capacity.as_str(), &plain, &quiet, |width| right - width, top);
        text(&row.value, &bold, &ink, |width| left - width, top);
        text(row.label, &small, &quiet, |_| PADDING as f64, top);

        let bottom = top + GRAPH_TOP + GRAPH_HEIGHT;
        color(INK, look.opacity * 0.12).setFill();
        color(INK, strength * 0.7).setStroke();
        for segment in row.graph.iter().flatten() {
            let points = segment.iter().map(|(x, y)| {
                let x = PADDING + x * (WIDTH - PADDING * 2.0);
                NSPoint::new(x as f64, (bottom - y * GRAPH_HEIGHT) as f64)
            });
            graph(&points.collect::<Vec<_>>(), bottom as f64);
        }
    }
}

/// Draws one line, centred in its row, from where `start` puts text of this width. Returns that place.
fn text(text: &str, font: &NSFont, color: &NSColor, start: impl Fn(f64) -> f64, top: f32) -> f64 {
    let attributes: Retained<NSDictionary<NSAttributedStringKey, AnyObject>> = unsafe {
        NSDictionary::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[font.as_ref(), color.as_ref()],
        )
    };
    let text = NSString::from_str(text);
    unsafe {
        let size = text.sizeWithAttributes(Some(&attributes));
        let x = start(size.width);
        let y = top as f64 + (TEXT_HEIGHT as f64 - size.height) / 2.0;
        text.drawAtPoint_withAttributes(NSPoint::new(x, y), Some(&attributes));
        x
    }
}

fn graph(points: &[NSPoint], bottom: f64) {
    let [first, .., last] = points else { return };
    let line = || {
        let path = NSBezierPath::bezierPath();
        path.moveToPoint(*first);
        points[1..].iter().for_each(|p| path.lineToPoint(*p));
        path
    };
    let area = line();
    area.lineToPoint(NSPoint::new(last.x, bottom));
    area.lineToPoint(NSPoint::new(first.x, bottom));
    area.closePath();
    area.fill();
    line().stroke();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{card::tests::sample_rows, metrics::Metric, settings::Settings};
    use block2::RcBlock;
    use objc2::AnyThread;

    /// Run with: cargo test screenshot -- --ignored
    /// Draws the README picture, Resting then Focused, to screenshot.png using made-up Readings.
    #[test]
    #[ignore = "writes screenshot.png"]
    fn screenshot() {
        const MARGIN: f64 = 20.0;
        let (width, height) = size(&Metric::DEFAULT);
        let (width, height) = (width as f64, height as f64);
        let all = NSSize::new(width * 2.0 + MARGIN * 3.0, height + MARGIN * 2.0);
        let draw = RcBlock::new(move |area: NSRect| {
            let ends = [color((92, 124, 158), 1.0), color((150, 112, 138), 1.0)];
            let wall = NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &ends[0], &ends[1]);
            wall.unwrap().drawInRect_angle(area, 35.0);
            let settings = Settings::default();
            for (n, opacity) in [settings.resting_opacity, settings.focused_opacity].into_iter().enumerate() {
                let shift = NSAffineTransform::transform();
                shift.translateXBy_yBy(MARGIN + n as f64 * (width + MARGIN), MARGIN);
                NSGraphicsContext::saveGraphicsState_class();
                let _: () = unsafe { objc2::msg_send![&shift, concat] };
                paint(NSSize::new(width, height), &sample_rows(), &Look { opacity, moving: false });
                NSGraphicsContext::restoreGraphicsState_class();
            }
            true.into()
        });
        let image = NSImage::imageWithSize_flipped_drawingHandler(all, true, &draw);
        let picture = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), std::ptr::null_mut(), all.width as isize * 2, all.height as isize * 2,
                8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
            )
        }
        .unwrap();
        picture.setSize(all);
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&picture);
        NSGraphicsContext::setCurrentContext(context.as_deref());
        image.drawInRect(NSRect::new(NSPoint::new(0.0, 0.0), all));
        let png = unsafe {
            picture.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        };
        std::fs::write("screenshot.png", png.unwrap().to_vec()).unwrap();
    }
}
