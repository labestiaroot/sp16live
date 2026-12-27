//! Fail-closed `StorageLease` mutual-exclusion state machine (`TM-V3-07`, `ZERO-FLASH`, `WF-18`).
//!
//! Coordinates USB-A `USB STOP` safe eject and USB-B `S1R72V27` Mass Storage export
//! strictly without `MNT_DETACH` lazy unmount and strictly refusing raw block/flash
//! devices (`/dev/mmcblk0`, `boot0/1`, `rpmb`, `/dev/mtd*`, `/dev/ubi*`, `/dev/mem`,
//! `/dev/watchdog`, and traversal paths).

use std::fmt;

/// Strict linear fail-closed phase of the unit's storage lease (`TM-V3-07`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum StorageLeasePhase {
    #[default]
    LiveMounted,
    Quiescing,
    Synced,
    Unmounted,
    UsbExported,
    Reclaiming,
    Faulted,
}

impl StorageLeasePhase {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LiveMounted => "live_mounted",
            Self::Quiescing => "quiescing",
            Self::Synced => "synced",
            Self::Unmounted => "unmounted",
            Self::UsbExported => "usb_exported",
            Self::Reclaiming => "reclaiming",
            Self::Faulted => "faulted",
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::LiveMounted => "LIVE MOUNTED",
            Self::Quiescing => "QUIESCING",
            Self::Synced => "SYNCED",
            Self::Unmounted => "USB SAFE TO REMOVE",
            Self::UsbExported => "USB MASS STORAGE",
            Self::Reclaiming => "RECLAIMING",
            Self::Faulted => "STORAGE FAULT",
        }
    }

    #[inline]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::LiveMounted)
    }

    #[inline]
    pub const fn is_safe_to_remove(self) -> bool {
        matches!(self, Self::Unmounted)
    }

    #[inline]
    pub const fn is_usb_exported(self) -> bool {
        matches!(self, Self::UsbExported)
    }

    #[inline]
    pub const fn is_faulted(self) -> bool {
        matches!(self, Self::Faulted)
    }
}

/// Unmount flags validated by [`StorageLease::unmount`].
///
/// Lazy unmount (`MNT_DETACH`) is unconditionally banned (`TM-V3-07`) because it allows
/// host USB Mass Storage export or stick removal while dirty FAT32 buffers remain open.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct StorageUnmountFlags {
    pub force_detach_mnt_detach: bool,
}

impl StorageUnmountFlags {
    #[inline]
    pub const fn clean() -> Self {
        Self {
            force_detach_mnt_detach: false,
        }
    }
}

/// Fail-closed refusal reasons emitted by [`StorageLease`] and [`StorageExportTarget`].
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub enum StorageLeaseError {
    ForbiddenMntDetach,
    ForbiddenRawDevice,
    WalInFlight,
    StageLockActive,
    HostStillConfigured,
    FaultedState,
    InvalidTransition {
        from: StorageLeasePhase,
        to: StorageLeasePhase,
    },
    BackendIo(String),
}

impl fmt::Display for StorageLeaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForbiddenMntDetach => {
                write!(f, "MNT_DETACH lazy unmount is strictly forbidden")
            }
            Self::ForbiddenRawDevice => {
                write!(
                    f,
                    "raw block, flash, memory, watchdog, or traversal device path is forbidden"
                )
            }
            Self::WalInFlight => {
                write!(f, "B.commit WAL transaction in flight: USB export refused")
            }
            Self::StageLockActive => {
                write!(f, "stage_lock is active: storage lease transition refused")
            }
            Self::HostStillConfigured => {
                write!(f, "USB host is still configured: reclaim refused")
            }
            Self::FaultedState => {
                write!(
                    f,
                    "storage lease is faulted: recover_from_fault() required before reuse"
                )
            }
            Self::InvalidTransition { from, to } => {
                write!(
                    f,
                    "invalid storage lease transition: {} -> {}",
                    from.as_str(),
                    to.as_str()
                )
            }
            Self::BackendIo(reason) => {
                write!(f, "storage OS backend error: {reason}")
            }
        }
    }
}

impl std::error::Error for StorageLeaseError {}

/// Validated partition-scoped block device target permitted for USB-B Mass Storage LUN export.
///
/// Permits ONLY explicit data partitions (`/dev/mmcblk<d>p<1..=15>` or `/dev/sd<a..=z><1..=15>`)
/// and hard-rejects raw whole-disk devices (`/dev/mmcblk0`, `/dev/sda`), boot/RPMB partitions,
/// MTD/UBI flash, `/dev/mem`, `/dev/watchdog`, and any traversal sequence (`..`).
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct StorageExportTarget {
    device_path: String,
}

impl StorageExportTarget {
    pub fn validate(device_path: &str) -> Result<Self, StorageLeaseError> {
        if !is_safe_partition_device_path(device_path) {
            return Err(StorageLeaseError::ForbiddenRawDevice);
        }
        Ok(Self {
            device_path: device_path.to_owned(),
        })
    }

    #[inline]
    pub fn device_path(&self) -> &str {
        &self.device_path
    }
}

/// Validates that `device_path` is strictly a safe partition-scoped block device path.
pub fn is_safe_partition_device_path(device_path: &str) -> bool {
    if device_path.is_empty()
        || device_path.len() > 64
        || device_path.contains('\0')
        || device_path.contains("..")
        || device_path.contains('\\')
        || device_path.contains("//")
        || device_path
            .bytes()
            .any(|b| b.is_ascii_control() || b == b' ')
    {
        return false;
    }

    let Some(name) = device_path.strip_prefix("/dev/") else {
        return false;
    };
    if name.is_empty() || name.contains('/') {
        return false;
    }

    // Explicitly reject flash, memory, watchdog, SPI/UART, and raw boot/RPMB devices.
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("mtd")
        || lower.starts_with("ubi")
        || lower == "mem"
        || lower == "kmem"
        || lower == "port"
        || lower.starts_with("watchdog")
        || lower.starts_with("subucom")
        || lower.starts_with("ttymxc")
        || lower.starts_with("spidev")
        || lower.starts_with("gpiochip")
        || lower.contains("boot")
        || lower.contains("rpmb")
    {
        return false;
    }

    // Case 1: eMMC / SD partition `/dev/mmcblk<disk>p<part>` where part in 1..=15.
    if let Some(rest) = name.strip_prefix("mmcblk") {
        let Some((disk_str, part_str)) = rest.split_once('p') else {
            // Raw whole eMMC block device (e.g. `/dev/mmcblk0`) is strictly forbidden!
            return false;
        };
        if disk_str.is_empty()
            || !disk_str.bytes().all(|b| b.is_ascii_digit())
            || part_str.is_empty()
            || !part_str.bytes().all(|b| b.is_ascii_digit())
        {
            return false;
        }
        return matches!(part_str.parse::<u8>(), Ok(1..=15));
    }

    // Case 2: USB mass-storage partition `/dev/sd<a..=z><part>` where part in 1..=15.
    if let Some(rest) = name.strip_prefix("sd") {
        let bytes = rest.as_bytes();
        if bytes.len() < 2 {
            // Raw whole disk (e.g. `/dev/sda`) is forbidden.
            return false;
        }
        if !bytes[0].is_ascii_lowercase() {
            return false;
        }
        let part_str = &rest[1..];
        if !part_str.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        return matches!(part_str.parse::<u8>(), Ok(1..=15));
    }

    false
}

/// Fail-closed mutual-exclusion FSM governing local mount vs USB export (`TM-V3-07`, `WF-18`).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct StorageLease {
    phase: StorageLeasePhase,
    exported_target: Option<StorageExportTarget>,
    fault_reason: Option<String>,
    stage_lock: bool,
    host_configured: bool,
    transition_count: u64,
}

impl StorageLease {
    pub const fn new() -> Self {
        Self {
            phase: StorageLeasePhase::LiveMounted,
            exported_target: None,
            fault_reason: None,
            stage_lock: false,
            host_configured: false,
            transition_count: 0,
        }
    }

    #[inline]
    pub const fn phase(&self) -> StorageLeasePhase {
        self.phase
    }

    #[inline]
    pub fn exported_target(&self) -> Option<&StorageExportTarget> {
        self.exported_target.as_ref()
    }

    #[inline]
    pub fn fault_reason(&self) -> Option<&str> {
        self.fault_reason.as_deref()
    }

    #[inline]
    pub const fn stage_lock(&self) -> bool {
        self.stage_lock
    }

    #[inline]
    pub fn set_stage_lock(&mut self, locked: bool) {
        self.stage_lock = locked;
    }

    #[inline]
    pub const fn host_configured(&self) -> bool {
        self.host_configured
    }

    #[inline]
    pub fn set_host_configured(&mut self, configured: bool) {
        self.host_configured = configured;
    }

    #[inline]
    pub const fn transition_count(&self) -> u64 {
        self.transition_count
    }

    /// Step 1: `LiveMounted -> Quiescing` (drains open handles and blocks new writes).
    pub fn begin_quiesce(&mut self) -> Result<(), StorageLeaseError> {
        if self.stage_lock {
            return Err(StorageLeaseError::StageLockActive);
        }
        if self.phase == StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::FaultedState);
        }
        if self.phase != StorageLeasePhase::LiveMounted {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::Quiescing,
            });
        }
        self.phase = StorageLeasePhase::Quiescing;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(())
    }

    /// Step 2: `Quiescing -> Synced` (confirms all dirty buffers and WAL commits flushed).
    pub fn mark_synced(&mut self) -> Result<(), StorageLeaseError> {
        if self.phase == StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::FaultedState);
        }
        if self.phase != StorageLeasePhase::Quiescing {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::Synced,
            });
        }
        self.phase = StorageLeasePhase::Synced;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(())
    }

    /// Step 3: `Synced -> Unmounted` (strictly refuses `MNT_DETACH` lazy unmount).
    pub fn unmount(&mut self, flags: StorageUnmountFlags) -> Result<(), StorageLeaseError> {
        if flags.force_detach_mnt_detach {
            return Err(StorageLeaseError::ForbiddenMntDetach);
        }
        if self.stage_lock {
            return Err(StorageLeaseError::StageLockActive);
        }
        if self.phase == StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::FaultedState);
        }
        if self.phase != StorageLeasePhase::Synced {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::Unmounted,
            });
        }
        self.phase = StorageLeasePhase::Unmounted;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(())
    }

    /// Step 4 (guarded): validates `stage_lock`, `wal_in_flight`, and `StorageExportTarget`
    /// before transitioning `Unmounted -> UsbExported`.
    pub fn request_usb_export(
        &mut self,
        device_path: &str,
        wal_in_flight: bool,
    ) -> Result<StorageExportTarget, StorageLeaseError> {
        if self.stage_lock {
            return Err(StorageLeaseError::StageLockActive);
        }
        if wal_in_flight {
            return Err(StorageLeaseError::WalInFlight);
        }
        let target = StorageExportTarget::validate(device_path)?;
        if self.phase == StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::FaultedState);
        }
        if self.phase != StorageLeasePhase::Unmounted {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::UsbExported,
            });
        }
        self.exported_target = Some(target.clone());
        self.phase = StorageLeasePhase::UsbExported;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(target)
    }

    /// Step 4 convenience wrapper assuming no in-flight WAL (`Unmounted -> UsbExported`).
    pub fn export_usb(
        &mut self,
        device_path: &str,
    ) -> Result<StorageExportTarget, StorageLeaseError> {
        self.request_usb_export(device_path, false)
    }

    /// Step 5: `UsbExported | Unmounted -> Reclaiming` (refuses while USB host is configured).
    pub fn begin_reclaim(&mut self) -> Result<(), StorageLeaseError> {
        if self.phase == StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::FaultedState);
        }
        if self.phase == StorageLeasePhase::UsbExported && self.host_configured {
            return Err(StorageLeaseError::HostStillConfigured);
        }
        if !matches!(
            self.phase,
            StorageLeasePhase::UsbExported | StorageLeasePhase::Unmounted
        ) {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::Reclaiming,
            });
        }
        self.phase = StorageLeasePhase::Reclaiming;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(())
    }

    /// Step 6: `Reclaiming -> LiveMounted` (restores exclusive local mount ownership).
    pub fn complete_remount(&mut self) -> Result<(), StorageLeaseError> {
        if self.phase == StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::FaultedState);
        }
        if self.phase != StorageLeasePhase::Reclaiming {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::LiveMounted,
            });
        }
        self.exported_target = None;
        self.phase = StorageLeasePhase::LiveMounted;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(())
    }

    /// Aborts a pre-unmount drain (`Quiescing | Synced -> LiveMounted`).
    pub fn cancel_quiesce(&mut self) -> Result<(), StorageLeaseError> {
        if self.phase == StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::FaultedState);
        }
        if !matches!(
            self.phase,
            StorageLeasePhase::Quiescing | StorageLeasePhase::Synced
        ) {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::LiveMounted,
            });
        }
        self.phase = StorageLeasePhase::LiveMounted;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(())
    }

    /// Transitions immediately to `Faulted` (blocking any USB export until explicitly recovered).
    pub fn fail_closed(&mut self, reason: impl Into<String>) {
        self.exported_target = None;
        self.fault_reason = Some(reason.into());
        self.phase = StorageLeasePhase::Faulted;
        self.transition_count = self.transition_count.wrapping_add(1);
    }

    /// Recovers explicitly from `Faulted` back to `LiveMounted` after operator/host verification.
    pub fn recover_from_fault(&mut self) -> Result<(), StorageLeaseError> {
        if self.phase != StorageLeasePhase::Faulted {
            return Err(StorageLeaseError::InvalidTransition {
                from: self.phase,
                to: StorageLeasePhase::LiveMounted,
            });
        }
        self.fault_reason = None;
        self.exported_target = None;
        self.phase = StorageLeasePhase::LiveMounted;
        self.transition_count = self.transition_count.wrapping_add(1);
        Ok(())
    }

    /// Executes full fail-closed `LiveMounted -> Quiescing -> Synced -> Unmounted` safe eject
    /// against a real [`StorageOsBackend`] (`sync`, `remount_readonly`, clean `unmount` without
    /// `MNT_DETACH`). Any backend failure automatically transitions the lease to `Faulted`.
    pub fn safe_eject_with_backend(
        &mut self,
        mount_point: &str,
        backend: &mut dyn StorageOsBackend,
    ) -> Result<(), StorageLeaseError> {
        self.begin_quiesce()?;
        if let Err(err) = backend.sync_all() {
            self.fail_closed(format!("sync_all failed: {err}"));
            return Err(err);
        }
        if let Err(err) = backend.remount_readonly(mount_point) {
            self.fail_closed(format!("remount_readonly failed: {err}"));
            return Err(err);
        }
        self.mark_synced()?;
        let flags = StorageUnmountFlags::clean();
        if let Err(err) = backend.unmount(mount_point, flags) {
            self.fail_closed(format!("unmount failed: {err}"));
            return Err(err);
        }
        self.unmount(flags)
    }

    /// Executes full fail-closed safe eject + partition-validated USB Mass Storage LUN export
    /// (`LiveMounted -> ... -> Unmounted -> UsbExported`) via [`StorageOsBackend`].
    pub fn export_usb_with_backend(
        &mut self,
        mount_point: &str,
        device_path: &str,
        wal_in_flight: bool,
        backend: &mut dyn StorageOsBackend,
    ) -> Result<StorageExportTarget, StorageLeaseError> {
        if wal_in_flight {
            return Err(StorageLeaseError::WalInFlight);
        }
        let validated = StorageExportTarget::validate(device_path)?;
        if self.phase == StorageLeasePhase::LiveMounted {
            self.safe_eject_with_backend(mount_point, backend)?;
        }
        let target = self.request_usb_export(validated.device_path(), wal_in_flight)?;
        if let Err(err) = backend.bind_usb_lun(&target) {
            self.fail_closed(format!("bind_usb_lun failed: {err}"));
            return Err(err);
        }
        Ok(target)
    }

    /// Reclaims exclusive local mount ownership (`UsbExported | Unmounted -> Reclaiming -> LiveMounted`)
    /// via [`StorageOsBackend`], refusing if the USB host is still configured.
    pub fn reclaim_with_backend(
        &mut self,
        mount_point: &str,
        backend: &mut dyn StorageOsBackend,
    ) -> Result<(), StorageLeaseError> {
        self.set_host_configured(backend.is_usb_host_configured());
        let was_exported = self.phase == StorageLeasePhase::UsbExported;
        self.begin_reclaim()?;
        if was_exported {
            if let Err(err) = backend.unbind_usb_lun() {
                self.fail_closed(format!("unbind_usb_lun failed: {err}"));
                return Err(err);
            }
        }
        if let Err(err) = backend.remount_readwrite(mount_point) {
            self.fail_closed(format!("remount_readwrite failed: {err}"));
            return Err(err);
        }
        self.complete_remount()
    }
}

/// Real OS storage control interface hooked by `sp16-app` (`sp16-hal-sys`) to perform
/// real `sync()`, `MS_REMOUNT | MS_RDONLY`, clean `umount2(0)` (never `MNT_DETACH`),
/// and `S1R72V27` / configfs USB Mass Storage LUN bind/unbind without unsafe code in `sp16-model`.
pub trait StorageOsBackend {
    fn sync_all(&mut self) -> Result<(), StorageLeaseError>;
    fn remount_readonly(&mut self, mount_point: &str) -> Result<(), StorageLeaseError>;
    fn unmount(
        &mut self,
        mount_point: &str,
        flags: StorageUnmountFlags,
    ) -> Result<(), StorageLeaseError>;
    fn bind_usb_lun(&mut self, target: &StorageExportTarget) -> Result<(), StorageLeaseError>;
    fn unbind_usb_lun(&mut self) -> Result<(), StorageLeaseError>;
    fn remount_readwrite(&mut self, mount_point: &str) -> Result<(), StorageLeaseError>;
    fn is_usb_host_configured(&self) -> bool;
}

/// Deterministic no-op OS backend for desktop simulation (`sp16-sim`) and unit tests.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct NoopStorageOsBackend {
    pub host_configured: bool,
}

impl StorageOsBackend for NoopStorageOsBackend {
    fn sync_all(&mut self) -> Result<(), StorageLeaseError> {
        Ok(())
    }

    fn remount_readonly(&mut self, _mount_point: &str) -> Result<(), StorageLeaseError> {
        Ok(())
    }

    fn unmount(
        &mut self,
        _mount_point: &str,
        flags: StorageUnmountFlags,
    ) -> Result<(), StorageLeaseError> {
        if flags.force_detach_mnt_detach {
            return Err(StorageLeaseError::ForbiddenMntDetach);
        }
        Ok(())
    }

    fn bind_usb_lun(&mut self, _target: &StorageExportTarget) -> Result<(), StorageLeaseError> {
        Ok(())
    }

    fn unbind_usb_lun(&mut self) -> Result<(), StorageLeaseError> {
        Ok(())
    }

    fn remount_readwrite(&mut self, _mount_point: &str) -> Result<(), StorageLeaseError> {
        Ok(())
    }

    fn is_usb_host_configured(&self) -> bool {
        self.host_configured
    }
}

impl Default for StorageLease {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_fail_closed_lifecycle_and_fault_recovery() {
        let mut lease = StorageLease::new();
        assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);

        // Cannot skip directly to unmount or export from LiveMounted.
        assert_eq!(
            lease.unmount(StorageUnmountFlags::clean()),
            Err(StorageLeaseError::InvalidTransition {
                from: StorageLeasePhase::LiveMounted,
                to: StorageLeasePhase::Unmounted,
            })
        );
        assert_eq!(
            lease.request_usb_export("/dev/mmcblk0p1", false),
            Err(StorageLeaseError::InvalidTransition {
                from: StorageLeasePhase::LiveMounted,
                to: StorageLeasePhase::UsbExported,
            })
        );

        assert!(lease.begin_quiesce().is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::Quiescing);
        assert!(lease.mark_synced().is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::Synced);

        // Lazy unmount MNT_DETACH is strictly banned.
        assert_eq!(
            lease.unmount(StorageUnmountFlags {
                force_detach_mnt_detach: true,
            }),
            Err(StorageLeaseError::ForbiddenMntDetach)
        );
        assert_eq!(lease.phase(), StorageLeasePhase::Synced);

        assert!(lease.unmount(StorageUnmountFlags::clean()).is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::Unmounted);
        assert!(lease.phase().is_safe_to_remove());

        // WAL in-flight refuses export.
        assert_eq!(
            lease.request_usb_export("/dev/mmcblk0p1", true),
            Err(StorageLeaseError::WalInFlight)
        );

        // Export safe partition succeeds.
        let exported = lease.export_usb("/dev/mmcblk0p1");
        assert!(exported.is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::UsbExported);
        assert_eq!(
            lease
                .exported_target()
                .map(StorageExportTarget::device_path),
            Some("/dev/mmcblk0p1")
        );

        // Host still configured blocks reclaim.
        lease.set_host_configured(true);
        assert_eq!(
            lease.begin_reclaim(),
            Err(StorageLeaseError::HostStillConfigured)
        );
        lease.set_host_configured(false);

        assert!(lease.begin_reclaim().is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::Reclaiming);
        assert!(lease.complete_remount().is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
        assert!(lease.exported_target().is_none());

        // Fault blocks export until explicit recover_from_fault().
        lease.fail_closed("EBUSY on umount2");
        assert_eq!(lease.phase(), StorageLeasePhase::Faulted);
        assert_eq!(lease.fault_reason(), Some("EBUSY on umount2"));
        assert_eq!(
            lease.request_usb_export("/dev/mmcblk0p1", false),
            Err(StorageLeaseError::FaultedState)
        );
        assert!(lease.recover_from_fault().is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
        assert!(lease.fault_reason().is_none());
    }

    #[test]
    fn forbidden_raw_devices_and_stage_lock_are_rejected() {
        let mut lease = StorageLease::new();
        assert!(lease.begin_quiesce().is_ok());
        assert!(lease.mark_synced().is_ok());
        assert!(lease.unmount(StorageUnmountFlags::clean()).is_ok());

        let forbidden = [
            "/dev/mmcblk0",
            "/dev/mmcblk0boot0",
            "/dev/mmcblk0boot1",
            "/dev/mmcblk0rpmb",
            "/dev/mtd0",
            "/dev/mtdblock0",
            "/dev/ubi0",
            "/dev/ubi0_0",
            "/dev/mem",
            "/dev/watchdog",
            "/dev/watchdog0",
            "/dev/sda",
            "/dev/mmcblk0p0",
            "/dev/../dev/mmcblk0p1",
            "/dev/mmcblk0p1/..",
            "../mmcblk0p1",
            "",
        ];
        for path in forbidden {
            assert_eq!(
                lease.request_usb_export(path, false),
                Err(StorageLeaseError::ForbiddenRawDevice),
                "expected ForbiddenRawDevice for {path}"
            );
        }

        // Valid USB partition accepted after stage_lock check.
        lease.set_stage_lock(true);
        assert_eq!(
            lease.request_usb_export("/dev/sda1", false),
            Err(StorageLeaseError::StageLockActive)
        );
        lease.set_stage_lock(false);
        assert!(lease.request_usb_export("/dev/sda1", false).is_ok());
    }

    #[test]
    fn storage_os_backend_orchestration_and_fail_closed_fault_handling() {
        let mut lease = StorageLease::new();
        let mut backend = NoopStorageOsBackend::default();

        // Full safe eject -> USB export -> blocked reclaim while host configured -> clean reclaim.
        let exported = lease.export_usb_with_backend("/mnt/usb", "/dev/sda1", false, &mut backend);
        assert!(exported.is_ok());
        assert_eq!(lease.phase(), StorageLeasePhase::UsbExported);

        backend.host_configured = true;
        assert_eq!(
            lease.reclaim_with_backend("/mnt/usb", &mut backend),
            Err(StorageLeaseError::HostStillConfigured)
        );
        assert_eq!(lease.phase(), StorageLeasePhase::UsbExported);

        backend.host_configured = false;
        assert_eq!(lease.reclaim_with_backend("/mnt/usb", &mut backend), Ok(()));
        assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
    }
}
