//! Tweaks for using Rnote with drawing tablets without a screen (e.g. a Wacom Intuos Pro),
//! especially on Windows.
//!
//! - The pen configuration popovers (e.g. the shape configuration) no longer swallow the next
//!   input on the canvas. They stay open while working in the sidebar, but close as soon as
//!   drawing continues on the canvas.
//! - Actions and layout independent keyboard shortcuts to increase / decrease the stroke width
//!   of the current pen. These can be assigned to the express keys or the touch ring of
//!   the tablet in the tablet driver.
//! - Horizontal scrolling with `<Shift>` + vertical scroll. The tablet driver emulates horizontal
//!   swipes on the touch surface this way, which is the common convention on Windows.

// Imports
use crate::{RnAppWindow, RnCanvas, RnCanvasWrapper};
use gtk4::{
    EventControllerLegacy, EventControllerScroll, EventControllerScrollFlags, PickFlags, Popover,
    PropagationPhase, Widget, gdk, gio, glib, glib::clone, prelude::*, subclass::prelude::*,
};
use rnote_engine::pens::PenStyle;

/// Factor by which the stroke width is changed with the stroke width actions.
const STROKE_WIDTH_FACTOR: f64 = 1.2;
/// The minimum stroke width change with the stroke width actions.
const STROKE_WIDTH_MIN_STEP: f64 = 0.1;

pub(crate) fn setup(appwindow: &RnAppWindow) {
    setup_config_popovers(appwindow);
    setup_stroke_width_actions(appwindow);
    setup_shift_scroll(appwindow);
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

/// Increases or decreases the stroke width of the current pen (brush, shaper or eraser).
fn change_current_stroke_width(appwindow: &RnAppWindow, increase: bool) {
    let Some(canvas) = appwindow.active_tab_canvas() else {
        return;
    };
    let penssidebar = appwindow.overlays().penssidebar();
    let pen_style = canvas.engine_ref().current_pen_style_w_override();
    let stroke_width_picker = match pen_style {
        PenStyle::Brush => penssidebar.brush_page().stroke_width_picker(),
        PenStyle::Shaper => penssidebar.shaper_page().stroke_width_picker(),
        PenStyle::Eraser => penssidebar.eraser_page().stroke_width_picker(),
        _ => return,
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

fn setup_shift_scroll(appwindow: &RnAppWindow) {
    let controller = EventControllerScroll::builder()
        .name("canvas_shift_scroll_controller")
        .propagation_phase(PropagationPhase::Capture)
        .flags(EventControllerScrollFlags::VERTICAL)
        .build();
    controller.connect_scroll(clone!(
        #[weak]
        appwindow,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |controller, _, dy| {
            let modifiers = controller.current_event_state();
            if !modifiers.contains(gdk::ModifierType::SHIFT_MASK)
                || modifiers.contains(gdk::ModifierType::CONTROL_MASK)
                || dy == 0.0
            {
                return glib::Propagation::Proceed;
            }
            let Some(event) = controller.current_event() else {
                return glib::Propagation::Proceed;
            };
            let Some(canvaswrapper) = pick_event_widget(&appwindow, &event)
                .and_then(|w| w.ancestor(RnCanvasWrapper::static_type()))
                .and_downcast::<RnCanvasWrapper>()
            else {
                return glib::Propagation::Proceed;
            };
            let hadjustment = canvaswrapper.scroller().hadjustment();
            let delta = if controller.unit() == gdk::ScrollUnit::Wheel {
                // the same scroll distance per wheel step as GtkScrolledWindow uses
                dy * hadjustment.page_size().powf(2.0 / 3.0)
            } else {
                dy
            };
            hadjustment.set_value(hadjustment.value() + delta);
            glib::Propagation::Stop
        }
    ));
    appwindow.add_controller(controller);
}
