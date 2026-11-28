//! Tweaks for using Rnote with drawing tablets without a screen (e.g. a Wacom Intuos Pro),
//! especially on Windows.
//!
//! - The pen configuration popovers (e.g. the shape configuration) no longer swallow the next
//!   input on the canvas. They stay open while working in the sidebar, but close as soon as
//!   drawing continues on the canvas.
//! - Actions and layout independent keyboard shortcuts to increase / decrease the stroke width
//!   of the current pen. These can be assigned to the express keys or the touch ring of
//!   the tablet in the tablet driver.
//! - Actions and shortcuts to select the next / previous stroke width preset of the current pen.
//! - Smooth scrolling on the canvas for scroll events in wheel steps (e.g. emitted by the
//!   touch surface of Wacom tablets on Windows), and horizontal scrolling with `<Shift>` +
//!   vertical scroll, which is the common convention on Windows.
//! - An input diagnostics window (`<Ctrl><Shift>F6` or in the app menu) that lists the received
//!   input events, to find out what the tablet driver actually sends.
//! - Additional stroke width presets, which can be added with a button below the presets and
//!   removed with a right click. They are included when switching between presets.
//!   All presets are displayed sorted by their stroke width.
//! - Panning horizontally with the back / forward mouse buttons on the canvas, which the touch
//!   surface of Wacom tablets on Windows emits for horizontal swipes.

// Imports
use crate::strokewidthpicker::RnStrokeWidthSetter;
use crate::{RnAppWindow, RnCanvas, RnCanvasWrapper, RnStrokeWidthPicker};
use gtk4::{
    Button, EventControllerLegacy, GestureClick, GestureLongPress, Label, PickFlags, Popover,
    PropagationPhase, ScrolledWindow, Widget, Window, gdk, gio, glib, glib::clone, prelude::*,
    subclass::prelude::*,
};
use rnote_engine::pens::PenStyle;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

/// Factor by which the stroke width is changed with the stroke width actions.
const STROKE_WIDTH_FACTOR: f64 = 1.2;
/// The minimum stroke width change with the stroke width actions.
const STROKE_WIDTH_MIN_STEP: f64 = 0.1;

pub(crate) fn setup(appwindow: &RnAppWindow) {
    setup_config_popovers(appwindow);
    setup_stroke_width_actions(appwindow);
    setup_stroke_width_preset_actions(appwindow);
    setup_extra_stroke_width_presets(appwindow);
    setup_scroll_and_diagnostics(appwindow);
}

fn config_popovers(appwindow: &RnAppWindow) -> [Popover; 4] {
    let penssidebar = appwindow.overlays().penssidebar();
    let brush_page = penssidebar.brush_page();
    let shaper_page = penssidebar.shaper_page();
    let tools_page = penssidebar.tools_page();
    [
        brush_page.imp().brushconfig_popover.get(),
        shaper_page.imp().shapeconfig_popover.get(),
        shaper_page.imp().shapebuildertype_popover.get(),
        tools_page.imp().verticalspace_popover.get(),
    ]
}

/// Picks the widget under the position of the event, if the event happened on the surface of the
/// app window (and not e.g. inside a popover).
fn pick_event_widget(appwindow: &RnAppWindow, event: &gdk::Event) -> Option<Widget> {
    let window_surface = appwindow.surface()?;
    if event.surface().as_ref() != Some(&window_surface) {
        return None;
    }
    let (x, y) = event.position()?;
    let (surface_x, surface_y) = appwindow.surface_transform();
    appwindow.pick(x - surface_x, y - surface_y, PickFlags::DEFAULT)
}

fn setup_config_popovers(appwindow: &RnAppWindow) {
    // By default these popovers autohide, but then an outside click is consumed for closing the
    // popover, which means it always needs an extra click before drawing can continue.
    for popover in config_popovers(appwindow) {
        popover.set_autohide(false);
    }

    let controller = EventControllerLegacy::builder()
        .name("close_config_popovers_controller")
        .propagation_phase(PropagationPhase::Capture)
        .build();
    controller.connect_event(clone!(
        #[weak]
        appwindow,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, event| {
            let is_press = match event.event_type() {
                gdk::EventType::ButtonPress => event
                    .downcast_ref::<gdk::ButtonEvent>()
                    .is_some_and(|e| e.button() == gdk::BUTTON_PRIMARY),
                gdk::EventType::TouchBegin => true,
                _ => false,
            };
            if !is_press {
                return glib::Propagation::Proceed;
            }
            let on_canvas = pick_event_widget(&appwindow, event)
                .and_then(|w| w.ancestor(RnCanvas::static_type()))
                .is_some();
            if on_canvas {
                for popover in config_popovers(&appwindow) {
                    popover.popdown();
                }
            }
            // never consume the event, so the input on the canvas starts right away
            glib::Propagation::Proceed
        }
    ));
    appwindow.add_controller(controller);
}

fn setup_stroke_width_actions(appwindow: &RnAppWindow) {
    let action_increase = gio::SimpleAction::new("stroke-width-increase", None);
    action_increase.connect_activate(clone!(
        #[weak]
        appwindow,
        move |_, _| change_current_stroke_width(&appwindow, true)
    ));
    appwindow.add_action(&action_increase);

    let action_decrease = gio::SimpleAction::new("stroke-width-decrease", None);
    action_decrease.connect_activate(clone!(
        #[weak]
        appwindow,
        move |_, _| change_current_stroke_width(&appwindow, false)
    ));
    appwindow.add_action(&action_decrease);

    // Function keys are used because they don't depend on the keyboard layout,
    // which makes them easy to assign to the buttons / touch ring of a drawing tablet.
    if let Some(app) = appwindow.application() {
        app.set_accels_for_action("win.stroke-width-increase", &["<Ctrl>F8"]);
        app.set_accels_for_action("win.stroke-width-decrease", &["<Ctrl>F7"]);
    }
}

/// The stroke width picker of the current pen, if it has one (brush, shaper or eraser).
fn current_stroke_width_picker(appwindow: &RnAppWindow) -> Option<RnStrokeWidthPicker> {
    let canvas = appwindow.active_tab_canvas()?;
    let penssidebar = appwindow.overlays().penssidebar();
    let pen_style = canvas.engine_ref().current_pen_style_w_override();
    match pen_style {
        PenStyle::Brush => Some(penssidebar.brush_page().stroke_width_picker()),
        PenStyle::Shaper => Some(penssidebar.shaper_page().stroke_width_picker()),
        PenStyle::Eraser => Some(penssidebar.eraser_page().stroke_width_picker()),
        _ => None,
    }
}

/// Increases or decreases the stroke width of the current pen (brush, shaper or eraser).
fn change_current_stroke_width(appwindow: &RnAppWindow, increase: bool) {
    let Some(stroke_width_picker) = current_stroke_width_picker(appwindow) else {
        return;
    };
    // Setting the value on the spinbutton clamps it to the valid range,
    // and the change is propagated to the engine through the bound "stroke-width" property.
    let spinbutton = stroke_width_picker.spinbutton();
    let current = spinbutton.value();
    let new = if increase {
        (current * STROKE_WIDTH_FACTOR).max(current + STROKE_WIDTH_MIN_STEP)
    } else {
        (current / STROKE_WIDTH_FACTOR).min(current - STROKE_WIDTH_MIN_STEP)
    };
    spinbutton.set_value(new);
}

fn setup_stroke_width_preset_actions(appwindow: &RnAppWindow) {
    let action_next = gio::SimpleAction::new("stroke-width-preset-next", None);
    action_next.connect_activate(clone!(
        #[weak]
        appwindow,
        move |_, _| select_stroke_width_preset(&appwindow, true)
    ));
    appwindow.add_action(&action_next);

    let action_prev = gio::SimpleAction::new("stroke-width-preset-prev", None);
    action_prev.connect_activate(clone!(
        #[weak]
        appwindow,
        move |_, _| select_stroke_width_preset(&appwindow, false)
    ));
    appwindow.add_action(&action_prev);

    if let Some(app) = appwindow.application() {
        app.set_accels_for_action("win.stroke-width-preset-next", &["<Ctrl>F10"]);
        app.set_accels_for_action("win.stroke-width-preset-prev", &["<Ctrl>F9"]);
    }
}

/// Selects the next (larger) or previous (smaller) stroke width preset of the current pen.
///
/// Stops at the first / last preset. When no preset is active, the next larger / smaller preset
/// compared to the current stroke width is selected.
fn select_stroke_width_preset(appwindow: &RnAppWindow, next: bool) {
    let Some(picker) = current_stroke_width_picker(appwindow) else {
        return;
    };
    // includes the additional presets
    let mut setters = all_setters(&picker);
    // the presets are displayed sorted by their width, but make sure the order is right
    setters.sort_by(|a, b| a.stroke_width().total_cmp(&b.stroke_width()));

    let target = match setters.iter().position(|s| s.is_active()) {
        Some(i) if next => setters.get(i + 1),
        Some(i) => i.checked_sub(1).and_then(|i| setters.get(i)),
        None => {
            let current = picker.spinbutton().value();
            if next {
                setters.iter().find(|s| s.stroke_width() > current)
            } else {
                setters.iter().rev().find(|s| s.stroke_width() < current)
            }
        }
    };
    if let Some(target) = target {
        // activating the setter deactivates the others and applies its stroke width
        target.set_active(true);
    }
}

/// Fraction of the remaining smooth scroll distance that is scrolled each frame.
const SMOOTH_SCROLL_FRACTION_PER_FRAME: f64 = 0.3;
/// The maximum number of lines kept in the input diagnostics window.
const DIAGNOSTICS_MAX_LINES: usize = 40;

#[derive(Debug, Default)]
struct SmoothScrollState {
    wrapper: RefCell<Option<glib::WeakRef<RnCanvasWrapper>>>,
    /// The remaining distance to scroll (x, y) in pixels.
    pending: Cell<(f64, f64)>,
    ticking: Cell<bool>,
}

#[derive(Debug, Default)]
struct DiagnosticsState {
    window: RefCell<Option<Window>>,
    label: RefCell<Option<Label>>,
    lines: RefCell<VecDeque<String>>,
}

impl DiagnosticsState {
    fn is_active(&self) -> bool {
        self.window
            .borrow()
            .as_ref()
            .is_some_and(|w| w.is_visible())
    }

    fn toggle(&self, appwindow: &RnAppWindow) {
        if self.window.borrow().is_none() {
            let label = Label::builder()
                .xalign(0.0)
                .yalign(0.0)
                .selectable(true)
                .margin_start(6)
                .margin_end(6)
                .margin_top(6)
                .margin_bottom(6)
                .css_classes(["monospace"])
                .build();
            let scroller = ScrolledWindow::builder().child(&label).build();
            let window = Window::builder()
                .title("Input Diagnostics (Ctrl+Shift+F6)")
                .transient_for(appwindow)
                .default_width(720)
                .default_height(420)
                .hide_on_close(true)
                .child(&scroller)
                .build();
            self.label.replace(Some(label));
            self.window.replace(Some(window));
        }
        let window = self.window.borrow().clone().unwrap();
        if window.is_visible() {
            window.set_visible(false);
        } else {
            self.lines.borrow_mut().clear();
            self.push_line(
                "Move the pen / swipe on the touch surface over the canvas. Newest events on top."
                    .to_string(),
            );
            window.present();
        }
    }

    fn push_line(&self, line: String) {
        let mut lines = self.lines.borrow_mut();
        lines.push_front(line);
        lines.truncate(DIAGNOSTICS_MAX_LINES);
        if let Some(label) = self.label.borrow().as_ref() {
            label.set_text(&lines.iter().cloned().collect::<Vec<String>>().join("\n"));
        }
    }
}

fn describe_event(event: &gdk::Event) -> Option<String> {
    let event_type = event.event_type();
    if matches!(
        event_type,
        gdk::EventType::MotionNotify | gdk::EventType::TouchUpdate
    ) {
        return None;
    }
    let device = event
        .device()
        .map(|d| format!("{} ({:?})", d.name(), d.source()))
        .unwrap_or_default();
    let details = if let Some(scroll) = event.downcast_ref::<gdk::ScrollEvent>() {
        let (dx, dy) = scroll.deltas();
        format!(
            "dir={:?} dx={dx:.3} dy={dy:.3} unit={:?} stop={}",
            scroll.direction(),
            scroll.unit(),
            scroll.is_stop()
        )
    } else if let Some(key) = event.downcast_ref::<gdk::KeyEvent>() {
        format!(
            "key={} keycode={}",
            key.keyval()
                .name()
                .map(|n| n.to_string())
                .unwrap_or_default(),
            key.keycode()
        )
    } else if let Some(button) = event.downcast_ref::<gdk::ButtonEvent>() {
        format!("button={}", button.button())
    } else {
        String::new()
    };
    Some(format!(
        "{:>10} {event_type:?} {details} mods={:?} dev={device}",
        event.time(),
        event.modifier_state()
    ))
}

/// Converts a scroll event into the scroll distance (x, y) in wheel steps or pixels.
fn scroll_event_deltas(scroll: &gdk::ScrollEvent) -> (f64, f64) {
    match scroll.direction() {
        gdk::ScrollDirection::Up => (0.0, -1.0),
        gdk::ScrollDirection::Down => (0.0, 1.0),
        gdk::ScrollDirection::Left => (-1.0, 0.0),
        gdk::ScrollDirection::Right => (1.0, 0.0),
        _ => scroll.deltas(),
    }
}

/// Handles a scroll event on the canvas. Returns whether it was handled.
fn handle_canvas_scroll(
    appwindow: &RnAppWindow,
    event: &gdk::Event,
    smooth: &Rc<SmoothScrollState>,
) -> bool {
    let Some(scroll) = event.downcast_ref::<gdk::ScrollEvent>() else {
        return false;
    };
    let modifiers = event.modifier_state();
    if modifiers.contains(gdk::ModifierType::CONTROL_MASK)
        || modifiers.contains(gdk::ModifierType::ALT_MASK)
    {
        // zooming etc. is handled by the canvas wrapper
        return false;
    }
    let (mut dx, mut dy) = scroll_event_deltas(scroll);
    if modifiers.contains(gdk::ModifierType::SHIFT_MASK) && dx == 0.0 {
        // horizontal scrolling with <shift> + vertical scroll
        (dx, dy) = (dy, 0.0);
    } else if scroll.unit() != gdk::ScrollUnit::Wheel {
        // precise scrolling (e.g. from a touchpad) is already smooth
        return false;
    }
    if dx == 0.0 && dy == 0.0 {
        return false;
    }
    let Some(wrapper) = pick_event_widget(appwindow, event)
        .and_then(|w| w.ancestor(RnCanvasWrapper::static_type()))
        .and_downcast::<RnCanvasWrapper>()
    else {
        return false;
    };
    let scroller = wrapper.scroller();
    let (hadj, vadj) = (scroller.hadjustment(), scroller.vadjustment());
    let (dx_px, dy_px) = if scroll.unit() == gdk::ScrollUnit::Wheel {
        // the same scroll distance per wheel step as GtkScrolledWindow uses
        (
            dx * hadj.page_size().powf(2.0 / 3.0),
            dy * vadj.page_size().powf(2.0 / 3.0),
        )
    } else {
        (dx, dy)
    };

    smooth_scroll_by(&wrapper, dx_px, dy_px, smooth);
    true
}

/// Scrolls the canvas of the wrapper smoothly (animated over a few frames) by the given distance.
fn smooth_scroll_by(
    wrapper: &RnCanvasWrapper,
    dx_px: f64,
    dy_px: f64,
    smooth: &Rc<SmoothScrollState>,
) {
    let same_wrapper = smooth
        .wrapper
        .borrow()
        .as_ref()
        .and_then(|w| w.upgrade())
        .is_some_and(|w| &w == wrapper);
    if !same_wrapper {
        smooth.wrapper.replace(Some(wrapper.downgrade()));
        smooth.pending.set((0.0, 0.0));
    }
    let (px, py) = smooth.pending.get();
    smooth.pending.set((px + dx_px, py + dy_px));

    if !smooth.ticking.get() {
        smooth.ticking.set(true);
        wrapper.add_tick_callback(clone!(
            #[strong]
            smooth,
            move |wrapper, _| {
                let scroller = wrapper.scroller();
                let (hadj, vadj) = (scroller.hadjustment(), scroller.vadjustment());
                let (px, py) = smooth.pending.get();
                let step = |pending: f64| {
                    if pending.abs() < 1.0 {
                        pending
                    } else {
                        pending * SMOOTH_SCROLL_FRACTION_PER_FRAME
                    }
                };
                let (sx, sy) = (step(px), step(py));
                if sx != 0.0 {
                    hadj.set_value(hadj.value() + sx);
                }
                if sy != 0.0 {
                    vadj.set_value(vadj.value() + sy);
                }
                let remaining = (px - sx, py - sy);
                smooth.pending.set(remaining);
                if remaining.0 == 0.0 && remaining.1 == 0.0 {
                    smooth.ticking.set(false);
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            }
        ));
    }
}

/// The horizontal pan distance for a back / forward button press, relative to the visible width.
const NAVIGATION_BUTTON_PAN_FRACTION: f64 = 0.4;

/// Handles presses of the back / forward mouse buttons on the canvas by panning horizontally.
///
/// The touch surface of Wacom tablets on Windows emits them for horizontal swipes,
/// instead of horizontal scroll events. Returns whether the event was handled.
fn handle_canvas_navigation_button(
    appwindow: &RnAppWindow,
    event: &gdk::Event,
    smooth: &Rc<SmoothScrollState>,
) -> bool {
    let Some(button) = event.downcast_ref::<gdk::ButtonEvent>() else {
        return false;
    };
    // On Windows the back / forward buttons are reported as 4 / 5, elsewhere as 8 / 9.
    let direction = match button.button() {
        4 if cfg!(target_os = "windows") => -1.0,
        5 if cfg!(target_os = "windows") => 1.0,
        8 => -1.0,
        9 => 1.0,
        _ => return false,
    };
    let Some(wrapper) = pick_event_widget(appwindow, event)
        .and_then(|w| w.ancestor(RnCanvasWrapper::static_type()))
        .and_downcast::<RnCanvasWrapper>()
    else {
        return false;
    };
    let page_size = wrapper.scroller().hadjustment().page_size();
    smooth_scroll_by(
        &wrapper,
        direction * page_size * NAVIGATION_BUTTON_PAN_FRACTION,
        0.0,
        smooth,
    );
    true
}

fn setup_scroll_and_diagnostics(appwindow: &RnAppWindow) {
    let smooth = Rc::new(SmoothScrollState::default());
    let diagnostics = Rc::new(DiagnosticsState::default());

    let action_diagnostics = gio::SimpleAction::new("input-diagnostics", None);
    action_diagnostics.connect_activate(clone!(
        #[weak]
        appwindow,
        #[strong]
        diagnostics,
        move |_, _| diagnostics.toggle(&appwindow)
    ));
    appwindow.add_action(&action_diagnostics);
    if let Some(app) = appwindow.application() {
        // F12 is avoided, because Windows reserves it for debuggers
        app.set_accels_for_action("win.input-diagnostics", &["<Ctrl><Shift>F6"]);
    }

    let controller = EventControllerLegacy::builder()
        .name("canvas_smooth_scroll_controller")
        .propagation_phase(PropagationPhase::Capture)
        .build();
    controller.connect_event(clone!(
        #[weak]
        appwindow,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, event| {
            if diagnostics.is_active()
                && let Some(line) = describe_event(event)
            {
                diagnostics.push_line(line);
            }
            let handled = match event.event_type() {
                gdk::EventType::Scroll => handle_canvas_scroll(&appwindow, event, &smooth),
                gdk::EventType::ButtonPress => {
                    handle_canvas_navigation_button(&appwindow, event, &smooth)
                }
                _ => false,
            };
            if handled {
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    appwindow.add_controller(controller);
}

/// All stroke width preset setters of the picker, including the additional ones.
fn all_setters(picker: &RnStrokeWidthPicker) -> Vec<RnStrokeWidthSetter> {
    let setter_box = picker.imp().setter_box.get();
    let mut setters = Vec::new();
    let mut child = setter_box.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        if let Ok(setter) = c.downcast::<RnStrokeWidthSetter>() {
            setters.push(setter);
        }
    }
    setters
}

fn setup_extra_stroke_width_presets(appwindow: &RnAppWindow) {
    let penssidebar = appwindow.overlays().penssidebar();
    let settings = appwindow.app().app_settings();
    for (key, picker) in [
        (
            "brush-width-extra",
            penssidebar.brush_page().stroke_width_picker(),
        ),
        (
            "shaper-width-extra",
            penssidebar.shaper_page().stroke_width_picker(),
        ),
        (
            "eraser-width-extra",
            penssidebar.eraser_page().stroke_width_picker(),
        ),
    ] {
        ExtraPresets::setup(picker, settings.clone(), key);
    }
}

/// Additional stroke width presets of a stroke width picker.
#[derive(Debug)]
struct ExtraPresets {
    picker: RnStrokeWidthPicker,
    add_button: Button,
    setters: RefCell<Vec<RnStrokeWidthSetter>>,
    settings: Option<gio::Settings>,
    key: &'static str,
    sort_queued: Cell<bool>,
}

impl ExtraPresets {
    fn setup(picker: RnStrokeWidthPicker, settings: Option<gio::Settings>, key: &'static str) {
        // don't fail when the settings schema is outdated
        let settings = settings.filter(|s| {
            s.settings_schema()
                .is_some_and(|schema| schema.has_key(key))
        });
        let add_button = Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add the current stroke width as preset")
            .css_classes(["flat"])
            .build();
        picker.imp().setter_box.append(&add_button);

        let extra = Rc::new(Self {
            picker,
            add_button,
            setters: RefCell::new(Vec::new()),
            settings,
            key,
            sort_queued: Cell::new(false),
        });

        extra.add_button.connect_clicked(clone!(
            #[strong]
            extra,
            move |_| {
                let width = extra.picker.spinbutton().value();
                let setter = extra.add_setter(width);
                extra.save();
                setter.set_active(true);
            }
        ));

        // activating one of the regular presets deselects the additional ones
        for setter in [
            extra.picker.setter_1(),
            extra.picker.setter_2(),
            extra.picker.setter_3(),
        ] {
            setter.connect_active_notify(clone!(
                #[strong]
                extra,
                move |setter| {
                    if setter.is_active() {
                        for s in extra.setters.borrow().iter() {
                            s.set_active(false);
                        }
                    }
                }
            ));
        }

        // changing the stroke width changes the active additional preset
        extra.picker.spinbutton().connect_value_changed(clone!(
            #[strong]
            extra,
            move |spinbutton| {
                let active = extra
                    .setters
                    .borrow()
                    .iter()
                    .find(|s| s.is_active())
                    .cloned();
                if let Some(active) = active {
                    active.set_stroke_width(spinbutton.value());
                    extra.save();
                }
            }
        ));

        // keep all presets sorted by their stroke width
        for setter in [
            extra.picker.setter_1(),
            extra.picker.setter_2(),
            extra.picker.setter_3(),
        ] {
            setter.connect_notify_local(
                Some("stroke-width"),
                clone!(
                    #[strong]
                    extra,
                    move |_, _| extra.queue_sort()
                ),
            );
        }

        let widths = extra
            .settings
            .as_ref()
            .map(|s| s.get::<Vec<f64>>(key))
            .unwrap_or_default();
        for width in widths {
            extra.add_setter(width);
        }
    }

    fn add_setter(self: &Rc<Self>, stroke_width: f64) -> RnStrokeWidthSetter {
        let setter = RnStrokeWidthSetter::new();
        setter.set_halign(gtk4::Align::Fill);
        setter.add_css_class("flat");
        setter.set_tooltip_text(Some("Right click or long press to remove"));
        setter.set_stroke_width(stroke_width);
        self.picker
            .bind_property("preview-style", &setter.preview(), "preview-style")
            .sync_create()
            .build();
        setter.insert_before(&self.picker.imp().setter_box.get(), Some(&self.add_button));

        setter.connect_active_notify(clone!(
            #[strong(rename_to = extra)]
            self,
            move |setter| {
                if !setter.is_active() {
                    return;
                }
                extra.picker.deselect_setters();
                for s in extra.setters.borrow().iter() {
                    if s != setter {
                        s.set_active(false);
                    }
                }
                // Must come after setting the other toggles inactive
                extra.picker.set_stroke_width(setter.stroke_width());
            }
        ));

        // remove with a right click (the side button of the pen) or a long press
        let right_click = GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        right_click.connect_pressed(clone!(
            #[strong(rename_to = extra)]
            self,
            #[weak]
            setter,
            move |gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                extra.remove_setter(&setter);
            }
        ));
        setter.add_controller(right_click);
        let long_press = GestureLongPress::builder().touch_only(true).build();
        long_press.connect_pressed(clone!(
            #[strong(rename_to = extra)]
            self,
            #[weak]
            setter,
            move |gesture, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                extra.remove_setter(&setter);
            }
        ));
        setter.add_controller(long_press);

        setter.connect_notify_local(
            Some("stroke-width"),
            clone!(
                #[strong(rename_to = extra)]
                self,
                move |_, _| extra.queue_sort()
            ),
        );

        self.setters.borrow_mut().push(setter.clone());
        self.queue_sort();
        setter
    }

    /// Sorts all presets (the regular and the additional ones) by their stroke width,
    /// so that they are displayed in a sensible order.
    fn queue_sort(self: &Rc<Self>) {
        if self.sort_queued.replace(true) {
            return;
        }
        glib::idle_add_local_once(clone!(
            #[strong(rename_to = extra)]
            self,
            move || {
                extra.sort_queued.set(false);
                let setter_box = extra.picker.imp().setter_box.get();
                let mut setters = all_setters(&extra.picker);
                setters.sort_by(|a, b| a.stroke_width().total_cmp(&b.stroke_width()));
                for setter in setters {
                    setter.insert_before(&setter_box, Some(&extra.add_button));
                }
            }
        ));
    }

    fn remove_setter(&self, setter: &RnStrokeWidthSetter) {
        self.setters.borrow_mut().retain(|s| s != setter);
        setter.unparent();
        self.save();
    }

    fn save(&self) {
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        let widths = self
            .setters
            .borrow()
            .iter()
            .map(|s| s.stroke_width())
            .collect::<Vec<f64>>();
        if let Err(e) = settings.set(self.key, widths) {
            tracing::error!("Saving additional stroke width presets failed, Err: {e:?}");
        }
    }
}
