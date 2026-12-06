//! Native desktop entry point; this frontend renders core directly.
#![deny(unsafe_code)]
fn main() {
    if let Err(error) = eml_gui::run_desktop(|request, control, sink| match request.mode {
        eml_core::RunMode::DryRun => eml_core::preview(request, control, sink),
        eml_core::RunMode::Create => eml_core::run(request, control, sink),
    }) {
        eprintln!("{}: {error}", eml_core::product::DISPLAY_NAME);
        std::process::exit(1);
    }
}
