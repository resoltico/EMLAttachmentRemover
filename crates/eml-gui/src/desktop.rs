//! Native desktop startup and event-loop ownership shared with adapter probes.
use crate::{
    DesktopController,
    ingress::{self, LaunchRequest},
    platform,
    preferences::Preferences,
    wording,
};
use slint::ComponentHandle;
use std::io::Write;
/// Run the production desktop with core-owned Check and Create.
pub fn run_desktop() -> Result<(), Box<dyn std::error::Error>> {
    run_with_controller(DesktopController::new_reviewed)
}

/// Run the native document adapter probe with an observing runner.
pub fn run_desktop_with_runner(
    runner: impl Fn(
        &eml_core::RunRequest,
        &eml_core::RunControl,
        &mut crate::RunSink,
    ) -> Result<eml_core::RunOutcome, eml_core::InvalidRequest>
    + Send
    + Sync
    + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    run_with_controller(|home, preferences| DesktopController::new(runner, home, preferences))
}

fn run_with_controller(
    controller: impl FnOnce(
        std::path::PathBuf,
        Preferences,
    ) -> Result<std::rc::Rc<DesktopController>, slint::PlatformError>,
) -> Result<(), Box<dyn std::error::Error>> {
    let arguments = match ingress::launch_request(std::env::args_os().skip(1).collect()) {
        LaunchRequest::Version => {
            writeln!(
                std::io::stdout().lock(),
                "emlattachmentremover-gui {}",
                eml_core::product::VERSION_WITH_REVISION.as_str()
            )?;
            return Ok(());
        }
        LaunchRequest::Help => {
            std::io::stdout()
                .lock()
                .write_all(wording::LAUNCH_HELP.as_bytes())?;
            return Ok(());
        }
        LaunchRequest::Documents(arguments) => arguments,
    };
    let home = dirs::home_dir().ok_or(crate::HOME_UNAVAILABLE)?;
    let preferences = Preferences::load(Preferences::default_path()?);
    let controller = controller(home, preferences)?;
    let ui = controller.window();
    ui.show()?;
    platform::install()?;
    ingress::install_native(&controller)?;
    let paths = ingress::launch_paths(arguments, &std::env::current_dir()?)?;
    if !paths.is_empty() {
        controller.open_documents(paths);
    }
    let timer = slint::Timer::default();
    let weak = std::rc::Rc::downgrade(&controller);
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(50),
        move || {
            if let Some(controller) = weak.upgrade() {
                controller.tick();
                if controller.should_exit() {
                    let _ = slint::quit_event_loop();
                }
            }
        },
    );
    slint::run_event_loop()?;
    Ok(())
}
