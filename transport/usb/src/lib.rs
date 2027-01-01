//! The camera transport's USB provider: the `fuji_usb_*` C ABI that
//! `FujiAF.Native` imports, over nusb. Only 04cb:ff80 devices are described or
//! opened. On Linux their listing descriptors come from sysfs, so listing opens
//! nothing; on macOS listing opens each one to read its active configuration.
//! A process holds at most one listing, one open device and one claim.

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!("fuji-usb supports Linux and macOS hosts");

use std::ffi::{c_char, c_int, c_uint, CStr};
use std::future::{Future, IntoFuture};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::{Duration, Instant};

use nusb::descriptors::{ConfigurationDescriptor, DeviceDescriptor, TransferType};
use nusb::transfer::{Buffer, Bulk, Completion, ControlOut, ControlType, EndpointDirection, In, Out, Recipient, TransferError};
use nusb::{Device, DeviceInfo, Endpoint, ErrorKind, Interface, MaybeFuture};

#[cfg(target_os = "linux")]
use admission::{Admission, Binding};

mod trace;
use trace::{Trace, TRACE};

const VENDOR: u16 = 0x04cb;
const PRODUCT: u16 = 0xff80;
const MAX_DEVICES: usize = 64;
const MAX_PORTS: usize = 8;
const PATH_BYTES: usize = 80;
const FIELDS: usize = 39;
const MAX_EXTRA_ENDPOINTS: usize = 6;
/// `transferCeilingMs` in FujiAF.Transport, the held `commit-f7` trigger reply.
const TIMEOUT_CEILING_MS: c_uint = 33_000;
/// One `read-bulk` chunk.
const BULK_IN_CEILING: c_int = 0x10_0000;
const TRANSFER_CEILING: c_int = 292;
const CONTROL_BYTES: c_int = 12;
/// How long past its timeout a transfer may take to be given back before the
/// provider stops waiting for it; below the session's own 1000 ms grace.
const UNREAPED_GRACE: Duration = Duration::from_millis(500);

#[cfg(target_os = "linux")]
const ENOMEM: u32 = 12;

/// Device and transfer statuses in libusb's numbering, which journals record.
mod libusb {
    use std::ffi::c_int;
    pub const IO: c_int = -1;
    pub const INVALID_PARAM: c_int = -2;
    pub const ACCESS: c_int = -3;
    pub const NO_DEVICE: c_int = -4;
    pub const NOT_FOUND: c_int = -5;
    pub const BUSY: c_int = -6;
    pub const TIMEOUT: c_int = -7;
    pub const OVERFLOW: c_int = -8;
    pub const PIPE: c_int = -9;
    #[cfg(target_os = "linux")]
    pub const NO_MEM: c_int = -11;
    pub const NOT_SUPPORTED: c_int = -12;
    pub const OTHER: c_int = -99;
}

/// The provider's own refusals.
mod refusal {
    use std::ffi::c_int;
    pub const LOADED: c_int = -100;
    pub const INIT: c_int = -103;
    pub const LIST: c_int = -104;
    pub const TOO_MANY: c_int = -105;
    pub const PORTS: c_int = -106;
    pub const DESCRIPTORS: c_int = -107;
    pub const FIELD: c_int = -108;
    pub const OPEN: c_int = -109;
    pub const AMBIGUOUS: c_int = -110;
    pub const NOT_ELIGIBLE: c_int = -111;
    pub const CLAIM: c_int = -112;
    pub const DRIVER_BOUND: c_int = -113;
    pub const TRANSFER: c_int = -114;
    pub const CONTROL_SIZE: c_int = -115;
    pub const KIND: c_int = -116;
    pub const DEVICE_CHANGED: c_int = -117;
    /// The host's USB stack had not given the transfer back `UNREAPED_GRACE`
    /// after its timeout; the request may still be pending, and every later
    /// transfer is refused with this status.
    pub const UNREAPED: c_int = -118;
}

/// One listed device. Fields 0 and 1 are the vendor and product ids; the rest
/// and the path are set for eligible devices only.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    path: String,
    fields: [c_int; FIELDS],
}

impl Entry {
    fn ineligible(vendor: u16, product: u16) -> Entry {
        let mut fields = [0; FIELDS];
        fields[0] = c_int::from(vendor);
        fields[1] = c_int::from(product);
        Entry { path: String::new(), fields }
    }

    fn eligible(&self) -> bool {
        self.fields[0] == c_int::from(VENDOR) && self.fields[1] == c_int::from(PRODUCT)
    }
}

struct Session {
    loaded: bool,
    initialized: bool,
    #[cfg(target_os = "linux")]
    binding: Binding,
    listing: Option<Vec<(DeviceInfo, Entry)>>,
    /// NUL-terminated listing paths; `fuji_usb_path` hands out pointers into them.
    paths: [[u8; PATH_BYTES]; MAX_DEVICES],
    opened: Option<(DeviceInfo, Device)>,
    claimed: Option<Interface>,
    unreaped: bool,
}

static SESSION: Mutex<Session> = Mutex::new(Session {
    loaded: false,
    initialized: false,
    #[cfg(target_os = "linux")]
    binding: Binding::Available,
    listing: None,
    paths: [[0; PATH_BYTES]; MAX_DEVICES],
    opened: None,
    claimed: None,
    unreaped: false,
});

fn session() -> MutexGuard<'static, Session> {
    SESSION.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    fn listed(&self, index: c_int) -> Option<&(DeviceInfo, Entry)> {
        self.listing.as_ref()?.get(usize::try_from(index).ok()?)
    }
}

#[no_mangle]
pub extern "C" fn fuji_usb_load() -> c_int {
    let mut session = session();
    if session.loaded {
        return refusal::LOADED;
    }
    session.loaded = true;
    trace::install();
    0
}

#[no_mangle]
pub extern "C" fn fuji_usb_init() -> c_int {
    let mut session = session();
    if !session.loaded || session.initialized {
        return refusal::INIT;
    }
    session.initialized = true;
    0
}

/// Binds the Linux session to one admitted attachment. Call after init and before the first list.
#[cfg(target_os = "linux")]
#[no_mangle]
pub extern "C" fn fuji_usb_bind_admitted(sysfs_dev: u64, sysfs_ino: u64, bus: c_uint, device: c_uint) -> c_int {
    let mut session = session();
    if !session.initialized || session.opened.is_some() || !matches!(session.binding, Binding::Available) {
        return refusal::OPEN;
    }
    match Admission::new(sysfs_dev, sysfs_ino, bus, device) {
        Ok(admission) => {
            session.binding = Binding::Admitted(admission);
            0
        }
        Err(status) => status,
    }
}

#[cfg(target_os = "macos")]
#[no_mangle]
pub extern "C" fn fuji_usb_bind_admitted(_sysfs_dev: u64, _sysfs_ino: u64, _bus: c_uint, _device: c_uint) -> c_int {
    libusb::NOT_SUPPORTED
}

/// Lists the host's devices and returns their count. Listing again is refused
/// while a device is open.
#[no_mangle]
pub extern "C" fn fuji_usb_list() -> c_int {
    let mut session = session();
    if !session.initialized || session.opened.is_some() {
        return refusal::LIST;
    }
    #[cfg(target_os = "linux")]
    if matches!(session.binding, Binding::Available) {
        session.binding = Binding::Unbound;
    }
    session.listing = None;
    let devices: Vec<DeviceInfo> = match nusb::list_devices().wait() {
        Ok(devices) => devices.collect(),
        Err(error) => return error_status(&error),
    };
    match inventory(&devices, |device| (device.vendor_id(), device.product_id()), describe) {
        Ok(entries) => {
            for (slot, entry) in session.paths.iter_mut().zip(&entries) {
                *slot = [0; PATH_BYTES];
                slot[..entry.path.len()].copy_from_slice(entry.path.as_bytes());
            }
            let count = entries.len();
            session.listing = Some(devices.into_iter().zip(entries).collect());
            count as c_int
        }
        Err(status) => status,
    }
}

/// The listed path of device `index`, valid until the next listing; the empty
/// string for an ineligible device.
#[no_mangle]
pub extern "C" fn fuji_usb_path(index: c_int) -> *const c_char {
    let session = session();
    match session.listed(index) {
        Some(_) => session.paths[index as usize].as_ptr().cast(),
        None => std::ptr::null(),
    }
}

#[no_mangle]
pub extern "C" fn fuji_usb_field(index: c_int, field: c_int) -> c_int {
    let session = session();
    match (session.listed(index), usize::try_from(field)) {
        (Some((_, entry)), Ok(field)) if field < FIELDS => entry.fields[field],
        _ => refusal::FIELD,
    }
}

/// Opens the one listed eligible device at `path`.
///
/// # Safety
/// `path` is null or a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn fuji_usb_open(path: *const c_char) -> c_int {
    let mut session = session();
    let Some(listing) = session.listing.as_ref().filter(|_| session.opened.is_none()) else {
        return refusal::OPEN;
    };
    if path.is_null() {
        return refusal::NOT_ELIGIBLE;
    }
    // SAFETY: the caller passes a NUL-terminated string.
    let path = unsafe { CStr::from_ptr(path) }.to_bytes();
    match open_listed(
        listing,
        path,
        |info| {
            #[cfg(target_os = "linux")]
            if let Binding::Admitted(admission) = &session.binding {
                return admission.open_device(info);
            }
            info.open().wait().map_err(|error| error_status(&error))
        },
        Device::device_descriptor,
    ) {
        Ok((info, device)) => {
            session.opened = Some((info.clone(), device));
            0
        }
        Err(status) => status,
    }
}

fn open_listed<'a, T, D>(
    listing: &'a [(T, Entry)],
    path: &[u8],
    open: impl FnOnce(&T) -> Result<D, c_int>,
    descriptor: impl FnOnce(&D) -> DeviceDescriptor,
) -> Result<(&'a T, D), c_int> {
    let mut matches = listing.iter().filter(|(_, entry)| entry.path.as_bytes() == path);
    let (info, entry) = match (matches.next(), matches.next()) {
        (Some(_), Some(_)) => return Err(refusal::AMBIGUOUS),
        (Some(listed), None) if listed.1.eligible() => listed,
        _ => return Err(refusal::NOT_ELIGIBLE),
    };
    let device = open(info)?;
    let descriptor = descriptor(&device);
    if [c_int::from(descriptor.vendor_id()), c_int::from(descriptor.product_id())] != entry.fields[..2] {
        return Err(refusal::DEVICE_CHANGED);
    }
    Ok((info, device))
}

/// Claims interface 0 of the open device, refusing while a kernel driver holds
/// it rather than detaching the driver.
#[no_mangle]
pub extern "C" fn fuji_usb_claim() -> c_int {
    let mut session = session();
    let Some((info, device)) = session.opened.clone().filter(|_| session.claimed.is_none()) else {
        return refusal::CLAIM;
    };
    match claim(kernel_driver_bound(&info), || device.claim_interface(0).wait().map_err(|error| error_status(&error))) {
        Ok(interface) => {
            session.claimed = Some(interface);
            0
        }
        Err(status) => status,
    }
}

fn claim<T>(driver_bound: Result<bool, c_int>, claim: impl FnOnce() -> Result<T, c_int>) -> Result<T, c_int> {
    match driver_bound? {
        true => Err(refusal::DRIVER_BOUND),
        false => claim(),
    }
}

#[no_mangle]
pub extern "C" fn fuji_usb_transfer_size_admitted(kind: c_int, size: c_int) -> c_int {
    size_admitted(kind, size).into()
}

/// A bulk IN (kind 2) up to one `read-bulk` chunk, every other kind up to 292 bytes.
fn size_admitted(kind: c_int, size: c_int) -> bool {
    let ceiling = if kind == 2 { BULK_IN_CEILING } else { TRANSFER_CEILING };
    (1..=ceiling).contains(&size)
}

/// Runs one transfer on the claimed interface: kind 0 the 12-byte vendor control
/// write, 1 a bulk OUT, 2 a bulk IN. Returns the status, with the bytes moved,
/// including those of a partial transfer, in `transferred`.
///
/// # Safety
/// `bytes` holds `size` bytes and `transferred` is writable.
#[no_mangle]
pub unsafe extern "C" fn fuji_usb_transfer(
    kind: c_int,
    endpoint: c_int,
    bytes: *mut u8,
    size: c_int,
    timeout: c_uint,
    transferred: *mut c_int,
) -> c_int {
    // SAFETY: the caller passes a writable count.
    unsafe { *transferred = 0 };
    let mut session = session();
    if session.unreaped {
        return refusal::UNREAPED;
    }
    let Some(interface) = session.claimed.as_ref() else {
        return refusal::TRANSFER;
    };
    if timeout == 0 || timeout > TIMEOUT_CEILING_MS || !size_admitted(kind, size) {
        return refusal::TRANSFER;
    }
    // SAFETY: the caller passes `size` bytes, and `size` is positive.
    let bytes = unsafe { std::slice::from_raw_parts_mut(bytes, size as usize) };
    let timeout = Duration::from_millis(timeout.into());
    TRACE.begin();
    TRACE.note(format_args!("transfer kind {kind} endpoint {endpoint:#04x} size {size} timeout {} ms", timeout.as_millis()));
    let (status, count) = match kind {
        0 if size != CONTROL_BYTES => return refusal::CONTROL_SIZE,
        0 => control(interface, bytes, timeout),
        1 => bulk_out(interface, endpoint as u8, bytes, timeout),
        2 => bulk_in(interface, endpoint as u8, bytes, timeout),
        _ => return refusal::KIND,
    };
    TRACE.note(format_args!("returning status {status} count {count}"));
    session.unreaped = status == refusal::UNREAPED;
    // SAFETY: as above.
    unsafe { *transferred = count as c_int };
    status
}

/// Copies the latest transfer's trace into `buffer` and returns its length, at
/// most `capacity` bytes of UTF-8. It takes only the trace's lock, so it
/// answers while a transfer is still running.
///
/// # Safety
/// `buffer` holds `capacity` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn fuji_usb_trace(buffer: *mut u8, capacity: c_int) -> c_int {
    let Ok(capacity) = usize::try_from(capacity) else {
        return 0;
    };
    let text = TRACE.text();
    let mut length = text.len().min(capacity);
    while !text.is_char_boundary(length) {
        length -= 1;
    }
    // SAFETY: the caller passes `capacity` writable bytes and `length` <= `capacity`.
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), buffer, length) };
    length as c_int
}

/// Unparks the waiting thread and records that nusb woke it.
struct ThreadWaker(Thread, &'static Trace);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.1.note(format_args!("woken"));
        self.0.unpark();
    }
}

/// Polls `future` on this thread until it is ready or `deadline` passes; `None`
/// leaves it pending. nusb's own `wait` has no bound: it returns only once
/// the event thread gives the request back.
fn wait_until<F: IntoFuture>(future: F, deadline: Instant, trace: &'static Trace) -> Option<F::Output> {
    let mut future = pin!(future.into_future());
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current(), trace)));
    let mut context = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return Some(output);
        }
        let now = Instant::now();
        if now >= deadline {
            trace.note(format_args!("still pending at the provider's deadline"));
            return None;
        }
        std::thread::park_timeout(deadline - now);
    }
}

fn control(interface: &Interface, bytes: &[u8], timeout: Duration) -> (c_int, usize) {
    // bmRequestType 0x43: host to device, vendor, other recipient.
    let request = ControlOut {
        control_type: ControlType::Vendor,
        recipient: Recipient::Other,
        request: 0,
        value: 0,
        index: 0,
        data: bytes,
    };
    let deadline = Instant::now() + timeout + UNREAPED_GRACE;
    match wait_until(interface.control_out(request, timeout), deadline, &TRACE) {
        Some(Ok(())) => (0, bytes.len()),
        Some(Err(error)) => (transfer_status(error), 0),
        None => (refusal::UNREAPED, 0),
    }
}

/// `Endpoint::transfer_blocking` with an end: the transfer is cancelled at its
/// timeout, and one not given back `UNREAPED_GRACE` later is left pending.
fn transfer_bounded<D: EndpointDirection>(endpoint: &mut Endpoint<Bulk, D>, buffer: Buffer, timeout: Duration) -> Option<Completion> {
    endpoint.submit(buffer);
    if let Some(completion) = endpoint.wait_next_complete(timeout) {
        return Some(completion);
    }
    TRACE.note(format_args!("timed out; cancelling"));
    endpoint.cancel_all();
    let completion = endpoint.wait_next_complete(UNREAPED_GRACE);
    if completion.is_none() {
        TRACE.note(format_args!("still pending at the provider's deadline"));
    }
    completion
}

fn bulk_out(interface: &Interface, address: u8, bytes: &[u8], timeout: Duration) -> (c_int, usize) {
    let mut endpoint = match interface.endpoint::<Bulk, Out>(address) {
        Ok(endpoint) => endpoint,
        Err(error) => return (error_status(&error), 0),
    };
    match transfer_bounded(&mut endpoint, Buffer::from(&*bytes), timeout) {
        Some(completion) => completion_outcome(completion.status, completion.actual_len, bytes.len()),
        None => (refusal::UNREAPED, 0),
    }
}

/// nusb requests whole packets, so a reply longer than `bytes` arrives whole and
/// is reported as libusb reports it: an overflow that fills `bytes`.
fn bulk_in(interface: &Interface, address: u8, bytes: &mut [u8], timeout: Duration) -> (c_int, usize) {
    let mut endpoint = match interface.endpoint::<Bulk, In>(address) {
        Ok(endpoint) => endpoint,
        Err(error) => return (error_status(&error), 0),
    };
    let requested = bytes.len().next_multiple_of(endpoint.max_packet_size().max(1));
    let buffer = endpoint.allocate(requested);
    match transfer_bounded(&mut endpoint, buffer, timeout) {
        Some(completion) => finish_bulk_in(completion, bytes),
        None => (refusal::UNREAPED, 0),
    }
}

fn finish_bulk_in(completion: Completion, bytes: &mut [u8]) -> (c_int, usize) {
    let (status, count) = completion_outcome(completion.status, completion.actual_len, bytes.len());
    bytes[..count].copy_from_slice(&completion.buffer[..count]);
    (status, count)
}

fn completion_outcome(status: Result<(), TransferError>, actual: usize, requested: usize) -> (c_int, usize) {
    if actual > requested {
        return (libusb::OVERFLOW, requested);
    }
    (status.map_or_else(transfer_status, |()| 0), actual)
}

#[no_mangle]
pub extern "C" fn fuji_usb_release() -> c_int {
    match session().claimed.take() {
        Some(interface) => interface.release().wait().map_or_else(|error| error_status(&error), |()| 0),
        None => 0,
    }
}

#[no_mangle]
pub extern "C" fn fuji_usb_close() -> c_int {
    let mut session = session();
    session.claimed = None;
    session.opened = None;
    0
}

#[no_mangle]
pub extern "C" fn fuji_usb_exit() -> c_int {
    let mut session = session();
    session.listing = None;
    #[cfg(target_os = "linux")]
    {
        session.binding = Binding::Available;
    }
    session.initialized = false;
    session.loaded = false;
    0
}

/// Describes eligible devices only; the others keep their ids alone.
fn inventory<T>(
    devices: &[T],
    ids: impl Fn(&T) -> (u16, u16),
    mut describe: impl FnMut(&T) -> Result<Entry, c_int>,
) -> Result<Vec<Entry>, c_int> {
    if devices.len() > MAX_DEVICES {
        return Err(refusal::TOO_MANY);
    }
    devices
        .iter()
        .map(|device| match ids(device) {
            (VENDOR, PRODUCT) => describe(device),
            (vendor, product) => Ok(Entry::ineligible(vendor, product)),
        })
        .collect()
}

fn describe(info: &DeviceInfo) -> Result<Entry, c_int> {
    let mut entry = Entry::ineligible(info.vendor_id(), info.product_id());
    entry.path = device_path(bus_number(info), info.port_chain())?;
    with_active_configuration(info, |configuration| descriptor_fields(configuration, &mut entry.fields))?;
    Ok(entry)
}

/// `BBB:p.p.p`, libusb's bus number and port chain.
fn device_path(bus: u8, ports: &[u8]) -> Result<String, c_int> {
    if ports.is_empty() || ports.len() > MAX_PORTS {
        return Err(refusal::PORTS);
    }
    let ports: Vec<String> = ports.iter().map(u8::to_string).collect();
    Ok(format!("{bus:03}:{}", ports.join(".")))
}

#[cfg(target_os = "linux")]
fn bus_number(info: &DeviceInfo) -> u8 {
    info.busnum()
}

#[cfg(target_os = "macos")]
fn bus_number(info: &DeviceInfo) -> u8 {
    (info.location_id() >> 24) as u8
}

/// Fills slots 2..=38 from the active configuration, refusing any shape but
/// one interface with one alternate setting, exactly one bulk IN and one bulk
/// OUT, and at most six other endpoints. Slots 8..=11 and 37..=38 are the bulk
/// pair; 12 counts the others and 13.. holds four slots for each.
fn descriptor_fields(configuration: &ConfigurationDescriptor, fields: &mut [c_int; FIELDS]) -> Result<(), c_int> {
    let mut interfaces = configuration.interfaces();
    let interface = match (configuration.num_interfaces(), interfaces.next(), interfaces.next()) {
        (1, Some(interface), None) => interface,
        _ => return Err(refusal::DESCRIPTORS),
    };
    let mut alternates = interface.alt_settings();
    let alternate = match (alternates.next(), alternates.next()) {
        (Some(alternate), None) => alternate,
        _ => return Err(refusal::DESCRIPTORS),
    };
    let endpoints: Vec<_> = alternate.endpoints().collect();
    if alternate.interface_number() != 0
        || alternate.alternate_setting() != 0
        || !(2..=8).contains(&endpoints.len())
        || endpoints.len() != usize::from(alternate.num_endpoints())
    {
        return Err(refusal::DESCRIPTORS);
    }
    let (mut ins, mut outs, mut extras) = (0, 0, 0);
    for endpoint in endpoints {
        let (address, attributes) = (endpoint.address(), endpoint.attributes());
        let packet = c_int::from(endpoint.max_packet_size_raw());
        let interval = c_int::from(endpoint.interval());
        if endpoint.transfer_type() != TransferType::Bulk {
            if extras == MAX_EXTRA_ENDPOINTS {
                return Err(refusal::DESCRIPTORS);
            }
            let slot = 13 + extras * 4;
            fields[slot..slot + 4].copy_from_slice(&[address.into(), attributes.into(), packet, interval]);
            extras += 1;
        } else if attributes != 2 {
            return Err(refusal::DESCRIPTORS);
        } else if address & 0x80 != 0 {
            ins += 1;
            (fields[8], fields[10], fields[37]) = (address.into(), packet, interval);
        } else {
            outs += 1;
            (fields[9], fields[11], fields[38]) = (address.into(), packet, interval);
        }
    }
    if (ins, outs) != (1, 1) {
        return Err(refusal::DESCRIPTORS);
    }
    fields[2] = configuration.configuration_value().into();
    fields[3] = alternate.interface_number().into();
    fields[4] = alternate.alternate_setting().into();
    fields[5] = alternate.class().into();
    fields[6] = alternate.subclass().into();
    fields[7] = alternate.protocol().into();
    fields[12] = extras as c_int;
    Ok(())
}

/// The active configuration from the kernel's cached descriptors in sysfs.
#[cfg(target_os = "linux")]
fn with_active_configuration<T>(
    info: &DeviceInfo,
    read: impl FnOnce(&ConfigurationDescriptor) -> Result<T, c_int>,
) -> Result<T, c_int> {
    let directory = info.sysfs_path();
    let value = std::fs::read_to_string(directory.join("bConfigurationValue")).map_err(|error| io_status(&error))?;
    let value: u8 = value.trim().parse().map_err(|_| libusb::NOT_FOUND)?;
    let descriptors = std::fs::read(directory.join("descriptors")).map_err(|error| io_status(&error))?;
    let configuration = configurations(&descriptors)
        .find(|configuration| configuration.configuration_value() == value)
        .ok_or(libusb::NOT_FOUND)?;
    read(&configuration)
}

/// The active configuration of the eligible device, opened for the read.
#[cfg(target_os = "macos")]
fn with_active_configuration<T>(
    info: &DeviceInfo,
    read: impl FnOnce(&ConfigurationDescriptor) -> Result<T, c_int>,
) -> Result<T, c_int> {
    let device = info.open().wait().map_err(|error| error_status(&error))?;
    let configuration = device.active_configuration().map_err(|_| libusb::NOT_FOUND)?;
    read(&configuration)
}

/// The configuration descriptors that follow the 18-byte device descriptor in
/// a sysfs `descriptors` file.
#[cfg(any(target_os = "linux", test))]
fn configurations(descriptors: &[u8]) -> impl Iterator<Item = ConfigurationDescriptor<'_>> {
    let mut rest = descriptors.get(18..).unwrap_or_default();
    std::iter::from_fn(move || {
        let total = usize::from(u16::from_le_bytes([*rest.get(2)?, *rest.get(3)?]));
        let configuration = rest.get(..total.max(1))?;
        rest = &rest[configuration.len()..];
        ConfigurationDescriptor::new(configuration)
    })
}

/// Whether a kernel driver is bound to interface 0 of the active configuration,
/// read from sysfs.
#[cfg(target_os = "linux")]
fn kernel_driver_bound(info: &DeviceInfo) -> Result<bool, c_int> {
    let directory = info.sysfs_path();
    let value = std::fs::read_to_string(directory.join("bConfigurationValue")).map_err(|error| io_status(&error))?;
    let name = directory.file_name().ok_or(libusb::NOT_FOUND)?.to_string_lossy();
    let interface = directory.join(format!("{name}:{}.0", value.trim()));
    Ok(interface.join("driver").exists())
}

/// Not checked on macOS: an interface a driver or another process holds fails
/// the claim as busy.
#[cfg(target_os = "macos")]
fn kernel_driver_bound(_info: &DeviceInfo) -> Result<bool, c_int> {
    Ok(false)
}

fn error_status(error: &nusb::Error) -> c_int {
    #[cfg(target_os = "linux")]
    if error.os_error() == Some(ENOMEM) {
        return libusb::NO_MEM;
    }
    match error.kind() {
        ErrorKind::Disconnected => libusb::NO_DEVICE,
        ErrorKind::Busy => libusb::BUSY,
        ErrorKind::PermissionDenied => libusb::ACCESS,
        ErrorKind::NotFound => libusb::NOT_FOUND,
        ErrorKind::Unsupported => libusb::NOT_SUPPORTED,
        _ => libusb::OTHER,
    }
}

#[cfg(target_os = "linux")]
fn io_status(error: &std::io::Error) -> c_int {
    match error.kind() {
        std::io::ErrorKind::NotFound => libusb::NO_DEVICE,
        std::io::ErrorKind::PermissionDenied => libusb::ACCESS,
        std::io::ErrorKind::OutOfMemory => libusb::NO_MEM,
        _ => libusb::IO,
    }
}

fn transfer_status(error: TransferError) -> c_int {
    match error {
        TransferError::Cancelled => libusb::TIMEOUT,
        TransferError::Stall => libusb::PIPE,
        TransferError::Disconnected => libusb::NO_DEVICE,
        TransferError::Fault => libusb::IO,
        TransferError::InvalidArgument => libusb::INVALID_PARAM,
        #[cfg(target_os = "linux")]
        TransferError::Unknown(ENOMEM) => libusb::NO_MEM,
        _ => libusb::OTHER,
    }
}

#[cfg(target_os = "linux")]
mod admission {
    use std::fs::{self, File, OpenOptions};
    use std::num::NonZeroU8;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::path::Path;

    use nusb::{Device, DeviceInfo, MaybeFuture};

    use super::{c_int, c_uint, error_status, io_status, libusb, refusal};

    pub(super) enum Binding {
        Available,
        Unbound,
        Admitted(Admission),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Generation {
        dev: u64,
        ino: u64,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Address {
        bus: NonZeroU8,
        device: NonZeroU8,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct NodeNumber(u64);

    impl Address {
        fn new(bus: c_uint, device: c_uint) -> Option<Self> {
            let bus = NonZeroU8::new(bus.try_into().ok()?)?;
            let device = NonZeroU8::new(device.try_into().ok()?).filter(|device| device.get() < 128)?;
            Some(Self { bus, device })
        }

        fn node_number(self) -> NodeNumber {
            const USB_DEVICE_MAJOR: u64 = 189;
            let minor = (u64::from(self.bus.get()) - 1) * 128 + (u64::from(self.device.get()) - 1);
            // Linux new_encode_dev, as returned by stat.
            NodeNumber((USB_DEVICE_MAJOR << 8) | (minor & 0xff) | ((minor & !0xff) << 12))
        }
    }

    struct OpenNode<F> {
        file: F,
        character_device: Option<NodeNumber>,
    }

    trait Usbfs {
        type File;
        type Device;

        fn generation(&self, path: &Path) -> Result<Generation, c_int>;
        fn open_node(&self, address: Address) -> Result<OpenNode<Self::File>, c_int>;
        fn initialize(&self, file: Self::File) -> Result<Self::Device, c_int>;
    }

    struct LinuxUsbfs;

    impl Usbfs for LinuxUsbfs {
        type File = File;
        type Device = Device;

        fn generation(&self, path: &Path) -> Result<Generation, c_int> {
            let metadata = fs::metadata(path).map_err(|error| io_status(&error))?;
            Ok(Generation { dev: metadata.dev(), ino: metadata.ino() })
        }

        fn open_node(&self, address: Address) -> Result<OpenNode<File>, c_int> {
            let path = format!("/dev/bus/usb/{:03}/{:03}", address.bus, address.device);
            let file = OpenOptions::new().read(true).write(true).open(path).map_err(|error| io_status(&error))?;
            let metadata = file.metadata().map_err(|error| io_status(&error))?;
            let character_device = metadata.file_type().is_char_device().then(|| NodeNumber(metadata.rdev()));
            Ok(OpenNode { file, character_device })
        }

        fn initialize(&self, file: File) -> Result<Device, c_int> {
            Device::from_fd(file.into()).wait().map_err(|error| error_status(&error))
        }
    }

    pub(super) struct Admission {
        generation: Generation,
        address: Address,
    }

    impl Admission {
        pub(super) fn new(dev: u64, ino: u64, bus: c_uint, device: c_uint) -> Result<Self, c_int> {
            let address = Address::new(bus, device).ok_or(libusb::INVALID_PARAM)?;
            Ok(Self { generation: Generation { dev, ino }, address })
        }

        pub(super) fn open_device(&self, info: &DeviceInfo) -> Result<Device, c_int> {
            let address = Address::new(info.busnum().into(), info.device_address().into()).ok_or(refusal::DEVICE_CHANGED)?;
            self.open(&LinuxUsbfs, info.sysfs_path(), address)
        }

        fn open<B: Usbfs>(&self, usbfs: &B, sysfs_path: &Path, address: Address) -> Result<B::Device, c_int> {
            if address != self.address {
                return Err(refusal::DEVICE_CHANGED);
            }
            self.check_generation(usbfs, sysfs_path)?;
            let node = usbfs.open_node(address)?;
            if node.character_device != Some(address.node_number()) {
                return Err(refusal::DEVICE_CHANGED);
            }
            self.check_generation(usbfs, sysfs_path)?;
            // nusb's from_fd issues GET_CONFIGURATION on the owned descriptor.
            let device = usbfs.initialize(node.file)?;
            self.check_generation(usbfs, sysfs_path)?;
            Ok(device)
        }

        fn check_generation(&self, usbfs: &impl Usbfs, sysfs_path: &Path) -> Result<(), c_int> {
            if self.generation != usbfs.generation(sysfs_path)? {
                return Err(refusal::DEVICE_CHANGED);
            }
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use std::cell::Cell;
        use std::path::Path;

        use super::{c_int, libusb, refusal, Address, Admission, Generation, NodeNumber, OpenNode, Usbfs};

        const A: Generation = Generation { dev: 26, ino: 100 };
        const B: Generation = Generation { dev: 26, ino: 101 };
        const USB_NODE: NodeNumber = NodeNumber(0x20bd06); // bus 5, device 7

        enum Replacement {
            None,
            BeforeOpen,
            AtOpen,
            AfterOpen,
            DuringInitialization,
        }

        struct SimulatedPort {
            replacement: Replacement,
            attached: Cell<Generation>,
            node: Option<NodeNumber>,
            request_recipient: Cell<Option<Generation>>,
        }

        impl SimulatedPort {
            fn new(replacement: Replacement, node: Option<NodeNumber>) -> Self {
                let attached = Cell::new(if matches!(replacement, Replacement::BeforeOpen) { B } else { A });
                Self { replacement, attached, node, request_recipient: Cell::new(None) }
            }

            fn open_admitted(&self, listed_bus: u32, listed_device: u32) -> Result<Generation, c_int> {
                let admission = Admission::new(A.dev, A.ino, 5, 7)?;
                let listed_address = Address::new(listed_bus, listed_device).ok_or(libusb::INVALID_PARAM)?;
                admission.open(self, Path::new("5-2"), listed_address)
            }
        }

        impl Usbfs for SimulatedPort {
            type File = Generation;
            type Device = Generation;

            fn generation(&self, _path: &Path) -> Result<Generation, c_int> {
                Ok(self.attached.get())
            }

            fn open_node(&self, _address: Address) -> Result<OpenNode<Generation>, c_int> {
                if matches!(self.replacement, Replacement::AtOpen) {
                    self.attached.set(B);
                }
                let file = self.attached.get();
                if matches!(self.replacement, Replacement::AfterOpen) {
                    self.attached.set(B);
                }
                Ok(OpenNode { file, character_device: self.node })
            }

            fn initialize(&self, file: Generation) -> Result<Generation, c_int> {
                self.request_recipient.set(Some(file));
                if matches!(self.replacement, Replacement::DuringInitialization) {
                    self.attached.set(B);
                }
                Ok(file)
            }
        }

        #[test]
        fn unchanged_attachment_opens_the_admitted_device() {
            let port = SimulatedPort::new(Replacement::None, Some(USB_NODE));
            assert_eq!(port.open_admitted(5, 7), Ok(A));
            assert_eq!(port.request_recipient.get(), Some(A));
        }

        #[test]
        fn replacement_at_same_port_never_receives_a_request() {
            for replacement in [Replacement::BeforeOpen, Replacement::AtOpen, Replacement::AfterOpen] {
                let port = SimulatedPort::new(replacement, Some(USB_NODE));
                assert_eq!(port.open_admitted(5, 7), Err(refusal::DEVICE_CHANGED));
                assert_eq!(port.request_recipient.get(), None);
            }
        }

        #[test]
        fn replacement_during_initialization_leaves_no_open_device() {
            let port = SimulatedPort::new(Replacement::DuringInitialization, Some(USB_NODE));
            assert_eq!(port.open_admitted(5, 7), Err(refusal::DEVICE_CHANGED));
            assert_eq!(port.request_recipient.get(), Some(A));
        }

        #[test]
        fn different_listed_bus_or_device_numbers_are_refused() {
            for (bus, device) in [(6, 7), (5, 8)] {
                let port = SimulatedPort::new(Replacement::None, Some(USB_NODE));
                assert_eq!(port.open_admitted(bus, device), Err(refusal::DEVICE_CHANGED));
                assert_eq!(port.request_recipient.get(), None);
            }
        }

        #[test]
        fn different_device_node_or_non_character_file_is_refused() {
            for node in [Some(NodeNumber(0x20bd07)), None] {
                let port = SimulatedPort::new(Replacement::None, node);
                assert_eq!(port.open_admitted(5, 7), Err(refusal::DEVICE_CHANGED));
                assert_eq!(port.request_recipient.get(), None);
            }
        }
    }
}

#[cfg(test)]
mod tests;
