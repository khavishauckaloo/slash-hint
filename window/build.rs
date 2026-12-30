//! Puts the look and the icons into the program.

fn main() {
    glib_build_tools::compile_resources(&["data"], "data/resources.xml", "window.gresource");
}
