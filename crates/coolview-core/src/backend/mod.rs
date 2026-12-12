pub mod delta;
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod mock;
pub mod traits;

pub use traits::{ProcessController, SampleMask, ServiceController, SystemBackend};

/// Constructs the platform telemetry backend, process controller, and service controller.
///
/// When `force_mock` is `true` (e.g. `coolview --mock`), always returns the deterministic
/// [`mock::MockBackend`] bundle regardless of the host OS.
pub fn create_backend(
    force_mock: bool,
) -> (
    Box<dyn SystemBackend>,
    Box<dyn ProcessController>,
    Box<dyn ServiceController>,
) {
    if force_mock {
        let (backend, proc_ctrl, svc_ctrl) = mock::create_mock_bundle();
        return (Box::new(backend), Box::new(proc_ctrl), Box::new(svc_ctrl));
    }

    #[cfg(target_os = "linux")]
    {
        (
            Box::new(linux::LinuxBackend::new()),
            Box::new(linux::LinuxProcessController),
            Box::new(linux::LinuxServiceController),
        )
    }

    #[cfg(target_os = "macos")]
    {
        (
            Box::new(macos::MacosBackend::new()),
            Box::new(macos::MacosProcessController),
            Box::new(macos::MacosServiceController),
        )
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let (backend, proc_ctrl, svc_ctrl) = mock::create_mock_bundle();
        (Box::new(backend), Box::new(proc_ctrl), Box::new(svc_ctrl))
    }
}
