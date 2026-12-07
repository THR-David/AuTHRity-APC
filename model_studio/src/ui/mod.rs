pub mod cases_tab;
pub mod datasets_tab;
pub mod deploy_tab;
pub mod matrix;
pub mod sim_tab;
pub mod variables;

/// Configure `egui_plot::Plot` interaction consistently across Model Studio.
/// By default (`allow_zoom_pan == false`), plots are locked and auto-fitted so they
/// never drift when dragging or hijack mouse-wheel scrolling of the surrounding page.
pub fn configure_plot<'a>(
    plot: egui_plot::Plot<'a>,
    allow_zoom_pan: bool,
) -> egui_plot::Plot<'a> {
    if allow_zoom_pan {
        plot.allow_drag(true)
            .allow_zoom(true)
            .allow_scroll(false)
            .allow_boxed_zoom(true)
    } else {
        plot.allow_drag(false)
            .allow_zoom(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .reset()
    }
}
