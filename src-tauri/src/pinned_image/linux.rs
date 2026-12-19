use super::{
    close_button_circle, hit_test, rgba_to_premultiplied_bgra, zoom_rect, HitZone, PinLabels,
    PinPlacement, PinnedImageData, PinnedImageState, Rect, ResizeEdge, SizeConstraints, ZOOM_STEP,
};
use gtk::{cairo, gdk, glib::Propagation, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    f64::consts::TAU,
    rc::Rc,
};
use tauri::{AppHandle, Manager};
use uclip_core::{AppError, ErrorCode};

thread_local! {
    static WINDOWS: RefCell<HashMap<u64, gtk::Window>> = RefCell::new(HashMap::new());
}

fn to_gdk_edge(edge: ResizeEdge) -> gdk::WindowEdge {
    match edge {
        ResizeEdge::North => gdk::WindowEdge::North,
        ResizeEdge::South => gdk::WindowEdge::South,
        ResizeEdge::East => gdk::WindowEdge::East,
        ResizeEdge::West => gdk::WindowEdge::West,
        ResizeEdge::NorthWest => gdk::WindowEdge::NorthWest,
        ResizeEdge::NorthEast => gdk::WindowEdge::NorthEast,
        ResizeEdge::SouthWest => gdk::WindowEdge::SouthWest,
        ResizeEdge::SouthEast => gdk::WindowEdge::SouthEast,
    }
}

fn cursor_name(zone: HitZone) -> &'static str {
    match zone {
        HitZone::CloseButton => "pointer",
        HitZone::Move => "move",
        HitZone::Resize(ResizeEdge::North | ResizeEdge::South) => "ns-resize",
        HitZone::Resize(ResizeEdge::East | ResizeEdge::West) => "ew-resize",
        HitZone::Resize(ResizeEdge::NorthWest | ResizeEdge::SouthEast) => "nwse-resize",
        HitZone::Resize(ResizeEdge::NorthEast | ResizeEdge::SouthWest) => "nesw-resize",
    }
}

fn apply_cursor(widget: &gtk::DrawingArea, zone: Option<HitZone>) {
    let Some(gdk_window) = widget.window() else {
        return;
    };
    let display = gdk_window.display();
    let cursor = zone
        .map(cursor_name)
        .and_then(|name| gdk::Cursor::from_name(&display, name));
    gdk_window.set_cursor(cursor.as_ref());
}

fn close_all_on_main_thread() {
    let windows: Vec<gtk::Window> =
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
    placement: PinPlacement,
    labels: PinLabels,
    activate: bool,
) -> Result<(), AppError> {
    let img_w = image.width;
    let img_h = image.height;
    let stride = cairo::Format::ARgb32
        .stride_for_width(img_w)
        .map_err(|_| AppError::new(ErrorCode::LimitExceeded))?;
    let bgra = rgba_to_premultiplied_bgra(&image.rgba);
    let surface = cairo::ImageSurface::create_for_data(
        bgra,
        cairo::Format::ARgb32,
        img_w as i32,
        img_h as i32,
        stride,
    )
    .map_err(|_| AppError::new(ErrorCode::Unavailable))?;

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("UClip Pin");
    window.set_decorated(false);
    window.set_resizable(true);
    window.set_keep_above(true);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_type_hint(gdk::WindowTypeHint::Normal);
    window.set_app_paintable(true);

    let composited = gtk::prelude::GtkWindowExt::screen(&window).is_some_and(|screen| {
        if screen.is_composited() {
            if let Some(visual) = screen.rgba_visual() {
                window.set_visual(Some(&visual));
                return true;
            }
        }
        false
    });

    let aspect = f64::from(img_w) / f64::from(img_h);
    let geometry = gdk::Geometry::new(
        placement.min_width as i32,
        placement.min_height as i32,
        placement.max_width as i32,
        placement.max_height as i32,
        0,
        0,
        0,
        0,
        aspect,
        aspect,
        gdk::Gravity::NorthWest,
    );
    window.set_geometry_hints(
        None::<&gtk::Widget>,
        Some(&geometry),
        gdk::WindowHints::MIN_SIZE | gdk::WindowHints::MAX_SIZE | gdk::WindowHints::ASPECT,
    );
    window.set_default_size(placement.width as i32, placement.height as i32);
    if !crate::desktop::wayland() {
        window.move_(placement.x, placement.y);
    }

    let area = gtk::DrawingArea::new();
    area.set_can_focus(true);
    area.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK
            | gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::SMOOTH_SCROLL_MASK,
    );

    let hovered = Rc::new(Cell::new(false));
    let close_hovered = Rc::new(Cell::new(false));
    let last_zone = Rc::new(Cell::new(None::<HitZone>));

    {
        let hovered = hovered.clone();
        let close_hovered = close_hovered.clone();
        area.connect_draw(move |widget, cr| {
            let width = f64::from(widget.allocated_width().max(1));
            let height = f64::from(widget.allocated_height().max(1));

            cr.save().ok();
            cr.set_operator(cairo::Operator::Source);
            if composited {
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            } else {
                cr.set_source_rgb(0.11, 0.11, 0.12);
            }
            let _ = cr.paint();
            cr.restore().ok();

            let scale = (width / f64::from(img_w)).min(height / f64::from(img_h));
            let draw_w = f64::from(img_w) * scale;
            let draw_h = f64::from(img_h) * scale;
            let offset_x = (width - draw_w) * 0.5;
            let offset_y = (height - draw_h) * 0.5;

            cr.save().ok();
            cr.translate(offset_x, offset_y);
            cr.scale(scale, scale);
            if cr.set_source_surface(&surface, 0.0, 0.0).is_ok() {
                cr.source().set_filter(cairo::Filter::Bilinear);
                let _ = cr.paint();
            }
            cr.restore().ok();

            // Subtle dual hairline border so bright and dark images stay legible on any desktop.
            cr.set_line_width(1.0);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.52);
            cr.rectangle(0.5, 0.5, (width - 1.0).max(0.0), (height - 1.0).max(0.0));
            let _ = cr.stroke();
            if width >= 4.0 && height >= 4.0 {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.34);
                cr.rectangle(1.5, 1.5, (width - 3.0).max(0.0), (height - 3.0).max(0.0));
                let _ = cr.stroke();
            }

            if hovered.get() {
                if let Some((cx, cy, radius)) = close_button_circle(width, height) {
                    if close_hovered.get() {
                        cr.set_source_rgba(0.84, 0.22, 0.22, 0.92);
                    } else {
                        cr.set_source_rgba(0.10, 0.10, 0.12, 0.72);
                    }
                    cr.arc(cx, cy, radius, 0.0, TAU);
                    let _ = cr.fill();

                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.28);
                    cr.set_line_width(1.0);
                    cr.arc(cx, cy, radius - 0.5, 0.0, TAU);
                    let _ = cr.stroke();

                    let cross = radius * 0.38;
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                    cr.set_line_width(1.6);
                    cr.set_line_cap(cairo::LineCap::Round);
                    cr.move_to(cx - cross, cy - cross);
                    cr.line_to(cx + cross, cy + cross);
                    cr.move_to(cx + cross, cy - cross);
                    cr.line_to(cx - cross, cy + cross);
                    let _ = cr.stroke();
                }
            }
            Propagation::Proceed
        });
    }

    {
        let hovered = hovered.clone();
        let close_hovered = close_hovered.clone();
        let last_zone = last_zone.clone();
        area.connect_motion_notify_event(move |widget, event| {
            let (x, y) = event.position();
            let zone = hit_test(
                x,
                y,
                f64::from(widget.allocated_width()),
                f64::from(widget.allocated_height()),
                true,
            );
            let now_close = zone == HitZone::CloseButton;
            let was_hovered = hovered.replace(true);
            let was_close_hovered = close_hovered.replace(now_close);
            if last_zone.replace(Some(zone)) != Some(zone) {
                apply_cursor(widget, Some(zone));
            }
            if !was_hovered || was_close_hovered != now_close {
                widget.queue_draw();
            }
            Propagation::Proceed
        });
    }

    {
        let hovered = hovered.clone();
        area.connect_enter_notify_event(move |widget, _| {
            if !hovered.replace(true) {
                widget.queue_draw();
            }
            Propagation::Proceed
        });
    }

    {
        let hovered = hovered.clone();
        let close_hovered = close_hovered.clone();
        let last_zone = last_zone.clone();
        area.connect_leave_notify_event(move |widget, event| {
            if event.detail() != gdk::NotifyType::Inferior {
                let was_hovered = hovered.replace(false);
                let was_close_hovered = close_hovered.replace(false);
                last_zone.set(None);
                apply_cursor(widget, None);
                if was_hovered || was_close_hovered {
                    widget.queue_draw();
                }
            }
            Propagation::Proceed
        });
    }

    let reset_size = {
        let weak = window.downgrade();
        move || {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let (cur_w, cur_h) = window.size();
            let target_w = placement.natural_width as i32;
            let target_h = placement.natural_height as i32;
            if !crate::desktop::wayland() {
                let (cur_x, cur_y) = window.position();
                window.move_(
                    cur_x + (cur_w - target_w) / 2,
                    cur_y + (cur_h - target_h) / 2,
                );
            }
            window.resize(target_w, target_h);
        }
    };

    {
        let weak = window.downgrade();
        let reset = reset_size.clone();
        area.connect_button_press_event(move |widget, event| {
            let Some(window) = weak.upgrade() else {
                return Propagation::Proceed;
            };
            match event.button() {
                1 => {
                    let (x, y) = event.position();
                    let zone = hit_test(
                        x,
                        y,
                        f64::from(widget.allocated_width()),
                        f64::from(widget.allocated_height()),
                        true,
                    );
                    let (root_x, root_y) = event.root();
                    match zone {
                        HitZone::CloseButton => window.close(),
                        HitZone::Move => window.begin_move_drag(
                            1,
                            root_x.round() as i32,
                            root_y.round() as i32,
                            event.time(),
                        ),
                        HitZone::Resize(edge) => window.begin_resize_drag(
                            to_gdk_edge(edge),
                            1,
                            root_x.round() as i32,
                            root_y.round() as i32,
                            event.time(),
                        ),
                    }
                    Propagation::Stop
                }
                2 => {
                    window.close();
                    Propagation::Stop
                }
                3 => {
                    let menu = gtk::Menu::new();
                    let item_reset = gtk::MenuItem::with_label(labels.reset_size);
                    let reset_action = reset.clone();
                    item_reset.connect_activate(move |_| reset_action());
                    menu.append(&item_reset);

                    let item_close = gtk::MenuItem::with_label(labels.close);
                    let close_weak = window.downgrade();
                    item_close.connect_activate(move |_| {
                        if let Some(window) = close_weak.upgrade() {
                            window.close();
                        }
                    });
                    menu.append(&item_close);

                    let item_close_all = gtk::MenuItem::with_label(labels.close_all);
                    item_close_all.connect_activate(|_| close_all_on_main_thread());
                    menu.append(&item_close_all);

                    menu.show_all();
                    menu.popup_at_pointer(Some(event));
                    Propagation::Stop
                }
                _ => Propagation::Proceed,
            }
        });
    }

    {
        let weak = window.downgrade();
        area.connect_scroll_event(move |_, event| {
            let Some(window) = weak.upgrade() else {
                return Propagation::Proceed;
            };
            let factor = match event.direction() {
                gdk::ScrollDirection::Up => Some(ZOOM_STEP),
                gdk::ScrollDirection::Down => Some(1.0 / ZOOM_STEP),
                gdk::ScrollDirection::Smooth => {
                    let (_, dy) = event.delta();
                    if dy < -0.05 {
                        Some(ZOOM_STEP)
                    } else if dy > 0.05 {
                        Some(1.0 / ZOOM_STEP)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let Some(factor) = factor else {
                return Propagation::Proceed;
            };
            let (cur_x, cur_y) = window.position();
            let (cur_w, cur_h) = window.size();
            let next = zoom_rect(
                Rect {
                    x: cur_x,
                    y: cur_y,
                    width: cur_w.max(1) as u32,
                    height: cur_h.max(1) as u32,
                },
                SizeConstraints {
                    aspect_w: img_w,
                    aspect_h: img_h,
                    min_w: placement.min_width,
                    min_h: placement.min_height,
                    max_w: placement.max_width,
                    max_h: placement.max_height,
                },
                factor,
            );
            if !crate::desktop::wayland() {
                window.move_(next.x, next.y);
            }
            window.resize(next.width as i32, next.height as i32);
            Propagation::Stop
        });
    }

    {
        let reset = reset_size.clone();
        window.connect_key_press_event(move |window, event| match event.keyval() {
            gdk::keys::constants::Escape => {
                window.close();
                Propagation::Stop
            }
            gdk::keys::constants::_0 | gdk::keys::constants::KP_0 => {
                reset();
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        });
    }

    let app_handle = app.clone();
    window.connect_destroy(move |_| {
        WINDOWS.with(|map| {
            map.borrow_mut().remove(&id);
        });
        app_handle.state::<PinnedImageState>().release(id);
    });

    window.add(&area);
    WINDOWS.with(|map| {
        map.borrow_mut().insert(id, window.clone());
    });
    window.set_focus_on_map(activate);
    window.show_all();
    if activate {
        window.present();
    }
    Ok(())
}
