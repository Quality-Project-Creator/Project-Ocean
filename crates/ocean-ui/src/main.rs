//! GPUI desktop UI for Project Ocean: manage projects, configure agents and
//! watch every sub-agent work in real time.

mod app;
mod bridge;
mod forms;
mod state;
mod text_field;

use gpui::{px, size, App, AppContext, Application, Bounds, WindowBounds, WindowOptions};

fn main() {
    Application::new().run(|cx: &mut App| {
        text_field::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(app::OceanApp::new),
        )
        .expect("failed to open the window");
        cx.activate(true);
    });
}
