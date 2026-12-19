use super::{
    close_button_circle, compute_placement_logical, zoom_rect, PinLabels, PinPlacement,
    PinnedImageData, PinnedImageState, Rect, SizeConstraints, ZOOM_STEP,
};
use objc2::{
    define_class, msg_send, rc::Retained, runtime::AnyObject, sel, DefinedClass, MainThreadMarker,
    MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSBezelStyle, NSBitmapFormat,
    NSBitmapImageRep, NSCalibratedRGBColorSpace, NSColor, NSEvent, NSFloatingWindowLevel, NSImage,
    NSImageScaling, NSImageView, NSMenu, NSMenuItem, NSScreen, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSInteger, NSPoint, NSRect, NSSize, NSString};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    ptr::null_mut,
};
use tauri::{AppHandle, Manager};
use uclip_core::{AppError, ErrorCode};

const KEY_ESCAPE: u16 = 53;

thread_local! {
    static WINDOWS: RefCell<HashMap<u64, Retained<PinnedImageWindow>>> = RefCell::new(HashMap::new());
}

struct PinnedWindowIvars {
    id: u64,
    app: AppHandle,
    img_w: u32,
    img_h: u32,
    placement: PinPlacement,
    labels: PinLabels,
    close_button: OnceCell<Retained<objc2_app_kit::NSButton>>,
    hovered: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSImageView))]
    #[thread_kind = MainThreadOnly]
    struct PinnedImageView;

    impl PinnedImageView {
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            // NSImageView otherwise blocks background dragging over the image.
            true
        }
    }
);

define_class!(
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PinnedWindowIvars]
    struct PinnedImageWindow;

    impl PinnedImageWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == KEY_ESCAPE {
                self.close();
                return;
            }
            if event
                .charactersIgnoringModifiers()
                .is_some_and(|chars| chars.to_string() == "0")
            {
                self.reset_to_natural_size();
                return;
            }
            unsafe {
                let _: () = msg_send![super(self), keyDown: event];
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let delta = event.scrollingDeltaY();
            if delta.abs() < 0.05 {
                return;
            }
            let factor = if delta > 0.0 {
                ZOOM_STEP
            } else {
                1.0 / ZOOM_STEP
            };
            let frame = self.frame();
            let ivars = self.ivars();
            let next = zoom_rect(
                Rect {
                    x: frame.origin.x.round() as i32,
                    y: frame.origin.y.round() as i32,
                    width: frame.size.width.round().max(1.0) as u32,
                    height: frame.size.height.round().max(1.0) as u32,
                },
                SizeConstraints {
                    aspect_w: ivars.img_w,
                    aspect_h: ivars.img_h,
                    min_w: ivars.placement.min_width,
                    min_h: ivars.placement.min_height,
                    max_w: ivars.placement.max_width,
                    max_h: ivars.placement.max_height,
                },
                factor,
            );
            let next_frame = NSRect::new(
                NSPoint::new(f64::from(next.x), f64::from(next.y)),
                NSSize::new(f64::from(next.width), f64::from(next.height)),
            );
            self.setFrame_display(next_frame, true);
            self.layout_close_button();
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            if event.buttonNumber() == 2 {
                self.close();
                return;
            }
            unsafe {
                let _: () = msg_send![super(self), otherMouseDown: event];
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let ivars = self.ivars();
            let menu = NSMenu::new(mtm);
            let empty = NSString::from_str("");

            let reset_title = NSString::from_str(ivars.labels.reset_size);
            let reset_item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &reset_title,
                    Some(sel!(pinResetSize:)),
                    &empty,
                )
            };
            unsafe { reset_item.setTarget(Some(self)) };
            menu.addItem(&reset_item);

            let close_title = NSString::from_str(ivars.labels.close);
            let close_item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &close_title,
                    Some(sel!(pinCloseSelf:)),
                    &empty,
                )
            };
            unsafe { close_item.setTarget(Some(self)) };
            menu.addItem(&close_item);

            let close_all_title = NSString::from_str(ivars.labels.close_all);
            let close_all_item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &close_all_title,
                    Some(sel!(pinCloseAll:)),
                    &empty,
                )
            };
            unsafe { close_all_item.setTarget(Some(self)) };
            menu.addItem(&close_all_item);

            if let Some(view) = self.contentView() {
                NSMenu::popUpContextMenu_withEvent_forView(&menu, event, &view);
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.layout_close_button();
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            if let Some(button) = self.ivars().close_button.get() {
                button.setHidden(true);
            }
        }

        #[unsafe(method(pinResetSize:))]
        fn pin_reset_size(&self, _sender: Option<&AnyObject>) {
            self.reset_to_natural_size();
        }

        #[unsafe(method(pinCloseSelf:))]
        fn pin_close_self(&self, _sender: Option<&AnyObject>) {
            self.close();
        }

        #[unsafe(method(pinCloseAll:))]
        fn pin_close_all(&self, _sender: Option<&AnyObject>) {
            close_all_on_main_thread();
        }

        #[unsafe(method(close))]
        fn close_override(&self) {
            let was_key = self.isKeyWindow();
            let ivars = self.ivars();
            // The registry may hold the last reference to this AppKit window.
            let _window = WINDOWS.with(|map| map.borrow_mut().remove(&ivars.id));
            ivars.app.state::<PinnedImageState>().release(ivars.id);
            unsafe {
                let _: () = msg_send![super(self), close];
            }
            if was_key {
                crate::desktop::yield_if_windowless();
            }
        }
    }
);

impl PinnedImageWindow {
    fn reset_to_natural_size(&self) {
        let frame = self.frame();
        let placement = self.ivars().placement;
        let next_w = f64::from(placement.natural_width);
        let next_h = f64::from(placement.natural_height);
        let next_frame = NSRect::new(
            NSPoint::new(
                frame.origin.x + (frame.size.width - next_w) * 0.5,
                frame.origin.y + (frame.size.height - next_h) * 0.5,
            ),
            NSSize::new(next_w, next_h),
        );
        self.setFrame_display(next_frame, true);
        self.layout_close_button();
    }

    fn layout_close_button(&self) {
        let Some(button) = self.ivars().close_button.get() else {
            return;
        };
        let Some(content) = self.contentView() else {
            return;
        };
        let bounds = content.bounds();
        if let Some((cx, cy_top, radius)) =
            close_button_circle(bounds.size.width, bounds.size.height)
        {
            let diameter = radius * 2.0;
            // AppKit view coordinates have origin at bottom-left.
            let y = bounds.size.height - cy_top - radius;
            button.setFrame(NSRect::new(
                NSPoint::new(cx - radius, y),
                NSSize::new(diameter, diameter),
            ));
            button.setHidden(!self.ivars().hovered.get());
        } else {
            button.setHidden(true);
        }
    }
}

fn close_all_on_main_thread() {
    let windows: Vec<Retained<PinnedImageWindow>> =
        WINDOWS.with(|map| map.borrow_mut().drain().map(|(_, w)| w).collect());
    for window in windows {
        window.close();
    }
}

pub fn close_all(app: &AppHandle) {
    let _ = app.run_on_main_thread(close_all_on_main_thread);
}

pub fn open(
    app: &AppHandle,
    id: u64,
    image: PinnedImageData,
    cascade: usize,
    labels: PinLabels,
    activate: bool,
) -> Result<(), AppError> {
    let mtm = MainThreadMarker::new().ok_or_else(|| AppError::new(ErrorCode::Unavailable))?;
    // AppKit points are continuous across displays with different backing scales.
    let pointer = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let primary = screens
        .firstObject()
        .ok_or_else(|| AppError::new(ErrorCode::Unavailable))?;
    let screen = screens
        .iter()
        .find(|screen| {
            let frame = screen.frame();
            pointer.x >= frame.origin.x
                && pointer.x < frame.origin.x + frame.size.width
                && pointer.y >= frame.origin.y
                && pointer.y < frame.origin.y + frame.size.height
        })
        .unwrap_or(primary);
    let work = screen.visibleFrame();
    let placement = compute_placement_logical(
        image.width,
        image.height,
        (pointer.x, -pointer.y),
        Rect {
            x: work.origin.x.round() as i32,
            y: (-(work.origin.y + work.size.height)).round() as i32,
            width: work.size.width.floor().max(1.0) as u32,
            height: work.size.height.floor().max(1.0) as u32,
        },
        screen.backingScaleFactor(),
        cascade,
    );

    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            mtm.alloc(),
            null_mut(),
            image.width as NSInteger,
            image.height as NSInteger,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            NSBitmapFormat::AlphaNonpremultiplied,
            (image.width * 4) as NSInteger,
            32,
        )
    }
    .ok_or_else(|| AppError::new(ErrorCode::Unavailable))?;

    let dst_ptr = bitmap.bitmapData();
    if dst_ptr.is_null() {
        return Err(AppError::new(ErrorCode::Unavailable));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(image.rgba.as_ptr(), dst_ptr, image.rgba.len());
    }

    let ns_image = NSImage::initWithSize(
        mtm.alloc(),
        NSSize::new(f64::from(image.width), f64::from(image.height)),
    );
    ns_image.addRepresentation(&bitmap);

    let cocoa_y = -f64::from(placement.y) - f64::from(placement.height);
    let content_rect = NSRect::new(
        NSPoint::new(f64::from(placement.x), cocoa_y),
        NSSize::new(f64::from(placement.width), f64::from(placement.height)),
    );

    let allocated = mtm
        .alloc::<PinnedImageWindow>()
        .set_ivars(PinnedWindowIvars {
            id,
            app: app.clone(),
            img_w: image.width,
            img_h: image.height,
            placement,
            labels,
            close_button: OnceCell::new(),
            hovered: Cell::new(false),
        });
    let window: Retained<PinnedImageWindow> = unsafe {
        msg_send![
            super(allocated),
            initWithContentRect: content_rect,
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::Resizable,
            backing: NSBackingStoreType::Buffered,
            defer: false,
        ]
    };

    // The pin opens under the pointer, which can be inside UClip's floating main window.
    let level = app
        .get_webview_window("main")
        .and_then(|main| {
            let pointer = main.ns_window().ok()?;
            // SAFETY: This runs on the main thread while Tauri owns the live main window.
            let native = unsafe { pointer.cast::<NSWindow>().as_ref() }?;
            Some(native.level())
        })
        .unwrap_or(NSFloatingWindowLevel);
    window.setLevel(level.max(NSFloatingWindowLevel));
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(true);
    window.setMovableByWindowBackground(true);
    window.setHidesOnDeactivate(false);
    // Keep default collection behavior (no CanJoinAllSpaces) so the pin stays on the active Space.
    window.setCollectionBehavior(NSWindowCollectionBehavior::Default);
    window.setContentAspectRatio(NSSize::new(f64::from(image.width), f64::from(image.height)));
    window.setMinSize(NSSize::new(
        f64::from(placement.min_width),
        f64::from(placement.min_height),
    ));
    window.setMaxSize(NSSize::new(
        f64::from(placement.max_width),
        f64::from(placement.max_height),
    ));
    unsafe {
        window.setReleasedWhenClosed(false);
    }

    let bounds = NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(f64::from(placement.width), f64::from(placement.height)),
    );
    let container = NSView::initWithFrame(mtm.alloc(), bounds);
    container.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );

    let image_view: Retained<PinnedImageView> = unsafe {
        msg_send![super(mtm.alloc::<PinnedImageView>().set_ivars(())), initWithFrame: bounds]
    };
    image_view.setImage(Some(&ns_image));
    image_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    image_view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    container.addSubview(&image_view);

    let close_title = NSString::from_str("×");
    let close_button = unsafe {
        objc2_app_kit::NSButton::buttonWithTitle_target_action(
            &close_title,
            Some(&window),
            Some(sel!(pinCloseSelf:)),
            mtm,
        )
    };
    close_button.setBezelStyle(NSBezelStyle::Circular);
    close_button.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMinYMargin,
    );
    close_button.setHidden(true);
    container.addSubview(&close_button);
    let _ = window.ivars().close_button.set(close_button);

    let tracking = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            mtm.alloc(),
            bounds,
            NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect,
            Some(&window),
            None,
        )
    };
    container.addTrackingArea(&tracking);

    window.setContentView(Some(&container));
    window.layout_close_button();

    WINDOWS.with(|map| {
        map.borrow_mut().insert(id, window.clone());
    });
    if activate {
        let ns_app = NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        ns_app.activateIgnoringOtherApps(true);
        window.makeKeyAndOrderFront(None);
    } else {
        window.orderFront(None);
    }
    Ok(())
}
