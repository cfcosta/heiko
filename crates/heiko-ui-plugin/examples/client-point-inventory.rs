fn main() {
    use heiko_ui_plugin::point_inventory;

    let source = if std::env::args().nth(1).as_deref() == Some("--luau") {
        point_inventory::luau_types()
    } else {
        point_inventory::markdown()
    };
    print!("{source}");
}
