/// Primary ownership source categories ordered from highest to lowest authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OwnershipSource {
    ManagedRecord,
    Flatpak,
    Snap,
    SystemRepo,
    SideloadedPkg,
    OfficialDirectory,
    AppImage,
    LocalBinary,
    CargoTool,
}

/// Returns numeric priority (higher wins) to resolve conflicts when the same software
/// is visible across multiple discovery channels.
pub const fn ownership_priority(source: OwnershipSource) -> u8 {
    match source {
        OwnershipSource::ManagedRecord => 100,
        OwnershipSource::Flatpak => 90,
        OwnershipSource::Snap => 85,
        OwnershipSource::SystemRepo => 80,
        OwnershipSource::SideloadedPkg => 70,
        OwnershipSource::OfficialDirectory => 65,
        OwnershipSource::AppImage => 60,
        OwnershipSource::LocalBinary => 40,
        OwnershipSource::CargoTool => 35,
    }
}

/// Pick the authoritative primary source among multiple candidate detections.
pub fn pick_primary_source(sources: &[OwnershipSource]) -> Option<OwnershipSource> {
    sources
        .iter()
        .copied()
        .max_by_key(|s| ownership_priority(*s))
}
