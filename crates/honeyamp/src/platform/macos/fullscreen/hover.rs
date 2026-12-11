//! Standalone AppKit window buttons lack the title bar's shared hover feedback.
//! Draw only the symbols above them and leave hit testing and pressing to AppKit.

use std::cell::Cell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSEvent, NSEventMask, NSImage, NSTrackingArea, NSTrackingAreaOptions, NSView};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize};

struct Marks {
    images: [Retained<NSImage>; 3],
    centres: Cell<[f64; 3]>,
    visible: Cell<bool>,
}

define_class!(
    // SAFETY: this transparent view uses the designated NSView initializer and
    // receives drawing and pointer events only on the main thread.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Marks]
    struct HoneyampWindowSymbols;

    impl HoneyampWindowSymbols {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let marks = self.ivars();
            if marks.visible.get() {
                let y = self.bounds().size.height / 2.0;
                for (image, x) in marks.images.iter().zip(marks.centres.get()) {
                    image.drawInRect(NSRect::new(NSPoint::new(x - 5.0, y - 5.0), NSSize::new(10.0, 10.0)));
                }
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) {
            self.show(NSEvent::pressedMouseButtons() & 1 == 0);
        }

        #[unsafe(method(mouseMoved:))]
        fn moved(&self, _event: &NSEvent) {
            // NSButton can consume mouse-up in its own tracking loop.
            self.show(NSEvent::pressedMouseButtons() & 1 == 0);
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {
            self.show(false);
        }
    }
);

impl HoneyampWindowSymbols {
    fn show(&self, visible: bool) {
        if self.ivars().visible.replace(visible) != visible {
            self.setNeedsDisplay(true);
        }
    }
}

pub(super) struct Symbols {
    view: Retained<HoneyampWindowSymbols>,
    area: Retained<NSTrackingArea>,
    monitor: Retained<AnyObject>,
}

impl Symbols {
    pub(super) fn install(content: &NSView) -> Option<Self> {
        let image = |svg: &str, ink: &str| {
            let data = NSData::with_bytes(svg.replace("currentColor", ink).as_bytes());
            NSImage::initWithData(NSImage::alloc(), &data)
        };
        let marks = Marks {
            images: [
                image(include_str!("../../../../../honeyamp-ui/assets/icons/honeyamp/window-close.svg"), "#990000")?,
                image(include_str!("../../../../../honeyamp-ui/assets/icons/honeyamp/window-minimize.svg"), "#985600")?,
                image(
                    include_str!("../../../../../honeyamp-ui/assets/icons/honeyamp/window-fullscreen.svg"),
                    "#036200",
                )?,
            ],
            centres: Cell::default(),
            visible: Cell::default(),
        };
        let view = HoneyampWindowSymbols::alloc(content.mtm()).set_ivars(marks);
        // SAFETY: the designated initializer takes the frame of the allocated view.
        let view: Retained<HoneyampWindowSymbols> = unsafe { msg_send![super(view), initWithFrame: NSRect::ZERO] };
        let weak = Weak::new(&*view);
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| {
            if let Some(view) = weak.load() {
                view.show(false);
            }
            event.as_ptr()
        });
        // SAFETY: the main-thread monitor always forwards the original event.
        let monitor =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &handler) }?;
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the view implements all requested callbacks and outlives the registration.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&area);
        content.addSubview(&view);
        Some(Self { view, area, monitor })
    }

    pub(super) fn layout(&self, centres: [f64; 3], y: f64) {
        // The fallback gives each button a 20 × 28 pt target. Include the gaps.
        let left = centres[0] - 10.0;
        let frame = NSRect::new(NSPoint::new(left, y - 14.0), NSSize::new(centres[2] + 10.0 - left, 28.0));
        let local = centres.map(|x| x - left);
        if self.view.ivars().centres.replace(local) != local {
            self.view.setNeedsDisplay(true);
        }
        if self.view.frame() != frame {
            self.view.setFrame(frame);
        }
    }
}

impl Drop for Symbols {
    fn drop(&mut self) {
        // SAFETY: the main-thread owner removes its local monitor exactly once.
        unsafe { NSEvent::removeMonitor(&self.monitor) };
        self.view.removeTrackingArea(&self.area);
        self.view.removeFromSuperview();
    }
}
