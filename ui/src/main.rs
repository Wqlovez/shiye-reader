mod app;
mod bridge;
mod components;
mod import_layer;
mod library;
mod reader;
mod state;

use app::App;
use leptos::prelude::*;

fn main() {
    console_error_panic_hook::set_once();
    mount_to_body(App);
}
