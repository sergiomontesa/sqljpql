use gpui_kit::prelude::*;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            let _ = cx.new(|cx| {});
        });
}