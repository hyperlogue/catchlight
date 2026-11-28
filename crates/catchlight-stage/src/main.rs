use gpui_kit::component::label::Label;
use gpui_kit::{
    AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions, div,
};

struct Stage;

impl Render for Stage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(Label::new("Catchlight Stage"))
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        if let Err(error) =
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Stage))
        {
            eprintln!("catchlight-stage: {error}");
            cx.quit();
        }
    });
}
