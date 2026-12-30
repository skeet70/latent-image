use super::*;

/// (address, bmAttributes, wMaxPacketSize, bInterval)
type Endpoint = (u8, u8, u16, u8);

/// A configuration descriptor with one interface descriptor per
/// (number, alternate, class triple, endpoints) entry.
fn configuration(value: u8, interfaces: &[(u8, u8, [u8; 3], &[Endpoint])]) -> Vec<u8> {
    let mut numbers: Vec<u8> = interfaces.iter().map(|interface| interface.0).collect();
    numbers.dedup();
    let mut bytes = vec![9, 2, 0, 0, numbers.len() as u8, value, 0, 0x80, 50];
    for &(number, alternate, [class, subclass, protocol], endpoints) in interfaces {
        bytes.extend([9, 4, number, alternate, endpoints.len() as u8, class, subclass, protocol, 0]);
        for &(address, attributes, packet, interval) in endpoints {
            let [low, high] = packet.to_le_bytes();
            bytes.extend([7, 5, address, attributes, low, high, interval]);
        }
    }
    let [low, high] = (bytes.len() as u16).to_le_bytes();
    (bytes[2], bytes[3]) = (low, high);
    bytes
}

fn fields_of(bytes: &[u8]) -> Result<[c_int; FIELDS], c_int> {
    let mut fields = [0; FIELDS];
    descriptor_fields(&ConfigurationDescriptor::new(bytes).expect("well-formed configuration"), &mut fields)?;
    Ok(fields)
}

const VENDOR_CLASS: [u8; 3] = [0xff, 0, 0];

#[test]
fn listing_describes_eligible_devices_only() {
    let devices = [(0x1d6b, 0x0002, 0x0612), STOCK_DEVICE, READBACK_DEVICE, COPY_DEVICE];
    let mut described = Vec::new();
    let entries = inventory(&devices, |device| *device, |device| {
        described.push(*device);
        let mut entry = Entry::ineligible(device.0, device.1);
        entry.path = device_path(1, &[2, 3])?;
        entry.firmware = Some(Firmware::Stock);
        Ok(entry)
    })
    .unwrap();
    assert_eq!(described, [STOCK_DEVICE]);
    assert_eq!(entries[0], Entry::ineligible(0x1d6b, 0x0002));
    assert_eq!(entries[0].path, "");
    assert_eq!(entries[1].path, "001:2.3");
    assert_eq!(entries[1].firmware, Some(Firmware::Stock));
    assert_eq!(entries[2..], [Entry::ineligible(VENDOR, 0xff80), Entry::ineligible(VENDOR, 0x02b6)]);
}

#[test]
fn opening_a_listed_device_refuses_a_changed_one() {
    let listed_descriptor = [18, 1, 0, 2, 0, 0, 0, 64, 0xcb, 0x04, 0x80, 0xff, 0, 1, 0, 0, 0, 1];
    let owned: &[(usize, u8)] = &[(12, 0x01), (13, 0x5a)];
    for changes in [&[][..], &[(8, 0xca)], &[(10, 0x81)], owned] {
        let devices = [std::cell::Cell::new(listed_descriptor)];
        let entries = inventory(
            &devices,
            |device| {
                let descriptor = DeviceDescriptor::new(&device.get()).unwrap();
                (descriptor.vendor_id(), descriptor.product_id(), descriptor.device_version())
            },
            |device| {
                let descriptor = DeviceDescriptor::new(&device.get()).unwrap();
                let mut entry = Entry::ineligible(descriptor.vendor_id(), descriptor.product_id());
                entry.path = "001:2.3".into();
                entry.firmware = Some(Firmware::Stock);
                Ok(entry)
            },
        )
        .unwrap();
        let listing: Vec<_> = devices.into_iter().zip(entries).collect();
        let status = open_listed(
            &listing,
            b"001:2.3",
            |device| {
                let mut descriptor = device.get();
                for &(index, value) in changes {
                    descriptor[index] = value;
                }
                device.set(descriptor);
                Ok(device.get())
            },
            |descriptor| DeviceDescriptor::new(descriptor).unwrap(),
        )
        .map_or_else(|status| status, |_| 0);
        assert_eq!(status, if !changes.is_empty() { -117 } else { 0 });
    }
}

const STOCK_DEVICE: (u16, u16, u16) = (VENDOR, PRODUCT, 0x0100);
const READBACK_DEVICE: (u16, u16, u16) = (VENDOR, 0xff80, 0x5a01);
const COPY_DEVICE: (u16, u16, u16) = (VENDOR, 0x02b6, 0x5a02);

fn device_descriptor((vendor, product, release): (u16, u16, u16)) -> DeviceDescriptor {
    let ([v0, v1], [p0, p1], [r0, r1]) = (vendor.to_le_bytes(), product.to_le_bytes(), release.to_le_bytes());
    DeviceDescriptor::new(&[18, 1, 0, 2, 0, 0, 0, 64, v0, v1, p0, p1, r0, r1, 0, 2, 0, 1]).unwrap()
}

#[test]
fn only_the_owned_firmware_is_eligible_for_reading() {
    let devices = [
        STOCK_DEVICE,
        READBACK_DEVICE,
        COPY_DEVICE,
        (VENDOR, 0x02b6, 0x0100),
        (VENDOR, 0xff80, 0x5a02),
        (0x1d6b, 0xff80, 0x5a01),
    ];
    let entries = owned_inventory(&devices, |device| *device, |device| Ok(format!("001:{}", device.1))).unwrap();
    let eligible: Vec<_> = entries.iter().map(|entry| (entry.path.as_str(), entry.fields[2], entry.firmware)).collect();
    let none = ("", 0, None);
    assert_eq!(
        eligible,
        [
            none,
            ("001:65408", 0x5a01, Some(Firmware::Owned { release: 0x5a01 })),
            ("001:694", 0x5a02, Some(Firmware::Owned { release: 0x5a02 })),
            none,
            none,
            none,
        ]
    );
}

#[test]
fn an_owned_device_replaced_since_the_listing_is_refused() {
    let entries = owned_inventory(&[READBACK_DEVICE], |device| *device, |_| Ok("001:1".into())).unwrap();
    let listing: Vec<_> = [()].into_iter().zip(entries).collect();
    let open = |found| open_listed(&listing, b"001:1", |()| Ok(found), |found| device_descriptor(*found)).map(|opened| opened.2);
    assert_eq!(open(READBACK_DEVICE), Ok(Firmware::Owned { release: 0x5a01 }));
    assert_eq!(open(STOCK_DEVICE), Err(refusal::DEVICE_CHANGED));
    assert_eq!(open(COPY_DEVICE), Err(refusal::DEVICE_CHANGED));
}

#[test]
fn an_ineligible_device_is_not_opened_by_its_empty_path() {
    let entries = owned_inventory(&[STOCK_DEVICE], |device| *device, |_| unreachable!()).unwrap();
    let listing: Vec<_> = [()].into_iter().zip(entries).collect();
    let opened = open_listed(&listing, b"", |()| -> Result<(), c_int> { unreachable!() }, |()| unreachable!());
    assert_eq!(opened.map(|_| ()), Err(refusal::NOT_ELIGIBLE));
}

#[test]
fn a_read_is_one_of_three_requests_of_at_most_a_page() {
    for request in 0..=u8::MAX {
        assert_eq!(fuji_usb_read_admitted(request, 32) != 0, [0x49, 0x4d, 0x54].contains(&request), "{request:#04x}");
    }
    for (size, admitted) in [(-1, false), (0, false), (1, true), (4096, true), (4097, false)] {
        assert_eq!(fuji_usb_read_admitted(0x4d, size) != 0, admitted, "{size} bytes");
    }
}

#[test]
fn a_claim_needs_stock_and_a_read_the_owned_firmware() {
    let [stock, owned] = [Firmware::Stock, Firmware::Owned { release: 0x5a01 }].map(|firmware| Opened { device: (), firmware });
    assert_eq!((stock.stock(), stock.owned()), (Some(&()), None));
    assert_eq!((owned.stock(), owned.owned()), (None, Some(&())));
}

#[test]
fn a_read_asks_the_device_itself() {
    let setup = read_setup(0x4d, 0x1234, 0x4010, 4096);
    assert!(matches!((setup.control_type, setup.recipient), (ControlType::Vendor, Recipient::Device)));
    assert_eq!((setup.request, setup.value, setup.index, setup.length), (0x4d, 0x1234, 0x4010, 4096));
}

#[test]
fn no_read_follows_one_that_was_not_given_back() {
    let read = || {
        let (mut bytes, mut count) = ([0; 32], 0);
        // SAFETY: the buffer has the size given and the count is writable.
        unsafe { fuji_usb_read(0x49, 0, 0, bytes.as_mut_ptr(), 32, 1000, &mut count) }
    };
    assert_eq!(read(), refusal::TRANSFER);
    session().unreaped = true;
    let status = read();
    session().unreaped = false;
    assert_eq!(status, refusal::UNREAPED);
}

#[test]
fn a_short_read_reports_the_bytes_that_came() {
    let mut bytes = [0; 4];
    assert_eq!(finish_read(&[1, 2], &mut bytes), (0, 2));
    assert_eq!(bytes, [1, 2, 0, 0]);
    assert_eq!(finish_read(&[1, 2, 3, 4, 5], &mut bytes), (libusb::OVERFLOW, 4));
}

#[test]
fn listing_refuses_more_than_64_devices() {
    let devices = [(0, 0, 0); MAX_DEVICES + 1];
    assert_eq!(inventory(&devices, |device| *device, |_| unreachable!()), Err(refusal::TOO_MANY));
}

#[test]
fn a_failed_description_fails_the_listing() {
    assert_eq!(inventory(&[STOCK_DEVICE], |device| *device, |_| Err(refusal::DESCRIPTORS)), Err(refusal::DESCRIPTORS));
}

#[test]
fn paths_are_bus_and_port_chain() {
    assert_eq!(device_path(5, &[1]).unwrap(), "005:1");
    assert_eq!(device_path(255, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap(), "255:1.2.3.4.5.6.7.8");
    assert_eq!(device_path(1, &[]), Err(refusal::PORTS));
    assert_eq!(device_path(1, &[1; 9]), Err(refusal::PORTS));
}

#[test]
fn extra_endpoints_and_bulk_pair_fill_their_slots() {
    let bytes = configuration(
        1,
        &[(0, 0, VENDOR_CLASS, &[(0x81, 2, 512, 2), (0x02, 2, 512, 1), (0x83, 3, 16, 8)])],
    );
    let fields = fields_of(&bytes).unwrap();
    assert_eq!(fields[12..=16], [1, 0x83, 3, 16, 8]);
    assert_eq!((fields[8], fields[10], fields[37]), (0x81, 512, 2));
    assert_eq!((fields[9], fields[11], fields[38]), (0x02, 512, 1));
}

/// The S01 jig-mode layout (E-JIG-USB-DESCRIPTORS), OUT listed before IN.
#[test]
fn jig_layout_fills_every_slot_the_haskell_provider_reads() {
    let bytes = configuration(
        1,
        &[(0, 0, [0xff, 0x21, 0xff], &[(0x01, 2, 512, 1), (0x82, 2, 512, 0), (0x83, 3, 8, 4)])],
    );
    let fields = fields_of(&bytes).unwrap();
    let expected = [
        (2, 1), (3, 0), (4, 0), (5, 0xff), (6, 0x21), (7, 0xff), (8, 0x82), (9, 0x01), (10, 512), (11, 512),
        (12, 1), (13, 0x83), (14, 3), (15, 8), (16, 4), (37, 0), (38, 1),
    ];
    for (slot, value) in expected {
        assert_eq!(fields[slot], value, "slot {slot}");
    }
}

#[test]
fn other_descriptor_shapes_are_refused() {
    let pair: &[Endpoint] = &[(0x81, 2, 512, 0), (0x02, 2, 512, 0)];
    let refused: [Vec<u8>; 7] = [
        configuration(1, &[(0, 0, VENDOR_CLASS, pair), (1, 0, VENDOR_CLASS, pair)]),
        configuration(1, &[(0, 0, VENDOR_CLASS, pair), (0, 1, VENDOR_CLASS, pair)]),
        configuration(1, &[(1, 0, VENDOR_CLASS, pair)]),
        configuration(1, &[(0, 0, VENDOR_CLASS, &[(0x81, 2, 512, 0)])]),
        configuration(1, &[(0, 0, VENDOR_CLASS, &[(0x81, 2, 512, 0), (0x82, 2, 512, 0)])]),
        configuration(1, &[(0, 0, VENDOR_CLASS, &[(0x81, 0x12, 512, 0), (0x02, 2, 512, 0)])]),
        configuration(
            1,
            &[(
                0,
                0,
                VENDOR_CLASS,
                &[(0x81, 2, 512, 0), (0x02, 2, 512, 0), (0x83, 3, 8, 4), (0x84, 3, 8, 4), (0x85, 3, 8, 4), (0x86, 3, 8, 4), (0x87, 3, 8, 4), (0x88, 3, 8, 4), (0x89, 3, 8, 4)],
            )],
        ),
    ];
    for (index, bytes) in refused.iter().enumerate() {
        assert_eq!(fields_of(bytes), Err(refusal::DESCRIPTORS), "shape {index}");
    }
}

#[test]
fn sysfs_descriptors_yield_each_configuration() {
    let pair: &[Endpoint] = &[(0x81, 2, 512, 0), (0x02, 2, 512, 0)];
    let mut descriptors = vec![18, 1];
    descriptors.resize(18, 0);
    descriptors.extend(configuration(1, &[(0, 0, VENDOR_CLASS, pair)]));
    descriptors.extend(configuration(2, &[(0, 0, [0xff, 0x21, 0xff], pair)]));
    let values: Vec<u8> = configurations(&descriptors).map(|configuration| configuration.configuration_value()).collect();
    assert_eq!(values, [1, 2]);
    assert_eq!(configurations(&descriptors[..20]).count(), 0);
}

#[test]
fn a_bound_driver_refuses_the_claim_before_claiming() {
    let mut claimed = false;
    assert_eq!(claim(Ok(true), || { claimed = true; Ok(()) }), Err(refusal::DRIVER_BOUND));
    assert!(!claimed);
    assert_eq!(claim(Err(libusb::NO_DEVICE), || -> Result<(), c_int> { unreachable!() }), Err(libusb::NO_DEVICE));
    assert_eq!(claim(Ok(false), || Ok(7)), Ok(7));
}

#[test]
fn partial_transfers_keep_their_bytes_and_status() {
    assert_eq!(completion_outcome(Err(TransferError::Cancelled), 3, 128), (libusb::TIMEOUT, 3));
    assert_eq!(completion_outcome(Err(TransferError::Stall), 0, 12), (libusb::PIPE, 0));
    assert_eq!(completion_outcome(Ok(()), 12, 12), (0, 12));
    assert_eq!(completion_outcome(Ok(()), 512, 128), (libusb::OVERFLOW, 128));
}

#[test]
fn bulk_in_overflow_reports_the_requested_count_and_bytes() {
    let mut bytes = [0; 3];
    let completion = Completion { buffer: Buffer::from(&[1, 2, 3, 4][..]), actual_len: 4, status: Ok(()) };
    assert_eq!(finish_bulk_in(completion, &mut bytes), (-8, 3));
    assert_eq!(bytes, [1, 2, 3]);
}

#[cfg(target_os = "linux")]
#[test]
fn bulk_in_kernel_out_of_memory_returns_libusb_no_memory() {
    let mut bytes = [0xff; 3];
    let completion = Completion { buffer: Buffer::new(3), actual_len: 0, status: Err(TransferError::Unknown(12)) };
    assert_eq!(finish_bulk_in(completion, &mut bytes), (-11, 0));
    assert_eq!(bytes, [0xff; 3]);
}

#[cfg(target_os = "linux")]
#[test]
fn sysfs_read_out_of_memory_has_a_distinct_status() {
    use std::io::Error;

    assert_eq!(io_status(&Error::from_raw_os_error(12)), -11);
    assert_eq!(io_status(&Error::other("read failed")), -1);
}

#[test]
fn size_gate_admits_one_chunk_in_and_292_bytes_otherwise() {
    for (kind, size, admitted) in [
        (2, 1, true), (2, 0x10_0000, true), (2, 0x10_0001, false), (2, 0, false),
        (1, 292, true), (1, 293, false), (1, 0x10_0000, false), (0, 12, true), (0, 293, false), (0, 0x10_0000, false),
    ] {
        assert_eq!(size_admitted(kind, size), admitted, "kind {kind}, {size} bytes");
    }
}

/// The LW1 control write: a request the host's USB stack never gives back.
#[test]
fn a_transfer_never_given_back_is_left_pending_at_the_deadline() {
    static TRACE: Trace = Trace::new();
    let trace = &TRACE;
    trace.begin();
    let start = Instant::now();
    let outcome = wait_until(std::future::pending::<()>(), start + Duration::from_millis(50), trace);
    let waited = start.elapsed();
    assert_eq!(outcome, None);
    assert!(waited >= Duration::from_millis(50) && waited < Duration::from_secs(2), "waited {waited:?}");
    assert!(trace.text().contains("still pending at the provider's deadline"), "{}", trace.text());
}

/// Given back on nusb's event thread, as a completion is.
#[test]
fn a_transfer_given_back_on_the_event_thread_wakes_the_waiter() {
    struct GivenBack(Arc<Mutex<(bool, Option<Waker>)>>);
    impl Future for GivenBack {
        type Output = u8;
        fn poll(self: std::pin::Pin<&mut Self>, context: &mut Context<'_>) -> Poll<u8> {
            let mut state = self.0.lock().unwrap();
            if state.0 {
                Poll::Ready(7)
            } else {
                state.1 = Some(context.waker().clone());
                Poll::Pending
            }
        }
    }
    static TRACE: Trace = Trace::new();
    let trace = &TRACE;
    trace.begin();
    let state = Arc::new(Mutex::new((false, None::<Waker>)));
    let events = {
        let state = state.clone();
        std::thread::Builder::new()
            .name("nusb-events".into())
            .spawn(move || loop {
                let waker = {
                    let mut state = state.lock().unwrap();
                    let waker = state.1.take();
                    state.0 = waker.is_some();
                    waker
                };
                match waker {
                    Some(waker) => break waker.wake(),
                    None => std::thread::sleep(Duration::from_millis(5)),
                }
            })
            .unwrap()
    };
    let outcome = wait_until(GivenBack(state), Instant::now() + Duration::from_secs(5), trace);
    events.join().unwrap();
    assert_eq!(outcome, Some(7));
    assert!(trace.text().contains("nusb-events: woken"), "{}", trace.text());
}

#[test]
fn a_trace_keeps_48_lines_of_at_most_160_bytes_and_counts_the_rest() {
    let trace = Trace::new();
    trace.note(format_args!("before any transfer"));
    assert_eq!(trace.text(), "");
    trace.begin();
    for index in 0..50 {
        trace.note(format_args!("{index} {}", "é".repeat(200)));
    }
    let text = trace.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 49);
    assert!(lines[..48].iter().all(|line| line.len() <= 160 && line.starts_with('+')), "{text}");
    assert_eq!(lines[48], "2 later lines dropped");
    trace.begin();
    assert_eq!(trace.text(), "");
}
