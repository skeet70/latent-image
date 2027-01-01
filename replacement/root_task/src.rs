#![no_std]

use core::panic::PanicInfo;

#[cfg(xm1_root_telemetry)]
mod telemetry;

#[cfg(xm1_root_milestones)]
mod milestones;
#[cfg(xm1_root_milestones)]
use milestones::Phase as Step;

#[cfg(all(xm1_root_boundary, any(xm1_root_milestones, xm1_root_telemetry)))]
compile_error!("Root boundary receipts require the task-only variant");

#[cfg(xm1_root_boundary)]
mod boundary;

macro_rules! boundary {
    ($name:ident($($arg:expr),*)) => {
        #[cfg(xm1_root_boundary)]
        boundary::$name($($arg),*);
    };
}

macro_rules! milestone {
    ($name:ident($($arg:expr),*)) => {
        #[cfg(xm1_root_milestones)]
        milestones::$name($($arg),*);
    };
}

#[repr(transparent)]
struct ResourceId(u32);
#[repr(u32)]
enum ResourceMode {
    One = 1,
}
#[repr(u32)]
enum PhaseMarker {
    Initial = 0x01010000,
    Later = 0x11010000,
}
#[repr(transparent)]
struct DataAddress(u32);
#[repr(transparent)]
struct RetainedStatus(u32);
#[repr(transparent)]
struct InitStatus(u32);
#[repr(transparent)]
struct RootMode(u32);
#[repr(u32)]
enum InitOption {
    One = 1,
}
#[repr(u32)]
enum ConfigKey {
    Index31 = 31,
    Index32 = 32,
    Index34 = 34,
}
#[repr(transparent)]
struct ConfigValue(u32);
#[repr(u32)]
enum ConfigOption {
    Zero = 0,
}
#[repr(transparent)]
struct PeriodTicks(u32);
#[repr(u32)]
enum CallbackMode {
    Event = 0,
}
#[repr(transparent)]
struct CallbackHandler(u32);
#[derive(Clone, Copy)]
#[repr(transparent)]
struct TokenOutput(u32);
#[repr(u32)]
enum CleanupTarget {
    Current = 0,
}
#[repr(transparent)]
pub struct CleanupStatus(i32);

macro_rules! retained_services {
    ($( $site:literal => fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $result:ty)?; )*) => {
        extern "C" {
            $(
                #[cfg_attr(xm1_root_telemetry, link_name = concat!("__wrap_", stringify!($name)))]
                fn $name($($arg: $ty),*) $(-> $result)?;
            )*
        }

        #[cfg(xm1_root_telemetry)]
        core::arch::global_asm!(
            include_str!("telemetry-entry.S"),
            $(concat!("traced_service ", stringify!($name), ", ", stringify!($site)),)*
            options(raw),
        );
    };
}

retained_services! {
    1 => fn root_platform_init();
    2 => fn root_runtime_init();
    3 => fn root_mark(marker: PhaseMarker);
    4 => fn root_install_table(table: DataAddress);
    5 => fn root_create_resource(id: ResourceId, mode: ResourceMode) -> RetainedStatus;
    6 => fn root_create_workers();
    7 => fn root_init_676054();
    8 => fn root_init_662e48();
    9 => fn root_init_665224();
    10 => fn root_init_649070();
    11 => fn root_init_6490dc(option: InitOption);
    12 => fn root_checked_init_a() -> InitStatus;
    13 => fn root_checked_init_b() -> InitStatus;
    14 => fn root_init_69f204();
    15 => fn root_init_656788();
    16 => fn root_init_7262cc();
    17 => fn root_install_descriptor(descriptor: DataAddress);
    18 => fn root_init_6a5634();
    19 => fn root_config_write(key: ConfigKey, value: ConfigValue, option: ConfigOption);
    20 => fn root_mode() -> RootMode;
    21 => fn root_config_query(key: ConfigKey) -> ConfigValue;
    22 => fn root_init_6a564c();
    23 => fn root_init_6a5c08();
    24 => fn root_init_6568ec();
    25 => fn root_submit_later();
    26 => fn xm1_app_register_callback(
        period: PeriodTicks,
        mode: CallbackMode,
        callback: CallbackHandler,
        token: TokenOutput,
    ) -> RetainedStatus;
    27 => fn root_cleanup(target: CleanupTarget) -> CleanupStatus;
}

extern "C" {
    fn root_periodic_callback();
    static root_periodic_context: u8;
}

#[inline(always)]
fn halt() -> ! {
    loop {}
}

/// # Safety
/// Entry requires an aligned allocated A32 task stack and retained AAPCS services with immutable code and nonoverlapping scratch.
#[no_mangle]
#[link_section = ".text.xm1_root_task"]
pub unsafe extern "C" fn xm1_root_task() -> CleanupStatus {
    unsafe {
        milestone!(enter());
        boundary!(phase(boundary::Phase::Entered));
        root_platform_init();
        root_runtime_init();
        root_mark(PhaseMarker::Initial);
        root_install_table(DataAddress(0x72835c));

        milestone!(phase(Step::CreatingResources));
        let mut resource = ResourceId(1);
        while resource.0 != 98 {
            let _status = root_create_resource(ResourceId(resource.0), ResourceMode::One);
            milestone!(resource(ResourceId(resource.0), _status));
            resource.0 += 1;
        }

        milestone!(phase(Step::ResourceLoopReturned));
        root_create_workers();
        root_init_676054();
        root_init_662e48();
        root_init_665224();
        root_init_649070();
        root_init_6490dc(InitOption::One);
        milestone!(phase(Step::CheckingInitA));
        boundary!(phase(boundary::Phase::CheckingInitA));
        let init_a = root_checked_init_a();
        if init_a.0 != 0 {
            boundary!(init_refused(boundary::Phase::InitARefused, init_a));
            milestone!(init_a(init_a));
            milestone!(phase(Step::InitARefused));
            halt();
        }
        milestone!(phase(Step::CheckingInitB));
        boundary!(phase(boundary::Phase::CheckingInitB));
        let init_b = root_checked_init_b();
        if init_b.0 != 0 {
            boundary!(init_refused(boundary::Phase::InitBRefused, init_b));
            milestone!(init_b(init_b));
            milestone!(phase(Step::InitBRefused));
            halt();
        }

        root_init_69f204();
        root_init_656788();
        root_init_7262cc();
        root_install_descriptor(DataAddress(0x726478));
        root_init_6a5634();
        root_config_write(ConfigKey::Index34, ConfigValue(0), ConfigOption::Zero);

        boundary!(phase(boundary::Phase::ModeInFlight));
        let mode = root_mode();
        #[cfg(xm1_root_boundary)]
        let mode = boundary::mode(mode);
        if mode.0 == 0 {
            milestone!(phase(Step::AlternateStartup));
            if root_config_query(ConfigKey::Index34).0 != 0 {
                root_config_write(ConfigKey::Index34, ConfigValue(0), ConfigOption::Zero);
                root_config_write(ConfigKey::Index31, ConfigValue(60), ConfigOption::Zero);
                root_config_write(ConfigKey::Index32, ConfigValue(0), ConfigOption::Zero);
                root_config_write(ConfigKey::Index34, ConfigValue(1), ConfigOption::Zero);
            }
            root_init_6a564c();
            root_init_6a5c08();
            root_init_6568ec();
            halt();
        }

        boundary!(phase(boundary::Phase::LaterInFlight));
        root_submit_later();
        boundary!(phase(boundary::Phase::LaterHandback));
        milestone!(phase(Step::Registering));
        boundary!(phase(boundary::Phase::RegistrationInFlight));
        #[cfg(xm1_root_milestones)]
        let handler = milestones::xm1_root_callback_witness;
        #[cfg(not(xm1_root_milestones))]
        let handler = root_periodic_callback;
        let token = TokenOutput(core::ptr::addr_of!(root_periodic_context) as u32);
        let _status = xm1_app_register_callback(
            PeriodTicks(30),
            CallbackMode::Event,
            CallbackHandler(handler as *const () as u32),
            token,
        );
        milestone!(registration(_status, token));
        boundary!(registration(_status, token));
        root_mark(PhaseMarker::Later);
        milestone!(phase(Step::CleanupRequested));
        boundary!(phase(boundary::Phase::CleanupRequested));
        let status = root_cleanup(CleanupTarget::Current);
        #[cfg(xm1_root_milestones)]
        let status = milestones::cleanup(status);
        #[cfg(xm1_root_boundary)]
        let status = boundary::cleanup(status);
        status
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    halt()
}
